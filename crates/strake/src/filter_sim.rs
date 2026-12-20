//! ArduPilot gyro filter simulator: `INS_GYRO_FILTER` low-pass plus the two harmonic notch
//! filters (`INS_HNTCH_*`, `INS_HNTC2_*`), including dynamic center-frequency tracking.
//!
//! Mirrors the firmware (ArduPilot `master`, checked Dec 2026):
//! - `libraries/Filter/LowPassFilter2p.cpp` `DigitalBiquadFilter::compute_params`
//! - `libraries/Filter/NotchFilter.cpp` `calculate_A_and_Q`, `init_with_A_and_Q`
//! - `libraries/Filter/HarmonicNotchFilter.cpp` `init`, `update`, `set_center_frequency`
//! - `libraries/AP_Vehicle/AP_Vehicle.cpp` `update_dynamic_notch`, `update_throttle_notch`
//!
//! and follows the ArduPilot WebTools Filter Review for which log fields feed tracking.
//! Not modeled: the 5%-per-update slew limit on dynamic notch moves, and per-motor
//! throttle notches (multi-source throttle mode falls back to the average throttle).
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

/// One harmonic notch filter's parameters (`INS_HNTCH_*` or `INS_HNTC2_*`).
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

impl NotchConfig {
    /// Read a notch from `log` using `prefix` (`"INS_HNTCH"` or `"INS_HNTC2"`).
    pub fn from_log(log: &Log, prefix: &str) -> Self {
        let get = |suffix: &str| log.params.get(&format!("{prefix}_{suffix}")).map(|x| x.value);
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

fn fmt_param(v: f64) -> String {
    // Parameters are floats on the vehicle: drop f64 noise such as 0.30000000000000004.
    let s = format!("{:.6}", v as f32);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.into()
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
pub fn notch_biquad(center_hz: f64, a: f64, q: f64, sample_rate_hz: f64) -> Option<Biquad> {
    if !(center_hz > 0.0 && center_hz < 0.5 * sample_rate_hz && q > 0.0) {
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
            spread: cfg.bw_hz / (32.0 * center),
            min_freq: cfg.freq_hz * cfg.fm_rat,
            composite,
            harmonics: cfg.harmonics,
            low_as_min: cfg.has_opt(opts::LOW_AS_MIN),
            fs: sample_rate_hz,
        })
    }

    /// The notches running when the tracked centers are `centers` (`HarmonicNotchFilter::update`).
    pub fn active(&self, centers: &[f64]) -> Vec<ActiveNotch> {
        let nyquist_limit = self.fs * HARMONIC_NYQUIST_CUTOFF;
        let mut out = Vec::new();
        for h in 0..MAX_HARMONICS {
            if self.harmonics & (1 << h) == 0 {
                continue;
            }
            let mul = h + 1;
            for &c in centers {
                let c = if c.is_finite() { c.clamp(0.0, nyquist_limit) } else { 0.0 };
                let mut push = |spread_mul: f64| {
                    if let Some(n) = self.set_center(c, spread_mul, mul) {
                        out.push(n);
                    }
                };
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
        out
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
        notch_biquad(f, a, self.q, self.fs).map(|_| ActiveNotch { center_hz: f, a, harmonic })
    }

    /// Biquads for the given tracked centers.
    pub fn biquads(&self, centers: &[f64]) -> Vec<Biquad> {
        self.active(centers).iter().filter_map(|n| notch_biquad(n.center_hz, n.a, self.q, self.fs)).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FilterConfig {
    /// `INS_GYRO_FILTER` (Hz); 0 disables the low-pass filter.
    pub gyro_lpf_hz: f64,
    /// Primary harmonic notch (`INS_HNTCH_*`).
    pub notch1: NotchConfig,
    /// Secondary harmonic notch (`INS_HNTC2_*`).
    pub notch2: NotchConfig,
}

impl Default for FilterConfig {
    fn default() -> Self {
        FilterConfig { gyro_lpf_hz: 20.0, notch1: NotchConfig::default(), notch2: NotchConfig::default() }
    }
}

/// Built filters for one sample rate: build once, then evaluate at many frequencies/times.
pub struct FilterBank {
    pub lpf: Option<Biquad>,
    pub notch1: Option<HarmonicNotch>,
    pub notch2: Option<HarmonicNotch>,
}

impl FilterBank {
    /// All biquads with Notch 1 / Notch 2 tracking `n1` / `n2`.
    pub fn biquads(&self, n1: &[f64], n2: &[f64]) -> Vec<Biquad> {
        let mut out: Vec<Biquad> = self.lpf.into_iter().collect();
        if let Some(n) = &self.notch1 {
            out.extend(n.biquads(n1));
        }
        if let Some(n) = &self.notch2 {
            out.extend(n.biquads(n2));
        }
        out
    }
}

impl FilterConfig {
    /// Read the filter settings from a log's `INS_*` parameters, with firmware defaults.
    pub fn from_log(log: &Log) -> Self {
        FilterConfig {
            gyro_lpf_hz: log.params.get("INS_GYRO_FILTER").map_or(20.0, |x| x.value),
            notch1: NotchConfig::from_log(log, "INS_HNTCH"),
            notch2: NotchConfig::from_log(log, "INS_HNTC2"),
        }
    }

    pub fn bank(&self, sample_rate_hz: f64) -> FilterBank {
        FilterBank {
            lpf: lpf_biquad(self.gyro_lpf_hz, sample_rate_hz),
            notch1: HarmonicNotch::new(&self.notch1, sample_rate_hz),
            notch2: HarmonicNotch::new(&self.notch2, sample_rate_hz),
        }
    }

    /// `(mag_db, unwrapped_phase_deg)` of `biquads` across `freqs`.
    pub fn bode(biquads: &[Biquad], freqs: &[f64], sample_rate_hz: f64) -> (Vec<f64>, Vec<f64>) {
        let mut mag_db = Vec::with_capacity(freqs.len());
        let mut phase = Vec::with_capacity(freqs.len());
        let mut prev_raw = 0.0f64;
        let mut offset = 0.0f64;
        for (i, &f) in freqs.iter().enumerate() {
            let h = cascade_response(biquads, &ZTerms::new(f, sample_rate_hz));
            mag_db.push(20.0 * h.0.hypot(h.1).max(1e-6).log10());
            let p = h.1.atan2(h.0).to_degrees();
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
        }
        (mag_db, phase)
    }

    /// All filter parameters in ArduPilot `.param` format. Both notches are written, so
    /// turning one off here turns it off on the vehicle too.
    pub fn to_param_text(&self) -> String {
        let mut out = format!("INS_GYRO_FILTER,{}\n", fmt_param(self.gyro_lpf_hz));
        out.push_str(&self.notch1.to_param_lines("INS_HNTCH"));
        out.push_str(&self.notch2.to_param_lines("INS_HNTC2"));
        out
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
    log.params.get("INS_GYRO_RATE").map(|p| 1000.0 * 2f64.powi(p.value.round().clamp(0.0, 3.0) as i32))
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
        if self.t.is_empty() {
            return Vec::new();
        }
        let i = self.t.partition_point(|&x| x < t);
        self.sources
            .iter()
            .map(|s| {
                if i == 0 {
                    s[0]
                } else if i >= self.t.len() {
                    s[self.t.len() - 1]
                } else {
                    let (t0, t1) = (self.t[i - 1], self.t[i]);
                    let f = ((t - t0) / (t1 - t0).max(1e-12)).clamp(0.0, 1.0);
                    s[i - 1] + f * (s[i] - s[i - 1])
                }
            })
            .collect()
    }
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
            // As the WebTools: RATE.AOut, else Copter's CTUN.ThO.
            let (tbl, col) = if log.messages.get("RATE").and_then(|t| t.num("AOut")).is_some() {
                ("RATE", "AOut")
            } else {
                ("CTUN", "ThO")
            };
            let t = log.messages.get(tbl).ok_or("throttle tracking needs RATE.AOut or CTUN.ThO in the log")?;
            let (time, vals) = window(t, col, t0, t1).ok_or("throttle tracking: no throttle samples in range")?;
            let f = vals.iter().map(|&thr| base * (thr.max(0.0) / r).sqrt()).collect();
            let note = multi.then(|| "Per-motor throttle notches are not simulated; using the average throttle".into());
            Ok(Some(Tracking { label: format!("{tbl}.{col}"), note, t: time, sources: vec![f] }))
        }
        NotchMode::Rpm | NotchMode::Rpm2 => {
            let inst = if notch.mode == NotchMode::Rpm { 0 } else { 1 };
            // Newer logs: one RPM instance per sensor with RPM and H (health) fields.
            let per_inst = log.messages.values().find(|t| t.base == "RPM" && t.instance == Some(inst as _));
            let (label, time, rpm) = if let Some(t) = per_inst.filter(|t| t.num("RPM").is_some()) {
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
                .filter(|t| t.base == "ESC" && t.num("RPM").is_some())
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
                    log.messages.values().filter(|t| t.base == "FTN2" && t.num("PkX").is_some()).collect();
                if !peaks.is_empty() {
                    let mut srcs = Vec::new();
                    let mut time_out = None;
                    for p in &peaks {
                        let Some((time, px)) = window(p, "PkX", t0, t1) else { continue };
                        let py = window(p, "PkY", t0, t1).map(|w| w.1).unwrap_or_else(|| px.clone());
                        let ex = window(p, "EnX", t0, t1).map(|w| w.1);
                        let ey = window(p, "EnY", t0, t1).map(|w| w.1);
                        let f: Vec<f64> = (0..time.len())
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
    fn reads_params_with_firmware_defaults() {
        let log = log_with(&[
            ("INS_GYRO_FILTER", 35.0),
            ("INS_HNTCH_ENABLE", 1.0),
            ("INS_HNTCH_MODE", 1.0),
            ("INS_HNTCH_OPTS", 17.0),
        ]);
        let cfg = FilterConfig::from_log(&log);
        assert_eq!(cfg.gyro_lpf_hz, 35.0);
        assert_eq!(cfg.notch1.harmonics, 3);
        assert_eq!(cfg.notch1.ref_val, 0.0);
        assert!(!cfg.notch1.is_dynamic(), "REF 0 keeps the notch at FREQ");
        assert_eq!(cfg.notch1.composite(), 2, "double wins over triple");
        let text = cfg.to_param_text();
        assert!(text.contains("INS_HNTCH_OPTS,17\n"));
        assert!(text.contains("INS_HNTC2_ENABLE,0\n"), "a disabled notch is still written");
        assert!(text.contains("INS_HNTCH_FM_RAT,1\n"));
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
        let cfg =
            FilterConfig { gyro_lpf_hz: 25.0, notch1: notch(100.0, 30.0, 30.0, 1), notch2: NotchConfig::default() };
        let bq = cfg.bank(1000.0).biquads(&[100.0], &[]);
        let freqs: Vec<f64> = (1..=400).map(|i| i as f64).collect();
        let (mag, phase) = FilterConfig::bode(&bq, &freqs, 1000.0);
        for w in phase.windows(2) {
            assert!((w[1] - w[0]).abs() < 180.0, "phase jump: {} -> {}", w[0], w[1]);
        }
        assert!(mag[0] > -1.0 && mag[399] < -20.0);
    }
}
