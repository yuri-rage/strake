//! ArduPilot gyro filter simulator: `INS_GYRO_FILTER` low-pass plus the harmonic notch
//! filters ([`NOTCH_PREFIXES`]), including dynamic center-frequency tracking.
//!
//! Mirrors the firmware (ArduPilot `master`, checked Dec 2026):
//! - `libraries/Filter/LowPassFilter2p.cpp` `DigitalBiquadFilter::compute_params`
//! - `libraries/Filter/NotchFilter.cpp` `calculate_A_and_Q`, `init_with_A_and_Q`
//! - `libraries/Filter/HarmonicNotchFilter.cpp` `init`, `update`, `set_center_frequency`
//! - `libraries/AP_Vehicle/AP_Vehicle.cpp` `update_dynamic_notch`, `update_throttle_notch`,
//!   `update_dynamic_notch_at_specified_rate`
//! - `libraries/AP_Motors` `AP_MotorsMulticopter::get_thrust`, `Thrust_Linearization`
//!   (per-motor throttle notches, from the logged motor PWM)
//!
//! and follows the ArduPilot WebTools Filter Review for which log fields feed tracking.
//! Dynamic notches move at most 5% per update (`NOTCH_MAX_SLEW`), stepped at the
//! firmware's update rate ([`HarmonicNotch::timeline`]).
//!
//! Pure math with no GUI dependency.

use logcore::{Log, MsgTable};
use std::f64::consts::{FRAC_PI_4, PI, TAU};

/// Harmonic notch above this fraction of the sample rate is disabled (`HARMONIC_NYQUIST_CUTOFF`).
const HARMONIC_NYQUIST_CUTOFF: f64 = 0.48;
/// Below this fraction of the minimum frequency a notch is disabled (`NOTCHFILTER_ATTENUATION_CUTOFF`).
const ATTENUATION_CUTOFF: f64 = 0.25;
/// Harmonics the firmware supports (`HNF_MAX_HARMONICS`).
pub const MAX_HARMONICS: u32 = 16;
/// A notch's center moves at most this fraction per update (`NOTCH_MAX_SLEW`).
const NOTCH_MAX_SLEW: f64 = 0.05;
/// The parameter prefix of each harmonic notch the firmware can have. Every build has the
/// first two; the others depend on the board (`HAL_INS_NUM_HARMONIC_NOTCH_FILTERS`).
pub const NOTCH_PREFIXES: [&str; 4] = ["INS_HNTCH", "INS_HNTC2", "INS_HNTC3", "INS_HNTC4"];
/// Sources a multi-source notch follows at most (`INS_MAX_NOTCHES`).
const MAX_SOURCES: usize = 12;

/// `INS_HNTCH_OPTS` bits (all listed, so an export keeps bits this tool doesn't use).
#[allow(dead_code)]
pub mod opts {
    pub const DOUBLE: u32 = 1 << 0;
    pub const MULTI_SOURCE: u32 = 1 << 1;
    pub const LOOP_RATE: u32 = 1 << 2;
    pub const ALL_IMUS: u32 = 1 << 3;
    pub const TRIPLE: u32 = 1 << 4;
    pub const LOW_AS_MIN: u32 = 1 << 5;
    pub const QUINTUPLE: u32 = 1 << 6;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum NotchMode {
    Fixed,
    #[default]
    Throttle,
    Rpm,
    Esc,
    DynamicFft,
    Rpm2,
}

impl NotchMode {
    pub const ALL: [NotchMode; 6] =
        [NotchMode::Fixed, NotchMode::Throttle, NotchMode::Rpm, NotchMode::Esc, NotchMode::DynamicFft, NotchMode::Rpm2];

    pub fn from_param(v: f64) -> Self {
        match v.round() as i32 {
            1 => NotchMode::Throttle,
            2 => NotchMode::Rpm,
            3 => NotchMode::Esc,
            4 => NotchMode::DynamicFft,
            5 => NotchMode::Rpm2,
            _ => NotchMode::Fixed,
        }
    }

    pub fn to_param(self) -> u8 {
        match self {
            NotchMode::Fixed => 0,
            NotchMode::Throttle => 1,
            NotchMode::Rpm => 2,
            NotchMode::Esc => 3,
            NotchMode::DynamicFft => 4,
            NotchMode::Rpm2 => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            NotchMode::Fixed => "Fixed",
            NotchMode::Throttle => "Throttle",
            NotchMode::Rpm => "RPM sensor",
            NotchMode::Esc => "ESC telemetry",
            NotchMode::DynamicFft => "In-flight FFT",
            NotchMode::Rpm2 => "RPM sensor 2",
        }
    }
}

/// One harmonic notch filter's parameters (`INS_HNTCH_*`, `INS_HNTC2_*`, …).
#[derive(Clone, Debug, PartialEq)]
pub struct NotchConfig {
    pub enabled: bool,
    pub mode: NotchMode,
    /// `*_FREQ`: base center frequency, Hz.
    pub freq_hz: f64,
    /// `*_BW`: bandwidth of the fundamental, Hz.
    pub bw_hz: f64,
    /// `*_ATT`: attenuation at the center, dB.
    pub att_db: f64,
    /// `*_HMNCS`: bit `k` enables harmonic `k + 1`.
    pub harmonics: u32,
    /// `*_REF`: throttle at `FREQ` for throttle mode, scale for RPM/ESC; 0 means fixed at `FREQ`.
    pub ref_val: f64,
    /// `*_FM_RAT`: lowest frequency as a ratio of `FREQ`.
    pub fm_rat: f64,
    /// `*_OPTS` bitmask, kept whole so bits not shown here survive an export.
    pub opts: u32,
    /// `*_ESCMSK`: ESCs used in ESC mode (0 = all). `None` when the log has no such parameter.
    pub esc_mask: Option<u32>,
}

impl Default for NotchConfig {
    /// Firmware defaults (`HarmonicNotchFilterParams::var_info`, multicopter build).
    fn default() -> Self {
        NotchConfig {
            enabled: false,
            mode: NotchMode::Throttle,
            freq_hz: 80.0,
            bw_hz: 40.0,
            att_db: 40.0,
            harmonics: 3,
            ref_val: 0.0,
            fm_rat: 1.0,
            opts: 0,
            esc_mask: None,
        }
    }
}

/// Test inputs for evaluating dynamic notches from parameters alone (without a log).
#[derive(Clone, Debug, PartialEq)]
pub struct ManualTracking {
    pub throttle: f64,
    pub rpm1: f64,
    pub rpm2: f64,
    pub esc_rpm: f64,
    pub fft_hz: f64,
    pub num_motors: usize,
}

impl Default for ManualTracking {
    fn default() -> Self {
        Self { throttle: 0.5, rpm1: 6000.0, rpm2: 6000.0, esc_rpm: 6000.0, fft_hz: 100.0, num_motors: 4 }
    }
}

impl NotchConfig {
    /// The notch from parameters looked up by full name, using `prefix` (one of
    /// [`NOTCH_PREFIXES`]).
    pub fn from_params(param: &dyn Fn(&str) -> Option<f64>, prefix: &str) -> Self {
        let get = |suffix: &str| param(&format!("{prefix}_{suffix}"));
        let d = Self::default();
        NotchConfig {
            enabled: get("ENABLE").is_some_and(|v| v != 0.0),
            mode: get("MODE").map_or(d.mode, NotchMode::from_param),
            freq_hz: get("FREQ").unwrap_or(d.freq_hz),
            bw_hz: get("BW").unwrap_or(d.bw_hz),
            att_db: get("ATT").unwrap_or(d.att_db),
            harmonics: get("HMNCS").map_or(d.harmonics, |v| v.max(0.0) as u32),
            ref_val: get("REF").unwrap_or(d.ref_val),
            fm_rat: get("FM_RAT").unwrap_or(d.fm_rat),
            opts: get("OPTS").map_or(0, |v| v.max(0.0) as u32),
            esc_mask: get("ESCMSK").map(|v| v.max(0.0) as u32),
        }
    }

    /// Notches per harmonic: 1, or 2/3/5 for double/triple/quintuple (double wins, as in
    /// `num_composite_notches`).
    pub fn composite(&self) -> u8 {
        if self.opts & opts::DOUBLE != 0 {
            2
        } else if self.opts & opts::TRIPLE != 0 {
            3
        } else if self.opts & opts::QUINTUPLE != 0 {
            5
        } else {
            1
        }
    }

    /// Set the composite count (1, 2, 3 or 5), clearing the other composite bits.
    pub fn set_composite(&mut self, n: u8) {
        self.opts &= !(opts::DOUBLE | opts::TRIPLE | opts::QUINTUPLE);
        self.opts |= match n {
            2 => opts::DOUBLE,
            3 => opts::TRIPLE,
            5 => opts::QUINTUPLE,
            _ => 0,
        };
    }

    pub fn has_opt(&self, bit: u32) -> bool {
        self.opts & bit != 0
    }

    /// Whether the center moves in flight: a tracking mode with a nonzero `REF`.
    pub fn is_dynamic(&self) -> bool {
        self.enabled && self.mode != NotchMode::Fixed && self.ref_val != 0.0
    }

    /// Center frequencies for this notch given manual test inputs (no log open).
    pub fn manual_centers(&self, inputs: &ManualTracking) -> Vec<f64> {
        if !self.enabled {
            return Vec::new();
        }
        if !self.is_dynamic() {
            return vec![self.freq_hz];
        }
        match self.mode {
            NotchMode::Fixed => vec![self.freq_hz],
            NotchMode::Throttle => {
                let f = self.freq_hz * (inputs.throttle.max(0.0) / self.ref_val).sqrt();
                if self.has_opt(opts::MULTI_SOURCE) {
                    vec![f; inputs.num_motors.clamp(1, MAX_SOURCES)]
                } else {
                    vec![f]
                }
            }
            NotchMode::Rpm => vec![inputs.rpm1.max(0.0) * self.ref_val / 60.0],
            NotchMode::Rpm2 => vec![inputs.rpm2.max(0.0) * self.ref_val / 60.0],
            NotchMode::Esc => {
                if self.has_opt(opts::MULTI_SOURCE) {
                    // Per-motor ESC tracking uses RPM / 60 directly (unscaled by REF).
                    vec![inputs.esc_rpm.max(0.0) / 60.0; inputs.num_motors.clamp(1, MAX_SOURCES)]
                } else {
                    vec![inputs.esc_rpm.max(0.0) * self.ref_val / 60.0]
                }
            }
            NotchMode::DynamicFft => vec![inputs.fft_hz.max(0.0)],
        }
    }

    /// Format this notch in ArduPilot `.param` format under `prefix`.
    pub fn to_param_lines(&self, prefix: &str) -> String {
        let mut out = format!(
            "{prefix}_ENABLE,{}\n{prefix}_MODE,{}\n{prefix}_FREQ,{}\n{prefix}_BW,{}\n{prefix}_ATT,{}\n\
             {prefix}_HMNCS,{}\n{prefix}_REF,{}\n{prefix}_FM_RAT,{}\n{prefix}_OPTS,{}\n",
            u8::from(self.enabled),
            self.mode.to_param(),
            fmt_param(self.freq_hz),
            fmt_param(self.bw_hz),
            fmt_param(self.att_db),
            self.harmonics,
            fmt_param(self.ref_val),
            fmt_param(self.fm_rat),
            self.opts
        );
        if let Some(m) = self.esc_mask {
            out.push_str(&format!("{prefix}_ESCMSK,{m}\n"));
        }
        out
    }
}

/// A parameter's value for a `.param` file. Parameters are 32-bit floats on the vehicle: this
/// is the shortest text that reads back as the same one (28.3, not 28.299999).
pub(crate) fn fmt_param(v: f64) -> String {
    let v = v as f32;
    // (no "-0")
    if v == 0.0 {
        "0".into()
    } else {
        v.to_string()
    }
}

/// A normalized biquad: `H(z) = (b0 + b1 z⁻¹ + b2 z⁻²) / (1 + a1 z⁻¹ + a2 z⁻²)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

/// `z⁻¹` and `z⁻²` at one frequency, shared by every biquad evaluated there.
#[derive(Clone, Copy, Debug)]
pub struct ZTerms {
    z1: (f64, f64),
    z2: (f64, f64),
}

impl ZTerms {
    pub fn new(freq_hz: f64, sample_rate_hz: f64) -> Self {
        let w = TAU * freq_hz / sample_rate_hz;
        ZTerms { z1: (w.cos(), -w.sin()), z2: ((2.0 * w).cos(), -(2.0 * w).sin()) }
    }
}

impl Biquad {
    /// Complex response `(re, im)` at `z`.
    pub fn response(&self, z: &ZTerms) -> (f64, f64) {
        let nr = self.b0 + self.b1 * z.z1.0 + self.b2 * z.z2.0;
        let ni = self.b1 * z.z1.1 + self.b2 * z.z2.1;
        let dr = 1.0 + self.a1 * z.z1.0 + self.a2 * z.z2.0;
        let di = self.a1 * z.z1.1 + self.a2 * z.z2.1;
        let den = (dr * dr + di * di).max(1e-300);
        ((nr * dr + ni * di) / den, (ni * dr - nr * di) / den)
    }

    /// `|H|²` at `z`.
    pub fn mag_sq(&self, z: &ZTerms) -> f64 {
        let nr = self.b0 + self.b1 * z.z1.0 + self.b2 * z.z2.0;
        let ni = self.b1 * z.z1.1 + self.b2 * z.z2.1;
        let dr = 1.0 + self.a1 * z.z1.0 + self.a2 * z.z2.0;
        let di = self.a1 * z.z1.1 + self.a2 * z.z2.1;
        (nr * nr + ni * ni) / (dr * dr + di * di).max(1e-300)
    }
}

/// Complex response of a cascade.
pub fn cascade_response(biquads: &[Biquad], z: &ZTerms) -> (f64, f64) {
    biquads.iter().fold((1.0, 0.0), |h, b| c_mul(h, b.response(z)))
}

/// `|H|²` of a cascade.
pub fn cascade_mag_sq(biquads: &[Biquad], z: &ZTerms) -> f64 {
    biquads.iter().map(|b| b.mag_sq(z)).product()
}

fn c_mul(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// The 2nd-order Butterworth gyro low-pass (`DigitalBiquadFilter::compute_params`): the
/// cutoff is held under 0.4 × the sample rate; zero or negative means pass-through.
pub fn lpf_biquad(cutoff_hz: f64, sample_rate_hz: f64) -> Option<Biquad> {
    let cutoff = cutoff_hz.min(sample_rate_hz * 0.4);
    if !(cutoff > 0.0 && sample_rate_hz > 0.0) {
        return None;
    }
    let fr = sample_rate_hz / cutoff;
    let ohm = (PI / fr).tan();
    let c = 1.0 + 2.0 * FRAC_PI_4.cos() * ohm + ohm * ohm;
    let b0 = ohm * ohm / c;
    Some(Biquad {
        b0,
        b1: 2.0 * b0,
        b2: b0,
        a1: 2.0 * (ohm * ohm - 1.0) / c,
        a2: (1.0 - 2.0 * FRAC_PI_4.cos() * ohm + ohm * ohm) / c,
    })
}

/// `NotchFilter::calculate_A_and_Q`.
pub fn calc_a_q(center_hz: f64, bandwidth_hz: f64, attenuation_db: f64) -> (f64, f64) {
    let a = 10f64.powf(-attenuation_db / 40.0);
    let q = if center_hz > 0.5 * bandwidth_hz {
        let octaves = (center_hz / (center_hz - bandwidth_hz / 2.0)).log2() * 2.0;
        2f64.powf(octaves).sqrt() / (2f64.powf(octaves) - 1.0)
    } else {
        0.0
    };
    (a, q)
}

/// `NotchFilter::init_with_A_and_Q`, without the slew limit.
///
/// A `BW` of 0 makes Q infinite (`calc_a_q`): the firmware's biquad then has a numerator
/// equal to its denominator, a pass-through with poles on the unit circle; here it is none.
pub fn notch_biquad(center_hz: f64, a: f64, q: f64, sample_rate_hz: f64) -> Option<Biquad> {
    if !(center_hz > 0.0 && center_hz < 0.5 * sample_rate_hz && q > 0.0 && q.is_finite()) {
        return None;
    }
    let omega = TAU * center_hz / sample_rate_hz;
    let alpha = omega.sin() / (2.0 * q);
    let a0_inv = 1.0 / (1.0 + alpha);
    let b1 = -2.0 * omega.cos() * a0_inv;
    Some(Biquad {
        b0: (1.0 + alpha * a * a) * a0_inv,
        b1,
        b2: (1.0 - alpha * a * a) * a0_inv,
        a1: b1,
        a2: (1.0 - alpha) * a0_inv,
    })
}

/// One active notch biquad: its center and attenuation factor `A` (1 = none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveNotch {
    pub center_hz: f64,
    pub a: f64,
    pub harmonic: u32,
}

/// A harmonic notch initialized for a sample rate (`HarmonicNotchFilter::init`).
#[derive(Clone, Debug)]
pub struct HarmonicNotch {
    a: f64,
    q: f64,
    spread: f64,
    min_freq: f64,
    composite: u8,
    harmonics: u32,
    low_as_min: bool,
    fs: f64,
}

impl HarmonicNotch {
    pub fn new(cfg: &NotchConfig, sample_rate_hz: f64) -> Option<Self> {
        if !cfg.enabled || cfg.harmonics == 0 || sample_rate_hz.is_nan() || sample_rate_hz <= 0.0 {
            return None;
        }
        let nyquist_limit = sample_rate_hz * HARMONIC_NYQUIST_CUTOFF;
        let bandwidth_limit = cfg.bw_hz * 0.52;
        // constrain_float(center, bandwidth_limit, nyquist_limit)
        let center = cfg.freq_hz.max(bandwidth_limit).min(nyquist_limit);
        let composite = cfg.composite();
        let (a, q) = calc_a_q(center, cfg.bw_hz / composite as f64, cfg.att_db);
        Some(HarmonicNotch {
            a,
            q,
            // Finite even with no center (FREQ and BW 0): the slots then stay off.
            spread: if center > 0.0 { cfg.bw_hz / (32.0 * center) } else { 0.0 },
            min_freq: cfg.freq_hz * cfg.fm_rat,
            composite,
            harmonics: cfg.harmonics,
            low_as_min: cfg.has_opt(opts::LOW_AS_MIN),
            fs: sample_rate_hz,
        })
    }

