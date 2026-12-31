//! Analytic Tune pane: estimates the aircraft plant frequency response from `RATE`
//! (over the `SIDD` stretch when present), or from `SIDP` for fixed-wing Plane, and predicts how changes to rate-PID gains,
//! feedforward, `FLTE`/`FLTD`/`FLTT`, the `NEF`/`NTF` notches, `ANG_P`, and `INS_GYRO_FILTER` affect the open-loop
//! and closed-loop rate and attitude responses and stability margins.
//!
//! Mirrors ArduPilot WebTools `AnalyticTune/AnalyticTune.js`. Assumes linear dynamics.

use crate::filter_sim::{fmt_param, lpf_biquad, ControllerNotch, ZTerms};
use crate::frf::{c_div, c_mul, db_phase, phase_anchor, Frf, Signal};
use crate::plot_zoom::{decimals, hover_values, ShowZoomable};
use crate::state::{AppState, LogId, LogKey};
use crate::util::{cluster, series_color, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints};
use logcore::Log;
use std::f64::consts::TAU;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

const SEGMENTS: [usize; 5] = [256, 512, 1024, 2048, 4096];
/// The coherence (γ²) over which margins are read.
const COH_MIN_MARGINS: f64 = crate::frf::COH_ANCHOR;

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

    /// The `SIDP` surface output, rate and rate target; `SIDP` has no rudder.
    fn surface_fields(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Axis::Roll => Some(("Aile", "r", "rdes")),
            Axis::Pitch => Some(("Elev", "p", "pdes")),
            Axis::Yaw => None,
        }
    }

    /// Plane's parameters start with this, for the fixed-wing controller.
    fn surface_prefix(self) -> &'static str {
        match self {
            Axis::Roll => "RLL",
            Axis::Pitch => "PTCH",
            Axis::Yaw => "YAW",
        }
    }

    /// The fixed-wing chirps on this axis, as `SID_AXIS` (and `SIDS.Ax`) numbers them: added
    /// to the angle target, and to the surface.
    fn surface_chirps(self) -> &'static [f64] {
        match self {
            Axis::Roll => &[20.0, 22.0],
            Axis::Pitch => &[21.0, 23.0],
            Axis::Yaw => &[],
        }
    }

    /// Rate-controller prefix, angle P and rate feedforward switch: Copter, then QuadPlane.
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

/// The controller analyzed: a QuadPlane has both.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum Controller {
    /// Copter's and QuadPlane's, on the motors (`RATE`).
    Motors,
    /// Plane's fixed-wing one, on the control surfaces (`SIDP`).
    #[default]
    Surfaces,
}

impl Controller {
    /// `wanted` where the log has data for both, else the one it has data for.
    fn of_log(log: &Log, wanted: Controller) -> Controller {
        match (log.messages.contains_key("RATE"), log.messages.contains_key("SIDP")) {
            (true, true) => wanted,
            (_, sidp) => {
                if sidp {
                    Controller::Surfaces
                } else {
                    Controller::Motors
                }
            }
        }
    }
}

