//! PID Review pane: closed-loop step-response estimates (Wiener deconvolution), frequency
//! response + coherence, and per-axis `P`/`I`/`D`/`FF` term breakdown from `RATE` or
//! `PIDR`/`PIDP`/`PIDY`, split automatically by PID parameter changes.

use crate::spectrum::fft;
use crate::state::{AppState, LogId, LogKey};
use crate::util::{fmt_time, series_color, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints, VLine};
use logcore::{EventKind, Log, VehicleType};
use std::borrow::Cow;
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum Axis {
    #[default]
    Roll,
    Pitch,
    Yaw,
}

impl Axis {
    const ALL: [Axis; 3] = [Axis::Roll, Axis::Pitch, Axis::Yaw];

    pub fn label(self) -> &'static str {
        match self {
            Axis::Roll => "Roll",
            Axis::Pitch => "Pitch",
            Axis::Yaw => "Yaw",
        }
    }

    fn pid_table(self) -> &'static str {
        match self {
            Axis::Roll => "PIDR",
            Axis::Pitch => "PIDP",
            Axis::Yaw => "PIDY",
        }
    }

    /// The parameter prefixes of the rate controller whose data `src` holds, for this axis.
    ///
    /// On Plane, `RATE` comes only from the QuadPlane VTOL controller (`Q_A_RAT_*`) and the
    /// fixed-wing loop is `PIDR`/`PIDP`/`PIDY` (`RLL_RATE_*`, `RLL2SRV_*` before 4.1). On the
    /// other vehicles both are the multicopter controller (`ATC_RAT_*`), or Rover's steering
    /// rate controller (`ATC_STR_RAT_*`) for yaw.
    fn gain_prefixes(self, src: &str, vehicle: VehicleType) -> &'static [&'static str] {
        let vtol = src == "RATE";
        match (vehicle, vtol, self) {
            (VehicleType::Plane, true, Axis::Roll) => &["Q_A_RAT_RLL_"],
            (VehicleType::Plane, true, Axis::Pitch) => &["Q_A_RAT_PIT_"],
            (VehicleType::Plane, true, Axis::Yaw) => &["Q_A_RAT_YAW_"],
            (VehicleType::Plane, false, Axis::Roll) => &["RLL_RATE_", "RLL2SRV_"],
            (VehicleType::Plane, false, Axis::Pitch) => &["PTCH_RATE_", "PTCH2SRV_"],
            (VehicleType::Plane, false, Axis::Yaw) => &["YAW_RATE_", "YAW2SRV_"],
            (VehicleType::Unknown, true, Axis::Roll) => &["ATC_RAT_RLL_", "Q_A_RAT_RLL_"],
            (VehicleType::Unknown, true, Axis::Pitch) => &["ATC_RAT_PIT_", "Q_A_RAT_PIT_"],
            (VehicleType::Unknown, true, Axis::Yaw) => &["ATC_RAT_YAW_", "Q_A_RAT_YAW_"],
            (VehicleType::Unknown, false, Axis::Roll) => &["ATC_RAT_RLL_", "RLL_RATE_", "RLL2SRV_"],
            (VehicleType::Unknown, false, Axis::Pitch) => &["ATC_RAT_PIT_", "PTCH_RATE_", "PTCH2SRV_"],
            (VehicleType::Unknown, false, Axis::Yaw) => &["ATC_RAT_YAW_", "YAW_RATE_", "YAW2SRV_", "ATC_STR_RAT_"],
            (_, _, Axis::Roll) => &["ATC_RAT_RLL_"],
            (_, _, Axis::Pitch) => &["ATC_RAT_PIT_"],
            (_, _, Axis::Yaw) => &["ATC_RAT_YAW_", "ATC_STR_RAT_"],
        }
    }
}

/// The gains shown in a segment's label, by their parameter suffix.
const GAINS: [&str; 4] = ["P", "I", "D", "FF"];

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
enum PidView {
    #[default]
    Step,
    Frequency,
    Terms,
}

#[derive(Clone, Debug)]
pub struct StepResponse {
    pub time_ms: Vec<f64>,
    pub response: Vec<f64>,
    pub rise_ms: Option<f64>,
    pub settling_ms: Option<f64>,
    pub overshoot_pct: f64,
    /// The level the response settles at (mean over 200–400 ms), which the statistics
    /// are measured against; `None` when the estimate is too short to tell.
    pub final_value: Option<f64>,
    pub freq_hz: Vec<f64>,
    pub mag_db: Vec<f64>,
    pub coherence: Vec<f64>,
    pub bandwidth_hz: Option<f64>,
    pub mean_coherence: f64,
    pub windows: usize,
    /// Length of each analysis window, s (windows overlap by half).
    pub window_s: f64,
    pub rate_hz: f64,
}

impl StepResponse {
    /// The estimate settles far from 1, so its statistics would mislead (WebTools'
    /// `unreliable`: final value outside 0.5–1.5).
    pub fn unsettled(&self) -> bool {
        self.final_value.is_some_and(|f| !(STATS_FINAL_MIN..=STATS_FINAL_MAX).contains(&f))
    }

    pub fn low_coherence(&self) -> bool {
        self.mean_coherence < COHERENCE_OK
    }
}

/// Step statistics as the WebTools' PID review measures them (`get_step_stats`): over the
/// first 400 ms (the end of the estimate can turn up or down from the method), against the
/// mean over 200–400 ms.
const STATS_END_MS: f64 = 400.0;
const STATS_FINAL_START_MS: f64 = 200.0;
const STATS_FINAL_MIN: f64 = 0.5;
const STATS_FINAL_MAX: f64 = 1.5;
const STATS_SETTLE_BAND: f64 = 0.05;
const STATS_RISING_MS: f64 = 50.0;
/// Slowest rate data a step response can be estimated from.
const MIN_RATE_HZ: f64 = 50.0;
/// Mean coherence (1–10 Hz) under which the input explains too little of the output for
/// the estimate to be trusted; the dashed line on the coherence plot.
pub const COHERENCE_OK: f64 = 0.6;

/// `(rise_ms, settling_ms, overshoot_pct, final_value)` of a step response estimate.
fn step_stats(time_ms: &[f64], response: &[f64]) -> (Option<f64>, Option<f64>, f64, Option<f64>) {
    let none = (None, None, 0.0, None);
    let Some(len) = time_ms.iter().position(|&t| t > STATS_END_MS) else { return none };
    let Some(final_start) = time_ms.iter().position(|&t| t >= STATS_FINAL_START_MS) else { return none };
    if len < 20 || final_start + 1 >= len {
        return none;
    }
    let fin = response[final_start..len].iter().sum::<f64>() / (len - final_start) as f64;
    if !(STATS_FINAL_MIN..=STATS_FINAL_MAX).contains(&fin) {
        return (None, None, 0.0, Some(fin));
    }
    let (t, r) = (&time_ms[..len], &response[..len]);
    let cross = |level: f64| {
        (1..len).find(|&i| r[i - 1] < level && r[i] >= level).map(|i| {
            let f = (level - r[i - 1]) / (r[i] - r[i - 1]).max(1e-9);
            t[i - 1] + f * (t[i] - t[i - 1])
        })
    };
    let rise = match (cross(0.1 * fin), cross(0.9 * fin)) {
        (Some(a), Some(b)) if b >= a => Some(b - a),
        _ => None,
    };
    let peak_i = (0..len).fold(0, |m, i| if r[i] > r[m] { i } else { m });
    let peak = r[peak_i];
    // No overshoot while still rising at the end: judged on the trend, so noise on the
    // last sample does not flip it.
    let rising_start = t.iter().position(|&x| x >= t[len - 1] - STATS_RISING_MS).unwrap_or(0);
    let rising = peak_i >= rising_start && r[len - 1] > r[rising_start] && peak - r[len - 1] <= STATS_SETTLE_BAND * fin;
    let overshoot = if rising { 0.0 } else { ((peak - fin) / fin).max(0.0) * 100.0 };
    let settle = match (0..len).rfind(|&i| (r[i] - fin).abs() > STATS_SETTLE_BAND * fin) {
        Some(i) if i + 1 < len => Some(t[i + 1]),
        Some(_) => None,
        None => Some(t[0]),
    };
    (rise, settle, overshoot, Some(fin))
}

