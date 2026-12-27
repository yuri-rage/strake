//! SysID pane: nonparametric frequency-response identification (Welch `H1 = Gxy / Gxx`
//! and coherence `γ² = |Gxy|² / (Gxx · Gyy)`) plus parametric transfer-function fitting
//! (1st order, 1st order + integrator, 2nd order with pure time delay) by Nelder-Mead
//! minimization of a CIFER-style magnitude/phase cost.

use crate::plot_zoom::ShowZoomable;
use crate::state::{AppState, LogKey};
use crate::util::{cluster, series_color, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints};
use logcore::Log;
use std::f64::consts::TAU;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

const SEGMENTS: [usize; 6] = [128, 256, 512, 1024, 2048, 4096];
const MAX_SAMPLES: usize = 200_000;

/// Nonparametric frequency-response estimate (`H1 = Gxy / Gxx`).
#[derive(Clone, Debug)]
pub struct FrfResult {
    pub freq: Vec<f64>,
    pub mag_db: Vec<f64>,
    pub phase_deg: Vec<f64>,
    pub coherence: Vec<f64>,
    pub fs: f64,
    pub segments: usize,
    pub samples: usize,
}

/// Welch `H1` frequency-response estimate with 50%-overlapping Hann-windowed,
/// mean-removed segments.
#[cfg(test)]
pub fn welch_frf(x: &[f64], y: &[f64], fs: f64, seg_len: usize) -> Result<FrfResult, String> {
    welch_frf_runs(&[(x, y)], fs, seg_len)
}

/// [`welch_frf`] over runs of input and output samples without a gap between them: each
/// segment lies within one run, none straddles a gap.
pub fn welch_frf_runs(runs: &[(&[f64], &[f64])], fs: f64, seg_len: usize) -> Result<FrfResult, String> {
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
    let bins = seg_len / 2; // skip DC (k = 0), keep k = 1..=seg_len/2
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
                // Gxy = Y * conj(X)
                gxy_re[k] += ay * ax + by * bx;
                gxy_im[k] += by * ax - ay * bx;
            }
            segments += 1;
            start += hop;
        }
    }

    let df = fs / seg_len as f64;
    let mut freq = Vec::with_capacity(bins);
    let mut mag_db = Vec::with_capacity(bins);
    let mut phase_deg = Vec::with_capacity(bins);
    let mut coherence = Vec::with_capacity(bins);
    for k in 0..bins {
        let f = (k + 1) as f64 * df;
        let xx = gxx[k].max(1e-30);
        let yy = gyy[k].max(1e-30);
        let hr = gxy_re[k] / xx;
        let hi = gxy_im[k] / xx;
        let mag = hr.hypot(hi);
        let coh = ((gxy_re[k] * gxy_re[k] + gxy_im[k] * gxy_im[k]) / (xx * yy)).clamp(0.0, 1.0);
        freq.push(f);
        mag_db.push(20.0 * mag.max(1e-6).log10());
        phase_deg.push(hi.atan2(hr).to_degrees());
        coherence.push(coh);
    }
    let phase_deg = unwrap_from(&phase_deg, phase_anchor(&coherence));

    Ok(FrfResult { freq, mag_db, phase_deg, coherence, fs, segments, samples: n })
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum TfModelKind {
    #[default]
    None,
    FirstOrder,
    FirstOrderIntegrator,
    SecondOrder,
}

impl TfModelKind {
    pub const ALL: [TfModelKind; 4] =
        [TfModelKind::None, TfModelKind::FirstOrder, TfModelKind::FirstOrderIntegrator, TfModelKind::SecondOrder];

    fn label(self) -> &'static str {
        match self {
            TfModelKind::None => "None",
            TfModelKind::FirstOrder => "1st order",
            TfModelKind::FirstOrderIntegrator => "1st order + integrator",
            TfModelKind::SecondOrder => "2nd order",
        }
    }
}

fn c_div(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let den = (b.0 * b.0 + b.1 * b.1).max(1e-30);
    ((a.0 * b.0 + a.1 * b.1) / den, (a.1 * b.0 - a.0 * b.1) / den)
}

fn c_mul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// Evaluate parametric transfer function `H(j·2πf) · exp(-j·2πf·tau)`.
pub fn eval_model(kind: TfModelKind, params: &[f64], freq_hz: f64) -> (f64, f64) {
    let w = TAU * freq_hz;
    match kind {
        TfModelKind::None => (1.0, 0.0),
        TfModelKind::FirstOrder => {
            let (k, a, tau) = (params[0], params[1], params[2]);
            let delay = ((-w * tau).cos(), (-w * tau).sin());
            c_div(c_mul((k, 0.0), delay), (a, w))
        }
        TfModelKind::FirstOrderIntegrator => {
            let (k, a, tau) = (params[0], params[1], params[2]);
            let delay = ((-w * tau).cos(), (-w * tau).sin());
            // jw * (jw + a) = -w^2 + j * a * w
            c_div(c_mul((k, 0.0), delay), (-w * w, a * w))
        }
        TfModelKind::SecondOrder => {
            let (k, wn, zeta, tau) = (params[0], params[1], params[2], params[3]);
            let delay = ((-w * tau).cos(), (-w * tau).sin());
            let num = c_mul((k * wn * wn, 0.0), delay);
            let den = (wn * wn - w * w, 2.0 * zeta * wn * w);
            c_div(num, den)
        }
    }
}

/// CIFER's coherence weighting, `[1.58 (1 − e^(−γ²))]²`: bins the input explains well count
/// more. `coherence` is γ² already.
fn cifer_weight(coherence: f64) -> f64 {
    (1.58 * (1.0 - (-coherence).exp())).powi(2)
}