/// How the fixed-wing controller scales its gains with airspeed, averaged over the time
/// analyzed (`AP_FW_Controller::run_rate_control`): P, I and D by the speed scaler squared,
/// and FF and D_FF by the scaler over EAS2TAS.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SpeedScale {
    pid: f64,
    ff: f64,
    /// The speed scaler's average, lowest and highest. `SIDP.aspd` holds it, not the airspeed.
    scaler: (f64, f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TuneParams {
    pub prefix: String,
    pub ang_param: String,
    /// The rate controller's: `SCHED_LOOP_RATE`, or the fast rate thread's rate.
    pub loop_rate_hz: f64,
    pub fast_rate: bool,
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
    /// The notches on the error and on the target.
    pub nef: Option<ControllerNotch>,
    pub ntf: Option<ControllerNotch>,
    /// The log's firmware has `NEF` and `NTF`.
    pub has_notches: bool,
    /// The free filters a new `NEF` and `NTF` would use.
    pub new_filters: [Option<u32>; 2],
    /// `ang_param`'s value: the angle P gain, or with `ang_is_tconst` the time constant (s).
    pub ang_p: f64,
    pub ang_is_tconst: bool,
    pub gyro_lpf_hz: f64,
}

impl Default for TuneParams {
    fn default() -> Self {
        Self {
            prefix: "ATC_RAT_RLL_".into(),
            ang_param: "ATC_ANG_RLL_P".into(),
            loop_rate_hz: 400.0,
            fast_rate: false,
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
            nef: None,
            ntf: None,
            has_notches: false,
            new_filters: [None; 2],
            ang_p: 4.5,
            ang_is_tconst: false,
            gyro_lpf_hz: 20.0,
        }
    }
}

impl TuneParams {
    pub fn from_log(log: &Log, axis: Axis, controller: Controller) -> Self {
        match controller {
            Controller::Motors => Self::motors(log, axis),
            Controller::Surfaces => Self::surfaces(log, axis),
        }
    }

    /// Fixed-wing Plane's controller (`AP_FW_Controller::run_angle_control`).
    fn surfaces(log: &Log, axis: Axis) -> Self {
        let get = |n: String| log.params.get(&n).map(|p| p.value);
        let name = axis.surface_prefix();
        // With input shaping the shaped target's rate is fed forward, and an angle P that is
        // set replaces the time constant. Firmware without shaping has neither parameter.
        let shaping = get(format!("{name}2SRV_ACCEL")).is_some_and(|v| v > 0.0);
        let angle_p = get(format!("{name}_ANGLE_P")).filter(|&v| shaping && v > 0.0);
        let (ang_param, ang_p) = match angle_p {
            Some(v) => (format!("{name}_ANGLE_P"), v),
            None => (format!("{name}2SRV_TCONST"), get(format!("{name}2SRV_TCONST")).unwrap_or(0.5)),
        };
        Self {
            ang_param,
            ang_p,
            ang_is_tconst: angle_p.is_none(),
            rate_ff: shaping,
            // The surfaces are always driven from the main loop.
            loop_rate_hz: crate::filter_sim::loop_rate_hz(log),
            fast_rate: false,
            ..Self::with_prefix(log, axis, &format!("{name}_RATE_"))
        }
    }

    /// The angle P gain, 1/s.
    fn angle_gain(&self) -> f64 {
        if self.ang_is_tconst {
            // The firmware's lowest time constant.
            1.0 / self.ang_p.max(0.05)
        } else {
            self.ang_p
        }
    }

    /// With the gains as the fixed-wing controller runs them at the speed flown.
    fn at_speed(&self, scale: Option<SpeedScale>) -> Self {
        let mut p = self.clone();
        if let Some(k) = scale {
            p.p *= k.pid;
            p.i *= k.pid;
            p.d *= k.pid;
            p.ff *= k.ff;
            p.d_ff = p.d_ff.map(|v| v * k.ff);
        }
        p
    }

    fn motors(log: &Log, axis: Axis) -> Self {
        let get = |n: &str| log.params.get(n).map(|p| p.value);
        let (prefix, ang_param, ff_enab) = axis
            .prefixes()
            .iter()
            .copied()
            .find(|(p, _, _)| get(&format!("{p}P")).is_some())
            .unwrap_or(axis.prefixes()[0]);
        Self {
            ang_param: ang_param.into(),
            ang_p: get(ang_param).unwrap_or(4.5),
            rate_ff: get(ff_enab).is_none_or(|v| v != 0.0),
            ..Self::with_prefix(log, axis, prefix)
        }
    }

    /// The rate controller's parameters, and what doesn't depend on the kind of controller.
    fn with_prefix(log: &Log, axis: Axis, prefix: &str) -> Self {
        let get = |n: &str| log.params.get(n).map(|p| p.value);
        let gyro = crate::filter_sim::gyro_filter_rate(log, 0);
        let fast = crate::filter_sim::fast_rate_hz(&get, gyro);
        let loop_rate_hz = fast.unwrap_or_else(|| crate::filter_sim::loop_rate_hz(log));
        let gyro_rate_hz = gyro.unwrap_or(2000.0);
        let def = Self::default();
        // Each axis takes filters of its own while there are enough, so that the files
        // exported for two axes don't both set the same one.
        let free = ControllerNotch::free_filters(log);
        let last = crate::filter_sim::last_filter(Some(log));
        let first = match axis {
            Axis::Roll => 0,
            Axis::Pitch => 2,
            Axis::Yaw => 4,
        };
        let new_filters = [first, first + 1].map(|k| (!free.is_empty()).then(|| free[k % free.len()]));
        Self {
            prefix: prefix.into(),
            loop_rate_hz,
            fast_rate: fast.is_some(),
            gyro_rate_hz,
            p: get(&format!("{prefix}P")).unwrap_or(def.p),
            i: get(&format!("{prefix}I")).unwrap_or(def.i),
            d: get(&format!("{prefix}D")).unwrap_or(def.d),
            ff: get(&format!("{prefix}FF")).unwrap_or(0.0),
            d_ff: get(&format!("{prefix}D_FF")),
            flte_hz: get(&format!("{prefix}FLTE")).unwrap_or(0.0),
            fltd_hz: get(&format!("{prefix}FLTD")).unwrap_or(20.0),
            fltt_hz: get(&format!("{prefix}FLTT")).unwrap_or(20.0),
            nef: ControllerNotch::from_params(&get, &format!("{prefix}NEF"), last),
            ntf: ControllerNotch::from_params(&get, &format!("{prefix}NTF"), last),
            has_notches: get(&format!("{prefix}NEF")).is_some(),
            new_filters,
            gyro_lpf_hz: get("INS_GYRO_FILTER").unwrap_or(20.0),
            ..def
        }
    }

    pub fn to_param_text(&self) -> String {
        let p = &self.prefix;
        let d_ff = self.d_ff.map_or(String::new(), |v| format!("{p}D_FF,{}\n", fmt_param(v)));
        // (one filter can be both notches)
        let ntf = self.ntf.filter(|t| self.nef.is_none_or(|e| e.index != t.index));
        let notches: String = [self.nef, ntf]
            .into_iter()
            .flatten()
            .map(|n| format!("FILT{}_TYPE,1\n{}", n.index, n.to_param_lines()))
            .collect();
        let index = |n: Option<ControllerNotch>| n.map_or(0, |n| n.index);
        let picks = if self.has_notches {
            format!("{p}NEF,{}\n{p}NTF,{}\n", index(self.nef), index(self.ntf))
        } else {
            String::new()
        };
        d_ff + &notches
            + &picks
            + &format!(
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

#[derive(Clone, Debug)]
pub struct PredictedLoops {
    pub rate_closed: (Vec<f64>, Vec<f64>),
    pub rate_open: (Vec<f64>, Vec<f64>),
    pub att_closed: (Vec<f64>, Vec<f64>),
    pub plant_eff: (Vec<f64>, Vec<f64>),
}

pub fn predict_responses(plant: &Frf, params: &TuneParams, logged_gyro_lpf_hz: f64) -> PredictedLoops {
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
        // Error and target each pass their notch, then their low-pass (`AC_PID::update_all`).
        let notch = |n: Option<ControllerNotch>| n.map_or((1.0, 0.0), |n| n.response(f, fs));
        let e_f = c_mul(notch(params.nef), lpf_1p(f, fs, params.flte_hz));
        let d_f = c_mul(e_f, lpf_1p(f, fs, params.fltd_hz));
        let t_f = c_mul(notch(params.ntf), lpf_1p(f, fs, params.fltt_hz));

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
        let ang = c_mul(c_div(z, (z.0 - 1.0, z.1)), (params.angle_gain() / fs, 0.0));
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
        rate_closed: db_phase(&rc, a),
        rate_open: db_phase(&ro, a),
        att_closed: db_phase(&ac, a),
        plant_eff: db_phase(&pe, a),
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
    /// For a log with both.
    pub controller: Controller,
    pub view: LoopView,
    /// `None` is Auto.
    pub segment_len: Option<usize>,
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
            controller: Controller::default(),
            view: LoopView::RateClosed,
            segment_len: None,
            log_freq: true,
            armed_only: true,
            plot_range_only: false,
            marks: true,
        }
    }
}

type CacheKey = (LogKey, (Axis, Controller), Option<usize>, bool, Option<(u64, u64)>, crate::time_filter::FilterKey);
type PlantOutput = Result<Plant, String>;

/// The measured plant.
struct Plant {
    frf: Frf,
    window: (f64, f64),
    /// Fixed wing only.
    speed: Option<SpeedScale>,
}

pub struct AnalyticTuneState {
    axis: Axis,
    controller: Controller,
    view: LoopView,
    segment_len: Option<usize>,
    log_freq: bool,
    armed_only: bool,
    plot_range_only: bool,
    /// Crossover markers on the Rate OL view.
    marks: bool,
    params: TuneParams,
    params_for: Option<(LogId, Axis, Controller)>,
    /// The `NEF` and `NTF` notches switched off, as they were left.
    notches_off: [Option<ControllerNotch>; 2],
    shown: Option<(CacheKey, PlantOutput)>,
    job: Option<(CacheKey, Receiver<PlantOutput>)>,
    settle: crate::util::Settle<CacheKey>,
    /// Fit was pressed: the plots show everything on the next frame.
    fit: bool,
}

impl Default for AnalyticTuneState {
    fn default() -> Self {
        let p = Prefs::default();
        Self {
            axis: p.axis,
            controller: p.controller,
            view: p.view,
            segment_len: p.segment_len,
            log_freq: p.log_freq,
            armed_only: p.armed_only,
            plot_range_only: p.plot_range_only,
            marks: p.marks,
            params: TuneParams::default(),
            params_for: None,
            notches_off: [None; 2],
            shown: None,
            job: None,
            settle: Default::default(),
            fit: false,
        }
    }
}

impl AnalyticTuneState {
    /// The axis's rate target, rate and controller output (RATE or SIDP): the plant is output
    /// to rate.
    pub fn plot_sources(&self, log: &Log) -> Option<crate::tool_sources::Sources> {
        use crate::tool_sources::{field, Sources};
        let (msg, names) = match Controller::of_log(log, self.controller) {
            Controller::Motors => {
                let (out, rate) = self.axis.rate_fields();
                ("RATE", [format!("{rate}Des"), rate.into(), out.into()])
            }
            Controller::Surfaces => {
                let (out, rate, target) = self.axis.surface_fields()?;
                ("SIDP", [target.into(), rate.into(), out.into()])
            }
        };
        let fields = names.iter().filter_map(|f| field(log, msg, f)).collect();
        Sources::new(format!("Analytic Tune: {:?}", self.axis), fields)
    }

    pub fn prefs(&self) -> Prefs {
        Prefs {
            axis: self.axis,
            controller: self.controller,
            view: self.view,
            segment_len: self.segment_len,
            log_freq: self.log_freq,
            armed_only: self.armed_only,
            plot_range_only: self.plot_range_only,
            marks: self.marks,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.axis = p.axis;
        self.controller = p.controller;
        self.view = p.view;
        self.segment_len = p.segment_len.filter(|n| SEGMENTS.contains(n));
        self.log_freq = p.log_freq;
        self.armed_only = p.armed_only;
        self.plot_range_only = p.plot_range_only;
        self.marks = p.marks;
    }
}

fn compute_plant(
    log: &Log,
    axis: Axis,
    seg_len: Option<usize>,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
) -> PlantOutput {
    let (in_col, out_col) = axis.rate_fields();
    let rate = log
        .messages
        .get("RATE")
        .filter(|t| t.has_num(in_col) && t.has_num(out_col))
        .ok_or_else(|| format!("No RATE.{in_col} / RATE.{out_col} messages in this log."))?;
    let vx = rate.num(in_col).unwrap();
    let vy = rate.num(out_col).unwrap();
    let x = Signal { name: "RATE", time: &rate.time, values: &vx };
    let y = Signal { name: "RATE", time: &rate.time, values: &vy };
    let mut runs = crate::frf::resampled_runs(log, x, y, armed_only, window_override, kept)?;
    // RATE logs deg/s; the rate PID works in rad/s (WebTools scales by 0.01745 too).
    for (_, ys) in &mut runs.runs {
        ys.iter_mut().for_each(|y| *y = y.to_radians());
    }
    Ok(Plant { frf: runs.welch_h1(seg_len)?, window: runs.window, speed: None })
}

/// The time fixed-wing chirps on `axis` ran, each from its `SIDS` to the next one or the end
/// of `SIDP` (the gap between chirps is a dropout, which [`crate::frf`] skips).
fn chirp_spans(log: &Log, axis: Axis, sidp_time: &[f64]) -> Vec<(f64, f64)> {
    let Some((t, ax)) = log.messages.get("SIDS").and_then(|t| Some((t, t.num("Ax")?))) else { return Vec::new() };
    let last = sidp_time.last().copied().unwrap_or(f64::NEG_INFINITY);
    (0..t.time.len())
        .filter(|&i| axis.surface_chirps().contains(&ax[i]))
        .filter_map(|i| {
            let next = t.time.get(i + 1).copied().unwrap_or(f64::INFINITY);
            let rows = sidp_time.partition_point(|&s| s < next);
            Some((t.time[i], (*sidp_time.get(rows.checked_sub(1)?)?).min(last)))
        })
        .filter(|(a, b)| b > a)
        .collect()
}

/// The plant from the control surface to the rate, from `SIDP`: over the axis's own chirps
/// unless `window_override` gives the time.
fn compute_surface_plant(
    log: &Log,
    axis: Axis,
    seg_len: Option<usize>,
    armed_only: bool,
    window_override: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
) -> PlantOutput {
    let (in_col, out_col, _) = axis.surface_fields().ok_or("SIDP has no rudder output or yaw rate to analyze.")?;
    let sidp = log
        .messages
        .get("SIDP")
        .filter(|t| t.has_num(in_col) && t.has_num(out_col))
        .ok_or_else(|| format!("No SIDP.{in_col} / SIDP.{out_col} messages in this log."))?;
    // Another axis's chirp only adds noise to this one's.
    let chirps = if window_override.is_none() { chirp_spans(log, axis, &sidp.time) } else { Vec::new() };
    let others = || log.messages.get("SIDS").is_some_and(|t| t.has_num("Ax") && !t.time.is_empty());
    if window_override.is_none() && chirps.is_empty() && others() {
        let [target, surface] = axis.surface_chirps() else { return Err("No chirp on this axis.".into()) };
        return Err(format!(
            "No {} chirp in this log (SID_AXIS {target} or {surface}). To analyze other flying, zoom the plots to it \
             and turn on Plot range only.",
            format!("{axis:?}").to_lowercase()
        ));
    }
    let window = window_override.or_else(|| Some((chirps.first()?.0, chirps.last()?.1)));
    let kept = match (kept, chirps.is_empty()) {
        (k, true) => k.map(<[_]>::to_vec),
        (Some(k), false) => Some(crate::time_filter::intersect(k, &chirps)),
        (None, false) => Some(chirps),
    };
    let kept = kept.as_deref();

    // Degrees of surface to deg/s: the controller works in radians of both, so no conversion.
    let (vx, vy) = (sidp.num(in_col).unwrap(), sidp.num(out_col).unwrap());
    let x = Signal { name: "SIDP", time: &sidp.time, values: &vx };
    let y = Signal { name: "SIDP", time: &sidp.time, values: &vy };
    let runs = crate::frf::resampled_runs(log, x, y, armed_only, window, kept)?;
    let mut frf = runs.welch_h1(seg_len)?;
    // Plane logs SIDP before it runs the controllers (`Plane::stabilize`), so each row has
    // the rate just measured and the surface output of the loop before. The controller
    // answers that rate one loop later than the log shows.
    let dt = 1.0 / crate::filter_sim::loop_rate_hz(log);
    for i in 0..frf.freq.len() {
        let w = TAU * frf.freq[i] * dt;
        (frf.h_re[i], frf.h_im[i]) = c_mul((frf.h_re[i], frf.h_im[i]), (w.cos(), -w.sin()));
    }
    let speed = speed_scale(sidp, runs.window, kept);
    Ok(Plant { frf, window: runs.window, speed })
}

/// The gains' scaling over `window`, where `kept`.
fn speed_scale(sidp: &logcore::MsgTable, window: (f64, f64), kept: Option<&[(f64, f64)]>) -> Option<SpeedScale> {
    let (scaler, eas2tas) = (sidp.num("aspd")?, sidp.num("eastas")?);
    let (mut n, mut sum, mut pid, mut ff) = (0.0, 0.0, 0.0, 0.0);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for (i, &t) in sidp.time.iter().enumerate() {
        let (s, e) = (scaler[i], eas2tas[i]);
        if t < window.0
            || t > window.1
            || !crate::time_filter::shows(kept, t)
            || !(s > 0.0 && s.is_finite() && e > 0.0 && e.is_finite())
        {
            continue;
        }
        n += 1.0;
        sum += s;
        pid += s * s;
        ff += s / e;
        lo = lo.min(s);
        hi = hi.max(s);
    }
    (n > 0.0).then_some(SpeedScale { pid: pid / n, ff: ff / n, scaler: (sum / n, lo, hi) })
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

/// A number with its label, which names it for a screen reader too.
fn named_value(ui: &mut egui::Ui, name: &str, hover: impl Into<egui::WidgetText>, value: egui::DragValue<'_>) {
    let label = ui.label(name).on_hover_text(hover);
    ui.add(value).labelled_by(label.id);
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

/// The controller's notches, each with a checkbox and, while on, its values to edit.
fn notches_ui(ui: &mut egui::Ui, p: &mut TuneParams, off: &mut [Option<ControllerNotch>; 2], logged: &TuneParams) {
    let new = p.new_filters;
    let logged_prefix = logged.prefix.as_str();
    let [nef_off, ntf_off] = off;
    let check = |ui: &mut egui::Ui,
                 slot: &mut Option<ControllerNotch>,
                 kept: &mut Option<ControllerNotch>,
                 logged: Option<ControllerNotch>,
                 new: Option<u32>,
                 other: Option<ControllerNotch>,
                 name: &str,
                 what: &str| {
        let mut on = slot.is_some();
        // The filter in use, or the one ticking it would use.
        let filter = slot.or(*kept).or(logged).map(|n| n.index).or(new);
        let r = ui.add_enabled(filter.is_some(), egui::Checkbox::new(&mut on, name));
        let r = match filter {
            Some(n) => r.on_hover_text(format!("{what} ({}{name}): filter {n} (FILT{n}_NOTCH_*)", logged_prefix)),
            None => r.on_disabled_hover_text("Every filter (FILTn) this firmware can use is taken"),
        };
        if r.changed() {
            crate::filter_sim::switch_notch(slot, kept, logged, new, &[other]);
        }
    };
    cluster(ui, "Error notch", |ui| {
        check(ui, &mut p.nef, nef_off, logged.nef, new[0], p.ntf, "NEF", "Notch on the error");
        if let Some(n) = &mut p.nef {
            n.values_ui(ui);
        }
    });
    cluster(ui, "Target notch", |ui| {
        check(ui, &mut p.ntf, ntf_off, logged.ntf, new[1], p.nef, "NTF", "Notch on the target");
        // One filter can be both notches: then it is edited once.
        if p.nef.zip(p.ntf).is_some_and(|(e, t)| e.index == t.index) {
            p.ntf = p.nef;
            ui.label(RichText::new("same filter as NEF").small().weak());
        } else if let Some(n) = &mut p.ntf {
            n.values_ui(ui);
        }
    });
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(cur) = st.current_log() else {
        crate::util::empty_pane(ui, "Open a DataFlash log with RATE or SIDP data to run Analytic Tune.");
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
    let sources_request = &mut st.plot_sources_request;
    let at = &mut st.analytic_tune;
    let has_both = log_arc.messages.contains_key("RATE") && log_arc.messages.contains_key("SIDP");

    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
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
                        "Predicted attitude closed-loop response (with the target rate fed forward when ATC_RATE_FF_ENAB, or fixed-wing input shaping, is on)",
                    ),
                    (LoopView::Plant, "Plant", "Identified aircraft plant response"),
                ],
            );
        });
        if has_both {
            cluster(ui, "Controller", |ui| {
                crate::util::segmented_value(
                    ui,
                    &mut at.controller,
                    &[
                        (Controller::Surfaces, "Fixed wing", "The control surfaces' controller, from SIDP"),
                        (Controller::Motors, "VTOL", "The motors' controller, from RATE"),
                    ],
                );
            });
        }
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
        crate::tool_hints::data_group(
            ui,
            &mut at.armed_only,
            &mut at.plot_range_only,
            sources_request,
            crate::tool_sources::Tool::AnalyticTune,
            |_| {},
        );
        cluster(ui, "Analysis", |ui| {
            let used = at.shown.as_ref().and_then(|(_, r)| Some(2 * r.as_ref().ok()?.frf.freq.len()));
            crate::tool_hints::segment_length_or_auto(ui, "at-seg", &mut at.segment_len, used, &SEGMENTS);
        });
        cluster(ui, "Axes", |ui| {
            ui.checkbox(&mut at.log_freq, "Log frequency");
            crate::tool_hints::fit_button(ui, &mut at.fit);
        });
    });

    // After the axis buttons, so a switch reads the new axis's parameters this frame.
    let at = &mut st.analytic_tune;
    let controller = Controller::of_log(&log_arc, at.controller);
    if at.params_for != Some((log_id, at.axis, controller)) {
        at.params = TuneParams::from_log(&log_arc, at.axis, controller);
        at.params_for = Some((log_id, at.axis, controller));
        at.notches_off = [None; 2];
    }
    let base_params = TuneParams::from_log(&log_arc, at.axis, controller);
    let range_opt = crate::tool_hints::pane_range(st, st.analytic_tune.plot_range_only);
    let win_log = range_opt
        .filter(|(from, _)| *from == crate::tool_hints::RangeFrom::PlotView)
        .map(|(_, (a, b))| (a - offset, b - offset));
    // The plots' filter goes with their range, as in MAGFit and PID Review.
    let use_plot = st.analytic_tune.plot_range_only;
    let filter = if use_plot { st.shared.filter.clone() } else { Default::default() };
    let filter_key = filter.key();
    let at = &mut st.analytic_tune;
    let key: CacheKey = (
        log_key,
        (at.axis, controller),
        at.segment_len,
        at.armed_only,
        win_log.map(|(a, b)| (a.to_bits(), b.to_bits())),
        filter_key,
    );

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
        let seg = at.segment_len;
        let armed = at.armed_only;
        let jk = key.clone();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let kept = crate::time_filter::of_log(&filter, &log_arc);
            let res = crate::util::guarded("Analytic Tune", || {
                let compute = match controller {
                    Controller::Motors => compute_plant,
                    Controller::Surfaces => compute_surface_plant,
                };
                compute(&log_arc, axis, seg, armed, win_log, kept.as_deref())
            });
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        at.job = Some((jk, rx));
    }

    if at.job.is_some() || !up_to_date {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Estimating plant response…");
        });
    }

    let Some((shown_key, res)) = &at.shown else { return };
    let (plant, window, speed) = match res {
        Ok(o) => (&o.frf, o.window, o.speed),
        Err(e) => {
            ui.label(RichText::new(e).color(ui.visuals().warn_fg_color));
            return;
        }
    };

    let edited = at.params != base_params;
    let pred = predict_responses(plant, &at.params.at_speed(speed), base_params.gyro_lpf_hz);
    let orig = edited.then(|| predict_responses(plant, &base_params.at_speed(speed), base_params.gyro_lpf_hz));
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
            cluster(ui, "Gains", |ui| {
                named_value(
                    ui,
                    "P",
                    format!("{pfx}P"),
                    egui::DragValue::new(&mut p.p).range(0.0..=5.0).speed(0.005).max_decimals(4),
                );
                named_value(
                    ui,
                    "I",
                    format!("{pfx}I"),
                    egui::DragValue::new(&mut p.i).range(0.0..=5.0).speed(0.005).max_decimals(4),
                );
                named_value(
                    ui,
                    "D",
                    format!("{pfx}D"),
                    egui::DragValue::new(&mut p.d).range(0.0..=0.5).speed(0.0005).max_decimals(5),
                );
                named_value(
                    ui,
                    "FF",
                    format!("{pfx}FF"),
                    egui::DragValue::new(&mut p.ff).range(0.0..=5.0).speed(0.005).max_decimals(4),
                );
                if let Some(d_ff) = &mut p.d_ff {
                    named_value(
                        ui,
                        "D_FF",
                        format!("{pfx}D_FF"),
                        egui::DragValue::new(d_ff).range(0.0..=0.1).speed(0.0002).max_decimals(5),
                    );
                }
                if p.ang_is_tconst {
                    let v = egui::DragValue::new(&mut p.ang_p).range(0.05..=3.0).speed(0.005).max_decimals(3);
                    named_value(
                        ui,
                        "TCONST",
                        format!("{}: the angle P gain is 1 / TCONST", p.ang_param),
                        v.suffix(" s"),
                    );
                } else {
                    named_value(
                        ui,
                        "ANG P",
                        p.ang_param.clone(),
                        egui::DragValue::new(&mut p.ang_p).range(0.0..=20.0).speed(0.1).max_decimals(2),
                    );
                }
            });
            cluster(ui, "Filters", |ui| {
                named_value(
                    ui,
                    "FLTE",
                    format!("{pfx}FLTE"),
                    egui::DragValue::new(&mut p.flte_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"),
                );
                named_value(
                    ui,
                    "FLTD",
                    format!("{pfx}FLTD"),
                    egui::DragValue::new(&mut p.fltd_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"),
                );
                named_value(
                    ui,
                    "FLTT",
                    format!("{pfx}FLTT"),
                    egui::DragValue::new(&mut p.fltt_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"),
                );
                named_value(
                    ui,
                    "Gyro LPF",
                    "INS_GYRO_FILTER",
                    egui::DragValue::new(&mut p.gyro_lpf_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"),
                );
            });
            if p.has_notches {
                notches_ui(ui, p, &mut at.notches_off, &base_params);
            }
            if edited {
                crate::util::badge(ui, "edited").on_hover_text("These parameters differ from the log.");
            }
            if ui.add_enabled(edited, egui::Button::new("Reset to log")).clicked() {
                *p = base_params.clone();
                at.notches_off = [None; 2];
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

    // The settings the result shown was worked out with, not the pane's as they are now.
    let armed = if shown_key.3 { "armed only" } else { "" };
    let filter_note = shown_key.5.note();
    let from = crate::tool_hints::result_from(shown_key.4);
    crate::tool_hints::range_pill(
        ui,
        from,
        (window.0 + offset, window.1 + offset),
        &clock,
        &[armed, filter_note.as_deref().unwrap_or("")],
    );
    ui.label(
        RichText::new(format!(
            "{} Hz · {} samples · {} segment{} · rate controller at {} Hz ({})",
            logcore::fmt_sig(plant.fs, 4),
            plant.samples,
            plant.segments,
            if plant.segments == 1 { "" } else { "s" },
            logcore::fmt_sig(at.params.loop_rate_hz, 4),
            if at.params.fast_rate { "fast rate thread" } else { "main loop" }
        ))
        .small()
        .weak(),
    );
    crate::tool_hints::few_segments_note(ui, plant.segments);
    if let Some(k) = speed {
        let (mean, lo, hi) = k.scaler;
        ui.label(RichText::new(format!("speed scaler {mean:.2} ({lo:.2} to {hi:.2})")).small().weak()).on_hover_text(
            format!(
                "The controller scales its gains with airspeed. Over the time analyzed, the average is \
                 P, I and D × {:.3}, and FF and D_FF × {:.3}. The gains here are the parameters, before scaling.",
                k.pid, k.ff
            ),
        );
    }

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
    let fit = std::mem::take(&mut at.fit);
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
        .link_cursor(link_id, [true, false])
        .y_axis_label("gain (dB)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values(
            "Gain",
            move |x| format!("{} Hz", logcore::fmt_sig(from_x(x), 4)),
            decimals(1, " dB"),
        ))
        .show_wheel_zoomable(ui, |pu| {
            if fit {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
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
        .link_cursor(link_id, [true, false])
        .y_axis_label("phase (°)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values(
            "Phase",
            move |x| format!("{} Hz", logcore::fmt_sig(from_x(x), 4)),
            decimals(1, "°"),
        ))
        .show_wheel_zoomable(ui, |pu| {
            if fit {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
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
        .link_cursor(link_id, [true, false])
        .x_axis_label(x_label)
        .y_axis_label("γ²")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values(
            "Coherence",
            move |x| format!("{} Hz", logcore::fmt_sig(from_x(x), 4)),
            decimals(3, ""),
        ))
        .show_wheel_zoomable(ui, |pu| {
            if fit {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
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

    fn integrator_plant(k: f64) -> Frf {
        let freq: Vec<f64> = (1..=400).map(|i| i as f64 * 0.1).collect();
        let mut h_re = Vec::new();
        let mut h_im = Vec::new();
        for &f in &freq {
            // H(jw) = k / (jw) = -j * k / w
            h_re.push(0.0);
            h_im.push(-k / (TAU * f));
        }
        Frf { coherence: vec![1.0; freq.len()], freq, h_re, h_im, fs: 400.0, segments: 8, samples: 4096 }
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
        let tp = TuneParams::from_log(&log, Axis::Roll, Controller::Motors);
        assert_eq!(tp.prefix, "ATC_RAT_RLL_");
        assert_eq!(tp.p, 0.18);
        assert_eq!(tp.ang_p, 5.0);
        let text = tp.to_param_text();
        assert!(text.contains("ATC_RAT_RLL_P,0.18"));
        assert!(text.contains("INS_GYRO_FILTER,35"));
        assert!(tp.rate_ff && tp.d_ff.is_none() && !text.contains("D_FF"));

        log.params.extend([param("ATC_RAT_RLL_D_FF", 0.002), param("ATC_RATE_FF_ENAB", 0.0)]);
        let tp = TuneParams::from_log(&log, Axis::Roll, Controller::Motors);
        assert!(!tp.rate_ff);
        assert!(tp.to_param_text().contains("ATC_RAT_RLL_D_FF,0.002"));
    }

    /// A notch the log doesn't have can be tried, on a filter nothing uses, and its export sets
    /// everything it needs to run. Off and on again, it keeps its values.
    #[test]
    fn a_notch_can_be_added_and_exported() {
        let param =
            |n: &str, v: f64| (n.to_string(), Param { name: n.into(), value: v, default: None, history: vec![] });
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.params.extend([param("ATC_RAT_RLL_P", 0.05), param("ATC_RAT_PIT_P", 0.06)]);
        // Firmware without them: no notch lines.
        let old = TuneParams::from_log(&log, Axis::Roll, Controller::Motors);
        assert!(!old.has_notches && !old.to_param_text().contains("NEF"));

        for ax in ["RLL", "PIT"] {
            log.params.extend([param(&format!("ATC_RAT_{ax}_NEF"), 0.0), param(&format!("ATC_RAT_{ax}_NTF"), 0.0)]);
        }
        log.params.extend((1..=8).map(|n| param(&format!("FILT{n}_TYPE"), 0.0)));
        // Filter 1 is a notch, and filter 2 is picked by another controller.
        log.params.extend([param("FILT1_TYPE", 1.0), param("PSC_D_ACC_NEF", 2.0)]);
        let logged = TuneParams::from_log(&log, Axis::Roll, Controller::Motors);
        assert_eq!(logged.new_filters, [Some(3), Some(4)]);
        assert_eq!(
            TuneParams::from_log(&log, Axis::Pitch, Controller::Motors).new_filters,
            [Some(5), Some(6)],
            "filters of its own"
        );
        assert!(logged.to_param_text().contains("ATC_RAT_RLL_NEF,0\n"));

        let (mut p, mut kept) = (logged.clone(), None);
        let new = p.new_filters[0];
        crate::filter_sim::switch_notch(&mut p.nef, &mut kept, logged.nef, new, &[None]);
        p.nef.as_mut().unwrap().freq_hz = 28.3;
        let text = p.to_param_text();
        for line in ["FILT3_TYPE,1\n", "FILT3_NOTCH_FREQ,28.3\n", "ATC_RAT_RLL_NEF,3\n", "ATC_RAT_RLL_NTF,0\n"] {
            assert!(text.contains(line), "{line} in {text}");
        }
        // The file reads back as the same notch.
        let file: std::collections::HashMap<&str, f64> =
            text.lines().filter_map(|l| l.split_once(',')).map(|(k, v)| (k, v.parse().unwrap())).collect();
        assert_eq!(ControllerNotch::from_params(&|n| file.get(n).copied(), "ATC_RAT_RLL_NEF", 8), p.nef);

        let set = p.clone();
        crate::filter_sim::switch_notch(&mut p.nef, &mut kept, logged.nef, new, &[None]);
        assert_eq!(p, logged, "off: as logged");
        crate::filter_sim::switch_notch(&mut p.nef, &mut kept, logged.nef, new, &[None]);
        assert_eq!(p, set, "on again: as it was left");

        // One filter as both notches: edited as NTF while NEF is off, NEF comes on with the edit.
        let both = ControllerNotch::new(3);
        let (mut nef, mut kept) = (Some(both), None);
        crate::filter_sim::switch_notch(&mut nef, &mut kept, None, None, &[Some(both)]);
        let edited = ControllerNotch { freq_hz: 45.0, ..both };
        crate::filter_sim::switch_notch(&mut nef, &mut kept, None, None, &[Some(edited)]);
        assert_eq!(nef, Some(edited));

        // Every filter in use: none to add.
        log.params.extend((1..=8).map(|n| param(&format!("FILT{n}_TYPE"), 1.0)));
        assert_eq!(TuneParams::from_log(&log, Axis::Roll, Controller::Motors).new_filters, [None; 2]);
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

    /// The controller's notches and the fast rate thread reach the predictions: a notch on the
    /// error takes phase margin, one on the target only shapes the closed loop.
    #[test]
    fn notches_and_the_fast_rate_change_the_loops() {
        let param =
            |n: &str, v: f64| (n.to_string(), Param { name: n.into(), value: v, default: None, history: vec![] });
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.params.extend([
            param("ATC_RAT_RLL_P", 1.0),
            param("ATC_RAT_RLL_NEF", 1.0),
            param("ATC_RAT_RLL_NTF", 1.0),
            param("FILT1_TYPE", 1.0),
            param("FILT1_NOTCH_FREQ", 15.0),
            param("FSTRATE_ENABLE", 3.0),
            param("FSTRATE_DIV", 2.0),
            param("INS_GYRO_RATE", 1.0),
        ]);
        let p = TuneParams::from_log(&log, Axis::Roll, Controller::Motors);
        assert_eq!((p.loop_rate_hz, p.fast_rate), (1000.0, true));
        assert_eq!(p.nef, Some(ControllerNotch { index: 1, freq_hz: 15.0, q: 2.0, att_db: 40.0 }));
        assert_eq!(p.ntf, p.nef);
        let text = p.to_param_text();
        assert_eq!(text.matches("FILT1_NOTCH_FREQ,15").count(), 1, "one filter, saved once: {text}");
        assert!(!text.contains("SCHED_LOOP_RATE"));

        // Crossover at 5 Hz.
        let plant = integrator_plant(5.0 * TAU);
        let at = |p: &TuneParams, hz: f64| {
            let r = predict_responses(&plant, p, p.gyro_lpf_hz);
            let i = plant.freq.iter().position(|f| (f - hz).abs() < 1e-9).unwrap();
            (r.rate_open.0[i], r.rate_open.1[i], r.rate_closed.0[i])
        };
        let none = TuneParams { nef: None, ntf: None, ..p.clone() };
        let error = TuneParams { ntf: None, ..p.clone() };
        let target = TuneParams { nef: None, ..p.clone() };
        assert!(at(&error, 5.0).1 < at(&none, 5.0).1 - 5.0, "{:?} {:?}", at(&error, 5.0), at(&none, 5.0));
        assert!((at(&error, 15.0).0 - at(&none, 15.0).0 + 40.0).abs() < 0.1);
        assert_eq!(at(&target, 15.0).0, at(&none, 15.0).0, "not in the loop");
        assert!((at(&target, 15.0).2 - at(&none, 15.0).2 + 40.0).abs() < 0.1);
    }

    #[test]
    fn sitl_copter_margins_in_rad_per_second() {
        let log = crate::test_logs::load(&crate::test_logs::dir().join("logs/copter-pid.bin"));
        let Plant { frf: plant, .. } = compute_plant(&log, Axis::Roll, Some(1024), true, None, None).unwrap();
        let p = TuneParams::from_log(&log, Axis::Roll, Controller::Motors);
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

    fn plane_log() -> Log {
        crate::test_logs::load(&crate::test_logs::dir().join("logs/plane-sysid.bin"))
    }

    /// The controller's whole answer to the surface, measured and predicted. The chirp is added
    /// to the surface output, so the log has both the controller's part and the sum, and the
    /// response from the sum to that part needs no model. The prediction must match it from the
    /// plant, the gains, their airspeed scaling and the loop's timing alone.
    #[test]
    fn sitl_plane_prediction_matches_the_measured_loop() {
        let log = plane_log();
        for axis in [Axis::Roll, Axis::Pitch] {
            let Plant { frf: plant, window, speed } =
                compute_surface_plant(&log, axis, None, true, None, None).unwrap();
            // Auto: at 1024 the only segment that fits gives 32° of error and a γ² of 1.
            assert_eq!((plant.segments, plant.freq.len()), (8, 128), "{axis:?}");
            let p = TuneParams::from_log(&log, axis, Controller::Surfaces).at_speed(speed);
            let pred = predict_responses(&plant, &p, p.gyro_lpf_hz);

            // Row k + 1 has loop k's output (SIDP), row k its waveform (SIDD).
            let (sidp, sidd) = (&log.messages["SIDP"], &log.messages["SIDD"]);
            let total = sidp.num(axis.surface_fields().unwrap().0).unwrap();
            let wave = sidd.num("Targ").unwrap();
            assert_eq!(sidp.len(), sidd.len());
            let rows: Vec<usize> =
                (0..sidp.len() - 1).filter(|&k| sidp.time[k] >= window.0 && sidp.time[k + 1] <= window.1).collect();
            let x: Vec<f64> = rows.iter().map(|&k| total[k + 1]).collect();
            let y: Vec<f64> = rows.iter().map(|&k| wave[k] - total[k + 1]).collect();
            let meas = crate::frf::welch_h1(&[(&x, &y)], plant.fs, 256).unwrap();

            let polar = |(db, deg): (f64, f64)| {
                let (m, a) = (10f64.powf(db / 20.0), deg.to_radians());
                (m * a.cos(), m * a.sin())
            };
            let mut n = 0;
            for (i, &f) in plant.freq.iter().enumerate() {
                if !(0.5..=5.5).contains(&f) || plant.coherence[i] < 0.9 || meas.coherence[i] < 0.9 {
                    continue;
                }
                // The rate loop, and the angle loop around it: P · z / ((z − 1) · fs).
                let l = polar((pred.rate_open.0[i], pred.rate_open.1[i]));
                let closed = polar((pred.rate_closed.0[i], pred.rate_closed.1[i]));
                let w = TAU * f / p.loop_rate_hz;
                let z = (w.cos(), w.sin());
                let ang = c_mul(c_div(z, (z.0 - 1.0, z.1)), (p.angle_gain() / p.loop_rate_hz, 0.0));
                let outer = c_mul(c_mul(closed, (1.0 + l.0, l.1)), ang);
                let want = (l.0 + outer.0, l.1 + outer.1);
                let d = c_div((meas.h_re[i], meas.h_im[i]), want);
                let (db, deg) = (20.0 * d.0.hypot(d.1).log10(), d.1.atan2(d.0).to_degrees());
                // The loop's delay alone is 7.2° per Hz, and the speed scaling 3 to 7 dB.
                assert!(db.abs() < 1.2 && deg.abs() < 7.0, "{axis:?} at {f:.2} Hz: {db:+.2} dB, {deg:+.1}°");
                n += 1;
            }
            assert!(n >= 12, "{axis:?}: only {n} frequencies to compare");
        }
    }

    /// Each axis is read over its own chirp, not the other's, and yaw has no data.
    #[test]
    fn plane_axes_use_their_own_chirps() {
        let log = plane_log();
        let window = |axis| compute_surface_plant(&log, axis, None, true, None, None).unwrap().window;
        let (roll, pitch) = (window(Axis::Roll), window(Axis::Pitch));
        assert!(roll.1 < pitch.0, "{roll:?} {pitch:?}");
        for (a, b) in [roll, pitch] {
            assert!((23.0..25.0).contains(&(b - a)), "a 24 s chirp: {a} to {b}");
        }
        assert!(compute_surface_plant(&log, Axis::Yaw, None, true, None, None).is_err());
        // Time picked by hand is used as it is.
        let picked = compute_surface_plant(&log, Axis::Roll, None, true, Some((roll.0, pitch.1)), None).unwrap();
        assert!(picked.window.1 > pitch.0);

        // With the roll chirp alone, pitch says so rather than reading over it.
        let mut log = log;
        let sids = log.messages.get_mut("SIDS").unwrap();
        let on_roll: Vec<f64> = sids
            .num("Ax")
            .unwrap()
            .iter()
            .map(|a| if Axis::Pitch.surface_chirps().contains(a) { 22.0 } else { *a })
            .collect();
        let ax = sids.fields.iter().position(|f| f.name == "Ax").unwrap();
        sids.columns[ax] = logcore::Column::Num(on_roll);
        let e = compute_surface_plant(&log, Axis::Pitch, None, true, None, None).err().unwrap();
        assert!(e.contains("No pitch chirp") && e.contains("21 or 23"), "{e}");
        assert!(compute_surface_plant(&log, Axis::Pitch, None, true, Some(pitch), None).is_ok());
        // Without SIDS, which chirp ran isn't known.
        log.messages.shift_remove("SIDS");
        assert!(compute_surface_plant(&log, Axis::Pitch, None, true, None, None).is_ok());
    }

    #[test]
    fn plane_parameters_and_controller_choice() {
        let mut log = plane_log();
        assert_eq!(Controller::of_log(&log, Controller::Motors), Controller::Surfaces, "no RATE");
        let p = TuneParams::from_log(&log, Axis::Pitch, Controller::Surfaces);
        assert_eq!((p.prefix.as_str(), p.ang_param.as_str()), ("PTCH_RATE_", "PTCH2SRV_TCONST"));
        assert_eq!((p.loop_rate_hz, p.angle_gain(), p.rate_ff), (50.0, 4.0, true));
        assert!(p.to_param_text().contains("PTCH2SRV_TCONST,0.25\n"), "{}", p.to_param_text());

        // An angle P is used while shaping is on; without shaping, the time constant.
        log.params.get_mut("PTCH_ANGLE_P").unwrap().value = 6.0;
        let p = TuneParams::from_log(&log, Axis::Pitch, Controller::Surfaces);
        assert_eq!((p.ang_param.as_str(), p.angle_gain()), ("PTCH_ANGLE_P", 6.0));
        log.params.get_mut("PTCH2SRV_ACCEL").unwrap().value = 0.0;
        let p = TuneParams::from_log(&log, Axis::Pitch, Controller::Surfaces);
        assert_eq!((p.ang_param.as_str(), p.rate_ff), ("PTCH2SRV_TCONST", false));

        // A QuadPlane's log has both: the pane's choice.
        let rate = log.messages["SIDP"].clone();
        log.messages.insert("RATE".into(), rate);
        for c in [Controller::Motors, Controller::Surfaces] {
            assert_eq!(Controller::of_log(&log, c), c);
        }
    }
}
