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

/// Welch `H1` over runs of input and output samples without a gap between them: each
/// segment (50%-overlapping, Hann-windowed, mean removed) lies within one run, none
/// straddles a gap.
pub fn estimate_plant_runs(runs: &[(&[f64], &[f64])], fs: f64, seg_len: usize) -> Result<PlantFrf, String> {
    let lens: Vec<usize> = runs.iter().map(|(x, y)| x.len().min(y.len())).collect();
    let n: usize = lens.iter().sum();
    let longest = lens.iter().copied().max().unwrap_or(0);
    if !seg_len.is_power_of_two() || seg_len < 16 {
        return Err("Segment length must be a power of two ≥ 16.".into());
    }
    if longest < seg_len {
        return Err(if runs.len() > 1 {
            format!(
                "No stretch without a gap has {seg_len} samples (the longest has {longest}): pick a shorter \
                 segment, or a time with fewer gaps."
            )
        } else {
            format!("Need at least {seg_len} samples for this segment length (have {n}).")
        });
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
    for (&(x, y), &len) in runs.iter().zip(&lens) {
        let mut start = 0usize;
        while start + seg_len <= len {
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

/// Gain (dB) and phase (degrees), the phase unwrapped outward from bin `anchor`.
fn to_db_phase(hs: &[(f64, f64)], anchor: usize) -> (Vec<f64>, Vec<f64>) {
    let db = hs.iter().map(|h| 20.0 * h.0.hypot(h.1).max(1e-6).log10()).collect();
    let wrapped: Vec<f64> = hs.iter().map(|h| h.1.atan2(h.0).to_degrees()).collect();
    (db, unwrap_from(&wrapped, anchor))
}

/// The bin phase is unwrapped from: the first that the input explains well, else the most
/// coherent. Unwrapped from bin 0, noise there could shift every bin by 360°.
fn phase_anchor(coherence: &[f64]) -> usize {
    coherence
        .iter()
        .position(|&c| c >= COH_MIN_MARGINS)
        .unwrap_or_else(|| coherence.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i))
}

/// Phases (degrees, each within ±180°) made continuous outward from bin `anchor`, which
/// keeps its own value.
fn unwrap_from(wrapped: &[f64], anchor: usize) -> Vec<f64> {
    let mut out = wrapped.to_vec();
    for i in anchor + 1..out.len() {
        out[i] = out[i - 1] + wrap_180(wrapped[i] - out[i - 1]);
    }
    for i in (0..anchor.min(out.len())).rev() {
        out[i] = out[i + 1] + wrap_180(wrapped[i] - out[i + 1]);
    }
    out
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

    let a = phase_anchor(&plant.coherence);
    PredictedLoops {
        rate_closed: to_db_phase(&rc, a),
        rate_open: to_db_phase(&ro, a),
        att_closed: to_db_phase(&ac, a),
        plant_eff: to_db_phase(&pe, a),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Margins {
    /// The first gain crossover and its phase margin.
    pub gain_crossover_hz: Option<f64>,
    pub phase_margin_deg: Option<f64>,
    /// The first phase crossover and its gain margin.
    pub phase_crossover_hz: Option<f64>,
    pub gain_margin_db: Option<f64>,
    pub rate_bw_hz: Option<f64>,
    pub rate_peak_db: Option<f64>,
    /// Every gain crossover (phase margins), crossings a few bins apart merged.
    pub gain_crossings: Vec<Crossing>,
    /// Every phase crossover (gain margins), merged as `gain_crossings`.
    pub phase_crossings: Vec<Crossing>,
}

/// Crossovers within a few bins of each other (noise around 0 dB or −180°), as one: the
/// frequencies and margins they span, and the lowest coherence at them.
#[derive(Clone, Debug, PartialEq)]
pub struct Crossing {
    pub lo_hz: f64,
    pub hi_hz: f64,
    pub margin_lo: f64,
    pub margin_hi: f64,
    pub coherence: f64,
    /// The last bin, for merging the next.
    bin: usize,
}

/// Crossings this many bins apart or closer are merged.
const MERGE_BINS: usize = 4;

fn add_crossing(list: &mut Vec<Crossing>, bin: usize, hz: f64, margin: f64, coherence: f64) {
    match list.last_mut() {
        Some(c) if bin - c.bin <= MERGE_BINS => {
            c.hi_hz = hz;
            c.margin_lo = c.margin_lo.min(margin);
            c.margin_hi = c.margin_hi.max(margin);
            c.coherence = c.coherence.min(coherence);
            c.bin = bin;
        }
        _ => list.push(Crossing { lo_hz: hz, hi_hz: hz, margin_lo: margin, margin_hi: margin, coherence, bin }),
    }
}

/// Degrees in (−180°, 180°]; NaN stays NaN (an infinity becomes NaN).
fn wrap_180(deg: f64) -> f64 {
    let w = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if w == -180.0 {
        180.0
    } else {
        w
    }
}

/// Stability margins of the open loop over the bins where `coh ≥ coh_min`: the readout's at
/// its first gain crossover falling through 0 dB and its first phase crossover falling
/// through −180° (else the first crossing either way), and every crossing listed. Crossings
/// are read from the wrapped phase, so a phase unwrapped a turn off can't hide one.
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
    // Degrees past −180°: 0 on the negative real axis.
    let past = |i: usize| wrap_180(open_phase[i] + 180.0);
    let at = |i: usize, frac: f64, v: &[f64]| v[i - 1] + frac * (v[i] - v[i - 1]);
    // The first crossing falling, and the first either way: (Hz, margin).
    let (mut gain_down, mut gain_any, mut phase_down, mut phase_any) = (None, None, None, None);
    for i in 1..n {
        if coh[i] < coh_min || coh[i - 1] < coh_min {
            continue;
        }
        // Gain crossover, either way: phase margin is how far the phase is from −180° there.
        if (open_db[i - 1] >= 0.0) != (open_db[i] >= 0.0) {
            let frac = (0.0 - open_db[i - 1]) / (open_db[i] - open_db[i - 1]);
            let (p0, p1) = (past(i - 1), past(i));
            let pm = wrap_180(p0 + frac * wrap_180(p1 - p0));
            let hz = at(i, frac, freq);
            gain_any = gain_any.or(Some((hz, pm)));
            if open_db[i] < 0.0 {
                gain_down = gain_down.or(Some((hz, pm)));
            }
            add_crossing(&mut m.gain_crossings, i, hz, pm, coh[i - 1].min(coh[i]));
        }
        // Phase crossover: through −180°, not across the ±180° seam of the wrapped phase.
        let (q0, q1) = (past(i - 1), past(i));
        if (q0 >= 0.0) != (q1 >= 0.0) && (q1 - q0).abs() < 180.0 {
            let frac = q0 / (q0 - q1);
            let gm = -at(i, frac, open_db);
            let hz = at(i, frac, freq);
            phase_any = phase_any.or(Some((hz, gm)));
            if q1 < 0.0 {
                phase_down = phase_down.or(Some((hz, gm)));
            }
            add_crossing(&mut m.phase_crossings, i, hz, gm, coh[i - 1].min(coh[i]));
        }
        if m.rate_bw_hz.is_none() && closed_db[i - 1] >= -3.0 && closed_db[i] < -3.0 {
            let frac = (-3.0 - closed_db[i - 1]) / (closed_db[i] - closed_db[i - 1]);
            m.rate_bw_hz = Some(at(i, frac, freq));
        }
    }
    if let Some((hz, pm)) = gain_down.or(gain_any) {
        m.gain_crossover_hz = Some(hz);
        m.phase_margin_deg = Some(pm);
    }
    if let Some((hz, gm)) = phase_down.or(phase_any) {
        m.phase_crossover_hz = Some(hz);
        m.gain_margin_db = Some(gm);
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
    /// Crossover markers on the Rate OL view.
    pub marks: bool,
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
            marks: true,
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
    /// Crossover markers on the Rate OL view.
    marks: bool,
    params: TuneParams,
    params_for: Option<(LogId, Axis)>,
    shown: Option<(CacheKey, PlantOutput)>,
    job: Option<(CacheKey, Receiver<PlantOutput>)>,
    settle: crate::util::Settle<CacheKey>,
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
            marks: p.marks,
            params: TuneParams::default(),
            params_for: None,
            shown: None,
            job: None,
            settle: Default::default(),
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
            marks: self.marks,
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
        self.marks = p.marks;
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
    // A longer range is cut at MAX_SAMPLES: the range shown is the one analyzed.
    let window = if n < total_n { (window.0, window.0 + (n - 1) as f64 * dt) } else { window };
    // Runs without a gap: a time skipped (disarmed, filtered out, no value) or a dropout
    // (a step over three times the usual one) ends a run, and no segment spans it.
    let gap = 3.0 * dt;
    let bridged = |t: f64| {
        let i = rate.time.partition_point(|&x| x < t);
        match (i.checked_sub(1).map(|j| rate.time[j]), rate.time.get(i)) {
            (_, Some(&b)) if b == t => true,
            (Some(a), Some(&b)) => b - a <= gap,
            _ => false,
        }
    };
    let mut runs = Vec::new();
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for i in 0..n {
        let t = window.0 + i as f64 * dt;
        let shown = (!armed_only || armed.is_empty() || armed.iter().any(|&(a, b)| t >= a && t <= b))
            && crate::time_filter::shows(kept, t)
            && bridged(t);
        // RATE logs deg/s; the rate PID works in rad/s (WebTools scales by 0.01745 too).
        let (x, y) = if shown {
            (interp(&rate.time, &vx, t), interp(&rate.time, &vy, t).to_radians())
        } else {
            (f64::NAN, f64::NAN)
        };
        if x.is_finite() && y.is_finite() {
            xs.push(x);
            ys.push(y);
        } else if !xs.is_empty() {
            runs.push((std::mem::take(&mut xs), std::mem::take(&mut ys)));
        }
    }
    if !xs.is_empty() {
        runs.push((xs, ys));
    }
    let runs: Vec<(&[f64], &[f64])> = runs.iter().map(|(x, y)| (x.as_slice(), y.as_slice())).collect();
    Ok((estimate_plant_runs(&runs, fs, seg_len)?, window))
}

/// A value or a range of them, to one decimal.
fn fmt_span(lo: f64, hi: f64, suffix: &str) -> String {
    if (hi - lo).abs() < 0.05 {
        format!("{lo:.1}{suffix}")
    } else {
        format!("{lo:.1}–{hi:.1}{suffix}")
    }
}

/// Every crossover of the open loop, with its margin and coherence, for the readout's
/// hover: the readout gives the first of each.
fn crossings_table(ui: &mut egui::Ui, m: &Margins) {
    egui::Grid::new("at-crossings").spacing([14.0, 2.0]).show(ui, |ui| {
        for (title, list, unit) in
            [("Gain crossovers (PM)", &m.gain_crossings, "°"), ("Phase crossovers (GM)", &m.phase_crossings, " dB")]
        {
            ui.strong(title);
            ui.end_row();
            for c in list {
                ui.monospace(fmt_span(c.lo_hz, c.hi_hz, " Hz"));
                ui.monospace(fmt_span(c.margin_lo, c.margin_hi, unit));
                ui.monospace(format!("γ² {:.2}", c.coherence));
                ui.end_row();
            }
        }
    });
    ui.label(RichText::new("Crossings a few bins apart are merged. Lower γ² is less certain.").small().weak());
}

/// A crossover's marker: at its start, solid for the first (`k` 0) and dashed after.
fn crossing_line(c: &Crossing, k: usize, what: &str, unit: &str, to_x: impl Fn(f64) -> f64) -> egui_plot::VLine {
    let name = format!("{what} {} at {}", fmt_span(c.margin_lo, c.margin_hi, unit), fmt_span(c.lo_hz, c.hi_hz, " Hz"));
    let style = if k == 0 { LineStyle::Solid } else { LineStyle::dashed_dense() };
    egui_plot::VLine::new(name, to_x(c.lo_hz)).color(Color32::from_gray(120)).style(style).width(1.0)
}

/// Turn the crossover markers on the Rate OL view on or off (the command palette).
pub fn toggle_marks(st: &mut AppState) {
    st.analytic_tune.marks ^= true;
}

/// The crossover markers are on.
pub fn marks_on(st: &AppState) -> bool {
    st.analytic_tune.marks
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

    // After the axis buttons, so a switch reads the new axis's parameters this frame.
    let at = &mut st.analytic_tune;
    if at.params_for != Some((log_id, at.axis)) {
        at.params = TuneParams::from_log(&log_arc, at.axis);
        at.params_for = Some((log_id, at.axis));
    }
    let base_params = TuneParams::from_log(&log_arc, at.axis);
    let range_opt = crate::tool_hints::pane_range(st, st.analytic_tune.plot_range_only);
    let win_log = range_opt
        .filter(|(from, _)| *from == crate::tool_hints::RangeFrom::PlotView)
        .map(|(_, (a, b))| (a - offset, b - offset));
    // The plots' filter goes with their range, as in MAGFit and PID Review.
    let use_plot = st.analytic_tune.plot_range_only;
    let filter = if use_plot { st.shared.filter.clone() } else { Default::default() };
    let filter_note = crate::tool_hints::filter_note(st).filter(|_| use_plot);
    let filter_key = filter.key();
    let at = &mut st.analytic_tune;
    let key: CacheKey =
        (log_key, at.axis, at.segment, at.armed_only, win_log.map(|(a, b)| (a.to_bits(), b.to_bits())), filter_key);

    if let Some((jk, rx)) = &at.job {
        match rx.try_recv() {
            Ok(res) => {
                at.shown = Some((jk.clone(), res));
                at.job = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => at.job = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    let up_to_date = at.shown.as_ref().is_some_and(|(k, _)| *k == key);
    let running = at.job.as_ref().is_some_and(|(k, _)| *k == key);
    // At once only for the first job: then one per pause in panning, not one per frame.
    let first = at.shown.is_none() && at.job.is_none();
    if !up_to_date && !running && at.settle.ready(&key, first, ui.ctx()) {
        let (tx, rx) = mpsc::channel();
        let axis = at.axis;
        let seg = at.segment;
        let armed = at.armed_only;
        let jk = key.clone();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let kept = crate::time_filter::of_log(&filter, &log_arc);
            let res = crate::util::guarded("Analytic Tune", || {
                compute_plant(&log_arc, axis, seg, armed, win_log, kept.as_deref())
            });
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        at.job = Some((jk, rx));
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
        let more = m_now.gain_crossings.len().saturating_sub(1) + m_now.phase_crossings.len().saturating_sub(1);
        ui.horizontal(|ui| {
            ui.label(RichText::new(readout).small());
            if more > 0 {
                let s = if more == 1 { "" } else { "s" };
                ui.label(RichText::new(format!("· {more} more crossover{s}")).small().underline())
                    .on_hover_ui(|ui| crossings_table(ui, &m_now));
            }
        });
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

    let armed = if at.armed_only { "armed only" } else { "" };
    let from = range_opt.map_or(crate::tool_hints::RangeFrom::WholeLog, |(from, _)| from);
    crate::tool_hints::range_pill(
        ui,
        from,
        (window.0 + offset, window.1 + offset),
        &clock,
        &[armed, filter_note.as_deref().unwrap_or("")],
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

    // Crossover markers on the open loop, where margins are read: the first solid, later
    // ones dashed, each labeled with its margin.
    let marks = (at.view == LoopView::RateOpen && at.marks).then_some(&m_now);
    let dark = ui.visuals().dark_mode;
    let log_freq = at.log_freq;
    let to_x = move |f: f64| if log_freq { f.max(1e-9).log10() } else { f };
    let from_x = move |x: f64| if log_freq { 10f64.powf(x) } else { x };
    let x_label = if log_freq { "Hz (log)" } else { "Hz" };
    // Each frequency scale has its own plots (and zoom): a view from one is off-screen on the
    // other, so switching fits the curves (or goes back to that scale's own zoom).
    let link_id = egui::Id::unique(("analytic-tune-link", log_freq));
    let avail_h = ui.available_height().max(240.0);
    let mag_h = avail_h * 0.38;
    let ph_h = avail_h * 0.38;
    let coh_h = (avail_h - mag_h - ph_h - 12.0).max(60.0);
    let main_col = series_color(PALETTE[0], dark);
    let orig_col = Color32::from_gray(if dark { 150 } else { 110 });

    Plot::new(("at-mag", log_freq))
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
            if let Some(m) = marks {
                for (k, c) in m.gain_crossings.iter().enumerate() {
                    pu.add(crossing_line(c, k, "PM", "°", to_x));
                }
            }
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

    Plot::new(("at-phase", log_freq))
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
            if let Some(m) = marks {
                for (k, c) in m.phase_crossings.iter().enumerate() {
                    pu.add(crossing_line(c, k, "GM", " dB", to_x));
                }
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

    Plot::new(("at-coh", log_freq))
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

    /// An unstable loop's phase margin is negative (−10°, not +350°); a phase crossover is
    /// found whichever turn the phase was unwrapped onto.
    #[test]
    fn margins_read_the_wrapped_phase() {
        let freq = [1.0, 2.0, 3.0, 4.0];
        let coh = [1.0; 4];
        let closed = [0.0; 4];
        // 0 dB crossed between 1 and 2 Hz, where the phase is −190°.
        let m = compute_margins(&freq, &[6.0, -6.0, -12.0, -18.0], &[-190.0; 4], &closed, &coh, 0.5);
        assert!((m.phase_margin_deg.unwrap() + 10.0).abs() < 1e-9, "{:?}", m.phase_margin_deg);
        // −180° crossed between 2 and 3 Hz at −10 dB, on a phase a turn below (−530° to −550°).
        for turn in [0.0, -360.0, 360.0] {
            let phase = [-160.0 + turn, -170.0 + turn, -190.0 + turn, -200.0 + turn];
            let m = compute_margins(&freq, &[-5.0, -10.0, -10.0, -15.0], &phase, &closed, &coh, 0.5);
            assert!((m.gain_margin_db.unwrap() - 10.0).abs() < 1e-9, "turn {turn}: {:?}", m.gain_margin_db);
            assert!((m.phase_crossover_hz.unwrap() - 2.5).abs() < 1e-9);
        }
        // The ±180° seam of the wrapped phase is not a crossover: +170° to −170° is.
        let m = compute_margins(&freq, &[-5.0; 4], &[-10.0, 170.0, -170.0, -10.0], &closed, &coh, 0.5);
        assert!((m.phase_crossover_hz.unwrap() - 2.5).abs() < 1e-9, "{:?}", m.phase_crossover_hz);
    }

    /// Every crossover is listed, those a few bins apart merged into one span; the readout's
    /// margins stay the first crossover's.
    #[test]
    fn crossovers_are_listed_and_merged() {
        let freq: Vec<f64> = (1..=20).map(f64::from).collect();
        // Gain wobbling about 0 dB over bins 2–5, then crossing up again at bin 15.
        let db = [
            3.0, -1.0, 1.0, -1.0, 1.0, -2.0, -4.0, -6.0, -8.0, -10.0, -8.0, -6.0, -4.0, -2.0, -1.0, 1.0, 2.0, 3.0, 4.0,
            5.0,
        ];
        let phase: Vec<f64> = (0..20).map(|i| -120.0 - 5.0 * i as f64).collect();
        let m = compute_margins(&freq, &db, &phase, &[0.0; 20], &[0.9; 20], 0.5);
        let spans: Vec<(f64, f64)> = m.gain_crossings.iter().map(|c| (c.lo_hz, c.hi_hz)).collect();
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert!((spans[0].0 - 1.75).abs() < 1e-9 && (spans[0].1 - 16.0 / 3.0).abs() < 1e-9, "{spans:?}");
        assert!((spans[1].0 - 15.5).abs() < 1e-9, "{spans:?}");
        let first = &m.gain_crossings[0];
        assert!(first.margin_lo < first.margin_hi);
        assert_eq!(m.gain_crossover_hz, Some(first.lo_hz));
        assert!((m.phase_margin_deg.unwrap() - first.margin_hi).abs() < 1e-9, "the first, the highest phase");
        assert!(m.gain_crossings[1].margin_hi < 0.0, "past −180° by then");
        assert_eq!(m.gain_crossings[1].coherence, 0.9);
    }

    /// A gain that rises through 0 dB before it falls: the readout's crossover is the fall.
    #[test]
    fn the_crossover_is_where_the_gain_falls() {
        let freq: Vec<f64> = (1..=6).map(f64::from).collect();
        let db = [-2.0, 2.0, 4.0, 2.0, -2.0, -4.0];
        let phase = [-100.0, -110.0, -120.0, -130.0, -140.0, -150.0];
        let m = compute_margins(&freq, &db, &phase, &[0.0; 6], &[0.9; 6], 0.5);
        assert_eq!(m.gain_crossover_hz, Some(4.5));
        assert!((m.phase_margin_deg.unwrap() - 45.0).abs() < 1e-9);
        assert_eq!(m.gain_crossings.len(), 1, "merged: {:?}", m.gain_crossings);
        assert!(wrap_180(f64::INFINITY).is_nan() && wrap_180(-180.0) == 180.0 && wrap_180(540.0) == 180.0);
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
        // Its later crossover near 40 Hz, past −180°, is listed rather than made the readout.
        assert!(m.gain_crossings.iter().skip(1).any(|c| c.lo_hz > 30.0 && c.margin_lo < 0.0), "{:?}", m.gain_crossings);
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
