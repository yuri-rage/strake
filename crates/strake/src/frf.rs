//! Frequency-response estimation shared by SysID and Analytic Tune: two log signals
//! resampled onto one time step, in runs without a gap, then Welch `H1 = Gxy / Gxx` and
//! coherence `γ² = |Gxy|² / (Gxx · Gyy)` over 50%-overlapping, Hann-windowed, mean-removed
//! segments that each lie within one run.

use logcore::Log;
use std::f64::consts::TAU;

/// The most samples resampled: a longer range is cut here, and the range shown is the one
/// analyzed.
const MAX_SAMPLES: usize = 200_000;

/// The segments a response needs averaged for its coherence to mean something: γ² of unrelated
/// signals averages one over their number, so with a few it reads high whatever was flown.
pub const MIN_SEGMENTS: usize = 8;

/// The lengths [`Runs::auto_segment`] chooses from, longest first.
const AUTO_SEGMENTS: [usize; 3] = [1024, 512, 256];

/// The coherence (γ²) from which phase is unwrapped: the input explains the output well.
pub const COH_ANCHOR: f64 = 0.5;

/// Nonparametric frequency response (`H1 = Gxy / Gxx`), one bin per frequency above DC.
#[derive(Clone, Debug)]
pub struct Frf {
    pub freq: Vec<f64>,
    pub h_re: Vec<f64>,
    pub h_im: Vec<f64>,
    pub coherence: Vec<f64>,
    pub fs: f64,
    pub segments: usize,
    pub samples: usize,
}

impl Frf {
    /// Gain (dB) and phase (degrees), the phase unwrapped from [`phase_anchor`].
    pub fn db_phase(&self) -> (Vec<f64>, Vec<f64>) {
        let hs: Vec<(f64, f64)> = self.h_re.iter().copied().zip(self.h_im.iter().copied()).collect();
        db_phase(&hs, phase_anchor(&self.coherence))
    }
}

/// Welch `H1` over runs of input and output samples without a gap between them: each
/// segment lies within one run, none straddles a gap.
pub fn welch_h1(runs: &[(&[f64], &[f64])], fs: f64, seg_len: usize) -> Result<Frf, String> {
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
    Ok(Frf { freq, h_re, h_im, coherence, fs, segments, samples: n })
}

pub fn c_mul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

pub fn c_div(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let den = (b.0 * b.0 + b.1 * b.1).max(1e-30);
    ((a.0 * b.0 + a.1 * b.1) / den, (a.1 * b.0 - a.0 * b.1) / den)
}

/// The bin phase is unwrapped from: the first that the input explains well (γ² ≥
/// [`COH_ANCHOR`]), else the most coherent. Unwrapped from bin 0, noise there could shift
/// every bin by 360°.
pub fn phase_anchor(coherence: &[f64]) -> usize {
    coherence
        .iter()
        .position(|&c| c >= COH_ANCHOR)
        .unwrap_or_else(|| coherence.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i))
}

/// Degrees in [−180°, 180°); NaN stays NaN (an infinity becomes NaN).
pub fn wrap_deg(d: f64) -> f64 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

/// Phases (degrees, each within ±180°) made continuous outward from bin `anchor`, which
/// keeps its own value (an anchor past the end is taken as the last bin).
pub fn unwrap_from(wrapped: &[f64], anchor: usize) -> Vec<f64> {
    let mut out = wrapped.to_vec();
    let anchor = anchor.min(out.len().saturating_sub(1));
    for i in anchor + 1..out.len() {
        out[i] = out[i - 1] + wrap_deg(wrapped[i] - out[i - 1]);
    }
    for i in (0..anchor).rev() {
        out[i] = out[i + 1] + wrap_deg(wrapped[i] - out[i + 1]);
    }
    out
}

/// Gain (dB) and phase (degrees) of complex responses, the phase unwrapped outward from bin
/// `anchor`.
pub fn db_phase(hs: &[(f64, f64)], anchor: usize) -> (Vec<f64>, Vec<f64>) {
    let db = hs.iter().map(|h| 20.0 * h.0.hypot(h.1).max(1e-6).log10()).collect();
    let wrapped: Vec<f64> = hs.iter().map(|h| h.1.atan2(h.0).to_degrees()).collect();
    (db, unwrap_from(&wrapped, anchor))
}

/// `ys` at `t`, linear between samples; NaN outside `ts`.
pub fn interp(ts: &[f64], ys: &[f64], t: f64) -> f64 {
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

/// A logged signal: its sample times and values, and a name for messages.
pub struct Signal<'a> {
    pub name: &'a str,
    pub time: &'a [f64],
    pub values: &'a [f64],
}