/// The bin phase is unwrapped from: the first that the input explains well (γ² ≥ 0.5), else
/// the most coherent. Unwrapped from bin 0, noise there could shift every bin by 360°.
fn phase_anchor(coherence: &[f64]) -> usize {
    coherence
        .iter()
        .position(|&c| c >= 0.5)
        .unwrap_or_else(|| coherence.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i))
}

/// Phases (degrees, each within ±180°) made continuous outward from bin `anchor`, which
/// keeps its own value.
fn unwrap_from(wrapped: &[f64], anchor: usize) -> Vec<f64> {
    let mut out = wrapped.to_vec();
    for i in anchor + 1..out.len() {
        out[i] = out[i - 1] + wrap_deg(wrapped[i] - out[i - 1]);
    }
    for i in (0..anchor.min(out.len())).rev() {
        out[i] = out[i + 1] + wrap_deg(wrapped[i] - out[i + 1]);
    }
    out
}

/// Degrees in [−180°, 180°); NaN stays NaN (an infinity becomes NaN).
fn wrap_deg(d: f64) -> f64 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

fn nelder_mead<F: Fn(&[f64]) -> f64>(cost: F, start: &[f64], step: &[f64], max_iter: usize) -> (Vec<f64>, f64) {
    let d = start.len();
    let mut simplex: Vec<(Vec<f64>, f64)> = Vec::with_capacity(d + 1);
    simplex.push((start.to_vec(), cost(start)));
    for i in 0..d {
        let mut p = start.to_vec();
        p[i] += step[i];
        let v = cost(&p);
        simplex.push((p, v));
    }

    for _ in 0..max_iter {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        if (simplex[d].1 - simplex[0].1).abs() < 1e-9 {
            break;
        }
        let mut centroid = vec![0.0; d];
        for (p, _) in &simplex[..d] {
            for j in 0..d {
                centroid[j] += p[j];
            }
        }
        for c in &mut centroid {
            *c /= d as f64;
        }
        let worst = &simplex[d].0;
        let xr: Vec<f64> = (0..d).map(|j| centroid[j] + (centroid[j] - worst[j])).collect();
        let fr = cost(&xr);
        if fr < simplex[0].1 {
            let xe: Vec<f64> = (0..d).map(|j| centroid[j] + 2.0 * (xr[j] - centroid[j])).collect();
            let fe = cost(&xe);
            simplex[d] = if fe < fr { (xe, fe) } else { (xr, fr) };
        } else if fr < simplex[d - 1].1 {
            simplex[d] = (xr, fr);
        } else {
            let xc: Vec<f64> = (0..d).map(|j| centroid[j] + 0.5 * (worst[j] - centroid[j])).collect();
            let fc = cost(&xc);
            if fc < simplex[d].1 {
                simplex[d] = (xc, fc);
            } else {
                let best = simplex[0].0.clone();
                for s in &mut simplex[1..] {
                    for j in 0..d {
                        s.0[j] = best[j] + 0.5 * (s.0[j] - best[j]);
                    }
                    s.1 = cost(&s.0);
                }
            }
        }
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    simplex.into_iter().next().unwrap()
}

/// Parametric transfer-function fit over selected high-coherence frequency bins.
#[derive(Clone, Debug)]
pub struct TfFit {
    #[cfg(test)]
    pub params: Vec<f64>,
    pub cost_j: f64,
    pub equation: String,
    pub mag_db: Vec<f64>,
    pub phase_deg: Vec<f64>,
    pub fit_bins: usize,
}

/// Fit a parametric transfer function to `frf` over `[f_min, f_max]` where `coherence >= coh_min`.
pub fn fit_transfer_function(
    frf: &FrfResult,
    kind: TfModelKind,
    f_min: f64,
    f_max: f64,
    coh_min: f64,
) -> Result<TfFit, String> {
    if kind == TfModelKind::None {
        return Err("No model selected.".into());
    }
    let idxs: Vec<usize> = (0..frf.freq.len())
        .filter(|&i| frf.freq[i] >= f_min && frf.freq[i] <= f_max && frf.coherence[i] >= coh_min)
        .collect();
    if idxs.len() < 5 {
        return Err(format!(
            "Too few high-coherence bins in {f_min:.2}–{f_max:.2} Hz (found {}, need at least 5).",
            idxs.len()
        ));
    }
    let n = idxs.len() as f64;
    let cost = |p: &[f64]| -> f64 {
        let mut penalty = 0.0;
        match kind {
            TfModelKind::None => {}
            TfModelKind::FirstOrder | TfModelKind::FirstOrderIntegrator => {
                if p[1] <= 0.01 {
                    penalty += 1e6 * (0.01 - p[1]).powi(2) + 1e4;
                }
                if p[2] < 0.0 {
                    penalty += 1e6 * p[2].powi(2) + 1e4;
                }
                if p[2] > 1.0 {
                    penalty += 1e6 * (p[2] - 1.0).powi(2) + 1e4;
                }
            }
            TfModelKind::SecondOrder => {
                if p[1] <= 0.05 {
                    penalty += 1e6 * (0.05 - p[1]).powi(2) + 1e4;
                }
                if p[2] <= 0.01 {
                    penalty += 1e6 * (0.01 - p[2]).powi(2) + 1e4;
                }
                if p[3] < 0.0 {
                    penalty += 1e6 * p[3].powi(2) + 1e4;
                }
                if p[3] > 1.0 {
                    penalty += 1e6 * (p[3] - 1.0).powi(2) + 1e4;
                }
            }
        }
        let mut sum = 0.0;
        for &i in &idxs {
            let h = eval_model(kind, p, frf.freq[i]);
            let m_db = 20.0 * h.0.hypot(h.1).max(1e-6).log10();
            let ph = h.1.atan2(h.0).to_degrees();
            let em = frf.mag_db[i] - m_db;
            let ep = wrap_deg(frf.phase_deg[i] - ph);
            let w_gamma = cifer_weight(frf.coherence[i]);
            sum += w_gamma * (em * em + 0.01745 * ep * ep);
        }
        (20.0 / n) * sum + penalty
    };

    let mid_i = idxs[idxs.len() / 2];
    let mid_w = TAU * frf.freq[mid_i];
    let mid_mag = 10f64.powf(frf.mag_db[mid_i] / 20.0);
    let starts: Vec<(Vec<f64>, Vec<f64>)> = match kind {
        TfModelKind::None => unreachable!(),
        TfModelKind::FirstOrder => vec![
            (vec![mid_mag * mid_w, 5.0, 0.01], vec![mid_mag * 2.0 + 1.0, 3.0, 0.01]),
            (vec![mid_mag * mid_w, 15.0, 0.02], vec![mid_mag * 2.0 + 1.0, 5.0, 0.02]),
            (vec![-mid_mag * mid_w, 5.0, 0.01], vec![mid_mag * 2.0 + 1.0, 3.0, 0.01]),
        ],
        TfModelKind::FirstOrderIntegrator => vec![
            (vec![mid_mag * mid_w * mid_w, 5.0, 0.01], vec![mid_mag * mid_w + 1.0, 3.0, 0.01]),
            (vec![mid_mag * mid_w * mid_w, 15.0, 0.02], vec![mid_mag * mid_w + 1.0, 5.0, 0.02]),
            (vec![-mid_mag * mid_w * mid_w, 5.0, 0.01], vec![mid_mag * mid_w + 1.0, 3.0, 0.01]),
        ],
        TfModelKind::SecondOrder => vec![
            (vec![mid_mag, mid_w, 0.7, 0.01], vec![mid_mag * 0.5 + 0.5, mid_w * 0.4 + 1.0, 0.2, 0.01]),
            (vec![mid_mag, mid_w * 0.5, 0.4, 0.02], vec![mid_mag * 0.5 + 0.5, mid_w * 0.4 + 1.0, 0.2, 0.02]),
            (vec![mid_mag, mid_w * 1.5, 1.0, 0.0], vec![mid_mag * 0.5 + 0.5, mid_w * 0.4 + 1.0, 0.2, 0.01]),
            (vec![-mid_mag, mid_w, 0.7, 0.01], vec![mid_mag * 0.5 + 0.5, mid_w * 0.4 + 1.0, 0.2, 0.01]),
        ],
    };

    let (best_p, best_j) =
        starts.into_iter().map(|(s, st)| nelder_mead(cost, &s, &st, 800)).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();

    // Evaluate fitted curve over the full FRF frequency vector.
    let mut mag_db = Vec::with_capacity(frf.freq.len());
    let mut phase_deg = Vec::with_capacity(frf.freq.len());
    for &f in &frf.freq {
        let h = eval_model(kind, &best_p, f);
        mag_db.push(20.0 * h.0.hypot(h.1).max(1e-6).log10());
        phase_deg.push(h.1.atan2(h.0).to_degrees());
    }
    // Unwrapped from the measured phase's anchor, and moved by whole turns to meet it there,
    // so the two curves are drawn together.
    let a = phase_anchor(&frf.coherence);
    let mut phase_deg = unwrap_from(&phase_deg, a);
    if let (Some(&m), Some(&p)) = (frf.phase_deg.get(a), phase_deg.get(a)) {
        let turns = ((m - p) / 360.0).round() * 360.0;
        phase_deg.iter_mut().for_each(|v| *v += turns);
    }

    let equation = match kind {
        TfModelKind::None => String::new(),
        TfModelKind::FirstOrder => format!(
            "H(s) = {:.3} / (s + {:.3}) · e^(-{:.4}s)   (delay {:.1} ms)",
            best_p[0],
            best_p[1],
            best_p[2],
            best_p[2] * 1000.0
        ),
        TfModelKind::FirstOrderIntegrator => format!(
            "H(s) = {:.3} / (s(s + {:.3})) · e^(-{:.4}s)   (delay {:.1} ms)",
            best_p[0],
            best_p[1],
            best_p[2],
            best_p[2] * 1000.0
        ),
        TfModelKind::SecondOrder => format!(
            "H(s) = {:.3}·{:.2}² / (s² + 2·{:.3}·{:.2}·s + {:.2}²) · e^(-{:.4}s)   (delay {:.1} ms)",
            best_p[0],
            best_p[1],
            best_p[2],
            best_p[1],
            best_p[1],
            best_p[3],
            best_p[3] * 1000.0
        ),
    };

    Ok(TfFit {
        #[cfg(test)]
        params: best_p,
        cost_j: best_j,
        equation,
        mag_db,
        phase_deg,
        fit_bins: idxs.len(),
    })
}

fn resolve_signal<'a>(log: &'a Log, expr: &str) -> Option<(&'a [f64], Vec<f64>)> {
    let (msg, field) = expr.trim().split_once('.')?;
    let tbl = log.messages.get(msg).or_else(|| log.messages.values().find(|t| t.base == msg && t.has_num(field)))?;
    let col = tbl.num(field)?;
    Some((&tbl.time, col.into_owned()))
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

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub segment: usize,
    pub log_freq: bool,
    pub armed_only: bool,
    pub plot_range_only: bool,
    pub model: TfModelKind,
    pub f_min: f64,
    pub f_max: f64,
    pub coh_min: f64,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            segment: 1024,
            log_freq: true,
            armed_only: true,
            plot_range_only: false,
            model: TfModelKind::None,
            f_min: 0.5,
            f_max: 20.0,
            coh_min: 0.5,
        }
    }
}

