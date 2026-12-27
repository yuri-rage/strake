//! Analytic Tune pane: estimates the aircraft plant frequency response from `RATE`
//! (over the `SIDD` stretch when present) and predicts how changes to rate-PID gains,
//! feedforward, `FLTE`/`FLTD`/`FLTT`, `ANG_P`, and `INS_GYRO_FILTER` affect the open-loop
//! and closed-loop rate and attitude responses and stability margins.
//!
//! Mirrors ArduPilot WebTools `AnalyticTune/AnalyticTune.js`. Assumes linear dynamics.

use crate::filter_sim::{lpf_biquad, ZTerms};
use crate::plot_zoom::ShowZoomable;
use crate::state::{AppState, LogId, LogKey};
use crate::util::{cluster, series_color, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints};
use logcore::Log;
use std::f64::consts::TAU;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

const SEGMENTS: [usize; 5] = [256, 512, 1024, 2048, 4096];
const MAX_SAMPLES: usize = 200_000;
const COH_MIN_MARGINS: f64 = 0.5;

fn c_mul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn c_div(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let den = (b.0 * b.0 + b.1 * b.1).max(1e-30);
    ((a.0 * b.0 + a.1 * b.1) / den, (a.1 * b.0 - a.0 * b.1) / den)
}

fn lpf_1p(freq_hz: f64, sample_rate_hz: f64, cutoff_hz: f64) -> (f64, f64) {
    if cutoff_hz <= 0.0 || sample_rate_hz <= 0.0 {
        return (1.0, 0.0);
    }
    let dt = 1.0 / sample_rate_hz;
    let rc = 1.0 / (TAU * cutoff_hz);
    let alpha = dt / (dt + rc);
    let w = TAU * freq_hz / sample_rate_hz;
    let z1 = (w.cos(), -w.sin());
    c_div((alpha, 0.0), (1.0 + (alpha - 1.0) * z1.0, (alpha - 1.0) * z1.1))
}

/// Nonparametric plant frequency response (`H1 = Gxy / Gxx`).
#[derive(Clone, Debug)]
pub struct PlantFrf {
    pub freq: Vec<f64>,
    pub h_re: Vec<f64>,
    pub h_im: Vec<f64>,
    pub coherence: Vec<f64>,
    pub fs: f64,
    pub segments: usize,
    pub samples: usize,
}