/// Input and output resampled in runs without a gap, at sample rate `fs`, over `window`.
pub struct Runs {
    pub runs: Vec<(Vec<f64>, Vec<f64>)>,
    pub fs: f64,
    pub window: (f64, f64),
}

impl Runs {
    /// How many half-overlapping segments of `seg_len` samples fit.
    fn segments(&self, seg_len: usize) -> usize {
        let fit = |n: usize| n.checked_sub(seg_len).map_or(0, |rest| rest / (seg_len / 2) + 1);
        self.runs.iter().map(|(x, y)| fit(x.len().min(y.len()))).sum()
    }

    /// The longest segment that fits [`MIN_SEGMENTS`] times, else the shortest there is.
    fn auto_segment(&self) -> usize {
        let enough = AUTO_SEGMENTS.into_iter().find(|&n| self.segments(n) >= MIN_SEGMENTS);
        enough.unwrap_or(AUTO_SEGMENTS[AUTO_SEGMENTS.len() - 1])
    }

    /// [`welch_h1`] over these runs, at the length that suits them if `seg_len` is `None`.
    pub fn welch_h1(&self, seg_len: impl Into<Option<usize>>) -> Result<Frf, String> {
        let seg_len = seg_len.into().unwrap_or_else(|| self.auto_segment());
        let runs: Vec<(&[f64], &[f64])> = self.runs.iter().map(|(x, y)| (x.as_slice(), y.as_slice())).collect();
        welch_h1(&runs, self.fs, seg_len)
    }
}

/// The input and output resampled onto the input's median step over the window (cut at
/// [`MAX_SAMPLES`]), as runs without a gap: a time skipped (disarmed, filtered out, no
/// value) or a dropout in either signal ends a run. The window is `window_override`, else
/// the `SIDD` stretch, else first to last armed, else the whole log.
pub fn resampled_runs(
    log: &Log,
    x: Signal<'_>,
    y: Signal<'_>,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
) -> Result<Runs, String> {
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

    let not_enough = |s: &Signal<'_>| format!("Not enough {} samples in the selected time range.", s.name);
    let dt = median_step(x.time, window).ok_or_else(|| not_enough(&x))?;
    // A step over three times the usual one is a dropout, not interpolated across.
    let gap_x = 3.0 * dt;
    let gap_y = 3.0 * median_step(y.time, window).ok_or_else(|| not_enough(&y))?;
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
            && bridged(x.time, t, gap_x)
            && bridged(y.time, t, gap_y);
        let (xv, yv) =
            if shown { (interp(x.time, x.values, t), interp(y.time, y.values, t)) } else { (f64::NAN, f64::NAN) };
        if xv.is_finite() && yv.is_finite() {
            xs.push(xv);
            ys.push(yv);
        } else if !xs.is_empty() {
            runs.push((std::mem::take(&mut xs), std::mem::take(&mut ys)));
        }
    }
    if !xs.is_empty() {
        runs.push((xs, ys));
    }
    Ok(Runs { runs, fs, window })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_deg_ends_on_an_infinity() {
        assert!(wrap_deg(f64::INFINITY).is_nan() && wrap_deg(f64::NAN).is_nan());
        assert_eq!(wrap_deg(190.0), -170.0);
        assert_eq!(wrap_deg(-540.0), -180.0);
    }

    /// Auto takes the longest segment that fits often enough, counting each run on its own.
    #[test]
    fn auto_segment_fits_often_enough() {
        let of = |lens: &[usize]| Runs {
            runs: lens.iter().map(|&n| (vec![0.0; n], vec![0.0; n])).collect(),
            fs: 50.0,
            window: (0.0, 1.0),
        };
        // Eight half-overlapping segments take 4.5 lengths.
        for (lens, want) in [
            (&[4608][..], 1024),
            (&[4607], 512),
            (&[2304], 512),
            (&[2303], 256),
            (&[1200], 256),
            (&[300], 256),
            (&[], 256),
            (&[2304, 2304], 512),
            (&[2560, 2560], 1024),
        ] {
            assert_eq!(of(lens).auto_segment(), want, "{lens:?}");
        }
        for n in [255, 256, 383, 384, 1200] {
            let runs = of(&[n]);
            assert_eq!(runs.segments(256), runs.welch_h1(256).map_or(0, |f| f.segments), "{n}");
        }
        assert_eq!(of(&[1200]).welch_h1(None).unwrap().segments, 8);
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
        // An anchor past the end is the last bin; no bins, nothing to unwrap.
        assert_eq!(unwrap_from(&wrapped, 99), unwrap_from(&wrapped, 7));
        assert!(unwrap_from(&[], 3).is_empty());
    }
}