/// What the frequency response depends on: log, signals, segment, armed only, range, filter.
type FrfKey = (LogKey, String, String, usize, bool, Option<(u64, u64)>, crate::time_filter::FilterKey);
/// The frequency response's, and the fit's: model, f_min, f_max, min γ².
type CacheKey = (FrfKey, TfModelKind, u64, u64, u64);

struct SysIdOutput {
    /// Shared with the next result when only the fit changes.
    frf: Arc<FrfResult>,
    fit: Option<Result<TfFit, String>>,
    window: (f64, f64),
}

pub struct SysIdState {
    input: String,
    output: String,
    segment: usize,
    log_freq: bool,
    armed_only: bool,
    plot_range_only: bool,
    model: TfModelKind,
    f_min: f64,
    f_max: f64,
    coh_min: f64,
    shown: Option<(CacheKey, Result<SysIdOutput, String>)>,
    job: Option<(CacheKey, Receiver<Result<SysIdOutput, String>>)>,
    settle: crate::util::Settle<CacheKey>,
}

impl Default for SysIdState {
    fn default() -> Self {
        let p = Prefs::default();
        Self {
            input: "RATE.ROut".into(),
            output: "RATE.R".into(),
            segment: p.segment,
            log_freq: p.log_freq,
            armed_only: p.armed_only,
            plot_range_only: p.plot_range_only,
            model: p.model,
            f_min: p.f_min,
            f_max: p.f_max,
            coh_min: p.coh_min,
            shown: None,
            job: None,
            settle: Default::default(),
        }
    }
}