#[derive(Clone, Debug)]
pub struct PidTerms {
    pub time: Vec<f64>,
    pub p: Vec<f64>,
    pub i: Vec<f64>,
    pub d: Vec<f64>,
    pub ff: Vec<f64>,
    pub rms: [f64; 4],
}

#[derive(Clone, Debug)]
pub struct TermsFft {
    pub freq_hz: Vec<f64>,
    pub p: Vec<f64>,
    pub i: Vec<f64>,
    pub d: Vec<f64>,
    pub ff: Vec<f64>,
    /// Peak `(freq_hz, amp)` of `D` above `10 Hz` (highlights D-term noise amplification).
    pub d_peak_hz: Option<(f64, f64)>,
}

#[derive(Clone, Debug)]
pub struct SegmentResult {
    /// The compared log's id and name, for a segment of it; `None` for the current log's.
    pub from: Option<(LogId, String)>,
    pub t0: f64,
    pub t1: f64,
    pub params_summary: String,
    pub step: Result<StepResponse, String>,
}

/// The current log, axis, armed only, plot range, mode, all axes, the range, the compared log.
type CacheKey = (LogKey, Axis, bool, bool, Option<String>, bool, Option<(u64, u64)>, Option<LogKey>);

struct Computed {
    key: CacheKey,
    source: Option<&'static str>,
    results: Vec<SegmentResult>,
    all_axes: Option<[Vec<SegmentResult>; 3]>,
}

/// The controller terms, worked out only while the PID terms view is open, and their
/// spectra only while it shows them (four masked columns and four Welch FFTs).
struct TermsComputed {
    key: CacheKey,
    /// Whether `terms_fft` was computed (it is `None` too when there were too few samples).
    with_fft: bool,
    terms: Option<PidTerms>,
    terms_fft: Option<TermsFft>,
}

pub struct PidReviewState {
    axis: Axis,
    all_axes: bool,
    view: PidView,
    terms_as_fft: bool,
    armed_only: bool,
    use_plot_range: bool,
    mode_filter: Option<String>,
    /// Another open log whose segments are shown with this one's.
    compare: Option<LogId>,
    shown: Option<Computed>,
    job: Option<(CacheKey, Receiver<Computed>)>,
    terms: Option<TermsComputed>,
    terms_job: Option<Receiver<TermsComputed>>,
    settle: crate::util::Settle<CacheKey>,
    visible: Vec<bool>,
    fit: bool,
}

impl Default for PidReviewState {
    fn default() -> Self {
        PidReviewState {
            axis: Axis::Roll,
            all_axes: false,
            view: PidView::Step,
            terms_as_fft: false,
            armed_only: true,
            use_plot_range: false,
            mode_filter: None,
            compare: None,
            shown: None,
            job: None,
            terms: None,
            terms_job: None,
            settle: Default::default(),
            visible: Vec::new(),
            fit: false,
        }
    }
}

type AxisData<'a> = (&'static str, &'a [f64], Cow<'a, [f64]>, Cow<'a, [f64]>);

pub fn extract_axis(log: &Log, axis: Axis) -> Option<AxisData<'_>> {
    if let Some(t) = log.messages.get("RATE") {
        let (dn, an) = match axis {
            Axis::Roll => ("RDes", "R"),
            Axis::Pitch => ("PDes", "P"),
            Axis::Yaw => ("YDes", "Y"),
        };
        if let (Some(des), Some(act)) = (t.num(dn), t.num(an)) {
            return Some(("RATE", &t.time, des, act));
        }
    }
    let tbl = axis.pid_table();
    if let Some(t) = log.messages.get(tbl) {
        if let (Some(des), Some(act)) = (t.num("Tar"), t.num("Act")) {
            return Some((tbl, &t.time, des, act));
        }
    }
    None
}