    /// The notches running when the tracked centers are `centers` (`HarmonicNotchFilter::update`).
    pub fn active(&self, centers: &[f64]) -> Vec<ActiveNotch> {
        let mut slots = Vec::new();
        self.slots_into(centers, &mut slots);
        slots.into_iter().flatten().collect()
    }

    /// Every notch filter slot, in the firmware's order (harmonic, then source, then the
    /// composite spread), `None` where the slot is disabled.
    fn slots_into(&self, centers: &[f64], out: &mut Vec<Option<ActiveNotch>>) {
        let nyquist_limit = self.fs * HARMONIC_NYQUIST_CUTOFF;
        out.clear();
        for h in 0..MAX_HARMONICS {
            if self.harmonics & (1 << h) == 0 {
                continue;
            }
            let mul = h + 1;
            for &c in centers {
                let c = if c.is_finite() { c.clamp(0.0, nyquist_limit) } else { 0.0 };
                let mut push = |spread_mul: f64| out.push(self.set_center(c, spread_mul, mul));
                if self.composite != 2 {
                    push(1.0);
                }
                if self.composite > 1 {
                    push(1.0 - self.spread);
                    push(1.0 + self.spread);
                }
                if self.composite > 3 {
                    push(1.0 - 2.0 * self.spread);
                    push(1.0 + 2.0 * self.spread);
                }
            }
        }
    }

    /// Step the notch through `tr` at the firmware's update rate, limiting each slot's
    /// move to `NOTCH_MAX_SLEW` per update (`NotchFilter::init_with_A_and_Q`). A slot that
    /// was disabled starts again at its target, as the firmware does.
    pub fn timeline(&self, tr: &Tracking, update_hz: f64) -> NotchTimeline {
        let (Some(&start), Some(&end)) = (tr.t.first(), tr.t.last()) else {
            return NotchTimeline::default();
        };
        if !(end - start).is_finite() {
            return NotchTimeline::default();
        }
        // At most `MAX_STEPS` updates: a corrupt timestamp far out can't stall the worker.
        const MAX_STEPS: f64 = 20e6;
        let dt = (1.0 / update_hz.max(1.0)).max((end - start) / MAX_STEPS);
        let (lower, upper) = (1.0 - NOTCH_MAX_SLEW, 1.0 / (1.0 - NOTCH_MAX_SLEW));
        let mut centers = Vec::new();
        let mut slots = Vec::new();
        tr.centers_into(start, &mut centers);
        self.slots_into(&centers, &mut slots);
        // Keep snapshots to a bounded size however many slots there are.
        let max_snaps = (400_000 / slots.len().max(1)).clamp(200, 8000);
        let snap_dt = ((end - start) / max_snaps as f64).max(dt);
        let mut prev: Vec<Option<f64>> = Vec::new();
        let mut out = NotchTimeline::default();
        let mut next_snap = start;
        let mut t = start;
        loop {
            tr.centers_into(t, &mut centers);
            self.slots_into(&centers, &mut slots);
            if prev.len() != slots.len() {
                prev = vec![None; slots.len()];
            }
            let snap = t >= next_snap || t >= end;
            let mut active = Vec::new();
            for (p, slot) in prev.iter_mut().zip(&slots) {
                match slot {
                    None => *p = None,
                    Some(n) => {
                        let mut n = *n;
                        if let Some(c) = *p {
                            if c > 0.0 {
                                n.center_hz = n.center_hz.clamp(c * lower, c * upper);
                            }
                        }
                        *p = Some(n.center_hz);
                        if snap {
                            active.push(n);
                        }
                    }
                }
            }
            if snap {
                out.t.push(t);
                out.notches.push(active);
                next_snap = t + snap_dt;
            }
            if t >= end {
                break;
            }
            t = (t + dt).min(end);
        }
        out
    }

    /// Biquads for notches from [`HarmonicNotch::active`] or a [`NotchTimeline`].
    pub fn biquads_of(&self, notches: &[ActiveNotch]) -> Vec<Biquad> {
        notches.iter().filter_map(|n| notch_biquad(n.center_hz, n.a, self.q, self.fs)).collect()
    }

    /// The edges of each notch's width (`BW`) as a ratio to its center: from `center / r`
    /// to `center · r`. The inverse of `NotchFilter::calc_center_and_bw` turning `BW` into
    /// Q (the edges are symmetric in log frequency, the lower one at `center − BW / 2`).
    pub fn width_ratio(&self) -> f64 {
        // No width without a Q (`BW` ≥ 2 · center), or with an infinite one (`BW` 0).
        if !(self.q > 0.0 && self.q.is_finite()) {
            return 1.0;
        }
        (1.0 + (1.0 + 4.0 * self.q * self.q).sqrt()) / (2.0 * self.q)
    }

    /// `HarmonicNotchFilter::set_center_frequency`.
    fn set_center(&self, center: f64, spread_mul: f64, harmonic: u32) -> Option<ActiveNotch> {
        let nyquist_limit = self.fs * HARMONIC_NYQUIST_CUTOFF;
        let mut f = center * harmonic as f64;
        if f >= nyquist_limit {
            return None;
        }
        let mut min = self.min_freq;
        let mut a = self.a;
        if self.low_as_min {
            min *= harmonic as f64;
        } else {
            let disable = min * ATTENUATION_CUTOFF;
            if f < disable {
                return None;
            }
            if f < min {
                // linear_interpolate(A, 1.0, f, min, disable): fade the notch out toward `disable`.
                let p = (f - min) / (disable - min);
                a += p * (1.0 - a);
            }
        }
        f = f.max(min) * spread_mul;
        // The checks `notch_biquad` makes, without building the filter.
        (f > 0.0 && f < 0.5 * self.fs && self.q > 0.0).then_some(ActiveNotch { center_hz: f, a, harmonic })
    }

    /// Biquads for the given tracked centers.
    #[cfg(test)]
    pub fn biquads(&self, centers: &[f64]) -> Vec<Biquad> {
        self.biquads_of(&self.active(centers))
    }
}

/// The notches a dynamic harmonic notch ran over time, after slew limiting.
#[derive(Clone, Debug, Default)]
pub struct NotchTimeline {
    t: Vec<f64>,
    notches: Vec<Vec<ActiveNotch>>,
}

impl NotchTimeline {
    /// The notches running at log time `t` (the last snapshot at or before it).
    pub fn at(&self, t: f64) -> &[ActiveNotch] {
        let i = self.t.partition_point(|&x| x <= t).saturating_sub(1);
        self.notches.get(i).map_or(&[], |v| v.as_slice())
    }

    pub fn covers(&self, t: f64) -> bool {
        self.t.first().is_some_and(|&a| t >= a) && self.t.last().is_some_and(|&b| t <= b)
    }
}

/// How often the firmware recomputes dynamic notch centers
/// (`AP_Vehicle::update_dynamic_notch_at_specified_rate`): every loop with OPTS bit 2,
/// else the first loop more than 5 whole milliseconds after the last update.
pub fn notch_update_hz(cfg: &NotchConfig, loop_hz: f64) -> f64 {
    let loop_hz = if loop_hz > 0.0 { loop_hz } else { 400.0 };
    if cfg.has_opt(opts::LOOP_RATE) {
        return loop_hz;
    }
    let period = 1.0 / loop_hz;
    1.0 / ((0.006 / period - 1e-9).ceil().max(1.0) * period)
}

/// The main loop rate (`SCHED_LOOP_RATE`, default 400 Hz).
pub fn loop_rate_hz(log: &Log) -> f64 {
    log.params.get("SCHED_LOOP_RATE").map_or(400.0, |p| p.value).max(1.0)
}

/// The rate controllers' rate where Copter runs them in a thread of their own, faster than
/// the main loop (`FSTRATE_ENABLE`): the gyro rate over `FSTRATE_DIV`, which is held to the
/// gyro rate over the main loop's, rounded to the nearest (`DIV_ROUND_INT` in
/// `Copter::rate_controller_thread`): 3 for 1000 Hz over 400 Hz, so 333 Hz at the slowest. `None` where they run in the main loop. With
/// `FSTRATE_ENABLE` 1 or 2 the vehicle can run slower than this for a time.
pub fn fast_rate_hz(param: &dyn Fn(&str) -> Option<f64>, gyro_hz: Option<f64>) -> Option<f64> {
    if param("FSTRATE_ENABLE").unwrap_or(0.0) <= 0.0 {
        return None;
    }
    let gyro = gyro_hz.or_else(|| param("INS_GYRO_RATE").and_then(gyro_rate_from_param)).filter(|g| *g > 0.0)?;
    let main = param("SCHED_LOOP_RATE").unwrap_or(400.0).max(1.0);
    let slowest = (gyro / main).round().max(1.0);
    Some(gyro / param("FSTRATE_DIV").unwrap_or(1.0).round().clamp(1.0, slowest))
}

/// The firmware's version, major and minor: from `VER`, or the version text (`ArduCopter
/// V4.7.4-beta1 (ee14ff38)`), as a `.tlog` has it.
pub(crate) fn firmware_version(log: &Log) -> Option<(u32, u32)> {
    if let Some(t) = log.table("VER") {
        if let (Some(major), Some(minor)) = (t.num_at("Maj", 0), t.num_at("Min", 0)) {
            return Some((major as u32, minor as u32));
        }
    }
    // (a board's "CubeOrange V2" has no minor version)
    log.firmware.as_deref()?.split_whitespace().find_map(|w| {
        let mut parts = w.strip_prefix('V')?.split('.');
        Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    })
}

/// The last filter a controller can use: the last the firmware has (`FILT8`, or `FILT4` in
/// builds for 1 MB of flash), but the one before it up to 4.7, where `AP_Filters::get_filter`
/// turned the last down and a controller set to it ran without a notch (ArduPilot #35895).
/// Without a log, or its firmware's version, as in the current firmware.
pub fn last_filter(log: Option<&Log>) -> u32 {
    let Some(log) = log else { return 8 };
    let last = (1..=8).rev().find(|n| log.params.contains_key(&format!("FILT{n}_TYPE"))).unwrap_or(8);
    if firmware_version(log).is_some_and(|v| v < (4, 8)) {
        last - 1
    } else {
        last
    }
}

/// A rate controller's notch: on its error (`NEF`) or its target (`NTF`), each the number of
/// a filter (`FILTn_NOTCH_*`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerNotch {
    pub index: u32,
    pub freq_hz: f64,
    pub q: f64,
    pub att_db: f64,
}

impl ControllerNotch {
    /// The notch `selector` (`ATC_RAT_RLL_NEF`) picks, or `None` for none that runs
    /// (`AC_PID::set_notch_sample_rate`, `AP_Filters::get_filter`). `last`: see [`last_filter`].
    pub fn from_params(param: &dyn Fn(&str) -> Option<f64>, selector: &str, last: u32) -> Option<Self> {
        let index = param(selector).filter(|v| (1.0..=last as f64).contains(v))? as u32;
        let get = |n: &str| param(&format!("FILT{index}_{n}"));
        // (a file may hold the notch without its type)
        if get("TYPE").is_some_and(|t| t != 1.0) {
            return None;
        }
        let n = ControllerNotch {
            index,
            freq_hz: get("NOTCH_FREQ").unwrap_or(0.0),
            q: get("NOTCH_Q").unwrap_or(2.0),
            att_db: get("NOTCH_ATT").unwrap_or(40.0),
        };
        (n.freq_hz != 0.0 && n.q != 0.0 && n.att_db != 0.0).then_some(n)
    }

    /// Its biquad at `rate_hz`, as the firmware sets it up
    /// (`AP_NotchFilter_params::setup_notch_filter`): from its bandwidth, `FREQ / Q`, and
    /// passing everything at or above half the rate.
    pub fn biquad(&self, rate_hz: f64) -> Option<Biquad> {
        let (a, q) = calc_a_q(self.freq_hz, self.freq_hz / self.q, self.att_db);
        notch_biquad(self.freq_hz, a, q, rate_hz)
    }

    /// Its response at `freq_hz`, run at `rate_hz`. Returns `(1, 0)` at or above half the
    /// rate so periodic mirroring does not appear when evaluated over a faster frequency axis.
    pub fn response(&self, freq_hz: f64, rate_hz: f64) -> (f64, f64) {
        if !(rate_hz > 0.0 && freq_hz < 0.5 * rate_hz) {
            return (1.0, 0.0);
        }
        self.biquad(rate_hz).map_or((1.0, 0.0), |b| b.response(&ZTerms::new(freq_hz, rate_hz)))
    }

    /// Its `|H|²` at `freq_hz`, run at `rate_hz`. Returns `1.0` at or above half the rate.
    pub fn mag_sq(&self, freq_hz: f64, rate_hz: f64) -> f64 {
        if !(rate_hz > 0.0 && freq_hz < 0.5 * rate_hz) {
            return 1.0;
        }
        self.biquad(rate_hz).map_or(1.0, |b| b.mag_sq(&ZTerms::new(freq_hz, rate_hz)))
    }

    /// A notch to try on a filter not in use yet: the firmware's Q and depth, at a frequency
    /// to drag to where it is wanted.
    pub fn new(index: u32) -> Self {
        ControllerNotch { index, freq_hz: 30.0, q: 2.0, att_db: 40.0 }
    }

    /// The filters no controller uses, in order: of a type that is off, and that no `NEF` or
    /// `NTF` picks. None past [`last_filter`].
    pub fn free_filters(log: &Log) -> Vec<u32> {
        Self::free_filters_in(None, Some(log))
    }

    /// The filters no controller uses across an optional parameter `file` overlaid on `log`:
    /// excludes any filter picked by a `*_NEF` or `*_NTF` key, or with a non-zero `FILTn_TYPE`.
    /// When `log` is `Some`, also requires `FILTn_TYPE` to exist and be `0`.
    pub fn free_filters_in(file: Option<&std::collections::HashMap<String, f64>>, log: Option<&Log>) -> Vec<u32> {
        let get = |k: &str| {
            file.and_then(|f| f.get(k).copied()).or_else(|| log.and_then(|l| l.params.get(k).map(|p| p.value)))
        };
        let picked = |n: u32| {
            let in_file = file.is_some_and(|f| {
                f.keys().any(|k| (k.ends_with("_NEF") || k.ends_with("_NTF")) && get(k) == Some(n as f64))
            });
            let in_log = log.is_some_and(|l| {
                l.params.keys().any(|k| (k.ends_with("_NEF") || k.ends_with("_NTF")) && get(k) == Some(n as f64))
            });
            in_file || in_log
        };
        (1..=last_filter(log))
            .filter(|&n| {
                let ty = get(&format!("FILT{n}_TYPE"));
                let type_ok = if log.is_some() { ty == Some(0.0) } else { !ty.is_some_and(|v| v != 0.0) };
                type_ok && !picked(n)
            })
            .collect()
    }