impl SysIdState {
    pub fn prefs(&self) -> Prefs {
        Prefs {
            segment: self.segment,
            log_freq: self.log_freq,
            armed_only: self.armed_only,
            plot_range_only: self.plot_range_only,
            model: self.model,
            f_min: self.f_min,
            f_max: self.f_max,
            coh_min: self.coh_min,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        if SEGMENTS.contains(&p.segment) {
            self.segment = p.segment;
        }
        self.log_freq = p.log_freq;
        self.armed_only = p.armed_only;
        self.plot_range_only = p.plot_range_only;
        self.model = p.model;
        self.f_min = p.f_min.max(0.01);
        self.f_max = p.f_max.max(self.f_min + 0.1);
        self.coh_min = p.coh_min.clamp(0.0, 0.99);
    }
}

/// The median time between samples in `ts` within `window`.
fn median_step(ts: &[f64], window: (f64, f64)) -> Option<f64> {
    let mut d: Vec<f64> = ts
        .windows(2)
        .filter(|w| w[0] >= window.0 && w[1] <= window.1)
        .map(|w| w[1] - w[0])
        .filter(|d| d.is_finite() && *d > 0.0)
        .collect();
    d.sort_by(f64::total_cmp);
    d.get(d.len() / 2).copied()
}

/// `ts` has a sample within `gap` on each side of `t` (or one at it): no dropout to
/// interpolate across.
fn bridged(ts: &[f64], t: f64, gap: f64) -> bool {
    let i = ts.partition_point(|&x| x < t);
    match (i.checked_sub(1).map(|j| ts[j]), ts.get(i)) {
        (_, Some(&b)) if b == t => true,
        (Some(a), Some(&b)) => b - a <= gap,
        _ => false,
    }
}

/// The input and output resampled onto the input's median step over `window` (cut at
/// [`MAX_SAMPLES`]), as runs without a gap: a time skipped (disarmed, filtered out, no
/// value) or a dropout in either signal ends a run. Also the sample rate and the window
/// analyzed.
#[allow(clippy::type_complexity)]
fn resampled_runs(
    log: &Log,
    input: &str,
    output: &str,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
) -> Result<(Vec<(Vec<f64>, Vec<f64>)>, f64, (f64, f64)), String> {
    let (tx, vx) = resolve_signal(log, input).ok_or_else(|| format!("Input signal '{input}' not found in log."))?;
    let (ty, vy) = resolve_signal(log, output).ok_or_else(|| format!("Output signal '{output}' not found in log."))?;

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

    let dt = median_step(tx, window).ok_or("Not enough input samples in the selected time range.")?;
    // A step over three times the usual one is a dropout, not interpolated across.
    let gap_x = 3.0 * dt;
    let gap_y = 3.0 * median_step(ty, window).ok_or("Not enough output samples in the selected time range.")?;
    let fs = 1.0 / dt;
    let total_n = ((window.1 - window.0) / dt).floor().max(0.0) as usize + 1;
    let n = total_n.min(MAX_SAMPLES);
    // A longer range is cut at MAX_SAMPLES: the range shown is the one analyzed.
    let window = if n < total_n { (window.0, window.0 + (n - 1) as f64 * dt) } else { window };

    let mut runs = Vec::new();
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for i in 0..n {
        let t = window.0 + i as f64 * dt;
        let shown = (!armed_only || armed.is_empty() || armed.iter().any(|&(a, b)| t >= a && t <= b))
            && crate::time_filter::shows(kept, t)
            && bridged(tx, t, gap_x)
            && bridged(ty, t, gap_y);
        let (x, y) = if shown { (interp(tx, &vx, t), interp(ty, &vy, t)) } else { (f64::NAN, f64::NAN) };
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
    Ok((runs, fs, window))
}

/// The frequency response of `output` to `input`, and the window analyzed.
fn compute_frf(
    log: &Log,
    input: &str,
    output: &str,
    seg_len: usize,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
) -> Result<(FrfResult, (f64, f64)), String> {
    let (runs, fs, window) = resampled_runs(log, input, output, armed_only, window_override, kept)?;
    let runs: Vec<(&[f64], &[f64])> = runs.iter().map(|(x, y)| (x.as_slice(), y.as_slice())).collect();
    Ok((welch_frf_runs(&runs, fs, seg_len)?, window))
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(cur) = st.current_log() else {
        ui.label(RichText::new("Open a DataFlash log to run system identification.").weak());
        return;
    };
    if cur.is_live() {
        ui.label(RichText::new(format!("SysID {}", crate::tool_hints::LIVE_NO_DATAFLASH)).weak());
        return;
    }
    let log_arc = Arc::clone(&cur.log);
    let log_key = cur.key();
    let offset = cur.offset();
    let clock = st.clock();
    let has_sidd = log_arc.messages.contains_key("SIDD");
    let help = &mut st.help_request;
    let sid = &mut st.sysid;

    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
        cluster(ui, "Signals", |ui| {
            // Plant: controller output to the rate it gives (SID_AXIS 10–12, mixer chirps);
            // RATE.R is after the gyro filters, SIDD.Gx before them (as WebTools uses it).
            // Closed loop: the rate asked for to the rate flown (SID_AXIS 7–9, rate chirps).
            let mut preset_choices = vec![
                ("Roll plant", "RATE.ROut", "RATE.R"),
                ("Pitch plant", "RATE.POut", "RATE.P"),
                ("Yaw plant", "RATE.YOut", "RATE.Y"),
            ];
            if has_sidd {
                preset_choices.extend([
                    ("Roll plant, raw gyro", "RATE.ROut", "SIDD.Gx"),
                    ("Pitch plant, raw gyro", "RATE.POut", "SIDD.Gy"),
                    ("Yaw plant, raw gyro", "RATE.YOut", "SIDD.Gz"),
                ]);
            }
            preset_choices.extend([
                ("Roll closed loop", "RATE.RDes", "RATE.R"),
                ("Pitch closed loop", "RATE.PDes", "RATE.P"),
                ("Yaw closed loop", "RATE.YDes", "RATE.Y"),
            ]);
            let cur_label = preset_choices
                .iter()
                .find(|(_, i, o)| sid.input == *i && sid.output == *o)
                .map_or("Custom", |(l, _, _)| *l);
            egui::ComboBox::from_id_salt("sysid-preset")
                .selected_text(cur_label)
                .width(150.0)
                .show_ui(ui, |ui| {
                    for (l, inp, out) in preset_choices {
                        if ui.selectable_label(sid.input == inp && sid.output == out, l).clicked() {
                            sid.input = inp.into();
                            sid.output = out.into();
                        }
                    }
                })
                .response
                .on_hover_text(
                    "Common input → output pairs. Plant: RATE.ROut → RATE.R (a mixer chirp, SID_AXIS 10–12). \
                     Closed loop: RATE.RDes → RATE.R (a rate chirp, SID_AXIS 7–9).",
                );
            ui.add(egui::TextEdit::singleline(&mut sid.input).desired_width(92.0))
                .on_hover_text("Input message.field (e.g. RATE.ROut or RATE.RDes)");
            ui.label("→");
            ui.add(egui::TextEdit::singleline(&mut sid.output).desired_width(92.0))
                .on_hover_text("Output message.field (e.g. RATE.R)");
            ui.checkbox(&mut sid.armed_only, "Armed only").on_hover_text("Exclude samples while disarmed");
            ui.checkbox(&mut sid.plot_range_only, "Plot range only")
                .on_hover_text("Analyze only the time range shown in the plots");
        });
        cluster(ui, "Spectrum", |ui| {
            egui::ComboBox::from_id_salt("sysid-seg")
                .selected_text(format!("{}", sid.segment))
                .width(64.0)
                .show_ui(ui, |ui| {
                    for s in SEGMENTS {
                        ui.selectable_value(&mut sid.segment, s, format!("{s}"));
                    }
                })
                .response
                .on_hover_text("FFT segment length in samples (50% overlap, Hann window)");
            ui.checkbox(&mut sid.log_freq, "Log frequency");
        });
        cluster(ui, "Model fit", |ui| {
            egui::ComboBox::from_id_salt("sysid-model")
                .selected_text(sid.model.label())
                .width(128.0)
                .show_ui(ui, |ui| {
                    for m in TfModelKind::ALL {
                        ui.selectable_value(&mut sid.model, m, m.label());
                    }
                })
                .response
                .on_hover_text("Parametric transfer-function model fitted to high-coherence bins");
            if sid.model != TfModelKind::None {
                // Each bound stays on its side of the other.
                let hi = sid.f_max.min(50.0);
                ui.add(egui::DragValue::new(&mut sid.f_min).range(0.01..=hi).speed(0.1).suffix(" Hz"))
                    .on_hover_text("Lower frequency bound for model fit");
                ui.label("–");
                let lo = sid.f_min.max(0.5);
                ui.add(egui::DragValue::new(&mut sid.f_max).range(lo..=200.0).speed(0.5).suffix(" Hz"))
                    .on_hover_text("Upper frequency bound for model fit");
                ui.add(egui::DragValue::new(&mut sid.coh_min).range(0.0..=0.99).speed(0.02).prefix("γ²≥"))
                    .on_hover_text("Minimum coherence required for a frequency bin to enter the fit");
            }
        });
    });