/// Armed time intervals from `EventKind::Arm`/`Disarm`. Empty if the log has no arm events.
/// A log that starts armed (split, or started in flight) is armed from its start until its
/// first disarm.
pub fn armed_spans(log: &Log) -> Vec<(f64, f64)> {
    let mut spans = Vec::new();
    let mut start: Option<f64> = None;
    let mut seen = false;
    for e in &log.events {
        match e.kind {
            EventKind::Arm if start.is_none() => {
                start = Some(e.time);
                seen = true;
            }
            EventKind::Disarm => {
                if !seen && start.is_none() {
                    start = Some(log.t_min);
                }
                seen = true;
                if let Some(t0) = start.take() {
                    if e.time > t0 {
                        spans.push((t0, e.time));
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(t0) = start {
        if log.t_max > t0 {
            spans.push((t0, log.t_max));
        }
    }
    spans
}

/// Time intervals during which `log` was in flight mode `mode_name`.
pub fn mode_spans(log: &Log, mode_name: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for (i, m) in log.modes.iter().enumerate() {
        if m.name == mode_name {
            let next = log.modes.get(i + 1).map_or(log.t_max, |n| n.time);
            if next > m.time {
                out.push((m.time, next));
            }
        }
    }
    out
}

/// Intersection of two sorted span lists. Returns empty if either is empty.
pub fn intersect_spans(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if hi > lo {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Whether time `t` is in `allowed` (empty: everything is).
fn in_spans(allowed: &[(f64, f64)], t: f64) -> bool {
    allowed.is_empty() || allowed.iter().any(|&(a, b)| t >= a && t <= b)
}

/// `col` with every sample outside `allowed` made NaN (the spectrum skips those, splitting
/// its averaging at the gaps).
fn masked(time: &[f64], col: &[f64], allowed: &[(f64, f64)]) -> Vec<f64> {
    time.iter().zip(col).map(|(&t, &v)| if in_spans(allowed, t) { v } else { f64::NAN }).collect()
}

/// The spans the analysis uses: armed (if asked) and in the chosen mode, or one empty
/// span when nothing is left.
fn allowed_spans(log: &Log, armed_only: bool, mode: Option<&str>) -> Vec<(f64, f64)> {
    let armed = if armed_only { armed_spans(log) } else { Vec::new() };
    let Some(name) = mode else { return armed };
    let ms = mode_spans(log, name);
    let spans = if armed.is_empty() || ms.is_empty() { ms } else { intersect_spans(&armed, &ms) };
    if spans.is_empty() {
        vec![(1.0, 0.0)]
    } else {
        spans
    }
}

/// Keep the controller terms current while the PID terms view is open: collect a finished
/// job, then start one (one at a time) when they are for another setup or lack the
/// spectra the view now shows.
fn terms_job(
    ctx: &egui::Context,
    ps: &mut PidReviewState,
    key: &CacheKey,
    log: &std::sync::Arc<Log>,
    range: Option<(f64, f64)>,
) {
    if let Some(rx) = &ps.terms_job {
        match rx.try_recv() {
            Ok(done) => {
                ps.terms = Some(done);
                ps.terms_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ps.terms_job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        }
    }
    if ps.view != PidView::Terms {
        return;
    }
    let want_fft = ps.terms_as_fft;
    if ps.terms.as_ref().is_some_and(|t| t.key == *key && (t.with_fft || !want_fft)) {
        return;
    }
    let (key, log, axis) = (key.clone(), log.clone(), ps.axis);
    let (armed_only, mode) = (ps.armed_only, ps.mode_filter.clone());
    let ctx = ctx.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let done = crate::util::guarded("PID terms", || {
            let allowed = allowed_spans(&log, armed_only, mode.as_deref());
            let terms = extract_pid_terms(&log, axis, range, &allowed);
            let terms_fft = if want_fft { compute_pid_terms_fft(&log, axis, range, &allowed) } else { None };
            Ok(TermsComputed { key: key.clone(), with_fft: want_fft, terms, terms_fft })
        })
        .unwrap_or(TermsComputed { key, with_fft: want_fft, terms: None, terms_fft: None });
        let _ = tx.send(done);
        ctx.request_repaint();
    });
    ps.terms_job = Some(rx);
}

/// Compute amplitude spectra for `P`, `I`, `D`, `FF` terms from `PIDR`/`PIDP`/`PIDY`, over
/// the `allowed` spans (armed, mode) within `range`.
pub fn compute_pid_terms_fft(
    log: &Log,
    axis: Axis,
    range: Option<(f64, f64)>,
    allowed: &[(f64, f64)],
) -> Option<TermsFft> {
    let t = log.messages.get(axis.pid_table())?;
    let p_col = masked(&t.time, &t.num("P")?, allowed);
    let i_col = masked(&t.time, &t.num("I")?, allowed);
    let d_col = masked(&t.time, &t.num("D")?, allowed);
    let ff_col = t.num("FF").map(|c| masked(&t.time, &c, allowed));
    let t0 = range.map_or(log.t_min, |r| r.0);
    let t1 = range.map_or(log.t_max, |r| r.1);
    let sp_p = crate::spectrum::spectrum(&t.time, &p_col, t0, t1, 512).ok()?;
    let sp_i = crate::spectrum::spectrum(&t.time, &i_col, t0, t1, 512).ok()?;
    let sp_d = crate::spectrum::spectrum(&t.time, &d_col, t0, t1, 512).ok()?;
    let sp_ff = ff_col.and_then(|c| crate::spectrum::spectrum(&t.time, &c, t0, t1, 512).ok());
    let d_peak_hz = sp_d
        .freq
        .iter()
        .zip(&sp_d.amp)
        .filter(|(&f, _)| f > 10.0)
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(&f, &a)| (f, a));
    let n = sp_p.freq.len().min(sp_i.amp.len()).min(sp_d.amp.len());
    let ff = match sp_ff {
        Some(s) if s.amp.len() >= n => s.amp[..n].to_vec(),
        _ => vec![0.0; n],
    };
    Some(TermsFft {
        freq_hz: sp_p.freq[..n].to_vec(),
        p: sp_p.amp[..n].to_vec(),
        i: sp_i.amp[..n].to_vec(),
        d: sp_d.amp[..n].to_vec(),
        ff,
        d_peak_hz,
    })
}

/// Extract per-axis `P`, `I`, `D`, `FF` traces from `PIDR`/`PIDP`/`PIDY`, thinned to ≤ 2000 pts,
/// over the `allowed` spans (armed, mode) within `range`.
pub fn extract_pid_terms(log: &Log, axis: Axis, range: Option<(f64, f64)>, allowed: &[(f64, f64)]) -> Option<PidTerms> {
    let t = log.messages.get(axis.pid_table())?;
    let p_col = t.num("P")?;
    let i_col = t.num("I")?;
    let d_col = t.num("D")?;
    let ff_col = t.num("FF");
    let n = t.time.len().min(p_col.len()).min(i_col.len()).min(d_col.len());
    let (t0, t1) = range.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let i0 = t.time[..n].partition_point(|&x| x < t0);
    let i1 = t.time[..n].partition_point(|&x| x <= t1);
    let span = i1.saturating_sub(i0);
    if span < 2 {
        return None;
    }
    let mut sum_sq = [0.0f64; 4];
    let mut cnt = 0usize;
    for k in (i0..i1).filter(|&k| in_spans(allowed, t.time[k])) {
        let vals = [p_col[k], i_col[k], d_col[k], ff_col.as_ref().and_then(|c| c.get(k)).copied().unwrap_or(0.0)];
        if vals.iter().all(|v| v.is_finite()) {
            for a in 0..4 {
                sum_sq[a] += vals[a] * vals[a];
            }
            cnt += 1;
        }
    }
    if cnt == 0 {
        return None;
    }
    let rms = sum_sq.map(|s| (s / cnt as f64).sqrt());
    let stride = (span / 2000).max(1);
    let mut time = Vec::with_capacity(span / stride + 1);
    let mut p = Vec::with_capacity(time.capacity());
    let mut i = Vec::with_capacity(time.capacity());
    let mut d = Vec::with_capacity(time.capacity());
    let mut ff = Vec::with_capacity(time.capacity());
    for k in (i0..i1).step_by(stride).filter(|&k| in_spans(allowed, t.time[k])) {
        let ffv = ff_col.as_ref().and_then(|c| c.get(k)).copied().unwrap_or(0.0);
        if t.time[k].is_finite() && p_col[k].is_finite() && i_col[k].is_finite() && d_col[k].is_finite() {
            time.push(t.time[k]);
            p.push(p_col[k]);
            i.push(i_col[k]);
            d.push(d_col[k]);
            ff.push(if ffv.is_finite() { ffv } else { 0.0 });
        }
    }
    Some(PidTerms { time, p, i, d, ff, rms })
}

/// Split `[t0, t1]` into segments separated by non-automatic changes to the gains of the
/// controller whose data `src` holds (see [`Axis::gain_prefixes`]).
pub fn segments(log: &Log, axis: Axis, src: &str, range: Option<(f64, f64)>) -> Vec<(f64, f64, String)> {
    let prefixes = axis.gain_prefixes(src, log.vehicle);
    let (t0, t1) = range.unwrap_or((log.t_min, log.t_max));
    if !(t0.is_finite() && t1.is_finite() && t1 - t0 >= 2.0) {
        return Vec::new();
    }
    // Changes less than 2 s apart (P, I and D set one after another) are one retune: the
    // segment starts after the last of them, so it and its label hold all of them.
    let mut bounds: Vec<f64> = vec![t0];
    let mut burst_start = f64::NEG_INFINITY;
    for c in &log.param_changes {
        if c.automatic || !prefixes.iter().any(|p| c.name.starts_with(p)) || c.time <= t0 || c.time >= t1 {
            continue;
        }
        if c.time - burst_start < 2.0 {
            *bounds.last_mut().unwrap() = c.time;
        } else {
            burst_start = c.time;
            bounds.push(c.time);
        }
    }
    bounds.push(t1);
    let mut out = Vec::new();
    for w in bounds.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b - a < 2.0 {
            continue;
        }
        let sample_t = (a + 0.5).min(b);
        let mut seen = Vec::new();
        let mut parts = Vec::new();
        for (pre, short) in prefixes.iter().flat_map(|p| GAINS.map(|g| (p, g))) {
            if seen.contains(&short) {
                continue;
            }
            if let Some(p) = log.params.get(&format!("{pre}{short}")) {
                let v = p.value_at(sample_t).unwrap_or(p.value);
                seen.push(short);
                parts.push(format!("{short}={}", logcore::fmt_sig(v, 3)));
            }
        }
        let summary = if parts.is_empty() { "—".into() } else { parts.join(" ") };
        out.push((a, b, summary));
    }
    out
}

/// Estimate the closed-loop step response, frequency magnitude, and coherence from
/// `des` → `act` over `[t0, t1]` via regularized Wiener deconvolution, from the samples in
/// `allowed` (armed, and in the chosen mode; empty: all).
pub fn estimate_step_response(
    time: &[f64],
    des: &[f64],
    act: &[f64],
    t0: f64,
    t1: f64,
    allowed: &[(f64, f64)],
    slow_hint: &str,
) -> Result<StepResponse, String> {
    let n_in = time.len().min(des.len()).min(act.len());
    let i0 = time[..n_in].partition_point(|&t| t < t0);
    let i1 = time[..n_in].partition_point(|&t| t <= t1);
    let mut t = Vec::with_capacity(i1.saturating_sub(i0));
    let mut x = Vec::with_capacity(t.capacity());
    let mut y = Vec::with_capacity(t.capacity());
    for i in i0..i1 {
        if time[i].is_finite()
            && des[i].is_finite()
            && act[i].is_finite()
            && in_spans(allowed, time[i])
            && t.last().is_none_or(|&prev| time[i] > prev)
        {
            t.push(time[i]);
            x.push(des[i]);
            y.push(act[i]);
        }
    }
    if t.len() < 64 {
        return Err("too few samples in this segment".into());
    }
    let step = crate::spectrum::median_step(&t).ok_or("no time between samples")?;
    let rate_hz = 1.0 / step;
    if rate_hz < MIN_RATE_HZ {
        // Without fast attitude logging the firmware writes RATE and PIDx at 10 Hz
        // (`ten_hz_logging_loop`): too slow to see how the rate loop responds.
        // `slow_hint` says how to log faster: it differs between vehicles.
        return Err(format!(
            "rates logged at only {rate_hz:.0} Hz; this needs {MIN_RATE_HZ:.0} Hz or more. {slow_hint}"
        ));
    }

    let win = ((1.5 * rate_hz).round() as usize).clamp(256, 2048).next_power_of_two().min(2048);
    let hop = win / 2;
    let window: Vec<f64> =
        (0..win).map(|k| 0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / win as f64).cos()).collect();

    let mut s_xy_r = vec![0.0f64; win];
    let mut s_xy_i = vec![0.0f64; win];
    let mut s_xx = vec![0.0f64; win];
    let mut s_yy = vec![0.0f64; win];
    let mut windows = 0usize;
    let (mut rx, mut ix) = (vec![0.0; win], vec![0.0; win]);
    let (mut ry, mut iy) = (vec![0.0; win], vec![0.0; win]);

    let runs = crate::spectrum::even_runs(&t, step, 1_000_000.0).ok_or("segment too long: zoom in or narrow range")?;
    let (mut ex, mut ey) = (Vec::new(), Vec::new());
    for run in runs {
        let n = run.2;
        if n >= win {
            crate::spectrum::resample_run(&t, &x, run, step, &mut ex);
            crate::spectrum::resample_run(&t, &y, run, step, &mut ey);
            let mut start = 0;
            while start + win <= n {
                let mx: f64 = ex[start..start + win].iter().sum::<f64>() / win as f64;
                let my: f64 = ey[start..start + win].iter().sum::<f64>() / win as f64;
                let rms = (ex[start..start + win].iter().map(|v| (v - mx) * (v - mx)).sum::<f64>() / win as f64).sqrt();
                if rms >= 0.5 {
                    for k in 0..win {
                        rx[k] = (ex[start + k] - mx) * window[k];
                        ix[k] = 0.0;
                        ry[k] = (ey[start + k] - my) * window[k];
                        iy[k] = 0.0;
                    }
                    fft(&mut rx, &mut ix);
                    fft(&mut ry, &mut iy);
                    for k in 0..win {
                        s_xy_r[k] += ry[k] * rx[k] + iy[k] * ix[k];
                        s_xy_i[k] += iy[k] * rx[k] - ry[k] * ix[k];
                        s_xx[k] += rx[k] * rx[k] + ix[k] * ix[k];
                        s_yy[k] += ry[k] * ry[k] + iy[k] * iy[k];
                    }
                    windows += 1;
                }
                start += hop;
            }
        }
    }

    if windows == 0 {
        return Err("no stick excitation in this segment".into());
    }
    let max_xx = s_xx.iter().copied().fold(0.0f64, f64::max);
    let lambda = (0.01 * max_xx).max(1e-12);
    let mut hr = vec![0.0f64; win];
    let mut hi = vec![0.0f64; win];
    for k in 0..win {
        let d = s_xx[k] + lambda;
        hr[k] = s_xy_r[k] / d;
        hi[k] = -s_xy_i[k] / d;
    }

    // Frequency-domain magnitude and coherence across 0.5..=25 Hz.
    let mut freq_hz = Vec::new();
    let mut mag_db = Vec::new();
    let mut coherence = Vec::new();
    let mut coh_sum = 0.0f64;
    let mut coh_cnt = 0usize;
    let mut bandwidth_hz = None;
    let nyq = 0.5 * rate_hz;
    for k in 1..=(win / 2) {
        let f = k as f64 * rate_hz / win as f64;
        if f < 0.5 || f > 25.0f64.min(nyq) {
            continue;
        }
        let mag = hr[k].hypot(hi[k]);
        let db = 20.0 * mag.max(1e-4).log10();
        let num = s_xy_r[k] * s_xy_r[k] + s_xy_i[k] * s_xy_i[k];
        let den = (s_xx[k] * s_yy[k]).max(1e-30);
        let coh = (num / den).clamp(0.0, 1.0);
        if bandwidth_hz.is_none() && db < -3.0 {
            bandwidth_hz = Some(f);
        }
        if (1.0..=10.0).contains(&f) {
            coh_sum += coh;
            coh_cnt += 1;
        }
        freq_hz.push(f);
        mag_db.push(db);
        coherence.push(coh);
    }
    let mean_coherence = if coh_cnt > 0 { coh_sum / coh_cnt as f64 } else { 0.0 };

    fft(&mut hr, &mut hi);
    let inv = 1.0 / win as f64;
    let max_k = ((0.5 / step).round() as usize).clamp(16, win / 2);
    let mut acc = 0.0f64;
    let mut time_ms = Vec::with_capacity(max_k);
    let mut response = Vec::with_capacity(max_k);
    for (k, &h) in hr.iter().enumerate().take(max_k) {
        acc += h * inv;
        time_ms.push(k as f64 * step * 1000.0);
        response.push(acc);
    }

    let (rise_ms, settling_ms, overshoot_pct, final_value) = step_stats(&time_ms, &response);

    Ok(StepResponse {
        time_ms,
        response,
        rise_ms,
        settling_ms,
        overshoot_pct,
        final_value,
        freq_hz,
        mag_db,
        coherence,
        bandwidth_hz,
        mean_coherence,
        windows,
        window_s: win as f64 * step,
        rate_hz,
    })
}

/// A segment's step response curve; dashed when the estimate is unreliable.
fn step_line<'a>(i: usize, seg: &SegmentResult, sp: &'a StepResponse, col: Color32, width: f32) -> Line<'a> {
    let pts: Vec<[f64; 2]> = sp.time_ms.iter().zip(&sp.response).map(|(&t, &r)| [t, r]).collect();
    let shaky = sp.low_coherence() || sp.unsettled();
    let log = seg.from.as_ref().map_or(String::new(), |(_, n)| format!("{n}: "));
    let name = format!("{log}{} ({}){}", i + 1, seg.params_summary, if shaky { " — low confidence" } else { "" });
    let line = Line::new(name, PlotPoints::from(pts)).color(col).width(width);
    if shaky {
        line.style(LineStyle::dashed_loose())
    } else {
        line
    }
}

/// The Bandwidth, Confidence and Input cells of a segment's row.
fn bandwidth_cells(ui: &mut egui::Ui, sp: &StepResponse, warn: Color32) {
    ui.label(sp.bandwidth_hz.map(|b| format!("{b:.1} Hz")).unwrap_or_else(|| "—".into()));
    if sp.low_coherence() {
        ui.colored_label(warn, format!("{:.2} low", sp.mean_coherence)).on_hover_text(
            "Under 0.6: the commands explain little of the measured rate, so this estimate is \
             unreliable. More, and sharper, stick inputs on this axis help.",
        );
    } else {
        ui.label(format!("{:.2}", sp.mean_coherence));
    }
    ui.label(format!("{} × {:.1} s", sp.windows, sp.window_s)).on_hover_text(format!("Logged at {:.0} Hz", sp.rate_hz));
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        ui.label("No log loaded");
        return;
    }
    if crate::tool_hints::live_notice(ui, st, "PID review") {
        return;
    }
    let li = st.current;
    let log_key = st.logs[li].key();
    let log_arc = st.logs[li].log.clone();
    let live_range = st.shared.view_x.map(|(a, b)| (st.to_log_time(a), st.to_log_time(b)));
    // What to log when the log has nothing to review (built here: the log moves to the worker).
    let pid_hint = crate::tool_hints::pid_logging(&log_arc);

    let mut mode_names: Vec<String> = Vec::new();
    for m in &log_arc.modes {
        if !mode_names.contains(&m.name) {
            mode_names.push(m.name.clone());
        }
    }

    let clock = st.clock();
    let shown_range = crate::tool_hints::pane_range(st, st.pid_review.use_plot_range);
    let others = crate::tool_hints::other_logs(st);
    // The compared log, once the menu below has dropped a closed one.
    let compare_of = |st: &AppState, id: Option<LogId>| {
        id.and_then(|id| st.log(id)).map(|l| (l.id, l.key(), l.log.clone(), l.name.clone()))
    };
    let ps = &mut st.pid_review;
    if ps.mode_filter.as_ref().is_some_and(|mf| !mode_names.contains(mf)) {
        ps.mode_filter = None;
    }
    let help = &mut st.help_request;
    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
        let views =
            [(PidView::Step, "Step", ""), (PidView::Frequency, "Frequency", ""), (PidView::Terms, "PID terms", "")];
        if crate::util::segmented_value(ui, &mut ps.view, &views) {
            if ps.view != PidView::Step {
                ps.all_axes = false;
            }
            ps.fit = true;
        }
        ui.separator();
        // Roll, pitch, yaw, then all three side by side (a step view).
        let mut axes: Vec<(&str, &str)> = Axis::ALL.iter().map(|a| (a.label(), "")).collect();
        axes.push(("All axes", "Side-by-side Roll / Pitch / Yaw step view"));
        let now = if ps.all_axes { Axis::ALL.len() } else { Axis::ALL.iter().position(|a| *a == ps.axis).unwrap_or(0) };
        match crate::util::segmented(ui, Some(now), &axes) {
            Some(i) if i == Axis::ALL.len() && !ps.all_axes => {
                ps.all_axes = true;
                ps.view = PidView::Step;
                ps.fit = true;
            }
            Some(i) if i < Axis::ALL.len() && (ps.all_axes || ps.axis != Axis::ALL[i]) => {
                ps.axis = Axis::ALL[i];
                ps.all_axes = false;
                ps.fit = true;
            }
            _ => {}
        }
        if !mode_names.is_empty() {
            ui.separator();
            let selected_lbl = ps.mode_filter.as_deref().unwrap_or("All modes");
            egui::ComboBox::from_id_salt("pid-mode-filter").selected_text(selected_lbl).show_ui(ui, |ui| {
                ui.selectable_value(&mut ps.mode_filter, None, "All modes");
                for m in &mode_names {
                    ui.selectable_value(&mut ps.mode_filter, Some(m.clone()), m);
                }
            });
        }
        ui.separator();
        ui.checkbox(&mut ps.armed_only, "Armed only").on_hover_text("Exclude disarmed ground time");
        ui.checkbox(&mut ps.use_plot_range, "Use plot range")
            .on_hover_text("Analyze only the time range currently shown in the plots");
        ui.separator();
        crate::tool_hints::compare_menu(ui, "pid-compare", &others, &mut ps.compare);
        if ui.button("Fit").clicked() {
            ps.fit = true;
        }
    });
    let compare = compare_of(st, st.pid_review.compare);
    let ps = &mut st.pid_review;
    if let Some((from, r)) = shown_range {
        let armed = if ps.armed_only { "armed only" } else { "" };
        crate::tool_hints::range_pill(ui, from, r, &clock, &[armed, ps.mode_filter.as_deref().unwrap_or("")]);
    }

    let range = if ps.use_plot_range { live_range } else { None };
    let key: CacheKey = (
        log_key,
        ps.axis,
        ps.armed_only,
        ps.use_plot_range,
        ps.mode_filter.clone(),
        ps.all_axes,
        range.map(|(a, b)| (a.to_bits(), b.to_bits())),
        compare.as_ref().map(|c| c.1),
    );

    if let Some((_, rx)) = &ps.job {
        match rx.try_recv() {
            Ok(done) => {
                ps.visible = vec![true; done.results.len()];
                ps.shown = Some(done);
                ps.job = None;
                ps.fit = true;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ps.job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
    terms_job(ui.ctx(), ps, &key, &log_arc, range);
    let up_to_date = ps.shown.as_ref().is_some_and(|c| c.key == key);
    let running = ps.job.as_ref().is_some_and(|j| j.0 == key);
    // At once only for the first job: while one runs, a new one waits for the key to settle
    // (one per pause in panning, not one per frame).
    let first = ps.shown.is_none() && ps.job.is_none();
    if !up_to_date && !running && ps.settle.ready(&key, first, ui.ctx()) {
        let axis = ps.axis;
        let all_axes = ps.all_axes;
        let armed_only = ps.armed_only;
        let mode_filter = ps.mode_filter.clone();
        let job_key = key.clone();
        let ctx = ui.ctx().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let computed = crate::util::guarded("PID review", || {
                // One log's segments on an axis: the current log over `range`, a compared one
                // over its whole span, each with its own armed and mode spans.
                let run = |log: &Log, ax: Axis, range: Option<(f64, f64)>, from: Option<(LogId, String)>| {
                    let Some((src, time, des, act)) = extract_axis(log, ax) else { return (None, Vec::new()) };
                    let allowed = allowed_spans(log, armed_only, mode_filter.as_deref());
                    let slow_hint = crate::tool_hints::fast_rate_logging(log);
                    let res = segments(log, ax, src, range)
                        .into_iter()
                        .map(|(t0, t1, params_summary)| SegmentResult {
                            from: from.clone(),
                            t0,
                            t1,
                            params_summary,
                            step: estimate_step_response(time, &des, &act, t0, t1, &allowed, slow_hint),
                        })
                        .collect::<Vec<_>>();
                    (Some(src), res)
                };
                let run_axis = |ax: Axis| {
                    let (src, mut res) = run(&log_arc, ax, range, None);
                    if let Some((id, _, clog, name)) = &compare {
                        res.extend(run(clog, ax, None, Some((*id, name.clone()))).1);
                    }
                    (src, res)
                };
                // Each axis once: the selected one is among the three.
                let (source, results, all_res) = if all_axes {
                    let all = [run_axis(Axis::Roll), run_axis(Axis::Pitch), run_axis(Axis::Yaw)];
                    let k = [Axis::Roll, Axis::Pitch, Axis::Yaw].iter().position(|&a| a == axis).unwrap_or(0);
                    let (source, results) = all[k].clone();
                    (source, results, Some(all.map(|a| a.1)))
                } else {
                    let (source, results) = run_axis(axis);
                    (source, results, None)
                };
                Ok(Computed { key: job_key.clone(), source, results, all_axes: all_res })
            })
            .unwrap_or_else(|e| Computed {
                key: job_key,
                source: None,
                results: vec![SegmentResult {
                    from: None,
                    t0: 0.0,
                    t1: 0.0,
                    params_summary: String::new(),
                    step: Err(e),
                }],
                all_axes: None,
            });
            let _ = tx.send(computed);
            ctx.request_repaint();
        });
        ps.job = Some((key, rx));
    }

    let busy = ps.job.is_some();
    let Some(shown) = &ps.shown else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Computing step responses…");
        });
        return;
    };
    if shown.source.is_none() {
        // No source: the log has none, or the worker failed (its error in the one result).
        match shown.results.first().map(|r| &r.step) {
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e.as_str());
            }
            _ => {
                ui.label(RichText::new("This log has no RATE or PIDR/PIDP/PIDY messages.").weak());
                crate::tool_hints::hint(ui, pid_hint);
            }
        }
        return;
    }

    let dark = ui.visuals().dark_mode;
    let mut jump = None;
    ui.horizontal_wrapped(|ui| {
        if busy {
            ui.spinner();
        }
        ui.label(
            RichText::new(format!("Source: {} · {} segment(s)", shown.source.unwrap_or(""), shown.results.len()))
                .small()
                .weak(),
        );
    });
    if !ps.all_axes {
        let warn = ui.visuals().warn_fg_color;
        egui::Grid::new("pid-segments").num_columns(9).striped(true).show(ui, |ui| {
            for (h, tip) in [
                ("Show", "Draw this segment's curves"),
                ("Range", "The time this segment covers. Click to zoom the plots to it."),
                (
                    "Gains",
                    "The rate controller gains in force for this segment. A new segment starts where they change.",
                ),
                ("Rise", "Time to go from 10% to 90% of the final level: how quickly the axis follows a command."),
                (
                    "Overshoot",
                    "How far the response goes past its final level, as a percentage of it. 0 when it is still \
                     rising at 400 ms.",
                ),
                (
                    "Settle",
                    "Time until the response stays within ±5% of its final level (the dotted band), within \
                     the first 400 ms. — when it never settles there.",
                ),
                (
                    "Bandwidth",
                    "Frequency at which the response falls 3 dB below the command: roughly the fastest \
                     motion the axis follows.",
                ),
                (
                    "Confidence",
                    "Mean coherence over 1–10 Hz: how much of the measured rate the commands explain (0–1). \
                     Under 0.6 the estimate is unreliable: fly with more, and sharper, stick inputs on this \
                     axis, or check for disturbances (wind, vibration) during the segment.",
                ),
                (
                    "Input",
                    "Analysis windows with enough stick input to use, and their length (windows overlap by \
                     half). More windows give a steadier estimate.",
                ),
            ] {
                ui.strong(h).on_hover_text(tip);
            }
            ui.end_row();
            for (i, seg) in shown.results.iter().enumerate() {
                let col = series_color(PALETTE[i % PALETTE.len()], dark);
                let vis = ps.visible.get_mut(i).expect("visible matches results");
                ui.horizontal(|ui| {
                    ui.checkbox(vis, "");
                    ui.label(RichText::new("━").color(col));
                });
                if ui
                    .small_button(format!("{} – {}", fmt_time(seg.t0), fmt_time(seg.t1)))
                    .on_hover_text("Zoom plots to this segment")
                    .clicked()
                {
                    jump = Some((seg.t0, seg.t1, seg.from.as_ref().map(|f| f.0)));
                }
                match &seg.from {
                    Some((_, name)) => ui
                        .label(RichText::new(format!("{name} · {}", seg.params_summary)).monospace().small())
                        .on_hover_text(format!("From the compared log, {name}")),
                    None => ui.label(RichText::new(&seg.params_summary).monospace().small()),
                };
                match &seg.step {
                    Ok(sp) if sp.unsettled() => {
                        let fin = sp.final_value.unwrap_or(f64::NAN);
                        ui.colored_label(warn, format!("settles at {fin:.2}")).on_hover_text(format!(
                            "The estimate levels off at {fin:.2} instead of near 1, so rise, overshoot and \
                             settling would mislead. Usually too little stick input in the segment; a very \
                             low I gain can also leave the rate short of the command."
                        ));
                        ui.label("—");
                        ui.label("—");
                        bandwidth_cells(ui, sp, warn);
                    }
                    Ok(sp) => {
                        let ms = |v: Option<f64>| v.map(|v| format!("{v:.0} ms")).unwrap_or_else(|| "—".into());
                        ui.label(ms(sp.rise_ms));
                        ui.label(format!("{:.0}%", sp.overshoot_pct));
                        ui.label(ms(sp.settling_ms));
                        bandwidth_cells(ui, sp, warn);
                    }
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                        for _ in 0..5 {
                            ui.label("—");
                        }
                    }
                }
                ui.end_row();
            }
        });
    }

    egui::CollapsingHeader::new(RichText::new("How to read this").small()).id_salt("pid-howto").show(ui, |ui| {
        let text = match ps.view {
            PidView::Step => {
                "Each curve is the estimated response of the axis to a sudden 1-unit rate command, worked \
                 out from the whole segment's stick inputs and measured rates (no step maneuver needed). \
                 A responsive, well-damped axis rises quickly to 1, goes little past it, and stays inside \
                 the dotted ±5% band. Compare segments to see what a gain change did. Dashed curves have \
                 low confidence (see the Confidence column): fly with more stick input before reading them."
            }
            PidView::Frequency => {
                "Top: how much of a command the axis follows at each frequency (0 dB = all of it). The \
                 response drops past the bandwidth (where it crosses −3 dB); a hump above 0 dB is \
                 overshoot. Bottom: coherence, how much of the measured rate the commands explain at that \
                 frequency. Read the top plot only where coherence is above the dashed 0.6 line."
            }
            PidView::Terms => {
                "What each controller term contributes to the output over time, and the frequency content \
                 of each. A D term with a strong peak at high frequency is mostly amplifying noise; P and D \
                 should do the work at the frequencies you fly at."
            }
        };
        ui.label(RichText::new(text).small());
    });

    let fit = std::mem::take(&mut ps.fit);
    // A block to leave early: the jump below must still run.
    'views: {
        match ps.view {
            PidView::Step if ps.all_axes => {
                if let Some(axes_res) = &shown.all_axes {
                    let link_id = egui::Id::unique("pid-all-link");
                    ui.columns(3, |cols| {
                        for (ax_idx, (ax, segs)) in Axis::ALL.iter().zip(axes_res.iter()).enumerate() {
                            let ui = &mut cols[ax_idx];
                            let summary = segs
                                .iter()
                                .rev()
                                .find_map(|s| s.step.as_ref().ok())
                                .map(|sp| {
                                    if sp.unsettled() {
                                        return format!("settles at {:.2}", sp.final_value.unwrap_or(f64::NAN));
                                    }
                                    let ms =
                                        |v: Option<f64>| v.map(|v| format!("{v:.0}")).unwrap_or_else(|| "—".into());
                                    let mut t = format!(
                                        "rise {} ms · overshoot {:.0}% · settle {} ms",
                                        ms(sp.rise_ms),
                                        sp.overshoot_pct,
                                        ms(sp.settling_ms)
                                    );
                                    if sp.low_coherence() {
                                        t += " · low confidence";
                                    }
                                    t
                                })
                                .unwrap_or_else(|| "no data".into());
                            ui.horizontal(|ui| {
                                ui.strong(ax.label());
                                ui.label(RichText::new(summary).small().weak());
                            });
                            Plot::new(("pid-step-all", ax_idx))
                                .link_axis(link_id, [true, true])
                                .x_axis_label("time (ms)")
                                .y_axis_label(if ax_idx == 0 { "step response" } else { "" })
                                .allow_scroll(false)
                                .show(ui, |pu| {
                                    if fit {
                                        pu.set_auto_bounds(egui::Vec2b::TRUE);
                                    }
                                    pu.add(
                                        HLine::new("target", 1.0)
                                            .color(Color32::from_gray(140))
                                            .style(LineStyle::dashed_dense())
                                            .width(1.0),
                                    );
                                    for level in [0.95, 1.05] {
                                        pu.add(
                                            HLine::new("±5%", level)
                                                .color(Color32::from_rgba_unmultiplied(140, 140, 140, 70))
                                                .style(LineStyle::dotted_dense())
                                                .width(1.0),
                                        );
                                    }
                                    for (i, seg) in segs.iter().enumerate() {
                                        let Ok(sp) = &seg.step else { continue };
                                        let col = series_color(PALETTE[i % PALETTE.len()], dark);
                                        pu.add(step_line(i, seg, sp, col, 1.6));
                                    }
                                });
                        }
                    });
                }
            }
            PidView::Step => {
                Plot::new("pid-step").x_axis_label("time (ms)").y_axis_label("step response").allow_scroll(false).show(
                    ui,
                    |pu| {
                        if fit {
                            pu.set_auto_bounds(egui::Vec2b::TRUE);
                        }
                        pu.add(
                            HLine::new("target", 1.0)
                                .color(Color32::from_gray(140))
                                .style(LineStyle::dashed_dense())
                                .width(1.0),
                        );
                        for level in [0.95, 1.05] {
                            pu.add(
                                HLine::new("±5%", level)
                                    .color(Color32::from_rgba_unmultiplied(140, 140, 140, 70))
                                    .style(LineStyle::dotted_dense())
                                    .width(1.0),
                            );
                        }
                        for (i, seg) in shown.results.iter().enumerate() {
                            if !ps.visible.get(i).copied().unwrap_or(false) {
                                continue;
                            }
                            let Ok(sp) = &seg.step else { continue };
                            let col = series_color(PALETTE[i % PALETTE.len()], dark);
                            pu.add(step_line(i, seg, sp, col, 1.75));
                        }
                    },
                );
            }
            PidView::Frequency => {
                let avail_h = ui.available_height().max(160.0);
                let mag_h = avail_h * 0.58;
                let coh_h = (avail_h - mag_h - 6.0).max(60.0);
                let link_id = egui::Id::unique("pid-freq-link");
                Plot::new("pid-mag")
                    .height(mag_h)
                    .link_axis(link_id, [true, false])
                    .y_axis_label("magnitude (dB)")
                    .allow_scroll(false)
                    .show(ui, |pu| {
                        if fit {
                            pu.set_auto_bounds(egui::Vec2b::TRUE);
                        }
                        for level in [0.0, -3.0] {
                            pu.add(
                                HLine::new(format!("{level:.0} dB"), level)
                                    .color(Color32::from_gray(120))
                                    .style(LineStyle::dashed_dense())
                                    .width(1.0),
                            );
                        }
                        for (i, seg) in shown.results.iter().enumerate() {
                            if !ps.visible.get(i).copied().unwrap_or(false) {
                                continue;
                            }
                            let Ok(sp) = &seg.step else { continue };
                            let col = series_color(PALETTE[i % PALETTE.len()], dark);
                            let pts: Vec<[f64; 2]> = sp.freq_hz.iter().zip(&sp.mag_db).map(|(&f, &m)| [f, m]).collect();
                            pu.add(Line::new(format!("{} mag", i + 1), PlotPoints::from(pts)).color(col).width(1.75));
                        }
                    });
                Plot::new("pid-coh")
                    .height(coh_h)
                    .link_axis(link_id, [true, false])
                    .x_axis_label("frequency (Hz)")
                    .y_axis_label("coherence")
                    .allow_scroll(false)
                    .show(ui, |pu| {
                        if fit {
                            pu.set_auto_bounds(egui::Vec2b::TRUE);
                        }
                        pu.add(
                            HLine::new("0.6", COHERENCE_OK)
                                .color(Color32::from_gray(120))
                                .style(LineStyle::dashed_dense())
                                .width(1.0),
                        );
                        for (i, seg) in shown.results.iter().enumerate() {
                            if !ps.visible.get(i).copied().unwrap_or(false) {
                                continue;
                            }
                            let Ok(sp) = &seg.step else { continue };
                            let col = series_color(PALETTE[i % PALETTE.len()], dark);
                            let pts: Vec<[f64; 2]> =
                                sp.freq_hz.iter().zip(&sp.coherence).map(|(&f, &c)| [f, c]).collect();
                            pu.add(Line::new(format!("{} coh", i + 1), PlotPoints::from(pts)).color(col).width(1.5));
                        }
                    });
            }
            PidView::Terms => {
                let Some(tc) = &ps.terms else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Computing PID terms…");
                    });
                    break 'views;
                };
                let Some(terms) = &tc.terms else {
                    ui.label(RichText::new("No PIDR/PIDP/PIDY term messages in this log.").weak());
                    break 'views;
                };
                ui.horizontal_wrapped(|ui| {
                    crate::util::segmented_value(
                        ui,
                        &mut ps.terms_as_fft,
                        &[(false, "Time", ""), (true, "Noise FFT", "")],
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "RMS — P: {:.3} · I: {:.3} · D: {:.3} · FF: {:.3}",
                            terms.rms[0], terms.rms[1], terms.rms[2], terms.rms[3]
                        ))
                        .small()
                        .monospace(),
                    );
                    if ps.terms_as_fft {
                        if let Some((f, a)) = tc.terms_fft.as_ref().and_then(|tf| tf.d_peak_hz) {
                            ui.label(RichText::new(format!("· D peak (>10 Hz): {f:.1} Hz ({a:.3})")).small().weak());
                        }
                    }
                });
                if ps.terms_as_fft {
                    let Some(tf) = &tc.terms_fft else {
                        if tc.with_fft {
                            ui.label(RichText::new("Too few samples for PID term FFT.").weak());
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Computing PID term spectra…");
                            });
                        }
                        break 'views;
                    };
                    Plot::new("pid-terms-fft")
                        .x_axis_label("frequency (Hz)")
                        .y_axis_label("magnitude (dB)")
                        .allow_scroll(false)
                        .show(ui, |pu| {
                            if fit {
                                pu.set_auto_bounds(egui::Vec2b::TRUE);
                            }
                            for (name, vals, col) in [
                                ("P", &tf.p, PALETTE[0]),
                                ("I", &tf.i, PALETTE[1]),
                                ("D", &tf.d, PALETTE[2]),
                                ("FF", &tf.ff, PALETTE[3]),
                            ] {
                                let pts: Vec<[f64; 2]> = tf
                                    .freq_hz
                                    .iter()
                                    .zip(vals)
                                    .skip(1)
                                    .map(|(&f, &a)| [f, 20.0 * a.max(1e-6).log10()])
                                    .collect();
                                pu.add(
                                    Line::new(name, PlotPoints::from(pts)).color(series_color(col, dark)).width(1.4),
                                );
                            }
                        });
                    break 'views;
                }
                let cursor = st.shared.cursor_t.map(|t| t - st.logs[li].offset());
                let mut clicked_t = None;
                let resp = Plot::new("pid-terms")
                    .x_axis_label("time")
                    .y_axis_label("PID output")
                    .x_axis_formatter(|m, _| fmt_time(m.value))
                    .allow_scroll(false)
                    .show(ui, |pu| {
                        if fit {
                            pu.set_auto_bounds(egui::Vec2b::TRUE);
                        }
                        for (name, vals, col) in [
                            ("P", &terms.p, PALETTE[0]),
                            ("I", &terms.i, PALETTE[1]),
                            ("D", &terms.d, PALETTE[2]),
                            ("FF", &terms.ff, PALETTE[3]),
                        ] {
                            let pts =
                                crate::util::break_gaps(terms.time.iter().zip(vals).map(|(&t, &v)| [t, v]).collect());
                            for run in crate::util::gap_runs(&pts) {
                                pu.add(
                                    Line::new(name, PlotPoints::from(run.to_vec()))
                                        .color(series_color(col, dark))
                                        .width(1.25)
                                        .allow_band(false),
                                );
                            }
                        }
                        if let Some(t) = cursor {
                            pu.add(
                                VLine::new("cursor", t)
                                    .color(Color32::from_rgba_unmultiplied(255, 220, 120, 180))
                                    .width(1.0),
                            );
                        }
                        if let Some(p) = pu.pointer_coordinate() {
                            clicked_t = Some(p.x);
                        }
                    });
                if resp.response.clicked() {
                    if let Some(t) = clicked_t {
                        jump = Some((t, t, None));
                    }
                }
            }
        }
    }
    // In the segment's own log's time: onto the timeline with that log's offset.
    if let Some((a, b, from)) = jump {
        let off = from.and_then(|id| st.log(id)).map_or_else(|| st.to_timeline(0.0), |l| l.offset());
        if a == b {
            st.shared.center_on(a + off);
        } else {
            let (ta, tb) = (a + off, b + off);
            st.shared.zoom(Some((ta, tb)));
            st.shared.cursor_t = Some(ta);
        }
    }
}