    pub fn to_param_lines(self) -> String {
        let n = self.index;
        format!(
            "FILT{n}_NOTCH_FREQ,{}\nFILT{n}_NOTCH_Q,{}\nFILT{n}_NOTCH_ATT,{}\n",
            fmt_param(self.freq_hz),
            fmt_param(self.q),
            fmt_param(self.att_db)
        )
    }

    /// Its frequency, Q and attenuation to edit.
    pub fn values_ui(&mut self, ui: &mut egui::Ui) {
        let n = self.index;
        // (a value past these is kept as logged until it is dragged)
        let drag = |v| egui::DragValue::new(v).clamp_existing_to_range(false);
        ui.add(drag(&mut self.freq_hz).range(1.0..=1000.0).speed(0.5).suffix(" Hz"))
            .on_hover_text(format!("FILT{n}_NOTCH_FREQ"));
        ui.add(drag(&mut self.q).range(0.6..=20.0).speed(0.05).prefix("Q ").max_decimals(2))
            .on_hover_text(format!("FILT{n}_NOTCH_Q"));
        ui.add(drag(&mut self.att_db).range(1.0..=80.0).speed(0.5).suffix(" dB"))
            .on_hover_text(format!("FILT{n}_NOTCH_ATT"));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilterConfig {
    /// `INS_GYRO_FILTER` (Hz); 0 disables the low-pass filter.
    pub gyro_lpf_hz: f64,
    /// The harmonic notches, in the order of [`NOTCH_PREFIXES`]: two, or as many as the
    /// parameters show the vehicle to have.
    pub notches: Vec<NotchConfig>,
}

impl Default for FilterConfig {
    fn default() -> Self {
        FilterConfig { gyro_lpf_hz: 20.0, notches: vec![NotchConfig::default(); 2] }
    }
}

/// Built filters for one sample rate: build once, then evaluate at many frequencies/times.
#[derive(Clone)]
pub struct FilterBank {
    pub lpf: Option<Biquad>,
    /// Per notch; `None` for one that is off.
    pub notches: Vec<Option<HarmonicNotch>>,
}

impl FilterBank {
    /// All biquads with each notch running the notches given for it.
    pub fn biquads_of<N: AsRef<[ActiveNotch]>>(&self, running: &[N]) -> Vec<Biquad> {
        let mut out: Vec<Biquad> = self.lpf.into_iter().collect();
        for (n, on) in self.notches.iter().zip(running) {
            out.extend(n.iter().flat_map(|n| n.biquads_of(on.as_ref())));
        }
        out
    }

    /// All biquads with each notch tracking the centers given for it.
    #[cfg(test)]
    pub fn biquads(&self, centers: &[&[f64]]) -> Vec<Biquad> {
        let on: Vec<_> =
            self.notches.iter().zip(centers).map(|(n, c)| n.as_ref().map_or(Vec::new(), |n| n.active(c))).collect();
        self.biquads_of(&on)
    }
}

impl FilterConfig {
    /// Read the filter settings from a log's `INS_*` parameters, with firmware defaults.
    pub fn from_log(log: &Log) -> Self {
        Self::from_params(&|n| log.params.get(n).map(|x| x.value))
    }

    /// The filters from parameters looked up by full name. A third and fourth notch are
    /// there when their `ENABLE` is: a vehicle with them always lists it, on or off.
    pub fn from_params(param: &dyn Fn(&str) -> Option<f64>) -> Self {
        let count = NOTCH_PREFIXES.iter().rposition(|p| param(&format!("{p}_ENABLE")).is_some()).map_or(0, |i| i + 1);
        FilterConfig {
            gyro_lpf_hz: param("INS_GYRO_FILTER").unwrap_or(20.0),
            notches: NOTCH_PREFIXES[..count.max(2)].iter().map(|p| NotchConfig::from_params(param, p)).collect(),
        }
    }

    /// The filters a parameter file sets, with anything it leaves out taken from `fallback`
    /// (the log's parameters). The count is how many of the file's parameters were used.
    pub fn from_param_file(
        file: &std::collections::HashMap<String, f64>,
        fallback: &dyn Fn(&str) -> Option<f64>,
    ) -> (Self, usize) {
        let cfg = Self::from_params(&|n| file.get(n).copied().or_else(|| fallback(n)));
        let of_a_notch = |k: &str| {
            NOTCH_PREFIXES[..cfg.notches.len()]
                .iter()
                .any(|p| k.strip_prefix(p).is_some_and(|rest| rest.starts_with('_')))
        };
        let used = file.keys().filter(|k| *k == "INS_GYRO_FILTER" || of_a_notch(k)).count();
        (cfg, used)
    }

    pub fn bank(&self, sample_rate_hz: f64) -> FilterBank {
        FilterBank {
            lpf: lpf_biquad(self.gyro_lpf_hz, sample_rate_hz),
            notches: self.notches.iter().map(|n| HarmonicNotch::new(n, sample_rate_hz)).collect(),
        }
    }

    /// `(mag_db, unwrapped_phase_deg)` of `biquads` across `freqs`.
    #[cfg(test)]
    pub fn bode(biquads: &[Biquad], freqs: &[f64], sample_rate_hz: f64) -> (Vec<f64>, Vec<f64>) {
        Self::bode_opts(biquads, freqs, sample_rate_hz, true, true)
    }

    /// `(magnitude, phase_deg)` of `biquads` across `freqs`.
    /// When `db` is true, magnitude is `20·log10(|H|)` (clamped at `1e-6`); otherwise linear `|H|`.
    /// When `unwrap_phase` is true, phase is unwrapped continuously; otherwise wrapped in `(-180, 180]`.
    #[cfg(test)]
    pub fn bode_opts(
        biquads: &[Biquad],
        freqs: &[f64],
        sample_rate_hz: f64,
        db: bool,
        unwrap_phase: bool,
    ) -> (Vec<f64>, Vec<f64>) {
        cascade_bode_opts(&[(biquads, sample_rate_hz)], freqs, db, unwrap_phase)
    }

    /// All filter parameters in ArduPilot `.param` format. Every notch is written, so
    /// turning one off here turns it off on the vehicle too.
    pub fn to_param_text(&self) -> String {
        let mut out = format!("INS_GYRO_FILTER,{}\n", fmt_param(self.gyro_lpf_hz));
        for (n, prefix) in self.notches.iter().zip(NOTCH_PREFIXES) {
            out.push_str(&n.to_param_lines(prefix));
        }
        out
    }
}

/// Decode `INS_GYRO_RATE` (0 = 1 kHz, 1 = 2 kHz, 2 = 4 kHz, 3 = 8 kHz) into Hz.
pub fn gyro_rate_from_param(v: f64) -> Option<f64> {
    match v.round() as i32 {
        0 => Some(1000.0),
        1 => Some(2000.0),
        2 => Some(4000.0),
        3 => Some(8000.0),
        _ => None,
    }
}

/// Axis selector for the parameter-based rate-PID frequency response.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum RatePidAxis {
    #[default]
    Roll,
    Pitch,
    Yaw,
}

impl RatePidAxis {
    pub const ALL: [RatePidAxis; 3] = [RatePidAxis::Roll, RatePidAxis::Pitch, RatePidAxis::Yaw];

    pub fn index(self) -> usize {
        match self {
            RatePidAxis::Roll => 0,
            RatePidAxis::Pitch => 1,
            RatePidAxis::Yaw => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RatePidAxis::Roll => "Roll",
            RatePidAxis::Pitch => "Pitch",
            RatePidAxis::Yaw => "Yaw",
        }
    }

    fn prefixes(self) -> &'static [&'static str] {
        match self {
            RatePidAxis::Roll => &["ATC_RAT_RLL_", "Q_A_RAT_RLL_", "RLL_RATE_"],
            RatePidAxis::Pitch => &["ATC_RAT_PIT_", "Q_A_RAT_PIT_", "PTCH_RATE_"],
            RatePidAxis::Yaw => &["ATC_RAT_YAW_", "Q_A_RAT_YAW_", "YAW_RATE_"],
        }
    }
}

/// One axis's rate-PID parameters (gains and 1st-order error / D-term low-pass cutoffs).
#[derive(Clone, Debug, PartialEq)]
pub struct AxisPidConfig {
    pub prefix: String,
    pub p: f64,
    pub i: f64,
    pub d: f64,
    pub flte_hz: f64,
    pub fltd_hz: f64,
    /// The notch on the error (`NEF`).
    pub nef: Option<ControllerNotch>,
}

impl AxisPidConfig {
    /// Copter's defaults (`AC_AttitudeControl_Multi.h`).
    fn default_for(axis: RatePidAxis) -> Self {
        match axis {
            RatePidAxis::Roll => Self {
                prefix: "ATC_RAT_RLL_".into(),
                p: 0.135,
                i: 0.135,
                d: 0.0036,
                flte_hz: 0.0,
                fltd_hz: 20.0,
                nef: None,
            },
            RatePidAxis::Pitch => Self {
                prefix: "ATC_RAT_PIT_".into(),
                p: 0.135,
                i: 0.135,
                d: 0.0036,
                flte_hz: 0.0,
                fltd_hz: 20.0,
                nef: None,
            },
            RatePidAxis::Yaw => {
                Self { prefix: "ATC_RAT_YAW_".into(), p: 0.18, i: 0.018, d: 0.0, flte_hz: 2.5, fltd_hz: 0.0, nef: None }
            }
        }
    }

    pub fn to_param_lines(&self, emit_nef_off: bool) -> String {
        let p = &self.prefix;
        let nef_line = match self.nef {
            Some(n) => format!("{p}NEF,{}\n", n.index),
            None if emit_nef_off => format!("{p}NEF,0\n"),
            None => String::new(),
        };
        format!(
            "{p}P,{}\n{p}I,{}\n{p}D,{}\n{p}FLTE,{}\n{p}FLTD,{}\n{nef_line}",
            fmt_param(self.p),
            fmt_param(self.i),
            fmt_param(self.d),
            fmt_param(self.flte_hz),
            fmt_param(self.fltd_hz),
        )
    }
}

/// Rate-PID parameters for Roll, Pitch, and Yaw plus the rate they run at.
#[derive(Clone, Debug)]
pub struct RatePidConfig {
    /// `SCHED_LOOP_RATE`, or the fast rate thread's rate ([`fast_rate_hz`]).
    pub loop_rate_hz: f64,
    /// The rate is the fast rate thread's: not one to save as `SCHED_LOOP_RATE`.
    pub fast_rate: bool,
    /// The log's firmware has `NEF` parameters (always true without a log).
    pub has_notches: bool,
    /// Free `FILTn` filter index each axis can use when enabling a new `NEF`.
    pub new_nef_filters: [Option<u32>; 3],
    pub axes: [AxisPidConfig; 3],
}

impl PartialEq for RatePidConfig {
    /// Metadata (`has_notches`, `new_nef_filters`) is excluded so loading or comparing
    /// equivalent configs never reports a false `"edited"` state.
    fn eq(&self, other: &Self) -> bool {
        self.loop_rate_hz == other.loop_rate_hz && self.fast_rate == other.fast_rate && self.axes == other.axes
    }
}

impl Default for RatePidConfig {
    fn default() -> Self {
        Self {
            loop_rate_hz: 400.0,
            fast_rate: false,
            has_notches: true,
            new_nef_filters: [Some(1), Some(2), Some(3)],
            axes: [
                AxisPidConfig::default_for(RatePidAxis::Roll),
                AxisPidConfig::default_for(RatePidAxis::Pitch),
                AxisPidConfig::default_for(RatePidAxis::Yaw),
            ],
        }
    }
}

/// Turn one controller notch on or off. Off, it is `kept` for the next time, so it can be
/// compared with and without; on, it is that one, else the log's, else a new one on filter
/// `new`. If another axis or slot already uses that filter index, adopt its current settings.
pub fn switch_notch(
    slot: &mut Option<ControllerNotch>,
    kept: &mut Option<ControllerNotch>,
    logged: Option<ControllerNotch>,
    new: Option<u32>,
    existing: &[Option<ControllerNotch>],
) {
    *slot = match slot.take() {
        Some(n) => {
            *kept = Some(n);
            None
        }
        None => {
            let on = kept.take().or(logged).or(new.map(ControllerNotch::new));
            on.and_then(|n| existing.iter().flatten().find(|e| e.index == n.index).copied().or(Some(n)))
        }
    };
}

impl RatePidConfig {
    pub fn axis(&self, axis: RatePidAxis) -> &AxisPidConfig {
        &self.axes[axis.index()]
    }

    pub fn axis_mut(&mut self, axis: RatePidAxis) -> &mut AxisPidConfig {
        &mut self.axes[axis.index()]
    }

    pub fn from_log(log: &Log) -> Self {
        let mut cfg = Self::from_params(
            &|n| log.params.get(n).map(|x| x.value),
            gyro_filter_rate(log, 0),
            last_filter(Some(log)),
        );
        cfg.has_notches = cfg.axes.iter().any(|a| log.params.contains_key(&format!("{}NEF", a.prefix)));
        let free = ControllerNotch::free_filters(log);
        cfg.new_nef_filters = [0, 1, 2].map(|k| (!free.is_empty()).then(|| free[k % free.len()]));
        cfg
    }

    /// `gyro_hz`: the gyro rate, where known better than by `INS_GYRO_RATE`. `last`: see [`last_filter`].
    pub fn from_params(param: &dyn Fn(&str) -> Option<f64>, gyro_hz: Option<f64>, last: u32) -> Self {
        let fast = fast_rate_hz(param, gyro_hz);
        let loop_rate_hz = fast.unwrap_or_else(|| param("SCHED_LOOP_RATE").unwrap_or(400.0).max(1.0));
        let axes = RatePidAxis::ALL.map(|axis| {
            let def = AxisPidConfig::default_for(axis);
            let prefix = axis
                .prefixes()
                .iter()
                .copied()
                // Any of the axis's parameters names its controller: a file may hold some.
                .find(|p| ["P", "I", "D", "FLTE", "FLTD", "NEF"].iter().any(|s| param(&format!("{p}{s}")).is_some()))
                .unwrap_or(&def.prefix)
                .to_string();
            AxisPidConfig {
                p: param(&format!("{prefix}P")).unwrap_or(def.p),
                i: param(&format!("{prefix}I")).unwrap_or(def.i),
                d: param(&format!("{prefix}D")).unwrap_or(def.d),
                flte_hz: param(&format!("{prefix}FLTE")).unwrap_or(def.flte_hz),
                fltd_hz: param(&format!("{prefix}FLTD")).unwrap_or(def.fltd_hz),
                nef: ControllerNotch::from_params(param, &format!("{prefix}NEF"), last),
                prefix,
            }
        });
        let free: Vec<u32> =
            (1..=last).filter(|&n| !axes.iter().any(|a| a.nef.is_some_and(|m| m.index == n))).collect();
        let new_nef_filters = [0, 1, 2].map(|k| (!free.is_empty()).then(|| free[k % free.len()]));
        Self { loop_rate_hz, fast_rate: fast.is_some(), has_notches: true, new_nef_filters, axes }
    }

    pub fn from_param_file(
        file: &std::collections::HashMap<String, f64>,
        fallback: &dyn Fn(&str) -> Option<f64>,
        gyro_hz: Option<f64>,
        last: u32,
    ) -> (Self, usize) {
        // (a rate the file sets comes before the one the log measured)
        let gyro_hz = gyro_hz.filter(|_| !file.contains_key("INS_GYRO_RATE"));
        let cfg = Self::from_params(&|n| file.get(n).copied().or_else(|| fallback(n)), gyro_hz, last);
        let used = file
            .keys()
            .filter(|k| {
                matches!(k.as_str(), "SCHED_LOOP_RATE" | "FSTRATE_ENABLE" | "FSTRATE_DIV")
                    || cfg.axes.iter().any(|a| {
                        k.strip_prefix(&a.prefix)
                            .is_some_and(|rest| matches!(rest, "P" | "I" | "D" | "FLTE" | "FLTD" | "NEF"))
                            || a.nef.is_some_and(|n| {
                                k.starts_with(&format!("FILT{}_NOTCH_", n.index))
                                    || **k == format!("FILT{}_TYPE", n.index)
                            })
                    })
            })
            .count();
        (cfg, used)
    }