pub fn estimate_plant(x: &[f64], y: &[f64], fs: f64, seg_len: usize) -> Result<PlantFrf, String> {
    let n = x.len().min(y.len());
    if !seg_len.is_power_of_two() || seg_len < 16 {
        return Err("Segment length must be a power of two ≥ 16.".into());
    }
    if n < seg_len {
        return Err(format!("Need at least {seg_len} samples for this segment length (have {n})."));
    }
    if !(fs.is_finite() && fs > 0.0) {
        return Err("Invalid sample rate.".into());
    }
    let hop = seg_len / 2;
    let bins = seg_len / 2;
    let win: Vec<f64> = (0..seg_len).map(|i| 0.5 * (1.0 - (TAU * i as f64 / (seg_len - 1) as f64).cos())).collect();
    let mut gxx = vec![0.0; bins];
    let mut gyy = vec![0.0; bins];
    let mut gxy_re = vec![0.0; bins];
    let mut gxy_im = vec![0.0; bins];
    let mut xr = vec![0.0; seg_len];
    let mut xi = vec![0.0; seg_len];
    let mut yr = vec![0.0; seg_len];
    let mut yi = vec![0.0; seg_len];

    let mut segments = 0usize;
    let mut start = 0usize;
    while start + seg_len <= n {
        let mx = x[start..start + seg_len].iter().sum::<f64>() / seg_len as f64;
        let my = y[start..start + seg_len].iter().sum::<f64>() / seg_len as f64;
        for i in 0..seg_len {
            xr[i] = (x[start + i] - mx) * win[i];
            xi[i] = 0.0;
            yr[i] = (y[start + i] - my) * win[i];
            yi[i] = 0.0;
        }
        crate::spectrum::fft(&mut xr, &mut xi);
        crate::spectrum::fft(&mut yr, &mut yi);
        for k in 0..bins {
            let b = k + 1;
            let (ax, bx) = (xr[b], xi[b]);
            let (ay, by) = (yr[b], yi[b]);
            gxx[k] += ax * ax + bx * bx;
            gyy[k] += ay * ay + by * by;
            gxy_re[k] += ay * ax + by * bx;
            gxy_im[k] += by * ax - ay * bx;
        }
        segments += 1;
        start += hop;
    }

    let df = fs / seg_len as f64;
    let mut freq = Vec::with_capacity(bins);
    let mut h_re = Vec::with_capacity(bins);
    let mut h_im = Vec::with_capacity(bins);
    let mut coherence = Vec::with_capacity(bins);
    for k in 0..bins {
        let xx = gxx[k].max(1e-30);
        let yy = gyy[k].max(1e-30);
        freq.push((k + 1) as f64 * df);
        h_re.push(gxy_re[k] / xx);
        h_im.push(gxy_im[k] / xx);
        coherence.push(((gxy_re[k] * gxy_re[k] + gxy_im[k] * gxy_im[k]) / (xx * yy)).clamp(0.0, 1.0));
    }
    Ok(PlantFrf { freq, h_re, h_im, coherence, fs, segments, samples: n })
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum Axis {
    #[default]
    Roll,
    Pitch,
    Yaw,
}

impl Axis {
    pub const ALL: [Axis; 3] = [Axis::Roll, Axis::Pitch, Axis::Yaw];

    fn rate_fields(self) -> (&'static str, &'static str) {
        match self {
            Axis::Roll => ("ROut", "R"),
            Axis::Pitch => ("POut", "P"),
            Axis::Yaw => ("YOut", "Y"),
        }
    }

    /// Rate-controller prefix, angle P and rate feedforward switch: Copter, then QuadPlane.
    /// Fixed-wing Plane logs `SIDP` rather than `RATE`, and is not modeled here.
    fn prefixes(self) -> &'static [(&'static str, &'static str, &'static str)] {
        match self {
            Axis::Roll => &[
                ("ATC_RAT_RLL_", "ATC_ANG_RLL_P", "ATC_RATE_FF_ENAB"),
                ("Q_A_RAT_RLL_", "Q_A_ANG_RLL_P", "Q_A_RATE_FF_ENAB"),
            ],
            Axis::Pitch => &[
                ("ATC_RAT_PIT_", "ATC_ANG_PIT_P", "ATC_RATE_FF_ENAB"),
                ("Q_A_RAT_PIT_", "Q_A_ANG_PIT_P", "Q_A_RATE_FF_ENAB"),
            ],
            Axis::Yaw => &[
                ("ATC_RAT_YAW_", "ATC_ANG_YAW_P", "ATC_RATE_FF_ENAB"),
                ("Q_A_RAT_YAW_", "Q_A_ANG_YAW_P", "Q_A_RATE_FF_ENAB"),
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TuneParams {
    pub prefix: String,
    pub ang_param: String,
    pub loop_rate_hz: f64,
    pub gyro_rate_hz: f64,
    pub p: f64,
    pub i: f64,
    pub d: f64,
    pub ff: f64,
    /// `D_FF`, the target-derivative feedforward; `None` where the firmware has none.
    pub d_ff: Option<f64>,
    /// `ATC_RATE_FF_ENAB`: the attitude controller feeds its target rate forward.
    pub rate_ff: bool,
    pub flte_hz: f64,
    pub fltd_hz: f64,
    pub fltt_hz: f64,
    pub ang_p: f64,
    pub gyro_lpf_hz: f64,
}

fn fmt_param(v: f64) -> String {
    let s = format!("{:.6}", v as f32);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.into()
    }
}

impl Default for TuneParams {
    fn default() -> Self {
        Self {
            prefix: "ATC_RAT_RLL_".into(),
            ang_param: "ATC_ANG_RLL_P".into(),
            loop_rate_hz: 400.0,
            gyro_rate_hz: 2000.0,
            p: 0.135,
            i: 0.135,
            d: 0.0036,
            ff: 0.0,
            d_ff: None,
            rate_ff: true,
            flte_hz: 0.0,
            fltd_hz: 20.0,
            fltt_hz: 20.0,
            ang_p: 4.5,
            gyro_lpf_hz: 20.0,
        }
    }
}

impl TuneParams {
    pub fn from_log(log: &Log, axis: Axis) -> Self {
        let get = |n: &str| log.params.get(n).map(|p| p.value);
        let (prefix, ang_param, ff_enab) = axis
            .prefixes()
            .iter()
            .copied()
            .find(|(p, _, _)| get(&format!("{p}P")).is_some())
            .unwrap_or(axis.prefixes()[0]);
        let loop_rate_hz = get("SCHED_LOOP_RATE").unwrap_or(400.0).max(1.0);
        let gyro_rate_hz = crate::filter_sim::gyro_filter_rate(log, 0).unwrap_or(2000.0);
        let def = Self::default();
        Self {
            prefix: prefix.into(),
            ang_param: ang_param.into(),
            loop_rate_hz,
            gyro_rate_hz,
            p: get(&format!("{prefix}P")).unwrap_or(def.p),
            i: get(&format!("{prefix}I")).unwrap_or(def.i),
            d: get(&format!("{prefix}D")).unwrap_or(def.d),
            ff: get(&format!("{prefix}FF")).unwrap_or(0.0),
            d_ff: get(&format!("{prefix}D_FF")),
            rate_ff: get(ff_enab).is_none_or(|v| v != 0.0),
            flte_hz: get(&format!("{prefix}FLTE")).unwrap_or(0.0),
            fltd_hz: get(&format!("{prefix}FLTD")).unwrap_or(20.0),
            fltt_hz: get(&format!("{prefix}FLTT")).unwrap_or(20.0),
            ang_p: get(ang_param).unwrap_or(4.5),
            gyro_lpf_hz: get("INS_GYRO_FILTER").unwrap_or(20.0),
        }
    }

    pub fn to_param_text(&self) -> String {
        let p = &self.prefix;
        let d_ff = self.d_ff.map_or(String::new(), |v| format!("{p}D_FF,{}\n", fmt_param(v)));
        d_ff + &format!(
            "{p}P,{}\n{p}I,{}\n{p}D,{}\n{p}FF,{}\n{p}FLTE,{}\n{p}FLTD,{}\n{p}FLTT,{}\n{},{}\nINS_GYRO_FILTER,{}\n",
            fmt_param(self.p),
            fmt_param(self.i),
            fmt_param(self.d),
            fmt_param(self.ff),
            fmt_param(self.flte_hz),
            fmt_param(self.fltd_hz),
            fmt_param(self.fltt_hz),
            self.ang_param,
            fmt_param(self.ang_p),
            fmt_param(self.gyro_lpf_hz),
        )
    }
}

fn to_db_phase(hs: &[(f64, f64)]) -> (Vec<f64>, Vec<f64>) {
    let mut db = Vec::with_capacity(hs.len());
    let mut ph = Vec::with_capacity(hs.len());
    let mut prev = 0.0;
    let mut off = 0.0;
    for (i, &h) in hs.iter().enumerate() {
        db.push(20.0 * h.0.hypot(h.1).max(1e-6).log10());
        let p = h.1.atan2(h.0).to_degrees();
        if i > 0 {
            let d = p - prev;
            if d > 180.0 {
                off -= 360.0;
            } else if d < -180.0 {
                off += 360.0;
            }
        }
        prev = p;
        ph.push(p + off);
    }
    (db, ph)
}

#[derive(Clone, Debug)]
pub struct PredictedLoops {
    pub rate_closed: (Vec<f64>, Vec<f64>),
    pub rate_open: (Vec<f64>, Vec<f64>),
    pub att_closed: (Vec<f64>, Vec<f64>),
    pub plant_eff: (Vec<f64>, Vec<f64>),
}

pub fn predict_responses(plant: &PlantFrf, params: &TuneParams, logged_gyro_lpf_hz: f64) -> PredictedLoops {
    let fs = params.loop_rate_hz.max(1.0);
    let g_fs = params.gyro_rate_hz.max(1.0);
    let bq_new = lpf_biquad(params.gyro_lpf_hz, g_fs);
    let bq_old = lpf_biquad(logged_gyro_lpf_hz, g_fs);
    let lpf_changed = (params.gyro_lpf_hz - logged_gyro_lpf_hz).abs() > 1e-6;

    let n = plant.freq.len();
    let mut rc = Vec::with_capacity(n);
    let mut ro = Vec::with_capacity(n);
    let mut ac = Vec::with_capacity(n);
    let mut pe = Vec::with_capacity(n);
    for (idx, &f) in plant.freq.iter().enumerate() {
        let mut hp = (plant.h_re[idx], plant.h_im[idx]);
        if lpf_changed {
            let zt = ZTerms::new(f, g_fs);
            let h_new = bq_new.map_or((1.0, 0.0), |b| b.response(&zt));
            let h_old = bq_old.map_or((1.0, 0.0), |b| b.response(&zt));
            hp = c_mul(hp, c_div(h_new, h_old));
        }

        let w = TAU * f / fs;
        let z = (w.cos(), w.sin());
        let z1 = (w.cos(), -w.sin());
        let e_f = lpf_1p(f, fs, params.flte_hz);
        let d_f = c_mul(e_f, lpf_1p(f, fs, params.fltd_hz));
        let t_f = lpf_1p(f, fs, params.fltt_hz);

        let ph = (e_f.0 * params.p, e_f.1 * params.p);
        let i_term = c_mul(c_div(z, (z.0 - 1.0, z.1)), e_f);
        let ih = (i_term.0 * params.i / fs, i_term.1 * params.i / fs);
        let d_term = c_mul((1.0 - z1.0, -z1.1), d_f);
        let dh = (d_term.0 * params.d * fs, d_term.1 * params.d * fs);
        let pid = (ph.0 + ih.0 + dh.0, ph.1 + ih.1 + dh.1);
        // Feedforward (DiscreteFilter.js `feedforward`): FF + D_FF·fs·(1 − z⁻¹).
        let kdff = params.d_ff.unwrap_or(0.0) * fs;
        let ff_pid = (pid.0 + params.ff + kdff * (1.0 - z1.0), pid.1 - kdff * z1.1);

        let l_rate = c_mul(hp, pid);
        let t_rate = c_div(c_mul(c_mul(hp, ff_pid), t_f), (l_rate.0 + 1.0, l_rate.1));
        // Angle P as the firmware runs it, a discrete integrator: P·z / ((z − 1)·fs)
        // (DiscreteFilter.js `Ang_P`). With ATC_RATE_FF_ENAB the target rate is also fed
        // forward (AnalyticTune.js `Ret_att_ff`); without it, `Ret_att_nff`.
        let ang = c_mul(c_div(z, (z.0 - 1.0, z.1)), (params.ang_p / fs, 0.0));
        let l_att = c_mul(t_rate, ang);
        let fwd = if params.rate_ff { (ang.0 + 1.0, ang.1) } else { ang };
        let t_att = c_div(c_mul(fwd, t_rate), (l_att.0 + 1.0, l_att.1));

        ro.push(l_rate);
        rc.push(t_rate);
        ac.push(t_att);
        pe.push(hp);
    }

    PredictedLoops {
        rate_closed: to_db_phase(&rc),
        rate_open: to_db_phase(&ro),
        att_closed: to_db_phase(&ac),
        plant_eff: to_db_phase(&pe),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Margins {
    pub gain_crossover_hz: Option<f64>,
    pub phase_margin_deg: Option<f64>,
    pub phase_crossover_hz: Option<f64>,
    pub gain_margin_db: Option<f64>,
    pub rate_bw_hz: Option<f64>,
    pub rate_peak_db: Option<f64>,
}

fn wrap_180(mut deg: f64) -> f64 {
    while deg > 180.0 {
        deg -= 360.0;
    }
    while deg <= -180.0 {
        deg += 360.0;
    }
    deg
}

pub fn compute_margins(
    freq: &[f64],
    open_db: &[f64],
    open_phase: &[f64],
    closed_db: &[f64],
    coh: &[f64],
    coh_min: f64,
) -> Margins {
    let mut m = Margins::default();
    let n = freq.len();
    for i in 1..n {
        if coh[i] < coh_min || coh[i - 1] < coh_min {
            continue;
        }
        if m.gain_crossover_hz.is_none() && open_db[i - 1] >= 0.0 && open_db[i] < 0.0 {
            let frac = (0.0 - open_db[i - 1]) / (open_db[i] - open_db[i - 1]);
            let f_gc = freq[i - 1] + frac * (freq[i] - freq[i - 1]);
            let ph = open_phase[i - 1] + frac * (open_phase[i] - open_phase[i - 1]);
            m.gain_crossover_hz = Some(f_gc);
            m.phase_margin_deg = Some(180.0 + wrap_180(ph));
        }
        if m.phase_crossover_hz.is_none() && open_phase[i - 1] >= -180.0 && open_phase[i] < -180.0 {
            let frac = (-180.0 - open_phase[i - 1]) / (open_phase[i] - open_phase[i - 1]);
            let f_pc = freq[i - 1] + frac * (freq[i] - freq[i - 1]);
            let db = open_db[i - 1] + frac * (open_db[i] - open_db[i - 1]);
            m.phase_crossover_hz = Some(f_pc);
            m.gain_margin_db = Some(-db);
        }
        if m.rate_bw_hz.is_none() && closed_db[i - 1] >= -3.0 && closed_db[i] < -3.0 {
            let frac = (-3.0 - closed_db[i - 1]) / (closed_db[i] - closed_db[i - 1]);
            m.rate_bw_hz = Some(freq[i - 1] + frac * (freq[i] - freq[i - 1]));
        }
    }
    let peak = freq
        .iter()
        .zip(closed_db)
        .zip(coh)
        .filter(|((_, _), &c)| c >= coh_min)
        .map(|((_, &d), _)| d)
        .fold(f64::NEG_INFINITY, f64::max);
    if peak.is_finite() {
        m.rate_peak_db = Some(peak);
    }
    m
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LoopView {
    #[default]
    RateClosed,
    RateOpen,
    AttClosed,
    Plant,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub axis: Axis,
    pub view: LoopView,
    pub segment: usize,
    pub log_freq: bool,
    pub armed_only: bool,
    pub plot_range_only: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            axis: Axis::Roll,
            view: LoopView::RateClosed,
            segment: 1024,
            log_freq: true,
            armed_only: true,
            plot_range_only: false,
        }
    }
}

type CacheKey = (LogKey, Axis, usize, bool, Option<(u64, u64)>, crate::time_filter::FilterKey);
type PlantOutput = Result<(PlantFrf, (f64, f64)), String>;

pub struct AnalyticTuneState {
    axis: Axis,
    view: LoopView,
    segment: usize,
    log_freq: bool,
    armed_only: bool,
    plot_range_only: bool,
    params: TuneParams,
    params_for: Option<(LogId, Axis)>,
    shown: Option<(CacheKey, PlantOutput)>,
    job: Option<(CacheKey, Receiver<PlantOutput>)>,
}

impl Default for AnalyticTuneState {
    fn default() -> Self {
        let p = Prefs::default();
        Self {
            axis: p.axis,
            view: p.view,
            segment: p.segment,
            log_freq: p.log_freq,
            armed_only: p.armed_only,
            plot_range_only: p.plot_range_only,
            params: TuneParams::default(),
            params_for: None,
            shown: None,
            job: None,
        }
    }
}

impl AnalyticTuneState {
    pub fn prefs(&self) -> Prefs {
        Prefs {
            axis: self.axis,
            view: self.view,
            segment: self.segment,
            log_freq: self.log_freq,
            armed_only: self.armed_only,
            plot_range_only: self.plot_range_only,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.axis = p.axis;
        self.view = p.view;
        if SEGMENTS.contains(&p.segment) {
            self.segment = p.segment;
        }
        self.log_freq = p.log_freq;
        self.armed_only = p.armed_only;
        self.plot_range_only = p.plot_range_only;
    }
}

fn interp(ts: &[f64], ys: &[f64], t: f64) -> f64 {
    if ts.is_empty() || t < ts[0] || t > ts[ts.len() - 1] {
        return f64::NAN;
    }
    let idx = ts.partition_point(|&x| x < t);
    if idx == 0 {
        return ys[0];
    }
    if idx >= ts.len() {
        return ys[ts.len() - 1];
    }
    let dt = ts[idx] - ts[idx - 1];
    if dt <= 0.0 {
        return ys[idx];
    }
    ys[idx - 1] + ((t - ts[idx - 1]) / dt) * (ys[idx] - ys[idx - 1])
}

fn compute_plant(
    log: &Log,
    axis: Axis,
    seg_len: usize,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
) -> Result<(PlantFrf, (f64, f64)), String> {
    let (in_col, out_col) = axis.rate_fields();
    let rate = log
        .messages
        .get("RATE")
        .filter(|t| t.has_num(in_col) && t.has_num(out_col))
        .ok_or_else(|| format!("No RATE.{in_col} / RATE.{out_col} messages in this log."))?;
    let vx = rate.num(in_col).unwrap();
    let vy = rate.num(out_col).unwrap();
    let armed = if armed_only { crate::pid_review::armed_spans(log) } else { Vec::new() };
    let window = window_override.unwrap_or_else(|| {
        if let Some(sidd) = log.messages.get("SIDD").filter(|t| !t.time.is_empty()) {
            (sidd.time[0], sidd.time[sidd.time.len() - 1])
        } else if let (Some(&(a, _)), Some(&(_, b))) = (armed.first(), armed.last()) {
            (a, b)
        } else {
            (log.t_min, log.t_max)
        }
    });

    let mut dts: Vec<f64> = rate
        .time
        .windows(2)
        .filter(|w| w[0] >= window.0 && w[1] <= window.1)
        .map(|w| w[1] - w[0])
        .filter(|d| d.is_finite() && *d > 0.0)
        .collect();
    if dts.is_empty() {
        return Err("Not enough RATE samples in the selected time range.".into());
    }
    dts.sort_by(f64::total_cmp);
    let dt = dts[dts.len() / 2];
    let fs = 1.0 / dt;
    let total_n = ((window.1 - window.0) / dt).floor().max(0.0) as usize + 1;
    let n = total_n.min(MAX_SAMPLES);
    let (mut xs, mut ys) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let t = window.0 + i as f64 * dt;
        if armed_only && !armed.is_empty() && !armed.iter().any(|&(a, b)| t >= a && t <= b) {
            continue;
        }
        if !crate::time_filter::shows(kept, t) {
            continue;
        }
        let x = interp(&rate.time, &vx, t);
        // RATE logs deg/s; the rate PID works in rad/s (WebTools scales by 0.01745 too).
        let y = interp(&rate.time, &vy, t).to_radians();
        if x.is_finite() && y.is_finite() {
            xs.push(x);
            ys.push(y);
        }
    }
    Ok((estimate_plant(&xs, &ys, fs, seg_len)?, window))
}

fn fmt_opt(v: Option<f64>, suffix: &str) -> String {
    v.map_or("—".into(), |x| format!("{x:.1}{suffix}"))
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(cur) = st.current_log() else {
        ui.label(RichText::new("Open a DataFlash log with RATE data to run Analytic Tune.").weak());
        return;
    };
    if cur.is_live() {
        ui.label(RichText::new(format!("Analytic Tune {}", crate::tool_hints::LIVE_NO_DATAFLASH)).weak());
        return;
    }
    let log_id = cur.id;
    let log_arc = Arc::clone(&cur.log);
    let log_key = cur.key();
    let offset = cur.offset();
    let clock = st.clock();
    let help = &mut st.help_request;
    let at = &mut st.analytic_tune;

    if at.params_for != Some((log_id, at.axis)) {
        at.params = TuneParams::from_log(&log_arc, at.axis);
        at.params_for = Some((log_id, at.axis));
    }
    let base_params = TuneParams::from_log(&log_arc, at.axis);

    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
        cluster(ui, "Axis", |ui| {
            crate::util::segmented_value(
                ui,
                &mut at.axis,
                &[
                    (Axis::Roll, "Roll", "Roll axis"),
                    (Axis::Pitch, "Pitch", "Pitch axis"),
                    (Axis::Yaw, "Yaw", "Yaw axis"),
                ],
            );
        });
        cluster(ui, "View", |ui| {
            crate::util::segmented_value(
                ui,
                &mut at.view,
                &[
                    (LoopView::RateClosed, "Rate CL", "Predicted rate closed-loop response"),
                    (LoopView::RateOpen, "Rate OL", "Predicted rate open-loop (broken-loop) response"),
                    (
                        LoopView::AttClosed,
                        "Attitude CL",
                        "Predicted attitude closed-loop response (with the target rate fed forward when ATC_RATE_FF_ENAB is on)",
                    ),
                    (LoopView::Plant, "Plant", "Identified aircraft plant response"),
                ],
            );
        });
        cluster(ui, "Data", |ui| {
            ui.checkbox(&mut at.armed_only, "Armed only").on_hover_text("Exclude samples while disarmed");
            ui.checkbox(&mut at.plot_range_only, "Plot range only")
                .on_hover_text("Estimate plant only over the plots' time range");
            egui::ComboBox::from_id_salt("at-seg")
                .selected_text(format!("{}", at.segment))
                .width(64.0)
                .show_ui(ui, |ui| {
                    for s in SEGMENTS {
                        ui.selectable_value(&mut at.segment, s, format!("{s}"));
                    }
                })
                .response
                .on_hover_text("FFT segment length in samples");
            ui.checkbox(&mut at.log_freq, "Log frequency");
        });
    });

    let range_opt = crate::tool_hints::pane_range(st, st.analytic_tune.plot_range_only);
    let win_log = range_opt
        .filter(|(from, _)| *from == crate::tool_hints::RangeFrom::PlotView)
        .map(|(_, (a, b))| (a - offset, b - offset));
    let filter = st.shared.filter.clone();
    let filter_key = filter.key();
    let at = &mut st.analytic_tune;
    let key: CacheKey =
        (log_key, at.axis, at.segment, at.armed_only, win_log.map(|(a, b)| (a.to_bits(), b.to_bits())), filter_key);

    if let Some((jk, rx)) = &at.job {
        if let Ok(res) = rx.try_recv() {
            at.shown = Some((jk.clone(), res));
            at.job = None;
        }
    }
    let need_job = at.shown.as_ref().is_none_or(|(k, _)| *k != key) && at.job.as_ref().is_none_or(|(k, _)| *k != key);
    if need_job {
        let (tx, rx) = mpsc::channel();
        let axis = at.axis;
        let seg = at.segment;
        let armed = at.armed_only;
        let jk = key.clone();
        std::thread::spawn(move || {
            let kept = crate::time_filter::of_log(&filter, &log_arc);
            let res = compute_plant(&log_arc, axis, seg, armed, win_log, kept.as_deref());
            let _ = tx.send(res);
        });
        at.job = Some((jk, rx));
        ui.ctx().request_repaint();
    }

    if at.job.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Estimating plant response…");
        });
    }

    let Some((_, res)) = &at.shown else { return };
    let (plant, window) = match res {
        Ok(o) => o,
        Err(e) => {
            ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
            return;
        }
    };

    let edited = at.params != base_params;
    let pred = predict_responses(plant, &at.params, base_params.gyro_lpf_hz);
    let orig = edited.then(|| predict_responses(plant, &base_params, base_params.gyro_lpf_hz));
    let m_now = compute_margins(
        &plant.freq,
        &pred.rate_open.0,
        &pred.rate_open.1,
        &pred.rate_closed.0,
        &plant.coherence,
        COH_MIN_MARGINS,
    );
    let m_orig = orig.as_ref().map(|o| {
        compute_margins(
            &plant.freq,
            &o.rate_open.0,
            &o.rate_open.1,
            &o.rate_closed.0,
            &plant.coherence,
            COH_MIN_MARGINS,
        )
    });

    let mut export_text = None;
    egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
        let p = &mut at.params;
        let pfx = p.prefix.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label("P").on_hover_text(format!("{pfx}P"));
            ui.add(egui::DragValue::new(&mut p.p).range(0.0..=5.0).speed(0.005).max_decimals(4));
            ui.label("I").on_hover_text(format!("{pfx}I"));
            ui.add(egui::DragValue::new(&mut p.i).range(0.0..=5.0).speed(0.005).max_decimals(4));
            ui.label("D").on_hover_text(format!("{pfx}D"));
            ui.add(egui::DragValue::new(&mut p.d).range(0.0..=0.5).speed(0.0005).max_decimals(5));
            ui.label("FF").on_hover_text(format!("{pfx}FF"));
            ui.add(egui::DragValue::new(&mut p.ff).range(0.0..=5.0).speed(0.005).max_decimals(4));
            if let Some(d_ff) = &mut p.d_ff {
                ui.label("D_FF").on_hover_text(format!("{pfx}D_FF"));
                ui.add(egui::DragValue::new(d_ff).range(0.0..=0.1).speed(0.0002).max_decimals(5));
            }
            ui.label("FLTE").on_hover_text(format!("{pfx}FLTE"));
            ui.add(egui::DragValue::new(&mut p.flte_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"));
            ui.label("FLTD").on_hover_text(format!("{pfx}FLTD"));
            ui.add(egui::DragValue::new(&mut p.fltd_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"));
            ui.label("FLTT").on_hover_text(format!("{pfx}FLTT"));
            ui.add(egui::DragValue::new(&mut p.fltt_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"));
            ui.label("ANG P").on_hover_text(p.ang_param.clone());
            ui.add(egui::DragValue::new(&mut p.ang_p).range(0.0..=20.0).speed(0.1).max_decimals(2));
            ui.label("Gyro LPF").on_hover_text("INS_GYRO_FILTER");
            ui.add(egui::DragValue::new(&mut p.gyro_lpf_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"));
            if edited {
                ui.label(RichText::new("edited").small().color(ui.visuals().warn_fg_color));
            }
            if ui.add_enabled(edited, egui::Button::new("Reset to log")).clicked() {
                *p = base_params.clone();
            }
            if ui.button("Export .param…").on_hover_text("Save the edited axis parameters").clicked() {
                export_text = Some(p.to_param_text());
            }
        });
        let mut readout = format!(
            "PM: {}  ·  GM: {}  ·  f_gc: {}  ·  Rate BW: {}  ·  Peak: {}",
            fmt_opt(m_now.phase_margin_deg, "°"),
            fmt_opt(m_now.gain_margin_db, " dB"),
            fmt_opt(m_now.gain_crossover_hz, " Hz"),
            fmt_opt(m_now.rate_bw_hz, " Hz"),
            fmt_opt(m_now.rate_peak_db, " dB"),
        );
        if let Some(mo) = &m_orig {
            readout.push_str(&format!(
                "   (as logged: PM {}, GM {}, BW {})",
                fmt_opt(mo.phase_margin_deg, "°"),
                fmt_opt(mo.gain_margin_db, " dB"),
                fmt_opt(mo.rate_bw_hz, " Hz"),
            ));
        }
        ui.label(RichText::new(readout).small());
    });

    if let Some(text) = export_text {
        if let Some(path) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
            .add_filter("Parameters", &["param"])
            .set_file_name("analytic_tune.param")
            .save_file()
            .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
        {
            match crate::util::write_atomic(&path, text.as_bytes()) {
                Err(e) => st.notices.push((format!("Could not write {}: {e}", path.display()), true)),
                Ok(()) => st.notices.push((format!("Saved {}", path.display()), false)),
            }
        }
    }

    let notes: Vec<&str> = if at.armed_only { vec!["armed only"] } else { Vec::new() };
    crate::tool_hints::range_pill(
        ui,
        if at.plot_range_only {
            crate::tool_hints::RangeFrom::PlotView
        } else {
            crate::tool_hints::RangeFrom::WholeLog
        },
        (window.0 + offset, window.1 + offset),
        &clock,
        &notes,
    );
    ui.label(
        RichText::new(format!(
            "{} Hz · {} samples · {} segment{}",
            logcore::fmt_sig(plant.fs, 4),
            plant.samples,
            plant.segments,
            if plant.segments == 1 { "" } else { "s" }
        ))
        .small()
        .weak(),
    );

    let (cur_pair, orig_pair) = match at.view {
        LoopView::RateClosed => (&pred.rate_closed, orig.as_ref().map(|o| &o.rate_closed)),
        LoopView::RateOpen => (&pred.rate_open, orig.as_ref().map(|o| &o.rate_open)),
        LoopView::AttClosed => (&pred.att_closed, orig.as_ref().map(|o| &o.att_closed)),
        LoopView::Plant => (&pred.plant_eff, orig.as_ref().map(|o| &o.plant_eff)),
    };

    let dark = ui.visuals().dark_mode;
    let log_freq = at.log_freq;
    let to_x = move |f: f64| if log_freq { f.max(1e-9).log10() } else { f };
    let from_x = move |x: f64| if log_freq { 10f64.powf(x) } else { x };
    let x_label = if log_freq { "Hz (log)" } else { "Hz" };
    let link_id = egui::Id::unique("analytic-tune-link");
    let avail_h = ui.available_height().max(240.0);
    let mag_h = avail_h * 0.38;
    let ph_h = avail_h * 0.38;
    let coh_h = (avail_h - mag_h - ph_h - 12.0).max(60.0);
    let main_col = series_color(PALETTE[0], dark);
    let orig_col = Color32::from_gray(if dark { 150 } else { 110 });

    Plot::new("at-mag")
        .height(mag_h)
        .link_axis(link_id, [true, false])
        .y_axis_label("gain (dB)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .allow_scroll(false)
        .show_zoomable(ui, |pu| {
            pu.add(HLine::new("0 dB", 0.0).color(Color32::from_gray(120)).style(LineStyle::dashed_dense()).width(1.0));
            pu.add(
                HLine::new("−3 dB", -3.0).color(Color32::from_gray(100)).style(LineStyle::dotted_dense()).width(1.0),
            );
            if let Some(o) = orig_pair {
                let pts: Vec<[f64; 2]> = plant.freq.iter().zip(&o.0).map(|(&f, &v)| [to_x(f), v]).collect();
                pu.add(Line::new("As logged", PlotPoints::from(pts)).color(orig_col).width(1.4));
            }
            let pts: Vec<[f64; 2]> = plant.freq.iter().zip(&cur_pair.0).map(|(&f, &v)| [to_x(f), v]).collect();
            pu.add(
                Line::new(if orig_pair.is_some() { "Predicted (edited)" } else { "Predicted" }, PlotPoints::from(pts))
                    .color(main_col)
                    .width(1.8),
            );
        });

    Plot::new("at-phase")
        .height(ph_h)
        .link_axis(link_id, [true, false])
        .y_axis_label("phase (°)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .allow_scroll(false)
        .show_zoomable(ui, |pu| {
            for r in [-90.0, -180.0] {
                pu.add(
                    HLine::new(format!("{r:.0}°"), r)
                        .color(Color32::from_gray(120))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            if let Some(o) = orig_pair {
                let pts: Vec<[f64; 2]> = plant.freq.iter().zip(&o.1).map(|(&f, &v)| [to_x(f), v]).collect();
                pu.add(Line::new("As logged", PlotPoints::from(pts)).color(orig_col).width(1.4));
            }
            let pts: Vec<[f64; 2]> = plant.freq.iter().zip(&cur_pair.1).map(|(&f, &v)| [to_x(f), v]).collect();
            pu.add(
                Line::new(if orig_pair.is_some() { "Phase (edited)" } else { "Phase" }, PlotPoints::from(pts))
                    .color(main_col)
                    .width(1.6),
            );
        });

    Plot::new("at-coh")
        .height(coh_h)
        .link_axis(link_id, [true, false])
        .x_axis_label(x_label)
        .y_axis_label("γ²")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .allow_scroll(false)
        .show_zoomable(ui, |pu| {
            pu.add(
                HLine::new("0.5", COH_MIN_MARGINS)
                    .color(Color32::from_gray(120))
                    .style(LineStyle::dashed_dense())
                    .width(1.0),
            );
            let pts: Vec<[f64; 2]> = plant.freq.iter().zip(&plant.coherence).map(|(&f, &c)| [to_x(f), c]).collect();
            pu.add(Line::new("Coherence", PlotPoints::from(pts)).color(main_col).width(1.4));
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{LogFormat, Param};

    fn integrator_plant(k: f64) -> PlantFrf {
        let freq: Vec<f64> = (1..=400).map(|i| i as f64 * 0.1).collect();
        let mut h_re = Vec::new();
        let mut h_im = Vec::new();
        for &f in &freq {
            // H(jw) = k / (jw) = -j * k / w
            h_re.push(0.0);
            h_im.push(-k / (TAU * f));
        }
        PlantFrf { coherence: vec![1.0; freq.len()], freq, h_re, h_im, fs: 400.0, segments: 8, samples: 4096 }
    }

    #[test]
    fn integrator_with_p_matches_theory_and_lpf_reduces_pm() {
        let plant = integrator_plant(10.0);
        let p = TuneParams {
            p: 1.0,
            i: 0.0,
            d: 0.0,
            ff: 0.0,
            flte_hz: 0.0,
            fltd_hz: 0.0,
            fltt_hz: 0.0,
            ang_p: 4.5,
            gyro_lpf_hz: 0.0,
            ..Default::default()
        };
        let pred = predict_responses(&plant, &p, 0.0);
        let m = compute_margins(
            &plant.freq,
            &pred.rate_open.0,
            &pred.rate_open.1,
            &pred.rate_closed.0,
            &plant.coherence,
            0.5,
        );
        let f_expected = 10.0 / TAU;
        assert!((m.gain_crossover_hz.unwrap() - f_expected).abs() < 0.1);
        assert!((m.phase_margin_deg.unwrap() - 90.0).abs() < 1.0);
        assert!((m.rate_bw_hz.unwrap() - f_expected).abs() < 0.15);

        let mut p_filt = p.clone();
        p_filt.gyro_lpf_hz = 10.0;
        let pred_f = predict_responses(&plant, &p_filt, 0.0);
        let m_f = compute_margins(
            &plant.freq,
            &pred_f.rate_open.0,
            &pred_f.rate_open.1,
            &pred_f.rate_closed.0,
            &plant.coherence,
            0.5,
        );
        assert!(m_f.phase_margin_deg.unwrap() < m.phase_margin_deg.unwrap() - 5.0);
    }

    #[test]
    fn tune_params_from_log_and_export() {
        let param =
            |n: &str, v: f64| (n.to_string(), Param { name: n.into(), value: v, default: None, history: vec![] });
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.params.extend([
            param("ATC_RAT_RLL_P", 0.18),
            param("ATC_RAT_RLL_I", 0.14),
            param("ATC_RAT_RLL_D", 0.004),
            param("ATC_ANG_RLL_P", 5.0),
            param("INS_GYRO_FILTER", 35.0),
        ]);
        let tp = TuneParams::from_log(&log, Axis::Roll);
        assert_eq!(tp.prefix, "ATC_RAT_RLL_");
        assert_eq!(tp.p, 0.18);
        assert_eq!(tp.ang_p, 5.0);
        let text = tp.to_param_text();
        assert!(text.contains("ATC_RAT_RLL_P,0.18"));
        assert!(text.contains("INS_GYRO_FILTER,35"));
        assert!(tp.rate_ff && tp.d_ff.is_none() && !text.contains("D_FF"));

        log.params.extend([param("ATC_RAT_RLL_D_FF", 0.002), param("ATC_RATE_FF_ENAB", 0.0)]);
        let tp = TuneParams::from_log(&log, Axis::Roll);
        assert!(!tp.rate_ff);
        assert!(tp.to_param_text().contains("ATC_RAT_RLL_D_FF,0.002"));
    }

    #[test]
    fn sitl_copter_margins_in_rad_per_second() {
        let log = crate::test_logs::load(&crate::test_logs::dir().join("logs/copter-pid.bin"));
        let (plant, _) = compute_plant(&log, Axis::Roll, 1024, true, None, None).unwrap();
        let p = TuneParams::from_log(&log, Axis::Roll);
        let pred = predict_responses(&plant, &p, p.gyro_lpf_hz);
        let m = compute_margins(
            &plant.freq,
            &pred.rate_open.0,
            &pred.rate_open.1,
            &pred.rate_closed.0,
            &plant.coherence,
            0.5,
        );
        // With RATE.R left in deg/s the loop gain was 35 dB high: no crossover, negative GM.
        let pm = m.phase_margin_deg.expect("a gain crossover");
        assert!(pm > 20.0 && pm < 120.0, "PM {pm}");
        assert!(m.gain_margin_db.is_none_or(|g| g > 0.0), "GM {:?}", m.gain_margin_db);
    }

    #[test]
    fn attitude_loop_follows_the_target_at_low_frequency() {
        let plant = integrator_plant(10.0);
        for rate_ff in [true, false] {
            let p =
                TuneParams { p: 1.0, i: 0.0, d: 0.0, fltt_hz: 0.0, gyro_lpf_hz: 0.0, rate_ff, ..Default::default() };
            let pred = predict_responses(&plant, &p, 0.0);
            // At 0.1 Hz the attitude loop passes the target through: about 0 dB.
            assert!(pred.att_closed.0[0].abs() < 0.5, "rate_ff={rate_ff}: {} dB", pred.att_closed.0[0]);
        }
    }
}