    let range_opt = crate::tool_hints::pane_range(st, st.sysid.plot_range_only);
    let win_log = range_opt
        .filter(|(from, _)| *from == crate::tool_hints::RangeFrom::PlotView)
        .map(|(_, (a, b))| (a - offset, b - offset));
    // The plots' filter goes with their range, as in MAGFit and PID Review.
    let use_plot = st.sysid.plot_range_only;
    let filter = if use_plot { st.shared.filter.clone() } else { Default::default() };
    let filter_note = crate::tool_hints::filter_note(st).filter(|_| use_plot);
    let filter_key = filter.key();
    let sid = &mut st.sysid;
    let frf_key: FrfKey = (
        log_key,
        sid.input.clone(),
        sid.output.clone(),
        sid.segment,
        sid.armed_only,
        win_log.map(|(a, b)| (a.to_bits(), b.to_bits())),
        filter_key,
    );
    let key: CacheKey = (frf_key, sid.model, sid.f_min.to_bits(), sid.f_max.to_bits(), sid.coh_min.to_bits());

    if let Some((jk, rx)) = &sid.job {
        match rx.try_recv() {
            Ok(res) => {
                sid.shown = Some((jk.clone(), res));
                sid.job = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => sid.job = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    let up_to_date = sid.shown.as_ref().is_some_and(|(k, _)| *k == key);
    let running = sid.job.as_ref().is_some_and(|(k, _)| *k == key);
    // At once only for the first job: then one per pause in typing, dragging or panning.
    let first = sid.shown.is_none() && sid.job.is_none();
    if !up_to_date && !running && sid.settle.ready(&key, first, ui.ctx()) {
        let (tx, rx) = mpsc::channel();
        let inp = sid.input.clone();
        let out = sid.output.clone();
        let seg = sid.segment;
        let armed = sid.armed_only;
        let model = sid.model;
        let f_min = sid.f_min;
        let f_max = sid.f_max;
        let coh_min = sid.coh_min;
        // Only the fit changed: the frequency response shown is reused.
        let reuse = match &sid.shown {
            Some((k, Ok(o))) if k.0 == key.0 => Some((o.frf.clone(), o.window)),
            _ => None,
        };
        let jk = key.clone();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let res = crate::util::guarded("SysID", || {
                let (frf, window) = match reuse {
                    Some(r) => r,
                    None => {
                        let kept = crate::time_filter::of_log(&filter, &log_arc);
                        let (frf, window) = compute_frf(&log_arc, &inp, &out, seg, armed, win_log, kept.as_deref())?;
                        (Arc::new(frf), window)
                    }
                };
                let fit =
                    (model != TfModelKind::None).then(|| fit_transfer_function(&frf, model, f_min, f_max, coh_min));
                Ok(SysIdOutput { frf, fit, window })
            });
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        sid.job = Some((jk, rx));
    }

    if sid.job.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Computing frequency response…");
        });
    }