    /// Parse a `.param` file overlaid on an optional `log`, returning `(config, pid_used, nef_used)`.
    /// Updates `has_notches` and `new_nef_filters` from the merged `file + log` parameters so
    /// `NTF` target notches and non-zero `FILTn_TYPE` filters are never overwritten.
    pub fn from_param_file_with_log(
        file: &std::collections::HashMap<String, f64>,
        log: Option<&Log>,
        gyro_hz: Option<f64>,
    ) -> (Self, usize, usize) {
        let fallback = |n: &str| log.and_then(|l| l.params.get(n).map(|x| x.value));
        let (mut cfg, pid_used) = Self::from_param_file(file, &fallback, gyro_hz, last_filter(log));
        cfg.has_notches = match log {
            Some(l) => cfg.axes.iter().any(|a| {
                let k = format!("{}NEF", a.prefix);
                file.contains_key(&k) || l.params.contains_key(&k)
            }),
            None => true,
        };
        let free: Vec<u32> = ControllerNotch::free_filters_in(Some(file), log)
            .into_iter()
            .filter(|&n| !cfg.axes.iter().any(|a| a.nef.is_some_and(|m| m.index == n)))
            .collect();
        cfg.new_nef_filters = [0, 1, 2].map(|k| (!free.is_empty()).then(|| free[k % free.len()]));
        let nef_used = file
            .keys()
            .filter(|k| {
                matches!(k.as_str(), "SCHED_LOOP_RATE" | "FSTRATE_ENABLE" | "FSTRATE_DIV")
                    || cfg.axes.iter().any(|a| {
                        **k == format!("{}NEF", a.prefix)
                            || a.nef.is_some_and(|n| {
                                k.starts_with(&format!("FILT{}_NOTCH_", n.index))
                                    || **k == format!("FILT{}_TYPE", n.index)
                            })
                    })
            })
            .count();
        (cfg, pid_used, nef_used)
    }

    pub fn to_param_text(&self) -> String {
        let mut out = String::new();
        if !self.fast_rate {
            out = format!("SCHED_LOOP_RATE,{}\n", fmt_param(self.loop_rate_hz));
        }
        for a in &self.axes {
            out.push_str(&a.to_param_lines(self.has_notches));
        }
        // (axes can share a filter: saved once)
        for (i, a) in self.axes.iter().enumerate() {
            if let Some(n) = a.nef.filter(|n| !self.axes[..i].iter().any(|b| b.nef.is_some_and(|m| m.index == n.index)))
            {
                out.push_str(&format!("FILT{}_TYPE,1\n", n.index));
                out.push_str(&n.to_param_lines());
            }
        }
        out
    }

    /// Only the `NEF` error-notch parameters (`FILTn_TYPE,1`, `FILTn_NOTCH_*`, `{prefix}NEF,{n}`),
    /// emitting `{prefix}NEF,0` when `has_notches` is true and an axis's `NEF` is off.
    pub fn nef_param_text(&self) -> String {
        let mut out = String::new();
        for (i, a) in self.axes.iter().enumerate() {
            if let Some(n) = a.nef.filter(|n| !self.axes[..i].iter().any(|b| b.nef.is_some_and(|m| m.index == n.index)))
            {
                out.push_str(&format!("FILT{}_TYPE,1\n", n.index));
                out.push_str(&n.to_param_lines());
            }
        }
        for a in &self.axes {
            if let Some(n) = a.nef {
                out.push_str(&format!("{}NEF,{}\n", a.prefix, n.index));
            } else if self.has_notches {
                out.push_str(&format!("{}NEF,0\n", a.prefix));
            }
        }
        out
    }

    /// Give the other axes that use `axis`'s error notch its settings: they are one filter.
    pub fn share_notch(&mut self, axis: RatePidAxis) {
        let Some(n) = self.axis(axis).nef else { return };
        for a in &mut self.axes {
            if a.nef.is_some_and(|m| m.index == n.index) {
                a.nef = Some(n);
            }
        }
    }
}

/// Frequency response of a rate-PID controller (and optional cascaded gyro filters).
pub struct PidBode {
    pub total: (Vec<f64>, Vec<f64>),
    pub p: (Vec<f64>, Vec<f64>),
    pub i: (Vec<f64>, Vec<f64>),
    pub d: (Vec<f64>, Vec<f64>),
    pub gyro: Option<(Vec<f64>, Vec<f64>)>,
}

fn c_div(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let den = (b.0 * b.0 + b.1 * b.1).max(1e-30);
    ((a.0 * b.0 + a.1 * b.1) / den, (a.1 * b.0 - a.0 * b.1) / den)
}

fn c_scale(a: (f64, f64), s: f64) -> (f64, f64) {
    (a.0 * s, a.1 * s)
}

/// Complex response of multiple biquad stages, each running at its own sample rate.
/// Stages are skipped (unity response) at or above half their sample rate.
pub fn cascade_stages_response(stages: &[(&[Biquad], f64)], freq_hz: f64) -> (f64, f64) {
    let mut h = (1.0, 0.0);
    for &(bqs, rate_hz) in stages {
        if !bqs.is_empty() && rate_hz > 0.0 && freq_hz < 0.5 * rate_hz {
            h = c_mul(h, cascade_response(bqs, &ZTerms::new(freq_hz, rate_hz)));
        }
    }
    h
}

/// `(magnitude, phase_deg)` of multiple biquad stages across `freqs`, each at its own sample rate.
pub fn cascade_bode_opts(
    stages: &[(&[Biquad], f64)],
    freqs: &[f64],
    db: bool,
    unwrap_phase: bool,
) -> (Vec<f64>, Vec<f64>) {
    let hs: Vec<(f64, f64)> = freqs.iter().map(|&f| cascade_stages_response(stages, f)).collect();
    complex_to_mag_phase(&hs, db, unwrap_phase)
}

fn complex_to_mag_phase(hs: &[(f64, f64)], db: bool, unwrap_phase: bool) -> (Vec<f64>, Vec<f64>) {
    let mut mag = Vec::with_capacity(hs.len());
    let mut phase = Vec::with_capacity(hs.len());
    let mut prev_raw = 0.0f64;
    let mut offset = 0.0f64;
    for (i, &h) in hs.iter().enumerate() {
        let m = h.0.hypot(h.1);
        mag.push(if db { 20.0 * m.max(1e-6).log10() } else { m });
        let p = h.1.atan2(h.0).to_degrees();
        if unwrap_phase {
            if i > 0 {
                let d = p - prev_raw;
                if d > 180.0 {
                    offset -= 360.0;
                } else if d < -180.0 {
                    offset += 360.0;
                }
            }
            prev_raw = p;
            phase.push(p + offset);
        } else {
            phase.push(p);
        }
    }
    (mag, phase)
}