/// PID review's options kept between sessions (its mode filter and comparison belong to logs).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    axis: Axis,
    all_axes: bool,
    view: PidView,
    terms_as_fft: bool,
    armed_only: bool,
    use_plot_range: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        PidReviewState::default().prefs()
    }
}

impl PidReviewState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs {
            axis: self.axis,
            all_axes: self.all_axes,
            view: self.view,
            terms_as_fft: self.terms_as_fft,
            armed_only: self.armed_only,
            use_plot_range: self.use_plot_range,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.axis = p.axis;
        self.all_axes = p.all_axes;
        self.view = p.view;
        self.terms_as_fft = p.terms_as_fft;
        self.armed_only = p.armed_only;
        self.use_plot_range = p.use_plot_range;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Event, LogFormat, Param, ParamChange};

    #[test]
    fn recovers_step_response_coherence_and_bandwidth() {
        // y[k] = a * y[k-1] + (1 - a) * x[k-1], tau = 0.05 s (f_-3dB ≈ 3.18 Hz) at 200 Hz.
        let fs = 200.0f64;
        let dt = 1.0 / fs;
        let alpha = (-dt / 0.05).exp();
        let n = 4000;
        let time: Vec<f64> = (0..n).map(|k| k as f64 * dt).collect();
        let mut seed = 0x1234_5678u32;
        let des: Vec<f64> = (0..n)
            .map(|k| {
                if k % 6 == 0 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                }
                ((seed >> 16) as f64 / 32768.0 - 1.0) * 15.0
            })
            .collect();
        let mut act = vec![0.0; n];
        for k in 1..n {
            act[k] = alpha * act[k - 1] + (1.0 - alpha) * des[k - 1];
        }
        let sp = estimate_step_response(&time, &des, &act, 0.0, 20.0, &[], "").unwrap();
        let settled = *sp.response.last().unwrap();
        assert!((settled - 1.0).abs() < 0.15, "settled={settled}");
        assert!(sp.rise_ms.is_some_and(|r| r > 40.0 && r < 200.0), "rise={:?}", sp.rise_ms);
        assert!(sp.settling_ms.is_some(), "settling={:?}", sp.settling_ms);
        assert!(sp.mean_coherence > 0.85, "coh={}", sp.mean_coherence);
        assert!(sp.bandwidth_hz.is_some_and(|b| (1.5..=6.0).contains(&b)), "bw={:?}", sp.bandwidth_hz);
        assert!(sp.windows >= 5);
    }

    #[test]
    fn armed_spans_exclude_disarmed_ground_time() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 100.0;
        log.events.push(Event { time: 10.0, kind: EventKind::Arm, desc: "Arm".into() });
        log.events.push(Event { time: 40.0, kind: EventKind::Disarm, desc: "Disarm".into() });
        log.events.push(Event { time: 60.0, kind: EventKind::Arm, desc: "Arm".into() });
        let spans = armed_spans(&log);
        assert_eq!(spans, vec![(10.0, 40.0), (60.0, 100.0)]);
        assert!(!in_spans(&spans, 5.0));
        assert!(in_spans(&spans, 25.0));
        assert!(!in_spans(&spans, 50.0));
        assert!(in_spans(&spans, 80.0));
    }

    #[test]
    fn quadplane_gains_follow_the_controller() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.vehicle = VehicleType::Plane;
        log.t_min = 0.0;
        log.t_max = 60.0;
        for (name, v) in [("Q_A_RAT_RLL_P", 0.2), ("RLL_RATE_P", 0.9)] {
            log.params.insert(name.into(), Param { name: name.into(), value: v, default: None, history: vec![] });
        }
        for (t, name) in [(20.0, "Q_A_RAT_RLL_P"), (40.0, "RLL_RATE_P")] {
            log.param_changes.push(ParamChange { time: t, name: name.into(), old: 0.1, new: 0.2, automatic: false });
        }
        // RATE is the VTOL controller: split at its retune only, labeled with its gains.
        let vtol = segments(&log, Axis::Roll, "RATE", None);
        assert_eq!(vtol.iter().map(|s| s.0).collect::<Vec<_>>(), [0.0, 20.0]);
        assert_eq!(vtol[0].2, "P=0.2");
        // PIDR is the fixed-wing controller.
        let fw = segments(&log, Axis::Roll, "PIDR", None);
        assert_eq!(fw.iter().map(|s| s.0).collect::<Vec<_>>(), [0.0, 40.0]);
        assert_eq!(fw[0].2, "P=0.9");
    }

    #[test]
    fn segments_split_on_pid_param_changes() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 60.0;
        log.params.insert(
            "ATC_RAT_RLL_P".into(),
            Param {
                name: "ATC_RAT_RLL_P".into(),
                value: 0.15,
                default: None,
                history: vec![(0.0, 0.12), (25.0, 0.15)],
            },
        );
        log.params.insert(
            "ATC_RAT_RLL_I".into(),
            Param {
                name: "ATC_RAT_RLL_I".into(),
                value: 0.14,
                default: None,
                history: vec![(0.0, 0.12), (26.0, 0.14)],
            },
        );
        log.param_changes.push(ParamChange {
            time: 25.0,
            name: "ATC_RAT_RLL_P".into(),
            old: 0.12,
            new: 0.15,
            automatic: false,
        });
        log.param_changes.push(ParamChange {
            time: 26.0,
            name: "ATC_RAT_RLL_I".into(),
            old: 0.12,
            new: 0.14,
            automatic: false,
        });
        let segs = segments(&log, Axis::Roll, "RATE", None);
        assert_eq!(segs.len(), 2);
        // P then I a second apart are one retune: the new segment starts after both.
        assert_eq!((segs[0].0, segs[0].1), (0.0, 26.0));
        assert_eq!((segs[1].0, segs[1].1), (26.0, 60.0));
        assert!(segs[0].2.contains("P=0.12") && segs[0].2.contains("I=0.12"), "{}", segs[0].2);
        assert!(segs[1].2.contains("P=0.15") && segs[1].2.contains("I=0.14"), "{}", segs[1].2);
    }

    #[test]
    fn mode_spans_and_intersection_filter_correctly() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 100.0;
        log.modes.push(logcore::ModeChange { time: 5.0, num: 0, name: "STABILIZE".into(), reason: None });
        log.modes.push(logcore::ModeChange { time: 30.0, num: 2, name: "ALT_HOLD".into(), reason: None });
        log.modes.push(logcore::ModeChange { time: 60.0, num: 0, name: "STABILIZE".into(), reason: None });
        log.events.push(Event { time: 10.0, kind: EventKind::Arm, desc: "Arm".into() });
        log.events.push(Event { time: 80.0, kind: EventKind::Disarm, desc: "Disarm".into() });

        let stab = mode_spans(&log, "STABILIZE");
        assert_eq!(stab, vec![(5.0, 30.0), (60.0, 100.0)]);
        let armed = armed_spans(&log);
        assert_eq!(intersect_spans(&armed, &stab), vec![(10.0, 30.0), (60.0, 80.0)]);
    }

    #[test]
    fn step_stats_follow_the_webtools_definitions() {
        // A second-order response sampled at 1 kHz: 0..500 ms.
        let t: Vec<f64> = (0..500).map(|i| i as f64).collect();
        let (wn, z) = (2.0 * std::f64::consts::PI * 8.0 / 1000.0, 0.4f64);
        let wd = wn * (1.0 - z * z).sqrt();
        let step = |k: f64| {
            t.iter()
                .map(|&x| {
                    k * (1.0 - (-z * wn * x).exp() * ((wd * x).cos() + z / (1.0 - z * z).sqrt() * (wd * x).sin()))
                })
                .collect::<Vec<f64>>()
        };
        let (rise, settle, os, fin) = step_stats(&t, &step(1.0));
        assert!((fin.unwrap() - 1.0).abs() < 0.01);
        // Textbook overshoot for ζ = 0.4: exp(−πζ/√(1−ζ²)) = 25.4%.
        assert!((os - 25.4).abs() < 1.0, "overshoot {os}");
        assert!(rise.unwrap() > 20.0 && rise.unwrap() < 40.0, "rise {rise:?}");
        assert!(settle.is_some());
        // Measured against the final level: the same shape at 0.8 reads the same overshoot.
        let (_, _, os2, fin2) = step_stats(&t, &step(0.8));
        assert!((fin2.unwrap() - 0.8).abs() < 0.01 && (os2 - os).abs() < 0.5, "{os2} vs {os}");
        // Far from 1: no statistics, only the level.
        let (r3, s3, os3, fin3) = step_stats(&t, &step(0.3));
        assert!(r3.is_none() && s3.is_none() && os3 == 0.0 && (fin3.unwrap() - 0.3).abs() < 0.01);
        // Still rising at the end: no overshoot.
        let ramp: Vec<f64> = t.iter().map(|&x| 0.6 + 0.6 * x / 500.0).collect();
        assert_eq!(step_stats(&t, &ramp).2, 0.0);
    }
}