    let Some((_, res)) = &sid.shown else { return };
    let out = match res {
        Ok(o) => o,
        Err(e) => {
            ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
            return;
        }
    };

    let armed = if sid.armed_only { "armed only" } else { "" };
    let from = range_opt.map_or(crate::tool_hints::RangeFrom::WholeLog, |(from, _)| from);
    crate::tool_hints::range_pill(
        ui,
        from,
        (out.window.0 + offset, out.window.1 + offset),
        &clock,
        &[armed, filter_note.as_deref().unwrap_or("")],
    );
    ui.label(
        RichText::new(format!(
            "{} Hz · {} samples · {} segment{}",
            logcore::fmt_sig(out.frf.fs, 4),
            out.frf.samples,
            out.frf.segments,
            if out.frf.segments == 1 { "" } else { "s" }
        ))
        .small()
        .weak(),
    );

    let fit_ok = match &out.fit {
        Some(Ok(f)) => {
            ui.label(
                RichText::new(format!("{}   (J = {:.1}, {} bins)", f.equation, f.cost_j, f.fit_bins))
                    .monospace()
                    .small(),
            );
            Some(f)
        }
        Some(Err(e)) => {
            ui.label(RichText::new(e).small().color(ui.visuals().warn_fg_color));
            None
        }
        None => None,
    };

    let dark = ui.visuals().dark_mode;
    let log_freq = sid.log_freq;
    let to_x = move |f: f64| if log_freq { f.max(1e-9).log10() } else { f };
    let from_x = move |x: f64| if log_freq { 10f64.powf(x) } else { x };
    let x_label = if log_freq { "Hz (log)" } else { "Hz" };
    // Each frequency scale has its own plots (and zoom): a view from one is off-screen on the
    // other, so switching fits the curves (or goes back to that scale's own zoom).
    let link_id = egui::Id::unique(("sysid-link", log_freq));
    let avail_h = ui.available_height().max(240.0);
    let mag_h = avail_h * 0.36;
    let ph_h = avail_h * 0.36;
    let coh_h = (avail_h - mag_h - ph_h - 12.0).max(60.0);
    let meas_col = series_color(PALETTE[0], dark);
    let fit_col = series_color(PALETTE[1], dark);