/// 1st-order low-pass filter response `H(z) = alpha / (1 - (1 - alpha) z⁻¹)`, matching
/// ArduPilot WebTools `FilterTool/filters.js` `LPF_1P`.
fn lpf_1p_response(freq_hz: f64, sample_rate_hz: f64, cutoff_hz: f64) -> (f64, f64) {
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

/// Rate-PID frequency response matching ArduPilot WebTools `FilterTool/filters.js` `PID`.
/// Frequencies should be strictly greater than 0 Hz to avoid the integrator pole at `z = 1`.
pub fn pid_bode(
    pid: &AxisPidConfig,
    loop_rate_hz: f64,
    gyro: Option<(&[Biquad], f64)>,
    freqs: &[f64],
    db: bool,
    unwrap_phase: bool,
) -> PidBode {
    let rate = loop_rate_hz.max(1.0);
    let ki = pid.i / rate;
    let kd = pid.d * rate;
    let mut tot_h = Vec::with_capacity(freqs.len());
    let mut p_h = Vec::with_capacity(freqs.len());
    let mut i_h = Vec::with_capacity(freqs.len());
    let mut d_h = Vec::with_capacity(freqs.len());
    let mut g_h = gyro.map(|_| Vec::with_capacity(freqs.len()));
    for &f in freqs {
        let w = TAU * f / rate;
        let z = (w.cos(), w.sin());
        let z1 = (w.cos(), -w.sin());
        // The error passes its notch, then its low-pass (`AC_PID::update_all`).
        let nef = pid.nef.map_or((1.0, 0.0), |n| n.response(f, rate));
        let e_trans = c_mul(nef, lpf_1p_response(f, rate, pid.flte_hz));
        let d_trans = c_mul(e_trans, lpf_1p_response(f, rate, pid.fltd_hz));
        let ph = c_scale(e_trans, pid.p);
        let ih = c_scale(c_mul(c_div(z, (z.0 - 1.0, z.1)), e_trans), ki);
        let dh = c_scale(c_mul((1.0 - z1.0, -z1.1), d_trans), kd);
        let pid_sum = (ph.0 + ih.0 + dh.0, ph.1 + ih.1 + dh.1);
        let total = if let Some((bq, gyro_fs)) = gyro {
            let gh = cascade_response(bq, &ZTerms::new(f, gyro_fs));
            if let Some(v) = &mut g_h {
                v.push(gh);
            }
            c_mul(pid_sum, gh)
        } else {
            pid_sum
        };
        tot_h.push(total);
        p_h.push(ph);
        i_h.push(ih);
        d_h.push(dh);
    }
    PidBode {
        total: complex_to_mag_phase(&tot_h, db, unwrap_phase),
        p: complex_to_mag_phase(&p_h, db, unwrap_phase),
        i: complex_to_mag_phase(&i_h, db, unwrap_phase),
        d: complex_to_mag_phase(&d_h, db, unwrap_phase),
        gyro: g_h.map(|v| complex_to_mag_phase(&v, db, unwrap_phase)),
    }
}

/// The rate the gyro filters run at for IMU `imu` (0-based): the mean logged `IMU.GHz`,
/// else `INS_GYRO_RATE` (1, 2, 4 or 8 kHz), else `None`.
pub fn gyro_filter_rate(log: &Log, imu: usize) -> Option<f64> {
    let imu_t = log
        .messages
        .values()
        .find(|t| t.base == "IMU" && t.instance.unwrap_or(0).max(0) as usize == imu)
        .or_else(|| log.messages.get("IMU"));
    if let Some(ghz) = imu_t.and_then(|t| t.num("GHz")) {
        let (s, n) = ghz.iter().filter(|v| v.is_finite() && **v > 0.0).fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
        if n > 0 {
            return Some(s / n as f64);
        }
    }
    log.params.get("INS_GYRO_RATE").and_then(|p| gyro_rate_from_param(p.value))
}

/// Where a dynamic notch's center comes from over time.
#[derive(Clone, Debug)]
pub struct Tracking {
    /// The log field(s) followed, e.g. `"ESC[0..3].RPM avg × REF"`.
    pub label: String,
    /// Shortcomings of the simulation for this setup, shown to the user.
    pub note: Option<String>,
    /// Sample times (log time), increasing.
    pub t: Vec<f64>,
    /// Center frequencies, one series per source, each the length of `t` (`NaN` = no value).
    pub sources: Vec<Vec<f64>>,
}

impl Tracking {
    /// Center frequencies at log time `t`, interpolated linearly as the WebTools do.
    pub fn centers_at(&self, t: f64) -> Vec<f64> {
        let mut out = Vec::new();
        self.centers_into(t, &mut out);
        out
    }

    fn centers_into(&self, t: f64, out: &mut Vec<f64>) {
        out.clear();
        if self.t.is_empty() {
            return;
        }
        let i = self.t.partition_point(|&x| x < t);
        out.extend(self.sources.iter().map(|s| {
            if i == 0 {
                s[0]
            } else if i >= self.t.len() {
                s[self.t.len() - 1]
            } else {
                let (t0, t1) = (self.t[i - 1], self.t[i]);
                let f = ((t - t0) / (t1 - t0).max(1e-12)).clamp(0.0, 1.0);
                s[i - 1] + f * (s[i] - s[i - 1])
            }
        }));
    }
}

/// The notch targets the vehicle logged for harmonic notch `index` (from 0): `FTNS.NF`
/// for one source, or `FTN.NF1..NFn` per source (`write_notch_log_messages`). These are
/// fundamentals, before slew limiting and the low-frequency fade, as [`tracking`] gives
/// them, so the two can be compared directly.
pub fn logged_notch(log: &Log, index: usize, t0: f64, t1: f64) -> Option<Tracking> {
    let find =
        |base: &str| log.messages.values().find(|t| t.base == base && t.instance.unwrap_or(0).max(0) as usize == index);
    let clean = |v: Vec<f64>| v.into_iter().map(|f| if f > 0.0 { f } else { f64::NAN }).collect::<Vec<_>>();
    if let Some(t) = find("FTNS") {
        let (time, f) = window(t, "NF", t0, t1)?;
        return Some(Tracking { label: "FTNS.NF".into(), note: None, t: time, sources: vec![clean(f)] });
    }
    let t = find("FTN")?;
    let count = t.num("NDn")?.iter().fold(0.0f64, |a, &b| a.max(b)) as usize;
    let mut sources = Vec::new();
    let mut time = Vec::new();
    for k in 1..=count.min(MAX_SOURCES) {
        let (tt, f) = window(t, &format!("NF{k}"), t0, t1)?;
        time = tt;
        sources.push(clean(f));
    }
    (!sources.is_empty()).then(|| Tracking {
        label: format!("FTN.NF1–NF{}", sources.len()),
        note: None,
        t: time,
        sources,
    })
}

/// The centers a notch follows over `[t0, t1]` (log time), or `None` for a notch that
/// stays at `FREQ` (fixed mode, `REF` = 0, or disabled). `Err` names missing log data.
pub fn tracking(log: &Log, notch: &NotchConfig, t0: f64, t1: f64) -> Result<Option<Tracking>, String> {
    if !notch.is_dynamic() {
        return Ok(None);
    }
    let r = notch.ref_val;
    let multi = notch.has_opt(opts::MULTI_SOURCE);
    let base = notch.freq_hz;
    match notch.mode {
        NotchMode::Fixed => Ok(None),
        NotchMode::Throttle => {
            // As the WebTools: RATE.AOut, else Copter's CTUN.ThO. Some firmware logs RATE.AOut
            // as 0 throughout (as MAGFit finds): then CTUN.ThO, if the log has it.
            let varies = |tbl: &str, col: &str| {
                log.messages
                    .get(tbl)
                    .and_then(|t| window(t, col, t0, t1))
                    .is_some_and(|(_, v)| v.iter().any(|x| x.is_finite() && *x != 0.0))
            };
            let has_ctun = log.messages.get("CTUN").and_then(|t| t.num("ThO")).is_some();
            let has_aout = log.messages.get("RATE").and_then(|t| t.num("AOut")).is_some();
            let (tbl, col) =
                if has_aout && (varies("RATE", "AOut") || !has_ctun) { ("RATE", "AOut") } else { ("CTUN", "ThO") };
            let thr_freq = |thr: f64| base * (thr.max(0.0) / r).sqrt();
            let mut note = None;
            if multi {
                // One notch per motor, from each motor's thrust (`get_thrust`).
                match motor_thrusts(log, t0, t1) {
                    Ok(m) => {
                        let sources = m.thrust.iter().map(|s| s.iter().map(|&x| thr_freq(x)).collect()).collect();
                        return Ok(Some(Tracking { label: m.label, note: m.note, t: m.time, sources }));
                    }
                    Err(e) => note = Some(format!("Per-motor notches need {e}; using the average throttle")),
                }
            }
            let t = log.messages.get(tbl).ok_or("throttle tracking needs RATE.AOut or CTUN.ThO in the log")?;
            let (time, vals) = window(t, col, t0, t1).ok_or("throttle tracking: no throttle samples in range")?;
            let f = vals.iter().map(|&thr| thr_freq(thr)).collect();
            Ok(Some(Tracking { label: format!("{tbl}.{col}"), note, t: time, sources: vec![f] }))
        }
        NotchMode::Rpm | NotchMode::Rpm2 => {
            let inst = if notch.mode == NotchMode::Rpm { 0 } else { 1 };
            // Newer logs: one RPM instance per sensor with RPM and H (health) fields.
            let per_inst = log.messages.values().find(|t| t.base == "RPM" && t.instance == Some(inst as _));
            let (label, time, rpm) = if let Some(t) = per_inst.filter(|t| t.has_num("RPM")) {
                let (time, mut rpm) = window(t, "RPM", t0, t1).ok_or("RPM tracking: no RPM samples in range")?;
                if let Some((_, h)) = window(t, "H", t0, t1) {
                    rpm.iter_mut().zip(h).filter(|(_, h)| *h == 0.0).for_each(|(v, _)| *v = -1.0);
                }
                (format!("{}.RPM", t.name), time, rpm)
            } else {
                let col = if inst == 0 { "rpm1" } else { "rpm2" };
                let t = log.messages.get("RPM").ok_or("RPM tracking needs RPM messages in the log")?;
                let (time, rpm) = window(t, col, t0, t1).ok_or("RPM tracking: no RPM samples in range")?;
                (format!("RPM.{col}"), time, rpm)
            };
            // An unhealthy sensor updates the notch with 0 Hz.
            let f = rpm.iter().map(|&v| if v > 0.0 { v * r / 60.0 } else { 0.0 }).collect();
            Ok(Some(Tracking { label, note: None, t: time, sources: vec![f] }))
        }
        NotchMode::Esc => {
            let mask = notch.esc_mask.unwrap_or(0);
            let mut escs: Vec<&MsgTable> = log
                .messages
                .values()
                .filter(|t| t.base == "ESC" && t.has_num("RPM"))
                .filter(|t| {
                    let i = t.instance.unwrap_or(0).max(0) as u32;
                    mask == 0 || (i < 32 && mask & (1 << i) != 0)
                })
                .collect();
            escs.sort_by_key(|t| t.instance.unwrap_or(0));
            if escs.is_empty() {
                return Err("ESC tracking needs ESC telemetry (ESC.RPM) in the log".into());
            }
            let (time, mut per) =
                resample_common(&escs, "RPM", t0, t1).ok_or("ESC tracking: no ESC samples in range")?;
            per.iter_mut().for_each(|s| s.iter_mut().for_each(|v| *v /= 60.0));
            let names = format!(
                "ESC[{}]",
                escs.iter().map(|t| t.instance.unwrap_or(0).to_string()).collect::<Vec<_>>().join(",")
            );
            if multi {
                // One notch per motor, at its own frequency (not scaled by REF).
                Ok(Some(Tracking { label: format!("{names}.RPM, per motor"), note: None, t: time, sources: per }))
            } else {
                let avg = (0..time.len())
                    .map(|i| {
                        let (s, n) = per
                            .iter()
                            .map(|s| s[i])
                            .filter(|v| v.is_finite())
                            .fold((0.0, 0), |a, v| (a.0 + v, a.1 + 1));
                        if n > 0 {
                            s / n as f64 * r
                        } else {
                            0.0
                        }
                    })
                    .collect();
                Ok(Some(Tracking { label: format!("{names}.RPM avg × REF"), note: None, t: time, sources: vec![avg] }))
            }
        }
        NotchMode::DynamicFft => {
            if multi {
                // Up to three noise peaks, each the energy-weighted mean of the X and Y peaks.
                let peaks: Vec<&MsgTable> =
                    log.messages.values().filter(|t| t.base == "FTN2" && t.has_num("PkX")).collect();
                if !peaks.is_empty() {
                    let mut srcs = Vec::new();
                    let mut time_out = None;
                    for p in &peaks {
                        let Some((time, px)) = window(p, "PkX", t0, t1) else { continue };
                        let py = window(p, "PkY", t0, t1).map(|w| w.1).unwrap_or_else(|| px.clone());
                        let ex = window(p, "EnX", t0, t1).map(|w| w.1);
                        let ey = window(p, "EnY", t0, t1).map(|w| w.1);
                        let n = time.len().min(px.len()).min(py.len());
                        let n = [&ex, &ey].iter().filter_map(|e| e.as_ref().map(Vec::len)).fold(n, usize::min);
                        let time = time[..n].to_vec();
                        let f: Vec<f64> = (0..n)
                            .map(|i| match (&ex, &ey) {
                                (Some(ex), Some(ey)) if ex[i] > 0.0 && ey[i] > 0.0 => {
                                    (px[i] * ex[i] + py[i] * ey[i]) / (ex[i] + ey[i])
                                }
                                _ => 0.5 * (px[i] + py[i]),
                            })
                            .collect();
                        match &time_out {
                            None => {
                                time_out = Some(time);
                                srcs.push(f);
                            }
                            Some(t_ref) => srcs.push(expr_interp(&time, &f, t_ref)),
                        }
                    }
                    if let Some(t) = time_out {
                        return Ok(Some(Tracking { label: "FTN2 peaks".into(), note: None, t, sources: srcs }));
                    }
                }
            }
            let t = log.messages.get("FTN1").ok_or("FFT tracking needs FTN1 messages in the log")?;
            let (time, f) = window(t, "PkAvg", t0, t1).ok_or("FFT tracking: no FTN1 samples in range")?;
            Ok(Some(Tracking { label: "FTN1.PkAvg".into(), note: None, t: time, sources: vec![f] }))
        }
    }
}

/// Each motor's thrust (0–1) over time, as `AP_MotorsMulticopter::get_thrust` gives it to
/// the per-motor throttle notch.
struct MotorThrusts {
    label: String,
    note: Option<String>,
    time: Vec<f64>,
    thrust: Vec<Vec<f64>>,
}

/// Rebuild each motor's thrust from its logged PWM output, undoing what the motor library
/// did to it: PWM range, spin min/max, thrust curve (`MOT_THST_EXPO`), battery voltage
/// scaling (`MOT_BAT_VOLT_*`, filtered at 0.5 Hz as the firmware does) and air density.
/// `Err` says what is missing.
fn motor_thrusts(log: &Log, t0: f64, t1: f64) -> Result<MotorThrusts, String> {
    let param = |n: &str| log.params.get(n).map(|p| p.value);
    // Copter `MOT_*`, QuadPlane `Q_M_*`.
    let prefix = if param("Q_M_SPIN_MIN").is_some() && param("MOT_SPIN_MIN").is_none() { "Q_M_" } else { "MOT_" };
    let mp = |n: &str| param(&format!("{prefix}{n}"));
    let frame = param("FRAME_CLASS").or_else(|| param("Q_FRAME_CLASS")).ok_or("FRAME_CLASS")?;
    // Motors the frame enables, numbered from 1 (servo functions Motor1–8 = 33–40, 9–12 = 82–85).
    let motors: Vec<u32> = match frame as i32 {
        1 => (1..=4).collect(),        // quad
        2 | 5 => (1..=6).collect(),    // hexa, Y6
        3 | 4 => (1..=8).collect(),    // octa, octaquad
        7 => vec![1, 2, 4],            // tri (motor 7 is the tail servo)
        8 | 9 => vec![5, 6],           // single, coax (AP_MOTORS_MOT_5/6)
        12 => (1..=12).collect(),      // dodecahexa
        14 => (1..=10).collect(),      // deca
        15..=17 => (1..=12).collect(), // scripting matrix: whatever is assigned
        _ => return Err(format!("a multicopter frame (FRAME_CLASS {frame} has no per-motor thrust)")),
    };
    let func_of = |m: u32| if m <= 8 { 32 + m } else { 73 + m };
    let mut outputs = Vec::new(); // (motor, 1-based servo channel)
    for m in motors {
        let ch = (1..=32).find(|c| param(&format!("SERVO{c}_FUNCTION")) == Some(func_of(m) as f64));
        match ch {
            Some(c) => outputs.push((m, c)),
            None if frame as i32 >= 15 => {}
            None => return Err(format!("SERVOn_FUNCTION for Motor{m}")),
        }
    }
    outputs.truncate(MAX_SOURCES);
    if outputs.is_empty() {
        return Err("motor outputs (SERVOn_FUNCTION)".into());
    }
    let (pwm_min, pwm_max) = (mp("PWM_MIN").unwrap_or(1000.0), mp("PWM_MAX").unwrap_or(2000.0));
    if pwm_min < 1.0 || pwm_min >= pwm_max {
        return Err(format!("valid {prefix}PWM_MIN / {prefix}PWM_MAX"));
    }
    let spin_min = mp("SPIN_MIN").unwrap_or(0.15);
    let spin_max = mp("SPIN_MAX").unwrap_or(0.95);
    if spin_min.is_nan() || spin_max.is_nan() || spin_min >= spin_max {
        return Err(format!("valid {prefix}SPIN_MIN / {prefix}SPIN_MAX"));
    }
    let expo = mp("THST_EXPO").unwrap_or(0.65).clamp(-1.0, 1.0);

    // PWM per motor, on the timebase of the first motor's output message.
    let msg_of = |c: u32| match c {
        1..=14 => "RCOU",
        15..=18 => "RCO2",
        _ => "RCO3",
    };
    let mut time = None;
    let mut pwm: Vec<Vec<f64>> = Vec::new();
    for &(_, c) in &outputs {
        let tbl = log.messages.get(msg_of(c)).ok_or_else(|| format!("{} messages", msg_of(c)))?;
        let (t, v) = window(tbl, &format!("C{c}"), t0, t1).ok_or_else(|| format!("{}.C{c} in range", msg_of(c)))?;
        match &time {
            None => {
                time = Some(t);
                pwm.push(v);
            }
            Some(base) => pwm.push(expr_interp(&t, &v, base)),
        }
    }
    let time = time.unwrap_or_default();

    // Battery compensation (`update_lift_max_from_batt_voltage`): normalized voltage,
    // filtered at 0.5 Hz unless MOT_OPTIONS asks for raw voltage, and lift_max.
    let mut notes = Vec::new();
    let (v_min, v_max) = (mp("BAT_VOLT_MIN").unwrap_or(0.0), mp("BAT_VOLT_MAX").unwrap_or(0.0));
    let batt: Option<(Vec<f64>, Vec<f64>)> = if v_max > 0.0 && v_min < v_max {
        let idx = mp("BAT_IDX").unwrap_or(0.0).max(0.0) as i64;
        let raw_opt = mp("OPTIONS").is_some_and(|o| (o as i64) & 1 != 0);
        let tbl = log
            .messages
            .values()
            .find(|t| t.base == "BAT" && t.instance.unwrap_or(0) == idx && t.has_num("Volt"))
            .ok_or_else(|| format!("battery {idx} voltage (BAT.Volt) for {prefix}BAT_VOLT_* compensation"))?;
        let v_min = v_min.max(v_max * 0.6);
        let (bt, volt) = window(tbl, "Volt", f64::NEG_INFINITY, t1).ok_or("BAT.Volt samples")?;
        let rest = window(tbl, "VoltR", f64::NEG_INFINITY, t1).map(|w| w.1);
        let mut filt = 1.0;
        let mut last_t = None;
        let mut out = Vec::with_capacity(bt.len());
        for (i, &t) in bt.iter().enumerate() {
            // Resting estimate is never below the measured voltage.
            let v = if raw_opt {
                volt[i]
            } else {
                rest.as_ref().and_then(|r| r.get(i)).map_or(volt[i], |r| r.max(volt[i]))
            };
            if !v.is_finite() {
                // A bad sample: hold the filter rather than carry NaN through the flight.
                out.push(filt);
                continue;
            }
            if v < 0.25 * v_min {
                filt = 1.0;
            } else {
                let norm = v.clamp(v_min, v_max) / v_max;
                filt = match (raw_opt, last_t) {
                    (false, Some(lt)) => {
                        let dt: f64 = t - lt;
                        let rc = 1.0 / (TAU * 0.5);
                        filt + (dt / (dt + rc)) * (norm - filt)
                    }
                    _ => norm,
                };
            }
            last_t = Some(t);
            out.push(filt);
        }
        Some((expr_interp(&bt, &out, &time), bt))
    } else {
        None
    };
    let batt = batt.map(|(v, _)| v);

    // Air density (`get_compensation_gain`): standard atmosphere at the barometer's
    // altitude above sea level (BARO.Alt plus the field elevation).
    let field_elev =
        param("BARO_FIELD_ELV").filter(|&e| e != 0.0).or_else(|| crate::wmm::log_location(log).map(|l| l.2));
    let primary = param("BARO_PRIMARY").unwrap_or(0.0) as i64;
    let baro = log.messages.values().find(|t| t.base == "BARO" && t.instance.unwrap_or(0) == primary);
    let density: Option<Vec<f64>> = match (baro, field_elev) {
        (Some(b), Some(elev)) => window(b, "Alt", t0, t1).map(|(bt, alt)| {
            let ratio: Vec<f64> = alt.iter().map(|&a| isa_density_ratio(a + elev)).collect();
            expr_interp(&bt, &ratio, &time)
        }),
        _ => {
            notes.push("no barometer altitude or field elevation, so air density is taken as sea level");
            None
        }
    };

    let thrust = pwm
        .iter()
        .map(|p| {
            p.iter()
                .enumerate()
                .map(|(i, &pwm)| {
                    let batt_filt = batt.as_ref().map_or(1.0, |b| b[i]);
                    let lift_max =
                        if batt.is_some() { batt_filt * (1.0 - expo) + expo * batt_filt * batt_filt } else { 1.0 };
                    let actuator = ((pwm - pwm_min) / (pwm_max - pwm_min)).clamp(spin_min, spin_max);
                    let thr =
                        remove_thrust_curve((actuator - spin_min) / (spin_max - spin_min), expo, batt_filt, lift_max);
                    // Divide by get_compensation_gain = (1 / lift_max) / constrained density ratio.
                    let mut gain = if lift_max > 0.0 { 1.0 / lift_max } else { 1.0 };
                    if let Some(d) = density.as_ref().map(|d| d[i]) {
                        if d > 0.3 && d < 1.5 {
                            gain /= d.clamp(0.5, 1.25);
                        }
                    }
                    thr / gain
                })
                .collect()
        })
        .collect();
    let chans: Vec<String> = outputs.iter().map(|(_, c)| format!("C{c}")).collect();
    Ok(MotorThrusts {
        label: format!("motor outputs {} → thrust, per motor", chans.join(",")),
        note: (!notes.is_empty()).then(|| notes.join("; ")),
        time,
        thrust,
    })
}

/// `Thrust_Linearization::remove_thrust_curve_and_volt_scaling`, input already scaled
/// from the spin range to 0–1.
fn remove_thrust_curve(throttle: f64, expo: f64, batt_filt: f64, lift_max: f64) -> f64 {
    let battery_scale = if batt_filt > 0.0 { 1.0 / batt_filt } else { 1.0 };
    if expo == 0.0 {
        return throttle / (lift_max * battery_scale);
    }
    let mut thrust = ((throttle / battery_scale) * (2.0 * expo)) - (expo - 1.0);
    thrust = (thrust * thrust) - ((1.0 - expo) * (1.0 - expo));
    thrust /= 4.0 * expo * lift_max;
    thrust.clamp(0.0, 1.0)
}

/// Air density relative to sea level in the 1976 standard atmosphere (troposphere), at
/// geometric altitude `alt_m` (`AP_Baro::get_air_density_for_alt_amsl` / `SSL_AIR_DENSITY`).
fn isa_density_ratio(alt_m: f64) -> f64 {
    const R0: f64 = 6356.766e3;
    const G: f64 = 9.80665;
    const R_SPECIFIC: f64 = 287.053072;
    const LAPSE: f64 = -6.5e-3;
    const T0: f64 = 288.15;
    let h = R0 * alt_m / (R0 + alt_m); // geopotential
    let temp = T0 + LAPSE * h;
    // rho = rho0 · (T/T0)^-(g/(L·R) + 1), and rho0 is SSL_AIR_DENSITY.
    (temp / T0).powf(-(G / (LAPSE * R_SPECIFIC) + 1.0))
}

/// Samples of `col` in `[t0, t1]` plus one on either side (so interpolation covers the
/// range), thinned to at most 4000 points.
fn window(t: &MsgTable, col: &str, t0: f64, t1: f64) -> Option<(Vec<f64>, Vec<f64>)> {
    let vals = t.num(col)?;
    let n = t.time.len().min(vals.len());
    let i0 = t.time[..n].partition_point(|&x| x < t0).saturating_sub(1);
    let i1 = (t.time[..n].partition_point(|&x| x <= t1) + 1).min(n);
    if i1 <= i0 {
        return None;
    }
    let stride = ((i1 - i0) / 4000).max(1);
    let mut time = Vec::with_capacity((i1 - i0) / stride + 1);
    let mut out = Vec::with_capacity(time.capacity());
    for i in (i0..i1).step_by(stride) {
        if t.time[i].is_finite() && time.last().is_none_or(|&l| t.time[i] > l) {
            time.push(t.time[i]);
            out.push(vals[i]);
        }
    }
    (!time.is_empty()).then_some((time, out))
}

/// `col` from several tables on the timebase of the one with the most samples.
fn resample_common(tables: &[&MsgTable], col: &str, t0: f64, t1: f64) -> Option<(Vec<f64>, Vec<Vec<f64>>)> {
    let wins: Vec<(Vec<f64>, Vec<f64>)> = tables.iter().filter_map(|t| window(t, col, t0, t1)).collect();
    let base = wins.iter().max_by_key(|w| w.0.len())?.0.clone();
    let per = wins.iter().map(|(t, v)| expr_interp(t, v, &base)).collect();
    Some((base, per))
}

/// Linear interpolation of `(t, v)` onto `at` (held at the ends).
fn expr_interp(t: &[f64], v: &[f64], at: &[f64]) -> Vec<f64> {
    at.iter()
        .map(|&x| {
            let i = t.partition_point(|&s| s < x);
            if i == 0 {
                v[0]
            } else if i >= t.len() {
                v[t.len() - 1]
            } else {
                let f = (x - t[i - 1]) / (t[i] - t[i - 1]).max(1e-12);
                v[i - 1] + f * (v[i] - v[i - 1])
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat, Param};

    fn db(bq: &[Biquad], f: f64, fs: f64) -> f64 {
        10.0 * cascade_mag_sq(bq, &ZTerms::new(f, fs)).log10()
    }

    fn notch(freq: f64, bw: f64, att: f64, harmonics: u32) -> NotchConfig {
        NotchConfig {
            enabled: true,
            mode: NotchMode::Fixed,
            freq_hz: freq,
            bw_hz: bw,
            att_db: att,
            harmonics,
            ..Default::default()
        }
    }

    #[test]
    fn butterworth_lpf_matches_firmware() {
        let bq = [lpf_biquad(40.0, 1000.0).unwrap()];
        assert!(db(&bq, 0.0, 1000.0).abs() < 1e-9);
        assert!((db(&bq, 40.0, 1000.0) + 3.0103).abs() < 0.05);
        let h = cascade_response(&bq, &ZTerms::new(40.0, 1000.0));
        assert!((h.1.atan2(h.0).to_degrees() + 90.0).abs() < 2.0);
        // Cutoff held under 0.4 × fs rather than switched off.
        let held = lpf_biquad(450.0, 1000.0).unwrap();
        assert_eq!(held, lpf_biquad(400.0, 1000.0).unwrap());
        assert!(lpf_biquad(0.0, 1000.0).is_none());
    }

    /// Coefficients straight from `NotchFilter::init_with_A_and_Q`, worked by hand.
    #[test]
    fn notch_coefficients_match_firmware_formula() {
        let (a, q) = calc_a_q(100.0, 50.0, 40.0);
        assert!((a - 0.1).abs() < 1e-12);
        let octaves = 2.0 * (100.0f64 / 75.0).log2();
        assert!((q - 2f64.powf(octaves).sqrt() / (2f64.powf(octaves) - 1.0)).abs() < 1e-12);
        let bq = notch_biquad(100.0, a, q, 1000.0).unwrap();
        let w = TAU * 0.1;
        let alpha = w.sin() / (2.0 * q);
        assert!((bq.b0 - (1.0 + alpha * 0.01) / (1.0 + alpha)).abs() < 1e-12);
        assert!((bq.a2 - (1.0 - alpha) / (1.0 + alpha)).abs() < 1e-12);
        // Depth at the center is the attenuation.
        assert!((db(&[bq], 100.0, 1000.0) + 40.0).abs() < 1e-6);
    }

    #[test]
    fn q_is_fixed_across_harmonics() {
        let cfg = notch(100.0, 50.0, 40.0, 0b11);
        // A high rate, so frequency warping doesn't blur the comparison.
        let fs = 20_000.0;
        let hn = HarmonicNotch::new(&cfg, fs).unwrap();
        let bq = hn.biquads(&[100.0]);
        assert_eq!(bq.len(), 2);
        // Constant Q: the 2nd harmonic's -20 dB width is twice the fundamental's.
        let width = |b: &Biquad, c: f64| {
            let (mut lo, mut hi) = (c, c);
            while 10.0 * b.mag_sq(&ZTerms::new(lo, fs)).log10() < -20.0 {
                lo -= 0.01;
            }
            while 10.0 * b.mag_sq(&ZTerms::new(hi, fs)).log10() < -20.0 {
                hi += 0.01;
            }
            hi - lo
        };
        let (w1, w2) = (width(&bq[0], 100.0), width(&bq[1], 200.0));
        assert!((w2 / w1 - 2.0).abs() < 0.02, "w1={w1} w2={w2}");
    }

    #[test]
    fn composite_notches_spread_as_firmware() {
        let mut cfg = notch(100.0, 40.0, 40.0, 1);
        cfg.set_composite(2);
        let hn = HarmonicNotch::new(&cfg, 1000.0).unwrap();
        let c: Vec<f64> = hn.active(&[100.0]).iter().map(|n| n.center_hz).collect();
        // spread = BW / (32 × center) = 0.0125
        assert_eq!(c.len(), 2);
        assert!((c[0] - 98.75).abs() < 1e-9 && (c[1] - 101.25).abs() < 1e-9, "{c:?}");
        cfg.set_composite(3);
        let c: Vec<f64> =
            HarmonicNotch::new(&cfg, 1000.0).unwrap().active(&[100.0]).iter().map(|n| n.center_hz).collect();
        assert_eq!(c, vec![100.0, 98.75, 101.25]);
        cfg.set_composite(5);
        assert_eq!(HarmonicNotch::new(&cfg, 1000.0).unwrap().active(&[100.0]).len(), 5);
        assert_eq!(cfg.opts, opts::QUINTUPLE);
    }

    #[test]
    fn low_frequency_fade_and_nyquist_cutoff() {
        let mut cfg = notch(100.0, 50.0, 40.0, 0b1);
        cfg.fm_rat = 0.8; // min 80 Hz, disabled under 20 Hz
        let hn = HarmonicNotch::new(&cfg, 1000.0).unwrap();
        assert!(hn.active(&[19.0]).is_empty());
        let mid = hn.active(&[50.0]);
        // Halfway between 80 and 20 Hz: A halfway between 0.1 and 1, center held at 80 Hz.
        assert!((mid[0].a - 0.55).abs() < 1e-9 && (mid[0].center_hz - 80.0).abs() < 1e-9, "{mid:?}");
        assert!((hn.active(&[90.0])[0].a - 0.1).abs() < 1e-12);
        // Treat-low-as-min: never disabled, held at the minimum.
        cfg.opts |= opts::LOW_AS_MIN;
        let hn = HarmonicNotch::new(&cfg, 1000.0).unwrap();
        let n = hn.active(&[0.0]);
        assert!((n[0].center_hz - 80.0).abs() < 1e-9 && (n[0].a - 0.1).abs() < 1e-12);
        // Harmonics at or above 0.48 × fs are off: 400 Hz passes at 1 kHz (limit 480), not at 800 Hz (384).
        let cfg = notch(200.0, 50.0, 40.0, 0b11);
        assert_eq!(HarmonicNotch::new(&cfg, 1000.0).unwrap().active(&[200.0]).len(), 2);
        assert_eq!(HarmonicNotch::new(&cfg, 800.0).unwrap().active(&[200.0]).len(), 1);
    }

    fn table(name: &str, inst: Option<i32>, cols: &[(&str, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap().into(),
            instance: inst.map(|i| i as _),
            fields: cols.iter().map(|(n, _)| FieldMeta { name: (*n).into(), ..Default::default() }).collect(),
            columns: cols.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    fn log_with(params: &[(&str, f64)]) -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        for &(k, v) in params {
            log.params.insert(k.into(), Param { name: k.into(), value: v, default: None, history: vec![] });
        }
        log
    }

    #[test]
    fn throttle_tracking_skips_an_all_zero_rate_aout() {
        let cfg = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 80.0,
            ref_val: 0.25,
            ..Default::default()
        };
        let time = vec![0.0, 1.0, 2.0];
        let mut log = log_with(&[]);
        log.messages.insert("RATE".into(), table("RATE", None, &[("AOut", vec![0.0; 3])], time.clone()));
        // RATE.AOut alone, even all zero: it is all there is.
        assert_eq!(tracking(&log, &cfg, 0.0, 2.0).unwrap().unwrap().label, "RATE.AOut");
        log.messages.insert("CTUN".into(), table("CTUN", None, &[("ThO", vec![0.25; 3])], time.clone()));
        let tr = tracking(&log, &cfg, 0.0, 2.0).unwrap().unwrap();
        assert_eq!(tr.label, "CTUN.ThO");
        assert!((tr.sources[0][0] - 80.0).abs() < 1e-9);
        // A RATE.AOut that moves is preferred, as the WebTools do.
        log.messages.insert("RATE".into(), table("RATE", None, &[("AOut", vec![0.2, 0.25, 0.3])], time));
        assert_eq!(tracking(&log, &cfg, 0.0, 2.0).unwrap().unwrap().label, "RATE.AOut");
    }

    #[test]
    fn reads_params_with_firmware_defaults() {
        let log = log_with(&[
            ("INS_GYRO_FILTER", 35.0),
            ("INS_HNTCH_ENABLE", 1.0),
            ("INS_HNTCH_MODE", 1.0),
            ("INS_HNTCH_OPTS", 17.0),
        ]);
        let cfg = FilterConfig::from_log(&log);
        assert_eq!(cfg.gyro_lpf_hz, 35.0);
        assert_eq!(cfg.notches[0].harmonics, 3);
        assert_eq!(cfg.notches[0].ref_val, 0.0);
        assert!(!cfg.notches[0].is_dynamic(), "REF 0 keeps the notch at FREQ");
        assert_eq!(cfg.notches[0].composite(), 2, "double wins over triple");
        let text = cfg.to_param_text();
        assert!(text.contains("INS_HNTCH_OPTS,17\n"));
        assert!(text.contains("INS_HNTC2_ENABLE,0\n"), "a disabled notch is still written");
        assert!(text.contains("INS_HNTCH_FM_RAT,1\n"));
    }

    /// A vehicle with a third and fourth notch lists their ENABLE, on or off.
    #[test]
    fn a_third_and_fourth_notch_are_read_run_and_written() {
        let two = FilterConfig::from_log(&log_with(&[("INS_HNTCH_ENABLE", 1.0)]));
        assert_eq!(two.notches.len(), 2);
        assert!(!two.to_param_text().contains("HNTC3"), "never set what the vehicle doesn't have");

        let mut log = log_with(&[
            ("INS_GYRO_FILTER", 0.0),
            ("INS_HNTCH_ENABLE", 0.0),
            ("INS_HNTC2_ENABLE", 0.0),
            ("INS_HNTC3_ENABLE", 1.0),
            ("INS_HNTC3_MODE", 0.0),
            ("INS_HNTC3_FREQ", 150.0),
            ("INS_HNTC3_HMNCS", 1.0),
            ("INS_HNTC4_ENABLE", 0.0),
        ]);
        let cfg = FilterConfig::from_log(&log);
        assert_eq!(cfg.notches.len(), 4);
        let bank = cfg.bank(1000.0);
        let on: Vec<Vec<ActiveNotch>> = cfg
            .notches
            .iter()
            .zip(&bank.notches)
            .map(|(c, n)| n.as_ref().map_or(Vec::new(), |n| n.active(&[c.freq_hz])))
            .collect();
        let db = 10.0 * cascade_mag_sq(&bank.biquads_of(&on), &ZTerms::new(150.0, 1000.0)).log10();
        assert!((db + 40.0).abs() < 0.1, "ATT 40 dB at the third notch's FREQ, got {db}");
        let text = cfg.to_param_text();
        assert!(text.contains("INS_HNTC3_FREQ,150\n") && text.contains("INS_HNTC4_ENABLE,0\n"));

        // What the vehicle logged for it, and a file that sets one the log doesn't have.
        log.messages.insert("FTNS[2]".into(), table("FTNS", Some(2), &[("NF", vec![140.0, 160.0])], vec![0.0, 1.0]));
        assert_eq!(logged_notch(&log, 2, 0.0, 1.0).unwrap().sources[0], [140.0, 160.0]);
        assert!(logged_notch(&log, 3, 0.0, 1.0).is_none());
        let file = crate::params::parse_param_file("INS_HNTC3_ENABLE,1\nINS_HNTC3_FREQ,95\nINS_HNTC4_FREQ,50\n");
        let (cfg, used) = FilterConfig::from_param_file(&file, &|_| None);
        assert_eq!((cfg.notches.len(), used), (3, 2));
        assert_eq!(cfg.notches[2].freq_hz, 95.0);
    }

    #[test]
    fn tracking_follows_firmware_formulas() {
        let mut log = log_with(&[]);
        log.messages.insert("CTUN".into(), table("CTUN", None, &[("ThO", vec![0.25, 0.5, 1.0])], vec![0.0, 5.0, 10.0]));
        log.messages
            .insert("ESC[0]".into(), table("ESC[0]", Some(0), &[("RPM", vec![6000.0, 9000.0])], vec![0.0, 10.0]));
        log.messages
            .insert("ESC[1]".into(), table("ESC[1]", Some(1), &[("RPM", vec![12000.0, 15000.0])], vec![0.0, 10.0]));
        log.messages.insert(
            "RPM[0]".into(),
            table("RPM[0]", Some(0), &[("RPM", vec![3000.0, 0.0]), ("H", vec![1.0, 1.0])], vec![0.0, 10.0]),
        );

        let thr = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 80.0,
            ref_val: 0.25,
            ..Default::default()
        };
        let tr = tracking(&log, &thr, 0.0, 10.0).unwrap().unwrap();
        assert_eq!(tr.label, "CTUN.ThO");
        assert!((tr.centers_at(0.0)[0] - 80.0).abs() < 1e-9);
        assert!((tr.centers_at(10.0)[0] - 160.0).abs() < 1e-9);

        let esc = NotchConfig { enabled: true, mode: NotchMode::Esc, ref_val: 1.0, ..Default::default() };
        let tr = tracking(&log, &esc, 0.0, 10.0).unwrap().unwrap();
        assert!((tr.centers_at(0.0)[0] - 150.0).abs() < 1e-9, "average of 100 and 200 Hz");
        let masked = NotchConfig { esc_mask: Some(0b10), ..esc.clone() };
        assert!((tracking(&log, &masked, 0.0, 10.0).unwrap().unwrap().centers_at(0.0)[0] - 200.0).abs() < 1e-9);
        let multi = NotchConfig { opts: opts::MULTI_SOURCE, ..esc };
        assert_eq!(tracking(&log, &multi, 0.0, 10.0).unwrap().unwrap().centers_at(10.0), vec![150.0, 250.0]);

        let rpm = NotchConfig { enabled: true, mode: NotchMode::Rpm, ref_val: 2.0, ..Default::default() };
        let tr = tracking(&log, &rpm, 0.0, 10.0).unwrap().unwrap();
        assert!((tr.centers_at(0.0)[0] - 100.0).abs() < 1e-9, "rpm × REF / 60");
        assert_eq!(tr.centers_at(10.0)[0], 0.0, "no RPM reads 0 Hz");

        let fixed_by_ref = NotchConfig { ref_val: 0.0, ..rpm };
        assert!(tracking(&log, &fixed_by_ref, 0.0, 10.0).unwrap().is_none());
        let fft = NotchConfig { enabled: true, mode: NotchMode::DynamicFft, ref_val: 1.0, ..Default::default() };
        assert!(tracking(&log, &fft, 0.0, 10.0).is_err());
    }

    #[test]
    fn filter_rate_from_imu_or_param() {
        let mut log = log_with(&[("INS_GYRO_RATE", 1.0)]);
        assert_eq!(gyro_filter_rate(&log, 0), Some(2000.0));
        log.messages
            .insert("IMU[0]".into(), table("IMU[0]", Some(0), &[("GHz", vec![1990.0, 2010.0])], vec![0.0, 1.0]));
        assert_eq!(gyro_filter_rate(&log, 0), Some(2000.0));
    }

    #[test]
    fn bode_unwraps_phase_continuously() {
        let cfg = FilterConfig { gyro_lpf_hz: 25.0, notches: vec![notch(100.0, 30.0, 30.0, 1)] };
        let bq = cfg.bank(1000.0).biquads(&[&[100.0]]);
        let freqs: Vec<f64> = (1..=400).map(|i| i as f64).collect();
        let (mag, phase) = FilterConfig::bode(&bq, &freqs, 1000.0);
        for w in phase.windows(2) {
            assert!((w[1] - w[0]).abs() < 180.0, "phase jump: {} -> {}", w[0], w[1]);
        }
        assert!(mag[0] > -1.0 && mag[399] < -20.0);
    }

    #[test]
    fn notches_slew_at_most_five_percent_per_update() {
        let cfg = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 50.0,
            bw_hz: 20.0,
            harmonics: 0b1,
            ref_val: 1.0,
            ..Default::default()
        };
        let hn = HarmonicNotch::new(&cfg, 1000.0).unwrap();
        // Target steps 100 → 200 Hz at t = 1 s, drops to 0 (disabled) at 2 s, then 150 Hz at 3 s.
        let t: Vec<f64> = vec![0.0, 0.999, 1.0, 1.999, 2.0, 2.999, 3.0, 4.0];
        let f = vec![100.0, 100.0, 200.0, 200.0, 0.0, 0.0, 150.0, 150.0];
        let tr = Tracking { label: String::new(), note: None, t, sources: vec![f] };
        let hz = notch_update_hz(&cfg, 400.0);
        assert!((hz - 1.0 / 0.0075).abs() < 1e-6, "every 3rd 2.5 ms loop: {hz}");
        let tl = hn.timeline(&tr, hz);
        let at = |t: f64| tl.at(t).first().map_or(0.0, |n| n.center_hz);
        // ln 2 / ln(1/0.95) = 13.5 updates of 7.5 ms ≈ 0.10 s to double.
        let mid = at(1.05);
        assert!(mid > 120.0 && mid < 190.0, "still slewing at 1.05 s: {mid}");
        assert!((at(1.2) - 200.0).abs() < 1e-9, "arrived: {}", at(1.2));
        assert!(tl.at(2.5).is_empty(), "0 Hz is below 25% of the minimum: off");
        // Re-enabled from off: no slew, straight to the target.
        assert!((at(3.01) - 150.0).abs() < 1e-9, "{}", at(3.01));
        // Every loop with OPTS bit 2.
        let fast = NotchConfig { opts: opts::LOOP_RATE, ..cfg };
        assert_eq!(notch_update_hz(&fast, 400.0), 400.0);
        assert!((notch_update_hz(&cfg, 300.0) - 150.0).abs() < 1e-6, "every 2nd 3.33 ms loop");
    }

    /// A corrupt timestamp far out bounds the steps instead of stalling the worker.
    #[test]
    fn notch_timeline_bounded_on_corrupt_time() {
        let cfg = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 50.0,
            bw_hz: 20.0,
            harmonics: 0b1,
            ref_val: 1.0,
            ..Default::default()
        };
        let hn = HarmonicNotch::new(&cfg, 1000.0).unwrap();
        let tr = Tracking { label: String::new(), note: None, t: vec![0.0, 1e12], sources: vec![vec![100.0, 100.0]] };
        // Before the cap this ran 4e14 updates; finishing is the check.
        assert!(!hn.timeline(&tr, 400.0).t.is_empty());
        let tr = Tracking { t: vec![0.0, f64::INFINITY], ..tr };
        assert!(hn.timeline(&tr, 400.0).t.is_empty());
    }

    #[test]
    fn isa_density_matches_standard_atmosphere() {
        assert!((isa_density_ratio(0.0) - 1.0).abs() < 1e-12);
        // US Standard Atmosphere 1976: 1.0581 kg/m³ at 1500 m, 0.7364 at 5000 m (geometric).
        assert!((isa_density_ratio(1500.0) * 1.225 - 1.0581).abs() < 2e-4, "{}", isa_density_ratio(1500.0) * 1.225);
        assert!((isa_density_ratio(5000.0) * 1.225 - 0.7364).abs() < 2e-4, "{}", isa_density_ratio(5000.0) * 1.225);
    }

    #[test]
    fn per_motor_throttle_notches_recover_each_motors_thrust() {
        let (expo, spin_min, spin_max, v_max, volt, elev) = (0.65, 0.15, 0.95, 16.8, 15.0, 1600.0);
        let mut log = log_with(&[
            ("FRAME_CLASS", 1.0),
            ("SERVO1_FUNCTION", 33.0),
            ("SERVO2_FUNCTION", 34.0),
            ("SERVO3_FUNCTION", 35.0),
            ("SERVO4_FUNCTION", 36.0),
            ("MOT_PWM_MIN", 1000.0),
            ("MOT_PWM_MAX", 2000.0),
            ("MOT_SPIN_MIN", spin_min),
            ("MOT_SPIN_MAX", spin_max),
            ("MOT_THST_EXPO", expo),
            ("MOT_BAT_VOLT_MAX", v_max),
            ("MOT_BAT_VOLT_MIN", 13.2),
            ("MOT_BAT_IDX", 0.0),
            ("MOT_OPTIONS", 1.0), // raw voltage: no 0.5 Hz filter
            ("BARO_FIELD_ELV", elev),
        ]);
        // The firmware's forward path: get_thrust() = actuator_to_thrust(actuator) / gain, so
        // the commanded thrust is T·gain, then thrust_to_actuator, then PWM.
        let b = volt / v_max;
        let lift = b * (1.0 - expo) + expo * b * b;
        let gain = (1.0 / lift) / isa_density_ratio(elev).clamp(0.5, 1.25);
        let apply_curve = |thrust: f64| {
            let r = ((expo - 1.0) + ((1.0 - expo) * (1.0 - expo) + 4.0 * expo * lift * thrust).sqrt()) / (2.0 * expo);
            (r / b).clamp(0.0, 1.0)
        };
        let thrusts = [0.3, 0.4, 0.5, 0.6];
        let pwm: Vec<(String, Vec<f64>)> = thrusts
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                let actuator = spin_min + (spin_max - spin_min) * apply_curve(t * gain);
                (format!("C{}", i + 1), vec![1000.0 + 1000.0 * actuator; 2])
            })
            .collect();
        let cols: Vec<(&str, Vec<f64>)> = pwm.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
        log.messages.insert("RCOU".into(), table("RCOU", None, &cols, vec![0.0, 10.0]));
        log.messages.insert("BAT".into(), table("BAT", None, &[("Volt", vec![volt; 2])], vec![0.0, 10.0]));
        log.messages.insert("BARO".into(), table("BARO", None, &[("Alt", vec![0.0; 2])], vec![0.0, 10.0]));
        log.messages.insert("CTUN".into(), table("CTUN", None, &[("ThO", vec![0.45; 2])], vec![0.0, 10.0]));

        let cfg = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 80.0,
            ref_val: 0.25,
            opts: opts::MULTI_SOURCE,
            ..Default::default()
        };
        let tr = tracking(&log, &cfg, 0.0, 10.0).unwrap().unwrap();
        assert!(tr.note.is_none(), "{:?}", tr.note);
        let c = tr.centers_at(5.0);
        assert_eq!(c.len(), 4, "{}", tr.label);
        for (f, t) in c.iter().zip(thrusts) {
            let want = 80.0 * (t / 0.25f64).sqrt();
            assert!((f - want).abs() < 1e-6, "{f} vs {want}");
        }

        // A NaN battery sample, with the 0.5 Hz voltage filter on, holds the filter rather
        // than poisoning the rest of the flight.
        log.params.get_mut("MOT_OPTIONS").unwrap().value = 0.0;
        log.messages
            .insert("BAT".into(), table("BAT", None, &[("Volt", vec![volt, f64::NAN, volt])], vec![0.0, 5.0, 10.0]));
        let tr = tracking(&log, &cfg, 0.0, 10.0).unwrap().unwrap();
        let later = tr.centers_at(8.0);
        assert!(later.iter().zip(&c).all(|(a, b)| (a - b).abs() < 1e-6), "{later:?} vs {c:?}");

        // Without motor outputs it falls back to the average throttle and says why.
        log.params.shift_remove("SERVO3_FUNCTION");
        let tr = tracking(&log, &cfg, 0.0, 10.0).unwrap().unwrap();
        assert_eq!(tr.sources.len(), 1);
        assert!(tr.note.as_deref().is_some_and(|n| n.contains("Motor3")), "{:?}", tr.note);
    }

    #[test]
    fn param_file_overrides_only_what_it_sets() {
        let log = log_with(&[("INS_GYRO_FILTER", 40.0), ("INS_HNTCH_ENABLE", 1.0), ("INS_HNTCH_FREQ", 80.0)]);
        let file =
            crate::params::parse_param_file("# test\nINS_HNTCH_FREQ,95\nINS_HNTC2_ENABLE 1\nATC_RAT_RLL_P,0.1\n");
        let (cfg, used) = FilterConfig::from_param_file(&file, &|n| log.params.get(n).map(|p| p.value));
        assert_eq!(used, 2, "ATC_* is not a filter parameter");
        assert_eq!(cfg.gyro_lpf_hz, 40.0, "left out: as logged");
        assert!(cfg.notches[0].enabled && cfg.notches[0].freq_hz == 95.0);
        assert!(cfg.notches[1].enabled);
    }

    #[test]
    fn reads_the_vehicles_logged_notch_targets() {
        let mut log = log_with(&[]);
        let t = vec![0.0, 1.0, 2.0];
        log.messages.insert(
            "FTN[0]".into(),
            table(
                "FTN[0]",
                Some(0),
                &[
                    ("NDn", vec![2.0; 3]),
                    ("NF1", vec![50.0, 60.0, 0.0]),
                    ("NF2", vec![55.0, 65.0, 70.0]),
                    ("NF3", vec![0.0; 3]),
                ],
                t.clone(),
            ),
        );
        log.messages.insert("FTNS[1]".into(), table("FTNS[1]", Some(1), &[("NF", vec![30.0, 31.0, 32.0])], t));
        let n1 = logged_notch(&log, 0, 0.0, 2.0).unwrap();
        assert_eq!(n1.sources.len(), 2, "NDn sources, not all twelve columns");
        assert!(n1.sources[0][2].is_nan(), "0 Hz is no target");
        assert_eq!(n1.sources[1], vec![55.0, 65.0, 70.0]);
        let n2 = logged_notch(&log, 1, 0.0, 2.0).unwrap();
        assert_eq!((n2.label.as_str(), n2.sources[0][1]), ("FTNS.NF", 31.0));
    }

    #[test]
    fn width_edges_come_back_from_q() {
        // FREQ 80, BW 40: the lower edge is 80 − 20 = 60 Hz, the upper 80² / 60.
        let hn = HarmonicNotch::new(&notch(80.0, 40.0, 40.0, 0b1), 1000.0).unwrap();
        let r = hn.width_ratio();
        assert!((80.0 / r - 60.0).abs() < 1e-9 && (80.0 * r - 80.0 * 80.0 / 60.0).abs() < 1e-9, "{r}");
    }

    #[test]
    fn manual_centers_match_modes() {
        let inputs = ManualTracking {
            throttle: 0.49,
            rpm1: 6000.0,
            rpm2: 9000.0,
            esc_rpm: 12000.0,
            fft_hz: 135.0,
            num_motors: 6,
        };
        let mut n = notch(80.0, 20.0, 40.0, 0b1);
        n.enabled = false;
        assert!(n.manual_centers(&inputs).is_empty());

        n.enabled = true;
        n.mode = NotchMode::Fixed;
        assert_eq!(n.manual_centers(&inputs), vec![80.0]);

        n.mode = NotchMode::Throttle;
        n.ref_val = 0.0;
        assert_eq!(n.manual_centers(&inputs), vec![80.0], "REF = 0 holds at FREQ");

        n.ref_val = 0.25;
        let c = n.manual_centers(&inputs);
        assert_eq!(c.len(), 1);
        assert!((c[0] - 80.0 * (0.49_f64 / 0.25).sqrt()).abs() < 1e-9);

        n.opts |= opts::MULTI_SOURCE;
        assert_eq!(n.manual_centers(&inputs).len(), 6);
        n.opts &= !opts::MULTI_SOURCE;

        n.mode = NotchMode::Rpm;
        n.ref_val = 1.5;
        assert!((n.manual_centers(&inputs)[0] - 150.0).abs() < 1e-9);

        n.mode = NotchMode::Rpm2;
        n.ref_val = 1.0;
        assert!((n.manual_centers(&inputs)[0] - 150.0).abs() < 1e-9);

        n.mode = NotchMode::Esc;
        n.ref_val = 0.5;
        assert!((n.manual_centers(&inputs)[0] - 100.0).abs() < 1e-9);

        n.opts |= opts::MULTI_SOURCE;
        let esc_multi = n.manual_centers(&inputs);
        assert_eq!(esc_multi.len(), 6);
        assert!((esc_multi[0] - 200.0).abs() < 1e-9, "per-motor ESC is RPM/60 unscaled by REF");

        n.mode = NotchMode::DynamicFft;
        n.opts &= !opts::MULTI_SOURCE;
        assert_eq!(n.manual_centers(&inputs), vec![135.0]);
    }

    #[test]
    fn bode_opts_linear_db_and_phase_wrapping() {
        let lpf = lpf_biquad(20.0, 1000.0).unwrap();
        let bq = [lpf, lpf, lpf]; // 6th order easily exceeds -180 deg phase
        let freqs: Vec<f64> = (1..=300).map(|i| i as f64).collect();
        let (db, unwrapped) = FilterConfig::bode_opts(&bq, &freqs, 1000.0, true, true);
        let (lin, wrapped) = FilterConfig::bode_opts(&bq, &freqs, 1000.0, false, false);
        assert_eq!(FilterConfig::bode(&bq, &freqs, 1000.0), (db.clone(), unwrapped.clone()));
        for ((&d, &l), (&u, &w)) in db.iter().zip(&lin).zip(unwrapped.iter().zip(&wrapped)) {
            assert!((d - 20.0 * l.max(1e-6).log10()).abs() < 1e-9);
            assert!((-180.0..=180.0).contains(&w), "wrapped phase out of range: {w}");
            let diff = ((u - w) / 360.0).round() * 360.0;
            assert!((u - w - diff).abs() < 1e-9, "unwrapped and wrapped differ modulo 360: {u} vs {w}");
        }
        assert!(unwrapped.last().copied().unwrap() < -180.0, "expected phase below -180 deg");
    }

    #[test]
    fn gyro_rate_from_param_decodes_known_values() {
        assert_eq!(gyro_rate_from_param(0.0), Some(1000.0));
        assert_eq!(gyro_rate_from_param(1.0), Some(2000.0));
        assert_eq!(gyro_rate_from_param(2.0), Some(4000.0));
        assert_eq!(gyro_rate_from_param(3.0), Some(8000.0));
        assert_eq!(gyro_rate_from_param(-1.0), None);
        assert_eq!(gyro_rate_from_param(4.0), None);
    }

    #[test]
    fn pid_bode_matches_pure_terms_and_post_filter() {
        let fs = 400.0;
        let freqs = [1.0, 2.0, 10.0];
        // Pure P: flat magnitude kP, 0 deg phase.
        let p_only = AxisPidConfig {
            prefix: "ATC_RAT_RLL_".into(),
            p: 0.25,
            i: 0.0,
            d: 0.0,
            flte_hz: 0.0,
            fltd_hz: 0.0,
            nef: None,
        };
        let res = pid_bode(&p_only, fs, None, &freqs, false, false);
        for (&m, &ph) in res.total.0.iter().zip(&res.total.1) {
            assert!((m - 0.25).abs() < 1e-12);
            assert!(ph.abs() < 1e-12);
        }

        // LPF_1P at cutoff << fs: ~ -3 dB and ~ -45 deg.
        let h_lpf = lpf_1p_response(5.0, 2000.0, 5.0);
        let mag_db = 20.0 * h_lpf.0.hypot(h_lpf.1).log10();
        let ph_deg = h_lpf.1.atan2(h_lpf.0).to_degrees();
        assert!((mag_db + 3.01).abs() < 0.1, "got {mag_db}");
        assert!((ph_deg + 45.0).abs() < 0.5, "got {ph_deg}");

        // Pure I: -20 dB/dec slope and ~ -90 deg phase at low frequency.
        let i_only = AxisPidConfig {
            prefix: "ATC_RAT_RLL_".into(),
            p: 0.0,
            i: 0.2,
            d: 0.0,
            flte_hz: 0.0,
            fltd_hz: 0.0,
            nef: None,
        };
        let ri = pid_bode(&i_only, fs, None, &[0.5, 1.0], false, false);
        assert!((ri.total.0[0] / ri.total.0[1] - 2.0).abs() < 0.02);
        assert!((ri.total.1[0] + 90.0).abs() < 1.0);

        // Pure D: +20 dB/dec slope and ~ +90 deg phase at low frequency.
        let d_only = AxisPidConfig {
            prefix: "ATC_RAT_RLL_".into(),
            p: 0.0,
            i: 0.0,
            d: 0.01,
            flte_hz: 0.0,
            fltd_hz: 0.0,
            nef: None,
        };
        let rd = pid_bode(&d_only, fs, None, &[0.5, 1.0], false, false);
        assert!((rd.total.0[1] / rd.total.0[0] - 2.0).abs() < 0.02);
        assert!((rd.total.1[0] - 90.0).abs() < 1.0);

        // Post-filter multiplies magnitudes and adds phases.
        let g = [lpf_biquad(20.0, 2000.0).unwrap()];
        let post = pid_bode(&p_only, fs, Some((&g, 2000.0)), &freqs, false, false);
        let gyro_res = post.gyro.as_ref().unwrap();
        for i in 0..freqs.len() {
            assert!((post.total.0[i] - res.total.0[i] * gyro_res.0[i]).abs() < 1e-12);
            assert!((post.total.1[i] - (res.total.1[i] + gyro_res.1[i])).abs() < 1e-9);
        }
    }

    #[test]
    fn fast_rate_thread_and_error_notch() {
        let mut p = vec![
            ("SCHED_LOOP_RATE", 400.0),
            ("INS_GYRO_RATE", 1.0),
            ("FSTRATE_DIV", 2.0),
            ("ATC_RAT_RLL_P", 0.1),
            ("ATC_RAT_RLL_NEF", 3.0),
            ("FILT3_TYPE", 1.0),
            ("FILT3_NOTCH_FREQ", 60.0),
        ];
        // Off, the main loop's rate; on, the gyro's over the divisor, no slower than the loop.
        let rate = |p: &[(&str, f64)]| {
            let c = RatePidConfig::from_log(&log_with(p));
            (c.loop_rate_hz, c.fast_rate)
        };
        assert_eq!(rate(&p), (400.0, false));
        p.push(("FSTRATE_ENABLE", 1.0));
        assert_eq!(rate(&p), (1000.0, true));
        let mut slow = p.clone();
        slow[2].1 = 10.0;
        assert_eq!(rate(&slow), (400.0, true), "divisor held to 5");

        let cfg = RatePidConfig::from_log(&log_with(&p));
        let n = cfg.axis(RatePidAxis::Roll).nef.unwrap();
        assert_eq!(n, ControllerNotch { index: 3, freq_hz: 60.0, q: 2.0, att_db: 40.0 });
        // The attenuation at the center, nothing far below it, lag between.
        let mag_ph = |f: f64| {
            let h = n.response(f, 1000.0);
            (20.0 * h.0.hypot(h.1).log10(), h.1.atan2(h.0).to_degrees())
        };
        assert!((mag_ph(60.0).0 + 40.0).abs() < 0.01, "{:?}", mag_ph(60.0));
        assert!(mag_ph(0.5).0.abs() < 0.01 && mag_ph(30.0).1 < -10.0, "{:?}", mag_ph(30.0));
        assert_eq!(n.response(10.0, 100.0), (1.0, 0.0), "above half the rate: off, as in the firmware");
        // In the controller's response, all of it.
        let mut without = cfg.axis(RatePidAxis::Roll).clone();
        without.nef = None;
        let (a, b) = (
            pid_bode(cfg.axis(RatePidAxis::Roll), 1000.0, None, &[60.0], true, false),
            pid_bode(&without, 1000.0, None, &[60.0], true, false),
        );
        assert!((a.total.0[0] - b.total.0[0] + 40.0).abs() < 0.01);

        // Two axes on one filter: an edit is both's, saved once.
        let mut both = p.clone();
        both.extend([("ATC_RAT_PIT_P", 0.1), ("ATC_RAT_PIT_NEF", 3.0)]);
        let mut both = RatePidConfig::from_log(&log_with(&both));
        both.axis_mut(RatePidAxis::Pitch).nef.as_mut().unwrap().freq_hz = 70.0;
        both.share_notch(RatePidAxis::Pitch);
        assert_eq!(both.axis(RatePidAxis::Roll).nef, both.axis(RatePidAxis::Pitch).nef);
        assert_eq!(both.to_param_text().matches("FILT3_NOTCH_FREQ,70").count(), 1);

        // Saved, the fast rate is never SCHED_LOOP_RATE; the notch goes along.
        let text = cfg.to_param_text();
        assert!(!text.contains("SCHED_LOOP_RATE"), "{text}");
        let file = crate::params::parse_param_file(&text);
        let (back, _) = RatePidConfig::from_param_file(&file, &|_| None, None, 8);
        assert_eq!(back.axes, cfg.axes);
        // 1000 Hz over a 400 Hz loop: the divisor is held to 3 (2.5 rounded), as in the firmware.
        let mut one_khz = slow.clone();
        one_khz[1].1 = 0.0;
        assert!((rate(&one_khz).0 - 1000.0 / 3.0).abs() < 1e-9);
        // A file loaded over a log keeps the gyro rate the log measured, unless it sets one.
        let log = log_with(&p);
        let over = |text: &str| {
            let file = crate::params::parse_param_file(text);
            let of_log = |n: &str| log.params.get(n).map(|x| x.value);
            RatePidConfig::from_param_file(&file, &of_log, Some(1000.0), 8).0.loop_rate_hz
        };
        assert_eq!(over("ATC_RAT_RLL_P,0.2\n"), 500.0);
        assert_eq!(over("INS_GYRO_RATE,1\n"), 1000.0);
        // Not a notch, or none set: no filter.
        for (i, v) in [(4, 0.0), (4, 9.0), (5, 0.0), (6, 0.0)] {
            let mut q = p.clone();
            q[i].1 = v;
            assert_eq!(RatePidConfig::from_log(&log_with(&q)).axis(RatePidAxis::Roll).nef, None, "{:?}", q[i]);
        }
    }

    /// Firmware up to 4.7 never runs its last filter, even when it is set up: `FILT8`, or
    /// `FILT4` in a build with four. Later firmware runs it.
    #[test]
    fn the_last_filter_runs_from_4_8() {
        for last in [4, 8] {
            let (ty, freq) = (format!("FILT{last}_TYPE"), format!("FILT{last}_NOTCH_FREQ"));
            let types: Vec<String> = (1..last).map(|n| format!("FILT{n}_TYPE")).collect();
            let mut p: Vec<(&str, f64)> = types.iter().map(|t| (t.as_str(), 0.0)).collect();
            p.extend([("ATC_RAT_RLL_P", 0.1), ("ATC_RAT_RLL_NEF", last as f64), (&ty, 1.0), (&freq, 60.0)]);
            let mut set = log_with(&p);
            let mut free = set.clone();
            free.params.get_mut(&ty).unwrap().value = 0.0;
            free.params.get_mut("ATC_RAT_RLL_NEF").unwrap().value = 0.0;
            for (firmware, runs) in [
                (Some("ArduCopter V4.6.3 (3fc7011a)"), false),
                (Some("CubeOrange V2 ArduCopter V4.7.4-beta1"), false),
                (Some("ArduCopter V4.8.0-dev (f2a1b3c4)"), true),
                (Some("ArduCopter V4.10.0"), true),
                (None, true),
            ] {
                set.firmware = firmware.map(Into::into);
                free.firmware = set.firmware.clone();
                let nef = RatePidConfig::from_log(&set).axis(RatePidAxis::Roll).nef;
                assert_eq!(nef.map(|n| n.index), runs.then_some(last), "{firmware:?}, {last} filters");
                let file = crate::params::parse_param_file("ATC_RAT_RLL_P,0.2\n");
                let (over, _, _) = RatePidConfig::from_param_file_with_log(&file, Some(&set), None);
                assert_eq!(over.axis(RatePidAxis::Roll).nef, nef, "{firmware:?}: under a file too");
                let offered = ControllerNotch::free_filters(&free);
                assert_eq!(offered, (1..=if runs { last } else { last - 1 }).collect::<Vec<_>>(), "{firmware:?}");
            }
        }
    }

    #[test]
    fn rate_pid_config_detects_prefixes_and_round_trips() {
        let log = log_with(&[
            ("SCHED_LOOP_RATE", 500.0),
            ("Q_A_RAT_RLL_P", 0.2),
            ("Q_A_RAT_RLL_I", 0.15),
            ("Q_A_RAT_RLL_D", 0.004),
            ("RLL_RATE_P", 0.9), // Q_A_RAT_RLL_ comes before RLL_RATE_
            ("PTCH_RATE_P", 0.5),
        ]);
        let cfg = RatePidConfig::from_log(&log);
        assert_eq!(cfg.loop_rate_hz, 500.0);
        assert_eq!(cfg.axis(RatePidAxis::Roll).prefix, "Q_A_RAT_RLL_");
        assert_eq!(cfg.axis(RatePidAxis::Roll).p, 0.2);
        assert_eq!(cfg.axis(RatePidAxis::Pitch).prefix, "PTCH_RATE_");
        assert_eq!(cfg.axis(RatePidAxis::Yaw).prefix, "ATC_RAT_YAW_");

        let file = crate::params::parse_param_file(&cfg.to_param_text());
        let (cfg2, used) = RatePidConfig::from_param_file(&file, &|_| None, None, 8);
        assert_eq!(used, 16, "SCHED_LOOP_RATE + 3 * 5 axis params");
        assert_eq!(cfg, cfg2);

        // A file without the P gains still names its controllers (QuadPlane, Plane).
        let file = crate::params::parse_param_file("Q_A_RAT_RLL_FLTD,30\nPTCH_RATE_I,0.2\n");
        let (cfg3, used) = RatePidConfig::from_param_file(&file, &|_| None, None, 8);
        assert_eq!(used, 2);
        assert_eq!(cfg3.axis(RatePidAxis::Roll).prefix, "Q_A_RAT_RLL_");
        assert_eq!(cfg3.axis(RatePidAxis::Roll).fltd_hz, 30.0);
        assert_eq!(cfg3.axis(RatePidAxis::Pitch).prefix, "PTCH_RATE_");
        assert_eq!(cfg3.axis(RatePidAxis::Pitch).i, 0.2);
    }

    #[test]
    fn nef_nyquist_guard_and_multirate_cascade() {
        let nef = ControllerNotch { index: 1, freq_hz: 60.0, q: 2.0, att_db: 40.0 };
        let rate_hz = 400.0;
        let gyro_hz = 2000.0;
        // Identity at and above loop Nyquist so mirroring never appears on faster axes.
        assert_eq!(nef.response(200.0, rate_hz), (1.0, 0.0));
        assert_eq!(nef.response(340.0, rate_hz), (1.0, 0.0));
        assert_eq!(nef.mag_sq(200.0, rate_hz), 1.0);
        assert_eq!(nef.mag_sq(340.0, rate_hz), 1.0);
        // Deep attenuation at the notch center below Nyquist.
        assert!((10.0 * nef.mag_sq(60.0, rate_hz).log10() + 40.0).abs() < 0.05);

        let lpf = [lpf_biquad(100.0, gyro_hz).unwrap()];
        let nef_bq = [nef.biquad(rate_hz).unwrap()];
        let freqs = [60.0, 300.0];
        let (tot_db, _) = cascade_bode_opts(&[(&lpf, gyro_hz), (&nef_bq, rate_hz)], &freqs, true, false);
        let (lpf_db, _) = cascade_bode_opts(&[(&lpf, gyro_hz)], &freqs, true, false);
        // At 60 Hz (< 200 Hz) the NEF adds ~-40 dB; at 300 Hz (>= 200 Hz) only the LPF applies.
        assert!((tot_db[0] - (lpf_db[0] - 40.0)).abs() < 0.05, "{tot_db:?} vs {lpf_db:?}");
        assert!((tot_db[1] - lpf_db[1]).abs() < 1e-12, "{tot_db:?} vs {lpf_db:?}");
    }

    #[test]
    fn switch_notch_preserves_edits_and_shares_filter() {
        let mut roll = None;
        let mut kept = None;
        // Turning on with no logged filter picks the free filter index.
        switch_notch(&mut roll, &mut kept, None, Some(3), &[None, None, None]);
        assert_eq!(roll.unwrap().index, 3);
        roll.as_mut().unwrap().freq_hz = 55.0;
        // Turning off stashes edits; turning on restores them.
        switch_notch(&mut roll, &mut kept, None, Some(3), &[None, None, None]);
        assert_eq!(roll, None);
        assert_eq!(kept.unwrap().freq_hz, 55.0);
        switch_notch(&mut roll, &mut kept, None, Some(3), &[None, None, None]);
        assert_eq!(roll.unwrap().freq_hz, 55.0);

        // Sharing an index adopts the other axis's current settings.
        let edited_pitch = Some(ControllerNotch { index: 3, freq_hz: 72.0, q: 3.0, att_db: 35.0 });
        let mut roll2 = None;
        let mut kept2 = None;
        switch_notch(&mut roll2, &mut kept2, None, Some(3), &[None, edited_pitch, None]);
        assert_eq!(roll2, edited_pitch);
    }

    #[test]
    fn nef_export_off_prefix_detection_and_free_filters() {
        // Unticking NEF when has_notches is true emits NEF,0 in RatePidConfig::to_param_text.
        let mut cfg = RatePidConfig { has_notches: true, ..Default::default() };
        cfg.axis_mut(RatePidAxis::Roll).nef = None;
        let text = cfg.to_param_text();
        assert!(text.contains("ATC_RAT_RLL_NEF,0\n"), "{text}");
        // Reloading over a log that had Roll NEF turns it off.
        let log = log_with(&[
            ("SCHED_LOOP_RATE", 400.0),
            ("ATC_RAT_RLL_NEF", 1.0),
            ("FILT1_TYPE", 1.0),
            ("FILT1_NOTCH_FREQ", 60.0),
        ]);
        let file = crate::params::parse_param_file(&text);
        let (reloaded, _, _) = RatePidConfig::from_param_file_with_log(&file, Some(&log), None);
        assert_eq!(reloaded.axis(RatePidAxis::Roll).nef, None);

        // QuadPlane NEF-only file detects Q_A_RAT_RLL_ prefix without any P/I/D gains.
        let qp_text = "Q_A_RAT_RLL_NEF,2\nFILT2_TYPE,1\nFILT2_NOTCH_FREQ,60\nPSC_D_ACC_NEF,3\n";
        let qp_file = crate::params::parse_param_file(qp_text);
        let (qp_cfg, _, nef_used) = RatePidConfig::from_param_file_with_log(&qp_file, None, None);
        assert_eq!(qp_cfg.axis(RatePidAxis::Roll).prefix, "Q_A_RAT_RLL_");
        assert_eq!(qp_cfg.axis(RatePidAxis::Roll).nef.unwrap().index, 2);
        // Position-controller PSC_D_ACC_NEF must not be counted.
        assert_eq!(nef_used, 3, "only Q_A_RAT_RLL_NEF, FILT2_TYPE, FILT2_NOTCH_FREQ");

        // free_filters_in excludes NTF target notches and non-zero FILTn_TYPE across file + log.
        let ntf_log = log_with(&[
            ("FILT1_TYPE", 1.0),
            ("FILT2_TYPE", 0.0),
            ("FILT3_TYPE", 0.0),
            ("FILT4_TYPE", 0.0),
            ("ATC_RAT_RLL_NTF", 2.0),
            ("PSC_D_ACC_NEF", 3.0),
        ]);
        let extra = crate::params::parse_param_file("FILT4_TYPE,1\n");
        let free = ControllerNotch::free_filters_in(Some(&extra), Some(&ntf_log));
        assert!(!free.contains(&1));
        assert!(!free.contains(&2));
        assert!(!free.contains(&3));
        assert!(!free.contains(&4));
    }
}