    Plot::new(("sysid-mag", log_freq))
        .height(mag_h)
        .link_axis(link_id, [true, false])
        .y_axis_label("gain (dB)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .allow_scroll(false)
        .show_zoomable(ui, |pu| {
            let pts: Vec<[f64; 2]> = out.frf.freq.iter().zip(&out.frf.mag_db).map(|(&f, &m)| [to_x(f), m]).collect();
            pu.add(Line::new("Measured H1", PlotPoints::from(pts)).color(meas_col).width(1.6));
            if let Some(f) = fit_ok {
                let pts: Vec<[f64; 2]> = out.frf.freq.iter().zip(&f.mag_db).map(|(&fr, &m)| [to_x(fr), m]).collect();
                pu.add(
                    Line::new("Fitted model", PlotPoints::from(pts))
                        .color(fit_col)
                        .style(LineStyle::dashed_dense())
                        .width(1.6),
                );
            }
        });

    Plot::new(("sysid-phase", log_freq))
        .height(ph_h)
        .link_axis(link_id, [true, false])
        .y_axis_label("phase (°)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .allow_scroll(false)
        .show_zoomable(ui, |pu| {
            for ref_deg in [-45.0, -90.0, -180.0] {
                pu.add(
                    HLine::new(format!("{ref_deg:.0}°"), ref_deg)
                        .color(Color32::from_gray(120))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            let pts: Vec<[f64; 2]> = out.frf.freq.iter().zip(&out.frf.phase_deg).map(|(&f, &p)| [to_x(f), p]).collect();
            pu.add(Line::new("Measured H1", PlotPoints::from(pts)).color(meas_col).width(1.6));
            if let Some(f) = fit_ok {
                let pts: Vec<[f64; 2]> = out.frf.freq.iter().zip(&f.phase_deg).map(|(&fr, &p)| [to_x(fr), p]).collect();
                pu.add(
                    Line::new("Fitted model", PlotPoints::from(pts))
                        .color(fit_col)
                        .style(LineStyle::dashed_dense())
                        .width(1.6),
                );
            }
        });

    Plot::new(("sysid-coh", log_freq))
        .height(coh_h)
        .link_axis(link_id, [true, false])
        .x_axis_label(x_label)
        .y_axis_label("γ²")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .allow_scroll(false)
        .show_zoomable(ui, |pu| {
            pu.add(
                HLine::new("min γ²", sid.coh_min)
                    .color(Color32::from_gray(120))
                    .style(LineStyle::dashed_dense())
                    .width(1.0),
            );
            let pts: Vec<[f64; 2]> = out.frf.freq.iter().zip(&out.frf.coherence).map(|(&f, &c)| [to_x(f), c]).collect();
            pu.add(Line::new("Coherence", PlotPoints::from(pts)).color(meas_col).width(1.4));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sim_first_order(k: f64, a: f64, fs: f64, n: usize) -> (Vec<f64>, Vec<f64>) {
        // Exact discrete response of H(s) = k / (s + a) via bilinear / Tustin transform
        let dt = 1.0 / fs;
        let b0 = k * dt / (2.0 + a * dt);
        let b1 = b0;
        let a1 = (a * dt - 2.0) / (2.0 + a * dt);
        let (mut x, mut y) = (vec![0.0; n], vec![0.0; n]);
        let (f0, f1) = (0.3_f64, 15.0_f64);
        let t_tot = n as f64 / fs;
        for i in 0..n {
            let t = i as f64 / fs;
            let phase = TAU * f0 * t_tot / (f1 / f0).ln() * ((f1 / f0).powf(t / t_tot) - 1.0);
            x[i] = phase.sin();
            if i > 0 {
                y[i] = b0 * x[i] + b1 * x[i - 1] - a1 * y[i - 1];
            }
        }
        (x, y)
    }

    #[test]
    fn wrap_deg_ends_on_an_infinity() {
        assert!(wrap_deg(f64::INFINITY).is_nan() && wrap_deg(f64::NAN).is_nan());
        assert_eq!(wrap_deg(190.0), -170.0);
        assert_eq!(wrap_deg(-540.0), -180.0);
    }

    #[test]
    fn the_cifer_weight_takes_coherence_as_gamma_squared() {
        // Tischler and Remple: W = [1.58 (1 − e^(−γ²))]², about 1 at γ² = 1.
        assert!((cifer_weight(1.0) - 0.9975).abs() < 1e-3, "{}", cifer_weight(1.0));
        assert!((cifer_weight(0.5) - 0.3866).abs() < 1e-3, "{}", cifer_weight(0.5));
    }

    /// A dropout in the output ends a run, and no segment straddles it.
    #[test]
    fn a_dropout_splits_the_runs() {
        use logcore::{Column, FieldMeta, LogFormat, MsgTable};
        let table = |name: &str, field: &str, t: Vec<f64>, v: Vec<f64>| MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: vec![FieldMeta { name: field.into(), ..Default::default() }],
            columns: vec![Column::Num(v)],
            time: t,
        };
        let t: Vec<f64> = (0..2000).map(|i| i as f64 * 0.01).collect();
        let x: Vec<f64> = t.iter().map(|t| (7.0 * t).sin()).collect();
        // The output is missing from 8 s to 12 s.
        let (ty, y): (Vec<f64>, Vec<f64>) =
            t.iter().zip(&x).filter(|(t, _)| **t < 8.0 || **t > 12.0).map(|(t, x)| (*t, 2.0 * x)).unzip();
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.t_min = 0.0;
        log.t_max = 19.99;
        log.messages.insert("IN".into(), table("IN", "X", t.clone(), x));
        log.messages.insert("OUT".into(), table("OUT", "Y", ty, y));
        let (runs, fs, _) = resampled_runs(&log, "IN.X", "OUT.Y", false, None, None).unwrap();
        assert!((fs - 100.0).abs() < 1e-6);
        let lens: Vec<usize> = runs.iter().map(|r| r.0.len()).collect();
        assert_eq!(lens.len(), 2, "{lens:?}");
        assert!(lens.iter().all(|&n| (795..=805).contains(&n)), "{lens:?}");
        // Longer than either run: said so, rather than a segment across the gap.
        let runs: Vec<(&[f64], &[f64])> = runs.iter().map(|(x, y)| (x.as_slice(), y.as_slice())).collect();
        let e = welch_frf_runs(&runs, fs, 1024).unwrap_err();
        assert!(e.contains("No stretch without a gap"), "{e}");
        let frf = welch_frf_runs(&runs, fs, 256).unwrap();
        assert_eq!(frf.segments, 2 * ((800 - 256) / 128 + 1));
    }

    /// Phase is unwrapped from the first coherent bin: noise in the bins below can't move the
    /// rest by a turn.
    #[test]
    fn phase_unwraps_from_a_coherent_bin() {
        // A delay's phase falling 50° a bin, with bin 0 noise (low coherence) at +170°.
        let truth: Vec<f64> = (0..8).map(|i| -10.0 - 50.0 * i as f64).collect();
        let mut wrapped: Vec<f64> = truth.iter().map(|&p| wrap_deg(p)).collect();
        wrapped[0] = 170.0;
        let coherence = [0.1, 0.9, 0.9, 0.9, 0.9, 0.9, 0.9, 0.9];
        let a = phase_anchor(&coherence);
        assert_eq!(a, 1);
        let out = unwrap_from(&wrapped, a);
        assert_eq!(&out[1..], &truth[1..]);
        // From bin 0, the coherent bins would sit a turn away.
        assert_eq!(unwrap_from(&wrapped, 0)[7], truth[7] + 360.0);
    }

    #[test]
    fn welch_frf_and_first_order_fit() {
        let fs = 200.0;
        let (k, a) = (10.0, 5.0);
        let (x, y) = sim_first_order(k, a, fs, 8192);
        let frf = welch_frf(&x, &y, fs, 1024).unwrap();
        let fit = fit_transfer_function(&frf, TfModelKind::FirstOrder, 0.5, 12.0, 0.9).unwrap();
        assert!(fit.cost_j < 10.0, "cost_j too high: {}", fit.cost_j);
        assert!((fit.params[0] - k).abs() < 0.8, "k = {}", fit.params[0]);
        assert!((fit.params[1] - a).abs() < 0.5, "a = {}", fit.params[1]);
        assert!(fit.params[2].abs() < 0.01, "tau = {}", fit.params[2]);
    }

    /// A model's own response, unwrapped, as a fully coherent measurement.
    fn model_frf(kind: TfModelKind, params: &[f64], freq: Vec<f64>) -> FrfResult {
        let h: Vec<(f64, f64)> = freq.iter().map(|&f| eval_model(kind, params, f)).collect();
        let wrapped: Vec<f64> = h.iter().map(|h| h.1.atan2(h.0).to_degrees()).collect();
        FrfResult {
            coherence: vec![1.0; freq.len()],
            mag_db: h.iter().map(|h| 20.0 * h.0.hypot(h.1).log10()).collect(),
            phase_deg: unwrap_from(&wrapped, 0),
            freq,
            fs: 200.0,
            segments: 8,
            samples: 4096,
        }
    }

    /// A plant with a negative gain (output against input) is fitted with its sign, by each
    /// model that can take one.
    #[test]
    fn a_negative_gain_is_fitted() {
        let freq: Vec<f64> = (1..=80).map(|i| i as f64 * 0.25).collect();
        for (kind, params) in [
            (TfModelKind::FirstOrder, vec![-10.0, 5.0, 0.01]),
            (TfModelKind::FirstOrderIntegrator, vec![-400.0, 8.0, 0.01]),
            (TfModelKind::SecondOrder, vec![-2.0, 12.0, 0.5, 0.02]),
        ] {
            let frf = model_frf(kind, &params, freq.clone());
            let fit = fit_transfer_function(&frf, kind, 0.5, 18.0, 0.9).unwrap();
            let rel = (fit.params[0] - params[0]).abs() / params[0].abs();
            assert!(rel < 0.05, "{kind:?}: k = {} (want {})", fit.params[0], params[0]);
        }
    }

    #[test]
    fn second_order_fit_with_delay() {
        let (k, wn, zeta, tau) = (2.0, 12.0, 0.5, 0.02);
        let freq: Vec<f64> = (1..=80).map(|i| i as f64 * 0.25).collect();
        let mut mag_db = Vec::new();
        let mut phase_deg = Vec::new();
        let mut prev = 0.0;
        let mut off = 0.0;
        for (i, &f) in freq.iter().enumerate() {
            let h = eval_model(TfModelKind::SecondOrder, &[k, wn, zeta, tau], f);
            mag_db.push(20.0 * h.0.hypot(h.1).log10());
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
            phase_deg.push(p + off);
        }
        let frf = FrfResult {
            coherence: vec![1.0; freq.len()],
            freq,
            mag_db,
            phase_deg,
            fs: 200.0,
            segments: 8,
            samples: 4096,
        };
        let fit = fit_transfer_function(&frf, TfModelKind::SecondOrder, 0.5, 18.0, 0.9).unwrap();
        assert!(fit.cost_j < 1.0, "cost_j = {}", fit.cost_j);
        assert!((fit.params[0] - k).abs() < 0.05, "k = {}", fit.params[0]);
        assert!((fit.params[1] - wn).abs() < 0.2, "wn = {}", fit.params[1]);
        assert!((fit.params[2] - zeta).abs() < 0.02, "zeta = {}", fit.params[2]);
        assert!((fit.params[3] - tau).abs() < 0.002, "tau = {}", fit.params[3]);
    }
}
