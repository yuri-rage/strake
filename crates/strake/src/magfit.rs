//! MAGFit pane: compass calibration from flight data, after the ArduPilot WebTools MAGFit.
//!
//! The logged `MAG` field has the vehicle's calibration in it. That is undone exactly as
//! the firmware applied it (`AP_Compass_Backend::correct_field`: offsets, scale, iron
//! matrix, then motor compensation, which `MAG.MOX/MOY/MOZ` logs), leaving the raw sensor
//! field. Three calibrations are then fitted by weighted least squares, each optionally
//! with motor compensation, so that the corrected field matches the Earth field the World
//! Magnetic Model predicts where the vehicle flew, rotated into the body by `ATT`:
//!
//! - offsets (`COMPASS_OFS*`),
//! - offsets and scale (`COMPASS_SCALE*`),
//! - offsets and iron (`COMPASS_DIA*` / `COMPASS_ODI*`, normalized into `COMPASS_SCALE*`).
//!
//! Samples are weighted by how often the flight saw each orientation (80 bins on a sphere)
//! so a long hover doesn't outweigh a short turn. The pane shows all three beside the
//! calibration in the log; the user picks one to plot and export.

use crate::plot_zoom::{decimals, hover_values, ShowZoomable};
use crate::state::{AppState, LogKey};
use crate::util::{cluster, fmt_time};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotPoints, VLine};
use logcore::Log;
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum MotorSource {
    #[default]
    None,
    Throttle,
    Current,
}

impl MotorSource {
    pub fn label(self) -> &'static str {
        match self {
            MotorSource::None => "None",
            MotorSource::Throttle => "Throttle",
            MotorSource::Current => "Battery current",
        }
    }

    /// Whether the firmware applies this kind of compensation on `vehicle`. Only Copter
    /// and Sub pass the throttle to the compass (`compass.set_throttle(motors->get_throttle())`):
    /// elsewhere `COMPASS_MOTCT` 1 does nothing (and Plane's `CTUN.ThO` is in percent).
    pub fn applies_to(self, vehicle: logcore::VehicleType) -> bool {
        use logcore::VehicleType as V;
        self != MotorSource::Throttle || matches!(vehicle, V::Copter | V::Sub | V::Unknown)
    }

    /// `COMPASS_MOTCT`.
    pub fn motct(self) -> u8 {
        match self {
            MotorSource::None => 0,
            MotorSource::Throttle => 1,
            MotorSource::Current => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct FitOptions {
    pub motor: MotorSource,
    pub armed_only: bool,
    pub use_plot_range: bool,
    /// Override of the Earth field strength (mG); `0` uses the WMM's.
    pub ref_field_mg: u32,
    /// Fit as if `COMPASS_ORIENT` were this (external compasses only); `None` keeps the logged one.
    pub orient: Option<u8>,
}

impl Default for FitOptions {
    fn default() -> Self {
        Self { motor: MotorSource::None, armed_only: true, use_plot_range: false, ref_field_mg: 0, orient: None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum FitKind {
    #[default]
    Offsets,
    Scale,
    Iron,
}

impl FitKind {
    pub const ALL: [FitKind; 3] = [FitKind::Offsets, FitKind::Scale, FitKind::Iron];

    pub fn label(self) -> &'static str {
        match self {
            FitKind::Offsets => "Offsets",
            FitKind::Scale => "Offsets + scale",
            FitKind::Iron => "Offsets + iron",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            FitKind::Offsets => "Fits COMPASS_OFS only. Resets scale to 1 and the iron matrix to none.",
            FitKind::Scale => "Fits COMPASS_OFS and one COMPASS_SCALE. Resets the iron matrix to none.",
            FitKind::Iron => {
                "Fits COMPASS_OFS and the iron matrix (COMPASS_DIA / COMPASS_ODI), with its overall size as \
                 COMPASS_SCALE. Needs the most varied flying."
            }
        }
    }
}

/// The WebTools' limits for a believable calibration (exclusive). A fit with any value
/// outside them is not offered for export: with too little rotation the solver can trade
/// scale against offsets and land on nonsense that still fits the data.
const OFS_RANGE: (f64, f64) = (-1500.0, 1500.0);
const DIA_RANGE: (f64, f64) = (0.8, 1.2);
const ODI_RANGE: (f64, f64) = (-0.2, 0.2);
const SCALE_RANGE: (f64, f64) = (0.8, 1.2);

/// One compass calibration, as the firmware applies it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    pub ofs: [f64; 3],
    pub scale: f64,
    pub dia: [f64; 3],
    pub odi: [f64; 3],
    pub mot: [f64; 3],
}

impl Default for Calibration {
    fn default() -> Self {
        Calibration { ofs: [0.0; 3], scale: 1.0, dia: [1.0; 3], odi: [0.0; 3], mot: [0.0; 3] }
    }
}

fn in_range(r: (f64, f64), v: &f64) -> bool {
    *v > r.0 && *v < r.1
}

/// Percent change from `logged` to `fit` (`None` when logged is near zero or non-finite).
fn pct_change(logged: f64, fit: f64) -> Option<f64> {
    (logged.is_finite() && fit.is_finite() && logged > 1e-6).then_some((fit - logged) / logged * 100.0)
}

/// Map `val` linearly onto `0.0..=1.0` across `lo..=hi` (clamped).
fn range_norm(val: f64, lo: f64, hi: f64) -> f32 {
    if !(val.is_finite() && hi > lo) {
        return 0.5;
    }
    ((val - lo) / (hi - lo)).clamp(0.0, 1.0) as f32
}

/// `AP_Compass` accepts a scale factor in this range (otherwise it is not applied).
fn scale_valid(s: f64) -> bool {
    (1.0 / 1.5..=1.5).contains(&s)
}

impl Calibration {
    fn iron(&self) -> [[f64; 3]; 3] {
        let (d, o) = (self.dia, self.odi);
        [[d[0], o[0], o[1]], [o[0], d[1], o[2]], [o[1], o[2], d[2]]]
    }

    /// `AP_Compass_Backend::correct_field`: raw sensor field to corrected, with motor signal `m`.
    pub fn apply(&self, raw: [f64; 3], m: f64) -> [f64; 3] {
        let mut v = [raw[0] + self.ofs[0], raw[1] + self.ofs[1], raw[2] + self.ofs[2]];
        if scale_valid(self.scale) {
            v = v.map(|x| x * self.scale);
        }
        if self.dia != [0.0; 3] {
            v = mat_vec(&self.iron(), &v);
        }
        [v[0] + self.mot[0] * m, v[1] + self.mot[1] * m, v[2] + self.mot[2] * m]
    }

    /// Names of values outside the WebTools' limits.
    fn out_of_range(&self, sfx: &str) -> Vec<String> {
        let mut out = Vec::new();
        let ax = ["X", "Y", "Z"];
        for (a, n) in ax.iter().enumerate() {
            if !in_range(OFS_RANGE, &self.ofs[a]) {
                out.push(format!("COMPASS_OFS{sfx}_{n}"));
            }
            if !in_range(DIA_RANGE, &self.dia[a]) {
                out.push(format!("COMPASS_DIA{sfx}_{n}"));
            }
            if !in_range(ODI_RANGE, &self.odi[a]) {
                out.push(format!("COMPASS_ODI{sfx}_{n}"));
            }
        }
        if !in_range(SCALE_RANGE, &self.scale) {
            out.push(format!("COMPASS_SCALE{sfx}"));
        }
        out
    }

    /// The full calibration in ArduPilot `.param` format. Every value of this compass is
    /// written, so an offsets-only fit also clears its old iron matrix and motor compensation
    /// (`COMPASS_MOT` 0). `COMPASS_MOTCT` is one setting for every compass: it is written only
    /// with a motor model, so a fit for one compass never turns off another's compensation.
    /// The parameters to load. `use_compass` also writes `COMPASS_USE{n}` (as the WebTool's
    /// per-compass Use / Don't use choice; `None` leaves it as it is).
    pub fn to_param_text(
        self,
        compass_idx: usize,
        motor: MotorSource,
        orient: Option<u8>,
        use_compass: Option<bool>,
    ) -> String {
        let s = compass_suffix(compass_idx);
        let ax = ["X", "Y", "Z"];
        let mut out = String::new();
        for (name, v, prec) in
            [("OFS", self.ofs, 1usize), ("DIA", self.dia, 4), ("ODI", self.odi, 4), ("MOT", self.mot, 4)]
        {
            for a in 0..3 {
                out.push_str(&format!("COMPASS_{name}{s}_{},{:.prec$}\n", ax[a], v[a]));
            }
        }
        out.push_str(&format!("COMPASS_SCALE{s},{:.4}\n", self.scale));
        if motor != MotorSource::None {
            out.push_str(&format!("COMPASS_MOTCT,{}\n", motor.motct()));
        }
        if let Some(o) = orient {
            out.push_str(&format!("COMPASS_ORIENT{s},{o}\n"));
        }
        if let Some(u) = use_compass {
            out.push_str(&format!("COMPASS_USE{s},{}\n", u as u8));
        }
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
enum MagView {
    #[default]
    Norm,
    HeadingErr,
    ThreeAxis,
    MultiCompass,
}

#[derive(Clone, Debug)]
pub struct MultiCompassCmp {
    pub other_name: String,
    pub time: Vec<f64>,
    pub heading_diff_deg: Vec<f64>,
    pub rms_diff_deg: f64,
}

/// How well one calibration matches the expected field, with thinned series to plot.
#[derive(Clone, Debug)]
pub struct Evaluated {
    pub cal: Calibration,
    /// Weighted RMS of `|corrected − expected|`, mG.
    pub rms_mg: f64,
    /// RMS of compass heading minus `ATT.Yaw`, degrees.
    pub heading_rms_deg: f64,
    pub corrected: Vec<[f64; 3]>,
    pub norm: Vec<f64>,
    pub heading_err: Vec<f64>,
    pub multi: Vec<MultiCompassCmp>,
}

#[derive(Clone, Debug)]
pub struct Fit {
    pub kind: FitKind,
    /// `None` when the solve failed (too little rotation for this model).
    pub result: Option<Evaluated>,
    /// Values outside the WebTools' limits; any makes the fit invalid.
    pub out_of_range: Vec<String>,
}

impl Fit {
    /// Solved, with every value within limits: can be selected and exported.
    pub fn valid(&self) -> bool {
        self.result.is_some() && self.out_of_range.is_empty()
    }
}

/// Where the expected field came from.
#[derive(Clone, Debug)]
pub enum FieldSource {
    Wmm {
        lat: f64,
        lon: f64,
        field: crate::wmm::WmmField,
    },
    /// No position in the log: direction and size estimated from the flight itself, so a
    /// scale (or iron size) can't be found.
    Estimated,
}

#[derive(Clone, Debug)]
pub struct FitResult {
    pub compass_idx: usize,
    pub motor: MotorSource,
    /// The log field used for the motor signal, e.g. `CTUN.ThO`.
    pub motor_field: Option<String>,
    /// External compasses only: how well each `COMPASS_ORIENT` fits.
    pub orientation: Option<OrientCheck>,
    pub samples: usize,
    pub outliers_rejected: usize,
    /// Share of 80 orientation bins with data (WebTools "coverage").
    pub coverage: f64,
    pub source: FieldSource,
    /// Expected field in NED, mG (after any strength override).
    pub earth_ned: [f64; 3],
    /// The calibration in the log, evaluated the same way.
    pub logged: Evaluated,
    pub fits: Vec<Fit>,
    /// Thinned plot times and expected body field.
    pub time: Vec<f64>,
    pub expected: Vec<[f64; 3]>,
}

/// `Vector3::rotate` for each `enum Rotation` 0–43, as matrices (`v' = M·v`), generated
/// by running the firmware's own switch (AP_Math/vector3.cpp).
#[allow(clippy::excessive_precision)]
const ROTATIONS: [[[f64; 3]; 3]; 44] = {
    const S: f64 = std::f64::consts::FRAC_1_SQRT_2;
    [
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],    // 0
        [[S, -S, 0.0], [S, S, 0.0], [0.0, 0.0, 1.0]],           // 1
        [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],   // 2
        [[-S, -S, 0.0], [S, -S, 0.0], [0.0, 0.0, 1.0]],         // 3
        [[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]],  // 4
        [[-S, S, 0.0], [-S, -S, 0.0], [0.0, 0.0, 1.0]],         // 5
        [[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],   // 6
        [[S, S, 0.0], [-S, S, 0.0], [0.0, 0.0, 1.0]],           // 7
        [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]],  // 8
        [[S, S, 0.0], [S, -S, 0.0], [0.0, 0.0, -1.0]],          // 9
        [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],   // 10
        [[-S, S, 0.0], [S, S, 0.0], [0.0, 0.0, -1.0]],          // 11
        [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]],  // 12
        [[-S, -S, 0.0], [-S, S, 0.0], [0.0, 0.0, -1.0]],        // 13
        [[0.0, -1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]], // 14
        [[S, -S, 0.0], [-S, -S, 0.0], [0.0, 0.0, -1.0]],        // 15
        [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]],   // 16
        [[S, 0.0, S], [S, 0.0, -S], [0.0, 1.0, 0.0]],           // 17
        [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],    // 18
        [[-S, 0.0, S], [S, 0.0, S], [0.0, 1.0, 0.0]],           // 19
        [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],   // 20
        [[S, 0.0, -S], [S, 0.0, S], [0.0, -1.0, 0.0]],          // 21
        [[0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]],  // 22
        [[-S, 0.0, -S], [S, 0.0, -S], [0.0, -1.0, 0.0]],        // 23
        [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],   // 24
        [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]],   // 25
        [[0.0, -1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]], // 26
        [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],   // 27
        [[0.0, 1.0, 0.0], [0.0, 0.0, -1.0], [-1.0, 0.0, 0.0]],  // 28
        [[0.0, 0.0, -1.0], [0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]], // 29
        [[0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]],  // 30
        [[-1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, -1.0, 0.0]], // 31
        [[-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]],   // 32
        [[0.0, -1.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]],  // 33
        [[0.0, 0.0, 1.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]],   // 34
        [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],    // 35
        [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]],  // 36
        [[0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],  // 37
        [
            [0.14303897231223747, 0.36877648650320383, -0.91844638134308709],
            [-0.3321327777966474, -0.85628942146641884, -0.39554550256296522],
            [-0.93232380121551217, 0.36162457008209242, 2.2143118612203611e-17],
        ], // 38
        [[S, 0.0, -S], [0.0, 1.0, 0.0], [S, 0.0, S]],           // 39
        [[S, -S, 0.0], [0.0, 0.0, -1.0], [S, S, 0.0]],          // 40
        [
            [0.99254615164132198, 0.0, 0.12186934340514749],
            [0.0, 1.0, 0.0],
            [-0.12186934340514749, 0.0, 0.99254615164132198],
        ], // 41
        [[1.0, 0.0, 0.0], [0.0, S, -S], [0.0, S, S]],           // 42
        [[1.0, 0.0, 0.0], [0.0, S, S], [0.0, -S, S]],           // 43
    ]
};

/// `ROTATION_*` names, for display.
const ROTATION_NAMES: [&str; 44] = [
    "None",
    "Yaw 45",
    "Yaw 90",
    "Yaw 135",
    "Yaw 180",
    "Yaw 225",
    "Yaw 270",
    "Yaw 315",
    "Roll 180",
    "Roll 180, Yaw 45",
    "Roll 180, Yaw 90",
    "Roll 180, Yaw 135",
    "Pitch 180",
    "Roll 180, Yaw 225",
    "Roll 180, Yaw 270",
    "Roll 180, Yaw 315",
    "Roll 90",
    "Roll 90, Yaw 45",
    "Roll 90, Yaw 90",
    "Roll 90, Yaw 135",
    "Roll 270",
    "Roll 270, Yaw 45",
    "Roll 270, Yaw 90",
    "Roll 270, Yaw 135",
    "Pitch 90",
    "Pitch 270",
    "Pitch 180, Yaw 90",
    "Pitch 180, Yaw 270",
    "Roll 90, Pitch 90",
    "Roll 180, Pitch 90",
    "Roll 270, Pitch 90",
    "Roll 90, Pitch 180",
    "Roll 270, Pitch 180",
    "Roll 90, Pitch 270",
    "Roll 180, Pitch 270",
    "Roll 270, Pitch 270",
    "Roll 90, Pitch 180, Yaw 90",
    "Roll 90, Yaw 270",
    "Roll 90, Pitch 68.8, Yaw 293.3",
    "Pitch 315",
    "Roll 90, Pitch 315",
    "Pitch 7",
    "Roll 45",
    "Roll 315",
];

/// Right-angle rotations (every matrix entry −1, 0 or 1): the WebTools' "Fix 90" set.
fn right_angle(rot: usize) -> bool {
    ROTATIONS[rot].iter().flatten().all(|v| (v.abs() < 1e-9) || ((v.abs() - 1.0).abs() < 1e-9))
}

pub fn rotation_name(rot: u8) -> String {
    ROTATION_NAMES.get(rot as usize).map_or_else(|| format!("rotation {rot}"), |n| n.to_string())
}

/// How well each `COMPASS_ORIENT` value explains the data (WebTools MAGFit's check).
#[derive(Clone, Debug)]
pub struct OrientCheck {
    /// `COMPASS_ORIENT` in the log.
    pub logged: u8,
    /// The orientation the fits use (logged, or the user's override).
    pub used: u8,
    /// `(rotation, weighted RMS mG)` after an offsets-only fit, best first.
    pub ranked: Vec<(u8, f64)>,
}

impl OrientCheck {
    /// Next-best RMS error over best. The WebTools compare mean squared errors and trust a
    /// different best above 2: an RMS ratio above √2 ([`Self::CLEAR`]).
    pub fn ratio(&self) -> f64 {
        match self.ranked.as_slice() {
            [a, b, ..] => b.1 / a.1.max(1e-9),
            _ => f64::INFINITY,
        }
    }

    /// The RMS ratio above which the best is clear (`cost_ratio > 2` on squared errors).
    pub const CLEAR: f64 = std::f64::consts::SQRT_2;

    /// The best orientation, when it differs from `used` clearly enough to suggest.
    pub fn suggestion(&self) -> Option<u8> {
        let best = self.ranked.first()?.0;
        (best != self.used && self.ratio() > Self::CLEAR).then_some(best)
    }
}

/// Try every orientation (skipping the two odd ones, as the WebTools do) on sensor-frame
/// data: rotate, fit offsets as the mean difference, weighted RMS error.
fn check_orientation(sensor: &[[f64; 3]], expected: &[[f64; 3]], w: &[f64], logged: u8, used: u8) -> OrientCheck {
    let n = sensor.len() as f64;
    let e_mean = [0, 1, 2].map(|a| expected.iter().map(|e| e[a]).sum::<f64>() / n);
    let mut ranked: Vec<(u8, f64)> = (0..ROTATIONS.len())
        .filter(|&r| r != 38 && r != 41)
        .map(|r| {
            let rotated: Vec<[f64; 3]> = sensor.iter().map(|v| mat_vec(&ROTATIONS[r], v)).collect();
            let m = [0, 1, 2].map(|a| rotated.iter().map(|v| v[a]).sum::<f64>() / n);
            let ofs = [0, 1, 2].map(|a| e_mean[a] - m[a]);
            let se: f64 = rotated
                .iter()
                .zip(expected)
                .zip(w)
                .map(|((v, e), wi)| wi * (0..3).map(|a| (v[a] + ofs[a] - e[a]).powi(2)).sum::<f64>())
                .sum();
            (r as u8, (se / n).sqrt())
        })
        .collect();
    ranked.sort_by(|a, b| a.1.total_cmp(&b.1));
    OrientCheck { logged, used, ranked }
}

/// Parameter suffix of compass `idx` (0..=2; see [`compass_tables`]).
fn compass_suffix(idx: usize) -> &'static str {
    match idx {
        0 => "",
        1 => "2",
        _ => "3",
    }
}

/// The log, compass, options, the range and the filter (with the plot range).
type CacheKey = (LogKey, usize, FitOptions, Option<(u64, u64)>, crate::time_filter::FilterKey);

struct Computed {
    key: CacheKey,
    result: Result<FitResult, String>,
}

#[derive(Default)]
pub struct MagFitState {
    compass_idx: usize,
    view: MagView,
    opts: FitOptions,
    /// The fit the user picked to show and export. `None`: the first fit that solved, or
    /// the logged calibration when `logged` is set.
    pick: Option<FitKind>,
    /// The user picked the logged calibration ("As logged").
    logged: bool,
    /// `COMPASS_USE` to export: `None` leaves it out (keeps the vehicle's).
    use_compass: Option<bool>,
    /// The log `opts.orient` and `use_compass` were chosen for: another log's vehicle
    /// starts from its own logged orientation, not the last one's override.
    chosen_for: Option<crate::state::LogId>,
    shown: Option<Computed>,
    job: Option<(CacheKey, Receiver<Computed>)>,
    settle: crate::util::Settle<CacheKey>,
    fit: bool,
}

/// Find available `MAG` tables as `(compass_index, table_name)`: the first three, the
/// compasses ArduPilot keeps a calibration for (`COMPASS_*`, `*2`, `*3`).
pub fn compass_tables(log: &Log) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for t in log.messages.values() {
        if t.base == "MAG" && t.has_num("MagX") && t.has_num("MagY") && t.has_num("MagZ") {
            let idx = t.instance.unwrap_or(0).max(0) as usize;
            if idx >= 3 {
                continue;
            }
            out.push((idx, t.name.clone()));
        }
    }
    out.sort_by_key(|(i, _)| *i);
    out
}

/// Body-from-NED rotation matrix `R_nb = R_bn^T` for ZYX Euler angles in degrees.
fn rot_nb(roll_deg: f64, pitch_deg: f64, yaw_deg: f64) -> [[f64; 3]; 3] {
    let (sr, cr) = roll_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    [
        [cp * cy, cp * sy, -sp],
        [sr * sp * cy - cr * sy, sr * sp * sy + cr * cy, sr * cp],
        [cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp],
    ]
}

fn mat_vec(m: &[[f64; 3]; 3], v: &[f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn mat_t_vec(m: &[[f64; 3]; 3], v: &[f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2],
        m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2],
        m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2],
    ]
}

fn mat3_inv(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let flat: Vec<f64> = m.iter().flatten().copied().collect();
    let mut inv = [[0.0; 3]; 3];
    for c in 0..3 {
        let mut e = vec![0.0; 3];
        e[c] = 1.0;
        let col = solve_linear(flat.clone(), e, 3, 1e-12)?;
        for r in 0..3 {
            inv[r][c] = col[r];
        }
    }
    Some(inv)
}

fn wrap_deg(d: f64) -> f64 {
    (d + 180.0).rem_euclid(360.0) - 180.0
}

/// Compass heading (true, with `decl_deg`) of body field `m` at the given roll and pitch.
fn heading_deg(m_body: &[f64; 3], roll_deg: f64, pitch_deg: f64, decl_deg: f64) -> f64 {
    let mh = mat_t_vec(&rot_nb(roll_deg, pitch_deg, 0.0), m_body);
    (-mh[1]).atan2(mh[0]).to_degrees() + decl_deg
}

/// Solve `A x = b` (`n × n`, row-major) by Gaussian elimination with partial pivoting.
///
/// `None` when a pivot falls below `min_pivot`: the system is singular at that scale.
fn solve_linear(mut a: Vec<f64>, mut b: Vec<f64>, n: usize, min_pivot: f64) -> Option<Vec<f64>> {
    for col in 0..n {
        let mut pivot = col;
        let mut best = a[col * n + col].abs();
        for r in (col + 1)..n {
            let v = a[r * n + col].abs();
            if v > best {
                best = v;
                pivot = r;
            }
        }
        if best < min_pivot || !best.is_finite() {
            return None;
        }
        if pivot != col {
            for c in 0..n {
                a.swap(col * n + c, pivot * n + c);
            }
            b.swap(col, pivot);
        }
        let diag = a[col * n + col];
        for r in (col + 1)..n {
            let f = a[r * n + col] / diag;
            a[r * n + col] = 0.0;
            for c in (col + 1)..n {
                a[r * n + c] -= f * a[col * n + c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let mut s = b[r];
        for c in (r + 1)..n {
            s -= a[r * n + c] * x[c];
        }
        x[r] = s / a[r * n + r];
    }
    Some(x)
}

/// Weighted normal equations.
struct Normal {
    n: usize,
    ata: Vec<f64>,
    atb: Vec<f64>,
}

impl Normal {
    fn new(n: usize) -> Self {
        Normal { n, ata: vec![0.0; n * n], atb: vec![0.0; n] }
    }

    fn add(&mut self, row: &[f64], rhs: f64, w: f64) {
        for i in 0..self.n {
            let ri = row[i];
            if ri == 0.0 {
                continue;
            }
            self.atb[i] += w * ri * rhs;
            for (j, &rj) in row.iter().enumerate().take(self.n) {
                self.ata[i * self.n + j] += w * ri * rj;
            }
        }
    }

    fn solve(&self) -> Option<Vec<f64>> {
        let n = self.n;
        // A parameter the samples never move (a zero column) can't be fitted.
        let diag: Vec<f64> = (0..n).map(|i| self.ata[i * n + i]).collect();
        if diag.iter().any(|&d| !(d > 0.0 && d.is_finite())) {
            return None;
        }
        // Scaled to a unit diagonal, so parameters in different units (offsets ~1, scale
        // ~1e5, throttle ~0.01) compare: a pivot this small then means two parameters the
        // flight didn't tell apart (columns nearly in proportion), whatever their units.
        let k: Vec<f64> = diag.iter().map(|d| 1.0 / d.sqrt()).collect();
        let a = (0..n * n).map(|ij| self.ata[ij] * k[ij / n] * k[ij % n]).collect();
        let b = (0..n).map(|i| self.atb[i] * k[i]).collect();
        let y = solve_linear(a, b, n, 1e-9)?;
        let x: Vec<f64> = y.iter().zip(&k).map(|(y, k)| y * k).collect();
        x.iter().all(|v| v.is_finite()).then_some(x)
    }
}

/// One sample ready to fit.
struct Sample {
    t: f64,
    raw: [f64; 3],
    /// External compasses: `raw` before COMPASS_ORIENT (else unused).
    sensor: [f64; 3],
    logged: [f64; 3],
    rot: [[f64; 3]; 3],
    roll: f64,
    pitch: f64,
    yaw: f64,
    motor: f64,
}

/// Fibonacci lattice bin of a unit vector (80 bins, as the WebTools).
const NUM_BINS: usize = 80;

fn bin_of(v: &[f64; 3], lattice: &[[f64; 3]]) -> usize {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    let u = [v[0] / n, v[1] / n, v[2] / n];
    let mut best = (0, f64::INFINITY);
    for (k, b) in lattice.iter().enumerate() {
        let d = (u[0] - b[0]).powi(2) + (u[1] - b[1]).powi(2) + (u[2] - b[2]).powi(2);
        if d < best.1 {
            best = (k, d);
        }
    }
    best.0
}

fn fibonacci_lattice() -> Vec<[f64; 3]> {
    (0..NUM_BINS)
        .map(|i| {
            let k = i as f64 + 0.5;
            let phi = (1.0 - 2.0 * k / NUM_BINS as f64).acos();
            let theta = std::f64::consts::PI * (1.0 + 5f64.sqrt()) * k;
            [theta.cos() * phi.sin(), theta.sin() * phi.sin(), phi.cos()]
        })
        .collect()
}

/// Weights that even out orientations, and the share of bins covered.
fn orientation_weights(expected: &[[f64; 3]]) -> (Vec<f64>, f64) {
    let lattice = fibonacci_lattice();
    let bins: Vec<usize> = expected.iter().map(|v| bin_of(v, &lattice)).collect();
    let mut count = [0usize; NUM_BINS];
    bins.iter().for_each(|&b| count[b] += 1);
    let unique = count.iter().filter(|&&c| c > 0).count().max(1);
    let mean = bins.len() as f64 / unique as f64;
    (bins.iter().map(|&b| mean / count[b] as f64).collect(), unique as f64 / NUM_BINS as f64)
}

/// A motor field: its name, times and values.
type MotorField<'a> = (String, &'a [f64], std::borrow::Cow<'a, [f64]>);

/// Logged fields that can carry the motor signal (throttle 0–1 or amps), in order of
/// preference: as the WebTools, `RATE.AOut` then Copter's `CTUN.ThO` for throttle.
fn motor_candidates(log: &Log, src: MotorSource) -> Vec<MotorField<'_>> {
    let fields: &[(&str, &str)] = match src {
        MotorSource::None => &[],
        MotorSource::Throttle => &[("RATE", "AOut"), ("CTUN", "ThO")],
        MotorSource::Current => &[("BAT", "Curr"), ("BAT[0]", "Curr")],
    };
    fields
        .iter()
        .filter_map(|&(m, f)| {
            let t = log.messages.get(m)?;
            Some((format!("{m}.{f}"), t.time.as_slice(), t.num(f)?))
        })
        .collect()
}

pub fn solve(
    log: &Log,
    table_name: &str,
    compass_idx: usize,
    range: Option<(f64, f64)>,
    kept: Option<&[(f64, f64)]>,
    opts: FitOptions,
) -> Result<FitResult, String> {
    let mag = log.messages.get(table_name).ok_or_else(|| format!("missing {table_name} table"))?;
    let att = log.messages.get("ATT").ok_or_else(|| "missing ATT table".to_string())?;
    let (Some(mx), Some(my), Some(mz)) = (mag.num("MagX"), mag.num("MagY"), mag.num("MagZ")) else {
        return Err("MAG table missing MagX/MagY/MagZ".into());
    };
    let (Some(ar), Some(ap), Some(ay)) = (att.num("Roll"), att.num("Pitch"), att.num("Yaw")) else {
        return Err("ATT table missing Roll/Pitch/Yaw".into());
    };
    let sfx = compass_suffix(compass_idx);
    let col = |name: &str| mag.num(name);
    let (ofs_c, mo_c, health) =
        ([col("OfsX"), col("OfsY"), col("OfsZ")], [col("MOX"), col("MOY"), col("MOZ")], col("Health"));
    let (ofs_l, mo_l) = (ofs_c.each_ref().map(|c| c.as_deref()), mo_c.each_ref().map(|c| c.as_deref()));
    let param = |name: &str, t: f64, def: f64| log.param_at(name, t).unwrap_or(def);
    // Parameter names, formatted once rather than per sample.
    let names3 = |p: &str| ["X", "Y", "Z"].map(|a| format!("COMPASS_{p}{sfx}_{a}"));
    let (ofs_names, dia_names, odi_names) = (names3("OFS"), names3("DIA"), names3("ODI"));
    let scale_name = format!("COMPASS_SCALE{sfx}");

    if !opts.motor.applies_to(log.vehicle) {
        return Err(format!(
            "{} doesn't apply throttle-based motor compensation: use battery current",
            log.vehicle.label()
        ));
    }
    let motor_cands = motor_candidates(log, opts.motor);
    if opts.motor != MotorSource::None && motor_cands.is_empty() {
        return Err(format!("no {} data in this log for motor compensation", opts.motor.label().to_lowercase()));
    }
    let armed = if opts.armed_only { crate::pid_review::armed_spans(log) } else { Vec::new() };
    // Armed (if asked), and in the filter's stretches (`kept`, with the plot range).
    let is_armed = |t: f64| {
        (armed.is_empty() || armed.iter().any(|&(a, b)| t >= a && t <= b)) && crate::time_filter::shows(kept, t)
    };

    let (t0, t1) = range.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let n_mag = mag.time.len().min(mx.len()).min(my.len()).min(mz.len());
    let i0 = mag.time[..n_mag].partition_point(|&t| t < t0);
    let i1 = mag.time[..n_mag].partition_point(|&t| t <= t1);
    if i1.saturating_sub(i0) < 30 {
        return Err("too few MAG samples in this range".into());
    }
    let stride = ((i1 - i0) / 6000).max(1);
    let idx: Vec<usize> = (i0..i1).step_by(stride).collect();
    let t_sel: Vec<f64> = idx.iter().map(|&i| mag.time[i]).collect();
    let rr = expr::resample(&att.time, &ar, &t_sel);
    let rp = expr::resample(&att.time, &ap, &t_sel);
    let ry = expr::resample(&att.time, &ay, &t_sel);
    // The first motor field that changes while armed (some firmware logs RATE.AOut as 0).
    let mut motor_field = None;
    let mut rc = None;
    for (name, bt, bc) in &motor_cands {
        let v = expr::resample(bt, bc, &t_sel);
        let (lo, hi) = v
            .iter()
            .zip(&t_sel)
            .filter(|(x, &t)| x.is_finite() && is_armed(t))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (&x, _)| (lo.min(x), hi.max(x)));
        if hi - lo > 1e-6 {
            motor_field = Some(name.clone());
            rc = Some(v);
            break;
        }
    }
    if !motor_cands.is_empty() && rc.is_none() {
        let names: Vec<&str> = motor_cands.iter().map(|c| c.0.as_str()).collect();
        return Err(format!(
            "{} doesn't change in this data, so motor compensation can't be fitted",
            names.join(" / ")
        ));
    }

    let mut samples = Vec::with_capacity(idx.len());
    for (k, &i) in idx.iter().enumerate() {
        let t = mag.time[i];
        let logged = [mx[i], my[i], mz[i]];
        let (r, p, y) = (rr[k], rp[k], ry[k]);
        let m = rc.as_ref().map_or(0.0, |v| v[k]);
        if !is_armed(t) || health.as_ref().is_some_and(|h| h.get(i) == Some(&0.0)) {
            continue;
        }
        if !(logged.iter().all(|v| v.is_finite()) && r.is_finite() && p.is_finite() && y.is_finite() && m.is_finite()) {
            continue;
        }
        // Undo the vehicle's calibration: subtract motor compensation, invert iron and
        // scale, subtract offsets (the reverse of correct_field).
        let get3 = |cols: &[Option<&[f64]>; 3], names: &[String; 3], def: f64| -> [f64; 3] {
            [0, 1, 2].map(|a| cols[a].and_then(|c| c.get(i)).copied().unwrap_or_else(|| param(&names[a], t, def)))
        };
        let ofs = get3(&ofs_l, &ofs_names, 0.0);
        let mo = [0, 1, 2].map(|a| mo_l[a].and_then(|c| c.get(i)).copied().unwrap_or(0.0));
        let cal = Calibration {
            ofs,
            scale: param(&scale_name, t, 0.0),
            dia: get3(&[None, None, None], &dia_names, 0.0),
            odi: get3(&[None, None, None], &odi_names, 0.0),
            mot: [0.0; 3],
        };
        let mut v = [logged[0] - mo[0], logged[1] - mo[1], logged[2] - mo[2]];
        if cal.dia != [0.0; 3] {
            let Some(inv) = mat3_inv(&cal.iron()) else { continue };
            v = mat_vec(&inv, &v);
        }
        if scale_valid(cal.scale) {
            v = v.map(|x| x / cal.scale);
        }
        let raw = [v[0] - ofs[0], v[1] - ofs[1], v[2] - ofs[2]];
        if raw.iter().any(|v| !v.is_finite()) {
            continue;
        }
        samples.push(Sample { t, raw, sensor: raw, logged, rot: rot_nb(r, p, y), roll: r, pitch: p, yaw: y, motor: m });
    }
    if samples.len() < 30 {
        return Err("too few valid MAG + ATT samples in this range (check Armed only)".into());
    }

    // External compasses: `MAG` is rotated by COMPASS_ORIENT (applied last in
    // `rotate_field`), so undoing it gives the sensor frame, where any orientation can be tried.
    let external = log
        .param_at(&format!("COMPASS_{}", ["EXTERNAL", "EXTERN2", "EXTERN3"][compass_idx.min(2)]), samples[0].t)
        .unwrap_or(0.0)
        != 0.0;
    let logged_orient = log.param_at(&format!("COMPASS_ORIENT{sfx}"), samples[0].t).unwrap_or(0.0) as usize;
    let orient = if external && logged_orient < ROTATIONS.len() {
        let used = opts.orient.map_or(logged_orient, |o| o as usize).min(ROTATIONS.len() - 1);
        let to_sensor = ROTATIONS[logged_orient];
        for smp in &mut samples {
            let sensor = mat_t_vec(&to_sensor, &smp.raw);
            smp.sensor = sensor;
            smp.raw = mat_vec(&ROTATIONS[used], &sensor);
        }
        Some((logged_orient as u8, used as u8))
    } else {
        None
    };

    // The Earth field: WMM where the vehicle flew, else estimated from this flight.
    let (source, mut earth) = match crate::wmm::field_from_log(log) {
        Some((field, (lat, lon))) => (FieldSource::Wmm { lat, lon, field }, field.ned_mg),
        None => {
            (FieldSource::Estimated, estimate_field(&samples).ok_or("too little rotation to estimate the Earth field")?)
        }
    };
    if opts.ref_field_mg > 0 {
        let n = norm(&earth).max(1e-9);
        earth = earth.map(|v| v * opts.ref_field_mg as f64 / n);
    }
    let decl_deg = earth[1].atan2(earth[0]).to_degrees();

    // Gross outliers (glitches): far off even after an offsets fit.
    let mut expected: Vec<[f64; 3]> = samples.iter().map(|s| mat_vec(&s.rot, &earth)).collect();
    let mut outliers_rejected = 0;
    {
        // Unweighted: a lone bad sample (a corrupt ATT row, say) would be alone in its
        // orientation bin, weighted far above the rest, and drag a weighted fit onto itself.
        let w = vec![1.0; samples.len()];
        if let Some(cal) = fit(FitKind::Offsets, &samples, &expected, &w, opts.motor != MotorSource::None) {
            let err: Vec<f64> =
                samples.iter().zip(&expected).map(|(s, e)| dist(&cal.apply(s.raw, s.motor), e)).collect();
            let mut sorted = err.clone();
            sorted.sort_by(f64::total_cmp);
            let thresh = (5.0 * sorted[sorted.len() / 2]).max(150.0);
            let keep: Vec<bool> = err.iter().map(|&e| e <= thresh).collect();
            let n_keep = keep.iter().filter(|&&k| k).count();
            if n_keep >= 30 && n_keep < samples.len() {
                outliers_rejected = samples.len() - n_keep;
                let mut k = keep.iter();
                samples.retain(|_| *k.next().unwrap());
                let mut k = keep.iter();
                expected.retain(|_| *k.next().unwrap());
            }
        }
    }
    let (weights, coverage) = orientation_weights(&expected);
    let use_motor = opts.motor != MotorSource::None;
    let orientation = orient.map(|(logged, used)| {
        let sensor: Vec<[f64; 3]> = samples.iter().map(|s| s.sensor).collect();
        check_orientation(&sensor, &expected, &weights, logged, used)
    });

    let thin = (samples.len() / 2500).max(1);
    let others: Vec<(String, [Vec<f64>; 3])> = compass_tables(log)
        .into_iter()
        .filter(|(i, _)| *i != compass_idx)
        .filter_map(|(_, name)| {
            let t = log.messages.get(&name)?;
            let ts: Vec<f64> = samples.iter().map(|s| s.t).collect();
            let r = [t.num("MagX")?, t.num("MagY")?, t.num("MagZ")?].map(|c| expr::resample(&t.time, &c, &ts));
            Some((name, r))
        })
        .collect();
    let eval = |corr: &dyn Fn(&Sample) -> [f64; 3], cal: Calibration| -> Evaluated {
        let mut se = 0.0;
        let mut hse = 0.0;
        let corrected: Vec<[f64; 3]> = samples.iter().map(corr).collect();
        let mut heading_err = Vec::with_capacity(samples.len());
        for ((s, c), (e, w)) in samples.iter().zip(&corrected).zip(expected.iter().zip(&weights)) {
            se += w * dist(c, e).powi(2);
            let h = wrap_deg(heading_deg(c, s.roll, s.pitch, decl_deg) - s.yaw);
            hse += h * h;
            heading_err.push(h);
        }
        let n = samples.len() as f64;
        let multi = others
            .iter()
            .map(|(name, r)| {
                let mut time = Vec::new();
                let mut diff = Vec::new();
                for (k, s) in samples.iter().enumerate() {
                    let o = [r[0][k], r[1][k], r[2][k]];
                    if o.iter().all(|v| v.is_finite()) {
                        time.push(s.t);
                        diff.push(wrap_deg(
                            heading_deg(&o, s.roll, s.pitch, 0.0) - heading_deg(&corrected[k], s.roll, s.pitch, 0.0),
                        ));
                    }
                }
                let rms = (diff.iter().map(|d| d * d).sum::<f64>() / diff.len().max(1) as f64).sqrt();
                let st = (diff.len() / 2500).max(1);
                MultiCompassCmp {
                    other_name: name.clone(),
                    time: time.into_iter().step_by(st).collect(),
                    heading_diff_deg: diff.into_iter().step_by(st).collect(),
                    rms_diff_deg: rms,
                }
            })
            .collect();
        Evaluated {
            cal,
            rms_mg: (se / n).sqrt(),
            heading_rms_deg: (hse / n).sqrt(),
            norm: corrected.iter().step_by(thin).map(norm).collect(),
            heading_err: heading_err.into_iter().step_by(thin).collect(),
            corrected: corrected.into_iter().step_by(thin).collect(),
            multi,
        }
    };
    // The logged calibration as the vehicle had it.
    let logged_cal = Calibration {
        // As the samples are undone: the logged offsets, else the parameters.
        ofs: [0, 1, 2].map(|a| {
            ofs_l[a].and_then(|c| c.last()).copied().unwrap_or_else(|| {
                log.params.get(&format!("COMPASS_OFS{sfx}_{}", ["X", "Y", "Z"][a])).map_or(0.0, |p| p.value)
            })
        }),
        scale: log.params.get(&format!("COMPASS_SCALE{sfx}")).map_or(0.0, |p| p.value),
        dia: ["X", "Y", "Z"].map(|a| log.params.get(&format!("COMPASS_DIA{sfx}_{a}")).map_or(0.0, |p| p.value)),
        odi: ["X", "Y", "Z"].map(|a| log.params.get(&format!("COMPASS_ODI{sfx}_{a}")).map_or(0.0, |p| p.value)),
        mot: ["X", "Y", "Z"].map(|a| log.params.get(&format!("COMPASS_MOT{sfx}_{a}")).map_or(0.0, |p| p.value)),
    };
    let logged = eval(&|s: &Sample| s.logged, logged_cal);
    let fits = FitKind::ALL
        .iter()
        .map(|&kind| {
            let cal = fit(kind, &samples, &expected, &weights, use_motor);
            let result = cal.map(|cal| eval(&|s: &Sample| cal.apply(s.raw, s.motor), cal));
            let out_of_range = cal.map(|c| c.out_of_range(sfx)).unwrap_or_default();
            Fit { kind, result, out_of_range }
        })
        .collect();

    Ok(FitResult {
        compass_idx,
        motor: opts.motor,
        motor_field,
        orientation,
        samples: samples.len(),
        outliers_rejected,
        coverage,
        source,
        earth_ned: earth,
        logged,
        fits,
        time: samples.iter().step_by(thin).map(|s| s.t).collect(),
        expected: expected.into_iter().step_by(thin).collect(),
    })
}

fn norm(v: &[f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn dist(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    norm(&[a[0] - b[0], a[1] - b[1], a[2] - b[2]])
}

/// One calibration model by weighted least squares (the WebTools' linear formulation):
/// offsets `raw + o + m·mot = e`; scale `s·raw + o' + m·mot = e`; iron `M·raw + o' + m·mot = e`,
/// with `o = o' / s` or `M⁻¹ o'` and the iron matrix normalized by its mean diagonal.
fn fit(kind: FitKind, samples: &[Sample], expected: &[[f64; 3]], w: &[f64], motor: bool) -> Option<Calibration> {
    let base = match kind {
        FitKind::Offsets => 3,
        FitKind::Scale => 4,
        FitKind::Iron => 9,
    };
    let n = base + if motor { 3 } else { 0 };
    let mut ne = Normal::new(n);
    let mut row = vec![0.0; n];
    for ((s, e), &wi) in samples.iter().zip(expected).zip(w) {
        let r = s.raw;
        for a in 0..3 {
            row.fill(0.0);
            row[a] = 1.0;
            let rhs = match kind {
                FitKind::Offsets => e[a] - r[a],
                FitKind::Scale => {
                    row[3] = r[a];
                    e[a]
                }
                FitKind::Iron => {
                    // [d00, d11, d22, d01, d02, d12] at 3..9
                    match a {
                        0 => {
                            row[3] = r[0];
                            row[6] = r[1];
                            row[7] = r[2];
                        }
                        1 => {
                            row[4] = r[1];
                            row[6] = r[0];
                            row[8] = r[2];
                        }
                        _ => {
                            row[5] = r[2];
                            row[7] = r[0];
                            row[8] = r[1];
                        }
                    }
                    e[a]
                }
            };
            if motor {
                row[base + a] = s.motor;
            }
            ne.add(&row, rhs, wi);
        }
    }
    let x = ne.solve()?;
    let mot = if motor { [x[base], x[base + 1], x[base + 2]] } else { [0.0; 3] };
    let o = [x[0], x[1], x[2]];
    let cal = match kind {
        FitKind::Offsets => Calibration { ofs: o, mot, ..Default::default() },
        FitKind::Scale => {
            let s = x[3];
            if s.abs() < 1e-6 {
                return None;
            }
            Calibration { ofs: o.map(|v| v / s), scale: s, mot, ..Default::default() }
        }
        FitKind::Iron => {
            let m = [[x[3], x[6], x[7]], [x[6], x[4], x[8]], [x[7], x[8], x[5]]];
            let ofs = mat_vec(&mat3_inv(&m)?, &o);
            let scale = (x[3] + x[4] + x[5]) / 3.0;
            if scale.abs() < 1e-6 {
                return None;
            }
            Calibration {
                ofs,
                scale,
                dia: [x[3] / scale, x[4] / scale, x[5] / scale],
                odi: [x[6] / scale, x[7] / scale, x[8] / scale],
                mot,
            }
        }
    };
    cal.ofs.iter().chain(&cal.dia).chain(&cal.odi).all(|v| v.is_finite()).then_some(cal)
}

/// With no position for the WMM: the NED field that best fits offsets-only, from the
/// flight itself (`R·b − o = raw`).
fn estimate_field(samples: &[Sample]) -> Option<[f64; 3]> {
    let mut ne = Normal::new(6);
    for s in samples {
        for a in 0..3 {
            let mut row = [s.rot[a][0], s.rot[a][1], s.rot[a][2], 0.0, 0.0, 0.0];
            row[3 + a] = -1.0;
            ne.add(&row, s.raw[a], 1.0);
        }
    }
    let x = ne.solve()?;
    Some([x[0], x[1], x[2]])
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        ui.label("No log loaded");
        return;
    }
    if crate::tool_hints::live_notice(ui, st, "MAGFit") {
        return;
    }
    let li = st.current;
    let log_key = st.logs[li].key();
    let log_arc = st.logs[li].log.clone();
    let vehicle = log_arc.vehicle;
    let tables = compass_tables(&log_arc);
    let log_id = st.logs[li].id;
    if st.magfit.chosen_for.replace(log_id) != Some(log_id) {
        st.magfit.opts.orient = None;
        st.magfit.use_compass = None;
    }
    if tables.is_empty() {
        ui.label(RichText::new("This log has no MAG messages.").weak());
        crate::tool_hints::hint(ui, &crate::tool_hints::compass_logging(&log_arc));
        return;
    }
    let live_range = st.shared.view_x.map(|(a, b)| (st.to_log_time(a), st.to_log_time(b)));
    let clock = st.clock();
    let shown_range = crate::tool_hints::pane_range(st, st.magfit.opts.use_plot_range);
    let filter_note = crate::tool_hints::filter_note(st);
    let filter = st.shared.filter.clone();

    let ms = &mut st.magfit;
    let selected_pos = tables.iter().position(|(i, _)| *i == ms.compass_idx).unwrap_or(0);
    ms.compass_idx = tables[selected_pos].0;
    let selected_name = tables[selected_pos].1.clone();

    let help = &mut st.help_request;
    let sources_request = &mut st.plot_sources_request;
    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
        cluster(ui, "Compass", |ui| {
            egui::ComboBox::from_id_salt("magfit-compass").selected_text(&selected_name).show_ui(ui, |ui| {
                for (idx, name) in &tables {
                    if ui.selectable_value(&mut ms.compass_idx, *idx, name).changed() {
                        // An orientation override belongs to one compass.
                        ms.opts.orient = None;
                        ms.use_compass = None;
                    }
                }
            })
            .response
            .on_hover_text("The compass fitted");
        });
        cluster(ui, "Data", |ui| {
            ui.checkbox(&mut ms.opts.armed_only, "Armed only").on_hover_text("Use only data while armed");
            ui.checkbox(&mut ms.opts.use_plot_range, "Plot range only").on_hover_text(
                "Use only the time range shown in the plots (zoom them to pick a stretch of flight), and only \
                 the time their filter keeps (flight modes, condition)",
            );
            crate::tool_sources::button(ui, sources_request, crate::tool_sources::Tool::MagFit);
        });
        cluster(ui, "Model", |ui| {
            ui.label("Motor compensation").on_hover_text(
                "Also fit COMPASS_MOT for interference that grows with throttle (Copter and Sub: RATE.AOut / CTUN.ThO) or with \
                 battery current (BAT.Curr). Exported with COMPASS_MOTCT.",
            );
            if !ms.opts.motor.applies_to(vehicle) {
                // Chosen for another log.
                ms.opts.motor = MotorSource::None;
            }
            egui::ComboBox::from_id_salt("magfit-motor").selected_text(ms.opts.motor.label()).show_ui(ui, |ui| {
                for src in [MotorSource::None, MotorSource::Throttle, MotorSource::Current] {
                    let ok = src.applies_to(vehicle);
                    ui.add_enabled_ui(ok, |ui| ui.selectable_value(&mut ms.opts.motor, src, src.label()))
                        .response
                        .on_disabled_hover_text(format!(
                            "{} doesn't pass the throttle to the compass, so COMPASS_MOTCT 1 has no effect",
                            vehicle.label()
                        ));
                }
            })
            .response
            .on_hover_text("Motor compensation: what the field the motors add is fitted against");
        });
    });
    if let Some((from, r)) = shown_range {
        let armed = if ms.opts.armed_only { "armed only" } else { "" };
        let kept = filter_note.as_deref().filter(|_| ms.opts.use_plot_range).unwrap_or("");
        crate::tool_hints::range_pill(ui, from, r, &clock, &[armed, kept]);
    }

    let ms = &mut st.magfit;
    // Looked up again: the selector above may have just changed the compass.
    let table_name = tables.iter().find(|(i, _)| *i == ms.compass_idx).map_or(selected_name, |t| t.1.clone());
    let range = if ms.opts.use_plot_range { live_range } else { None };
    let filter = if ms.opts.use_plot_range { filter.clone() } else { Default::default() };
    let key: CacheKey =
        (log_key, ms.compass_idx, ms.opts, range.map(|(a, b)| (a.to_bits(), b.to_bits())), filter.key());
    if let Some((_, rx)) = &ms.job {
        match rx.try_recv() {
            Ok(done) => {
                ms.shown = Some(done);
                ms.job = None;
                ms.fit = true;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ms.job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
    let up_to_date = ms.shown.as_ref().is_some_and(|c| c.key == key);
    let running = ms.job.as_ref().is_some_and(|j| j.0 == key);
    // At once only for the first job: while one runs, a new one waits for the key to settle
    // (one per pause in panning, not one per frame).
    let first = ms.shown.is_none() && ms.job.is_none();
    if !up_to_date && !running && ms.settle.ready(&key, first, ui.ctx()) {
        let cidx = ms.compass_idx;
        let opts = ms.opts;
        let ctx = ui.ctx().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let log_arc = log_arc.clone();
        let job_key = key.clone();
        std::thread::spawn(move || {
            let kept = crate::time_filter::of_log(&filter, &log_arc);
            let result =
                crate::util::guarded("MAGFit", || solve(&log_arc, &table_name, cidx, range, kept.as_deref(), opts));
            let _ = tx.send(Computed { key: job_key, result });
            ctx.request_repaint();
        });
        ms.job = Some((key, rx));
    }

    let busy = ms.job.is_some();
    let Some(shown) = &ms.shown else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Fitting…");
        });
        return;
    };
    let res = match &shown.result {
        Ok(r) => r,
        Err(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return;
        }
    };
    // Show the first fit that solved unless the user picked one.
    if ms.pick.is_some_and(|k| res.fits.iter().all(|f| f.kind != k || !f.valid())) {
        ms.pick = None;
    }
    let pick = if ms.logged { None } else { ms.pick.or_else(|| res.fits.iter().find(|f| f.valid()).map(|f| f.kind)) };
    let warn = ui.visuals().warn_fg_color;

    // What the fit is against, and how much of the sphere the flight covered.
    ui.horizontal_wrapped(|ui| {
        if busy {
            ui.spinner();
        }
        match &res.source {
            FieldSource::Wmm { lat, lon, field } => {
                ui.label(
                    RichText::new(format!(
                        "Expected field: WMM2025 at {lat:.4}, {lon:.4} — {:.0} mG, declination {:.1}°, inclination {:.1}°",
                        norm(&res.earth_ned),
                        field.decl_deg,
                        field.incl_deg
                    ))
                    .small(),
                );
            }
            FieldSource::Estimated => {
                ui.label(
                    RichText::new(
                        "Expected field estimated from this flight (no position in the log): offsets are found, \
                         but scale can't be.",
                    )
                    .small()
                    .color(warn),
                );
            }
        }
        ui.add(egui::DragValue::new(&mut ms.opts.ref_field_mg).range(0..=700).speed(2.0).prefix("strength ").suffix(" mG"))
            .on_hover_text("Override the expected field strength (0 = from the model)");
        ui.separator();
        ui.label(RichText::new("Coverage").small()).on_hover_text(
            "How many vehicle orientations the data covers, out of 80 directions on a sphere (upside-down \
             included). Results are more trustworthy with more coverage; the WebTools suggest above 30%.",
        );
        ui.add(egui::ProgressBar::new(res.coverage as f32).desired_width(80.0).text(format!("{:.0}%", res.coverage * 100.0)));
        let rej = if res.outliers_rejected > 0 { format!(", {} glitches dropped", res.outliers_rejected) } else { String::new() };
        let mot = res.motor_field.as_ref().map_or(String::new(), |f| format!(", motor signal {f}"));
        ui.label(RichText::new(format!("{} samples{rej}{mot}", res.samples)).small().weak())
            .on_hover_text("Glitches: samples more than 5× the median error (and over 150 mG) from an offsets-only fit, left out of every fit");
    });

    // External compass mounting (COMPASS_ORIENT), checked as the WebTools do.
    if let Some(oc) = &res.orientation {
        let sfx = compass_suffix(res.compass_idx);
        ui.horizontal_wrapped(|ui| {
            let orient_label = ui.label(RichText::new(format!("COMPASS_ORIENT{sfx}")).monospace()).on_hover_text(
                "How this external compass is mounted. Every orientation was tried with an offsets-only fit; \
                 the list is sorted by error. The fits above use the one selected here, and the export \
                 includes it.",
            );
            let label = |r: u8, err: f64| {
                let tag = if r == oc.logged { " (logged)" } else { "" };
                let kind = if right_angle(r as usize) { "" } else { " ·45°" };
                format!("{r}: {}{kind}{tag} — {err:.0} mG", rotation_name(r))
            };
            let used_err = oc.ranked.iter().find(|(r, _)| *r == oc.used).map_or(f64::NAN, |x| x.1);
            egui::ComboBox::from_id_salt("magfit-orient")
                .selected_text(label(oc.used, used_err))
                .height(400.0)
                .show_ui(ui, |ui| {
                    for &(r, err) in &oc.ranked {
                        let sel = oc.used == r;
                        if ui.selectable_label(sel, label(r, err)).clicked() && !sel {
                            ms.opts.orient = (r != oc.logged).then_some(r);
                        }
                    }
                })
                .response
                .labelled_by(orient_label.id);
            let ratio = oc.ratio();
            if let Some(best) = oc.suggestion() {
                let txt = format!("Best match: {} — {ratio:.1}× lower error than the next", rotation_name(best));
                ui.label(RichText::new(txt).small().color(warn));
                if ui.small_button("Use it").clicked() {
                    ms.opts.orient = (best != oc.logged).then_some(best);
                }
            } else if oc.ranked.first().is_some_and(|b| b.0 == oc.used) {
                ui.label(RichText::new(format!("Best match ({ratio:.1}× lower error than the next)")).small().weak());
            } else {
                ui.label(
                    RichText::new(format!(
                        "No clear best: the top two differ by only {ratio:.2}× (over {:.2}× needed; more \
                         varied orientations in the flight separate them)",
                        OrientCheck::CLEAR
                    ))
                    .small()
                    .weak(),
                );
            }
        });
    }

    // The logged calibration and the three fits side by side.
    let sfx = compass_suffix(res.compass_idx);
    let mut export: Option<String> = None;
    let dark = ui.visuals().dark_mode;
    let good = if dark { Color32::from_rgb(80, 200, 120) } else { Color32::from_rgb(25, 135, 60) };
    let picked_eval = pick.and_then(|k| res.fits.iter().find(|f| f.kind == k)).and_then(|f| f.result.as_ref());
    egui::ScrollArea::horizontal().id_salt("magfit-table").show(ui, |ui| {
        egui::Grid::new("magfit-params").striped(true).spacing([14.0, 2.0]).show(ui, |ui| {
            ui.label("");
            if ui
                .selectable_label(pick.is_none(), RichText::new("As logged").strong())
                .on_hover_text("The calibration the vehicle flew with")
                .clicked()
            {
                ms.pick = None;
                ms.logged = true;
            }
            for f in &res.fits {
                let r = ui
                    .add_enabled(
                        f.valid(),
                        egui::Button::selectable(pick == Some(f.kind), RichText::new(f.kind.label()).strong()),
                    )
                    .on_hover_text(f.kind.hint())
                    .on_disabled_hover_text(if f.result.is_none() {
                        format!(
                            "{}\n\nNo solution: the flight didn't turn through enough orientations for this model.",
                            f.kind.hint()
                        )
                    } else {
                        format!(
                            "{}\n\nNot usable: {} outside the limits (shown in color). Usually the flight didn't turn \
                             through enough orientations (see Coverage) for this model.",
                            f.kind.hint(),
                            f.out_of_range.join(", ")
                        )
                    });
                if r.clicked() {
                    ms.pick = Some(f.kind);
                    ms.logged = false;
                }
            }
            ui.label(RichText::new("Range").small().weak())
                .on_hover_text("Logged (hollow) → selected fit (filled) within allowed limits");
            ui.end_row();

            // Error rows with inline proportional horizontal bars and % delta vs As logged.
            let err_row = |ui: &mut egui::Ui,
                           name: &str,
                           hint: &str,
                           val: &dyn Fn(&Evaluated) -> f64,
                           fmt: &dyn Fn(f64) -> String| {
                ui.label(RichText::new(name).monospace()).on_hover_text(hint);
                let logged_v = val(&res.logged);
                let max_v = res
                    .fits
                    .iter()
                    .filter_map(|f| f.result.as_ref().map(val))
                    .filter(|v| v.is_finite())
                    .fold(if logged_v.is_finite() { logged_v } else { 0.0 }, f64::max)
                    .max(1e-6);
                let draw_err = |ui: &mut egui::Ui, v: f64, is_logged: bool, selected: bool| {
                    let delta = if is_logged { None } else { pct_change(logged_v, v) };
                    let text = match delta {
                        Some(d) => format!("{}  {:+.0}%", fmt(v), d),
                        None => fmt(v),
                    };
                    let col = match delta {
                        Some(d) if d < -0.5 => good,
                        Some(d) if d > 0.5 => warn,
                        _ => ui.visuals().text_color(),
                    };
                    let rt = RichText::new(text).monospace().color(col);
                    let resp = ui.label(if selected { rt.strong() } else { rt });
                    let frac = (v / max_v).clamp(0.0, 1.0) as f32;
                    if frac > 0.0 {
                        let bar_col = if is_logged {
                            ui.visuals().weak_text_color().gamma_multiply(0.55)
                        } else if v <= logged_v {
                            good.gamma_multiply(0.75)
                        } else {
                            warn.gamma_multiply(0.85)
                        };
                        let r = resp.rect;
                        let bar = egui::Rect::from_min_max(
                            egui::pos2(r.left(), r.bottom() - 2.0),
                            egui::pos2(r.left() + r.width() * frac, r.bottom() + 1.0),
                        );
                        ui.painter().rect_filled(bar, 1.0, bar_col);
                    }
                };
                draw_err(ui, logged_v, true, pick.is_none());
                for f in &res.fits {
                    match &f.result {
                        Some(e) => draw_err(ui, val(e), false, pick == Some(f.kind)),
                        None => {
                            ui.label(RichText::new("—").weak());
                        }
                    }
                }
                ui.label("");
                ui.end_row();
            };
            err_row(
                ui,
                "Field error",
                "RMS distance from the expected field, weighted by orientation (mG)",
                &|e| e.rms_mg,
                &|v| format!("{v:.1} mG"),
            );
            err_row(
                ui,
                "Heading error",
                "RMS of the compass heading minus ATT.Yaw (°)",
                &|e| e.heading_rms_deg,
                &|v| format!("{v:.1}°"),
            );

            // Parameter rows with dimmed identity values, emphasized active column, and limit tracks.
            let cell = |ui: &mut egui::Ui,
                        e: Option<&Evaluated>,
                        get: &dyn Fn(&Evaluated) -> String,
                        is_id: &dyn Fn(&Evaluated) -> bool,
                        bad: bool,
                        selected: bool| match e {
                Some(e) => {
                    let mut t = RichText::new(get(e)).monospace();
                    if bad {
                        t = t.color(warn);
                    } else if is_id(e) {
                        t = t.weak();
                    } else if selected {
                        t = t.strong();
                    }
                    ui.label(t).on_hover_text(if bad {
                        "Outside the WebTools' limits, so this fit can't be exported"
                    } else {
                        ""
                    });
                }
                None => {
                    ui.label(RichText::new("—").weak());
                }
            };
            let bullet = |ui: &mut egui::Ui,
                          logged_v: f64,
                          sel_v: Option<f64>,
                          bounds: Option<((f64, f64), f64)>,
                          bad: bool| {
                let Some(((lo, hi), neutral)) = bounds else {
                    ui.label("");
                    return;
                };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(84.0, 14.0), egui::Sense::hover());
                let p = ui.painter();
                let cy = rect.center().y;
                let x_of = |v: f64| rect.left() + 5.0 + (rect.width() - 10.0) * range_norm(v, lo, hi);
                let track_col = ui.visuals().weak_text_color().gamma_multiply(0.5);
                p.line_segment(
                    [egui::pos2(rect.left() + 5.0, cy), egui::pos2(rect.right() - 5.0, cy)],
                    egui::Stroke::new(1.5, track_col),
                );
                let xn = x_of(neutral);
                p.line_segment([egui::pos2(xn, cy - 4.0), egui::pos2(xn, cy + 4.0)], egui::Stroke::new(1.0, track_col));
                let xl = x_of(logged_v);
                if let Some(sv) = sel_v {
                    let xs = x_of(sv);
                    let dot_col = if bad { warn } else { good };
                    p.line_segment(
                        [egui::pos2(xl, cy), egui::pos2(xs, cy)],
                        egui::Stroke::new(2.0, dot_col.gamma_multiply(0.75)),
                    );
                    p.circle_filled(egui::pos2(xs, cy), 3.2, dot_col);
                }
                p.circle_stroke(egui::pos2(xl, cy), 3.0, egui::Stroke::new(1.2, ui.visuals().text_color()));
                let tip = match sel_v {
                    Some(sv) => format!("Logged: {logged_v:.3} → Selected: {sv:.3}\nLimits: {lo} .. {hi}"),
                    None => format!("Logged: {logged_v:.3}\nLimits: {lo} .. {hi}"),
                };
                resp.on_hover_text(tip);
            };
            #[allow(clippy::too_many_arguments)]
            let row = |ui: &mut egui::Ui,
                       name: &str,
                       hint: &str,
                       num: &dyn Fn(&Evaluated) -> f64,
                       get: &dyn Fn(&Evaluated) -> String,
                       is_id: &dyn Fn(&Evaluated) -> bool,
                       param: Option<&str>,
                       bounds: Option<((f64, f64), f64)>| {
                ui.label(RichText::new(name).monospace()).on_hover_text(hint);
                cell(ui, Some(&res.logged), get, is_id, false, pick.is_none());
                let mut sel_bad = false;
                for f in &res.fits {
                    let bad = param.is_some_and(|p| f.out_of_range.iter().any(|o| o == p));
                    if pick == Some(f.kind) {
                        sel_bad = bad;
                    }
                    cell(ui, f.result.as_ref(), get, is_id, bad, pick == Some(f.kind));
                }
                let lv = num(&res.logged);
                let lv = if bounds.is_some_and(|(_, n)| n == 1.0) && lv == 0.0 { 1.0 } else { lv };
                let sv = picked_eval.map(num);
                bullet(ui, lv, sv, bounds, sel_bad);
                ui.end_row();
            };
            let ax = ["X", "Y", "Z"];
            for (a, n) in ax.iter().enumerate() {
                let p = format!("COMPASS_OFS{sfx}_{n}");
                row(
                    ui,
                    &p,
                    "Offset (mG)",
                    &|e| e.cal.ofs[a],
                    &|e| format!("{:.1}", e.cal.ofs[a]),
                    &|e| e.cal.ofs[a].abs() < 1e-6,
                    Some(&p),
                    Some((OFS_RANGE, 0.0)),
                );
            }
            let p = format!("COMPASS_SCALE{sfx}");
            row(
                ui,
                &p,
                "Scale (0 or 1 = none)",
                &|e| e.cal.scale,
                &|e| format!("{:.4}", e.cal.scale),
                &|e| e.cal.scale == 0.0 || (e.cal.scale - 1.0).abs() < 1e-6,
                Some(&p),
                Some((SCALE_RANGE, 1.0)),
            );
            for (a, n) in ax.iter().enumerate() {
                let p = format!("COMPASS_DIA{sfx}_{n}");
                row(
                    ui,
                    &p,
                    "Iron matrix diagonal",
                    &|e| e.cal.dia[a],
                    &|e| format!("{:.4}", e.cal.dia[a]),
                    &|e| (e.cal.dia[a] - 1.0).abs() < 1e-6,
                    Some(&p),
                    Some((DIA_RANGE, 1.0)),
                );
            }
            for (a, n) in ax.iter().enumerate() {
                let p = format!("COMPASS_ODI{sfx}_{n}");
                row(
                    ui,
                    &p,
                    "Iron matrix off-diagonal",
                    &|e| e.cal.odi[a],
                    &|e| format!("{:.4}", e.cal.odi[a]),
                    &|e| e.cal.odi[a].abs() < 1e-6,
                    Some(&p),
                    Some((ODI_RANGE, 0.0)),
                );
            }
            if res.motor != MotorSource::None || res.logged.cal.mot != [0.0; 3] {
                for (a, n) in ax.iter().enumerate() {
                    let p = format!("COMPASS_MOT{sfx}_{n}");
                    row(
                        ui,
                        &p,
                        "Motor compensation (mG per unit throttle or per amp)",
                        &|e| e.cal.mot[a],
                        &|e| format!("{:.3}", e.cal.mot[a]),
                        &|e| e.cal.mot[a].abs() < 1e-6,
                        Some(&p),
                        None,
                    );
                }
            }
        });
    });
    if pick == Some(FitKind::Iron) {
        let ofs_rms = res
            .fits
            .iter()
            .find(|f| f.kind == FitKind::Offsets && f.valid())
            .and_then(|f| f.result.as_ref())
            .map(|e| e.rms_mg);
        let iron_rms = res
            .fits
            .iter()
            .find(|f| f.kind == FitKind::Iron && f.valid())
            .and_then(|f| f.result.as_ref())
            .map(|e| e.rms_mg);
        if let (Some(or), Some(ir)) = (ofs_rms, iron_rms) {
            if ir > or * 0.95 {
                ui.label(
                    RichText::new(
                        "Offsets + iron improves field RMS by less than 5% over Offsets — the simpler model is less likely to overfit.",
                    )
                    .small()
                    .weak(),
                );
            }
        }
    }
    let picked_fit = pick.and_then(|k| res.fits.iter().find(|f| f.kind == k));
    ui.horizontal_wrapped(|ui| {
        cluster(ui, "Apply", |ui| {
            let can = picked_fit.is_some_and(|f| f.valid());
            if ui
                .add_enabled(can, egui::Button::new("Export .param…"))
                .on_hover_text(
                    "Save the selected fit's COMPASS_OFS, SCALE, DIA, ODI and MOT, COMPASS_MOTCT with a motor \
                     model, and COMPASS_USE unless kept",
                )
                .on_disabled_hover_text("Select a fit (column heading) to export")
                .clicked()
            {
                if let Some(Fit { result: Some(e), .. }) = picked_fit {
                    export = Some(e.cal.to_param_text(
                        res.compass_idx,
                        res.motor,
                        res.orientation.as_ref().map(|o| o.used),
                        ms.use_compass,
                    ));
                }
            }
            let use_name = format!("COMPASS_USE{}", compass_suffix(res.compass_idx));
            let logged_use = log_arc.params.get(&use_name).map(|p| p.value);
            let keep = match logged_use {
                Some(v) => format!("{use_name}: keep ({v})"),
                None => format!("{use_name}: keep"),
            };
            let text = |u: Option<bool>| match u {
                None => keep.clone(),
                Some(true) => format!("{use_name}: 1 (use)"),
                Some(false) => format!("{use_name}: 0 (don't use)"),
            };
            egui::ComboBox::from_id_salt("magfit-use")
                .selected_text(text(ms.use_compass))
                .show_ui(ui, |ui| {
                    for u in [None, Some(true), Some(false)] {
                        ui.selectable_value(&mut ms.use_compass, u, text(u));
                    }
                })
                .response
                .on_hover_text(
                    "Whether the vehicle uses this compass for heading, written with the export. Keep leaves \
                     it out of the file. Don't use suits a compass that fits poorly or sits near interference; \
                     another compass must then be in use.",
                );
        });
        if res.fits.iter().all(|f| !f.valid()) {
            ui.label(
                RichText::new(
                    "No fit is within limits. Fly a pattern with turns, climbs and banks in many directions, or \
                     pick a range with more maneuvering (Plot range only).",
                )
                .small()
                .color(warn),
            );
        }
    });

    ui.horizontal_wrapped(|ui| {
        crate::util::segmented_value(
            ui,
            &mut ms.view,
            &[
                (MagView::Norm, "Field strength", ""),
                (MagView::HeadingErr, "Heading error", ""),
                (MagView::ThreeAxis, "X / Y / Z", ""),
                (MagView::MultiCompass, "Other compasses", ""),
            ],
        );
    });

    let fit = std::mem::take(&mut ms.fit);
    let view = ms.view;
    // Before the views, some of which return early.
    if let Some(text) = export {
        if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
            .add_filter("Parameters", &["param"])
            .set_file_name("magfit.param")
            .save_file()
            .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
        {
            match crate::util::write_atomic(&p, text.as_bytes()) {
                Err(e) => st.notices.push((format!("Could not write {}: {e}", p.display()), true)),
                Ok(()) => st.notices.push((format!("Saved {}", p.display()), false)),
            }
        }
    }

    let shown_eval = picked_fit.and_then(|f| f.result.as_ref());
    let shown_name = picked_fit.map_or("As logged", |f| f.kind.label());
    let cursor = st.shared.cursor_t.map(|t| t - st.logs[li].offset());
    let mut clicked_t = None;
    // One `Line` per unbroken run (gaps while disarmed); the legend merges them by name.
    let line =
        |pu: &mut egui_plot::PlotUi, name: &str, xs: &[f64], ys: Vec<f64>, col: Color32, w: f32, style: LineStyle| {
            let pts = crate::util::break_gaps(xs.iter().zip(ys).map(|(&t, v)| [t, v]).collect());
            for run in crate::util::gap_runs(&pts) {
                pu.add(
                    Line::new(name, PlotPoints::from(run.to_vec())).color(col).width(w).style(style).allow_band(false),
                );
            }
        };
    let gray = Color32::from_gray(140);
    let blue = Color32::from_rgb(80, 180, 255);
    let (plot_id, y_label, unit) = match view {
        MagView::Norm => ("magfit-norm", "|field| (mG)", " mG"),
        MagView::HeadingErr => ("magfit-hdg-err", "heading − ATT.Yaw (°)", "°"),
        MagView::ThreeAxis => ("magfit-3axis", "field (mG)", " mG"),
        MagView::MultiCompass => ("magfit-multi", "other − this compass heading (°)", "°"),
    };
    let multi = shown_eval.unwrap_or(&res.logged).multi.clone();
    if view == MagView::MultiCompass {
        if multi.is_empty() {
            ui.label(RichText::new("This log has only one compass.").weak());
            return;
        }
        let summary: Vec<String> =
            multi.iter().map(|c| format!("RMS vs {}: {:.1}°", c.other_name, c.rms_diff_deg)).collect();
        ui.label(RichText::new(format!("{} ({shown_name})", summary.join(" · "))).small().weak());
    }
    let resp = Plot::new(plot_id)
        .x_axis_label("time")
        .y_axis_label(y_label)
        .x_axis_formatter(|m, _| fmt_time(m.value))
        .label_formatter(hover_values("", fmt_time, decimals(1, unit)))
        .show_wheel_zoomable(ui, |pu| {
            if fit {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
            match view {
                MagView::Norm => {
                    pu.add(
                        HLine::new("expected", norm(&res.earth_ned))
                            .color(Color32::from_gray(110))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                    line(pu, "As logged", &res.time, res.logged.norm.clone(), gray, 1.0, LineStyle::Solid);
                    if let Some(e) = shown_eval {
                        line(pu, shown_name, &res.time, e.norm.clone(), blue, 1.5, LineStyle::Solid);
                    }
                }
                MagView::HeadingErr => {
                    pu.add(
                        HLine::new("0°", 0.0)
                            .color(Color32::from_gray(110))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                    line(pu, "As logged", &res.time, res.logged.heading_err.clone(), gray, 1.0, LineStyle::Solid);
                    if let Some(e) = shown_eval {
                        line(
                            pu,
                            shown_name,
                            &res.time,
                            e.heading_err.clone(),
                            Color32::from_rgb(100, 210, 140),
                            1.5,
                            LineStyle::Solid,
                        );
                    }
                }
                MagView::ThreeAxis => {
                    let colors = [
                        Color32::from_rgb(240, 100, 100),
                        Color32::from_rgb(100, 210, 120),
                        Color32::from_rgb(90, 175, 255),
                    ];
                    let e = shown_eval.unwrap_or(&res.logged);
                    for (a, n) in ["X", "Y", "Z"].iter().enumerate() {
                        line(
                            pu,
                            &format!("{n} {shown_name}"),
                            &res.time,
                            e.corrected.iter().map(|m| m[a]).collect(),
                            colors[a],
                            1.4,
                            LineStyle::Solid,
                        );
                        line(
                            pu,
                            &format!("{n} expected"),
                            &res.time,
                            res.expected.iter().map(|m| m[a]).collect(),
                            colors[a].gamma_multiply(0.65),
                            1.0,
                            LineStyle::dashed_dense(),
                        );
                    }
                }
                MagView::MultiCompass => {
                    pu.add(
                        HLine::new("0°", 0.0)
                            .color(Color32::from_gray(110))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                    let palette = [
                        Color32::from_rgb(245, 169, 127),
                        Color32::from_rgb(166, 218, 149),
                        Color32::from_rgb(198, 160, 246),
                    ];
                    for (ci, cmp) in multi.iter().enumerate() {
                        line(
                            pu,
                            &cmp.other_name,
                            &cmp.time,
                            cmp.heading_diff_deg.clone(),
                            palette[ci % palette.len()],
                            1.4,
                            LineStyle::Solid,
                        );
                    }
                }
            }
            if let Some(t) = cursor {
                pu.add(VLine::new("cursor", t).color(Color32::from_rgba_unmultiplied(255, 220, 120, 180)).width(1.0));
            }
            if let Some(p) = pu.pointer_coordinate() {
                clicked_t = Some(p.x);
            }
        });
    if resp.response.clicked() {
        if let Some(t) = clicked_t {
            st.shared.center_on(st.to_timeline(t));
        }
    }
}

/// MAGFit's options kept between sessions (the compass, motor source and orientation belong to a log).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    view: MagView,
    armed_only: bool,
    use_plot_range: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        MagFitState::default().prefs()
    }
}

impl MagFitState {
    /// The fitted compass's field, and the battery current on the right axis (motor
    /// interference).
    pub fn plot_sources(&self, log: &Log) -> Option<crate::tool_sources::Sources> {
        use crate::tool_sources::{field, Sources};
        let tables = compass_tables(log);
        let (_, mag) = tables.iter().find(|(i, _)| *i == self.compass_idx).or(tables.first())?;
        let mut fields: Vec<String> = ["MagX", "MagY", "MagZ"].iter().map(|f| format!("{mag}.{f}")).collect();
        if let Some(c) = field(log, "BAT", "Curr") {
            fields.push(format!("{c}:2"));
        }
        Sources::new(format!("MAGFit: {mag}"), fields)
    }

    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs { view: self.view, armed_only: self.opts.armed_only, use_plot_range: self.opts.use_plot_range }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.view = p.view;
        self.opts.armed_only = p.armed_only;
        self.opts.use_plot_range = p.use_plot_range;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the WebTools: a different orientation is suggested when the next best's mean
    /// squared error is over twice the best's (RMS 10 vs 15 mG: 2.25×), not twice the RMS.
    #[test]
    fn orientation_suggestion_matches_webtools_cost_ratio() {
        let oc = |next: f64| OrientCheck { logged: 0, used: 0, ranked: vec![(8, 10.0), (0, next)] };
        assert_eq!(oc(15.0).suggestion(), Some(8));
        assert_eq!(oc(14.0).suggestion(), None); // 1.96× in squared error
    }

    /// The fit compares parameters by their scaled pivots, not raw diagonals: a well-posed
    /// fit with columns in very different units solves; nearly proportional columns don't.
    #[test]
    fn normal_equations_judge_conditioning_by_scaled_pivots() {
        let truth = [3.0, 2e-5, 40.0];
        let mut ne = Normal::new(3);
        for i in 0..200 {
            let u = (i as f64 * 0.37).sin();
            // An offset (1), a scale-like column (~1e5) and a throttle-like one (~0.01).
            let row = [1.0, 1e5 * (1.0 + 0.5 * u), 0.01 * (i as f64 * 0.11).cos()];
            let rhs: f64 = row.iter().zip(&truth).map(|(r, t)| r * t).sum();
            ne.add(&row, rhs, 1.0);
        }
        let x = ne.solve().expect("well posed");
        for (x, t) in x.iter().zip(&truth) {
            assert!((x / t - 1.0).abs() < 1e-6, "{x} vs {t}");
        }

        let mut ne = Normal::new(2);
        for i in 0..200 {
            let u = (i as f64 * 0.37).sin();
            ne.add(&[u, 1e5 * u * (1.0 + 1e-13 * i as f64)], u, 1.0);
        }
        assert!(ne.solve().is_none(), "columns in proportion");
    }
    use logcore::{Column, FieldMeta, LogFormat, MsgTable, Param};

    fn mk_table(name: &str, cols: &[(&str, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap_or(name).into(),
            instance: None,
            fields: cols.iter().map(|(n, _)| FieldMeta { name: (*n).into(), ..Default::default() }).collect(),
            columns: cols.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    const LAT: f64 = 35.0;
    const LON: f64 = -106.6;

    /// A flight tumbling through many orientations near Albuquerque. The sensor sees
    /// `raw = cal⁻¹(expected)` for `truth`; the log records `logged_cal(raw)` with its
    /// offsets in `OfsX..` and motor offset in `MOX..`, as the firmware does.
    fn synthetic_log(truth: Calibration, logged_cal: Calibration, motor: Option<&str>) -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        let (field, _) = {
            log.messages.insert(
                "POS".into(),
                mk_table(
                    "POS",
                    &[("Lat", vec![LAT; 2]), ("Lng", vec![LON; 2]), ("Alt", vec![1600.0; 2])],
                    vec![0.0, 1.0],
                ),
            );
            crate::wmm::field_from_log(&log).unwrap()
        };
        let n = 1500;
        let time: Vec<f64> = (0..n).map(|k| k as f64 * 0.1).collect();
        let roll: Vec<f64> = time.iter().map(|&t| 170.0 * (0.21 * t).sin()).collect();
        let pitch: Vec<f64> = time.iter().map(|&t| 80.0 * (0.37 * t + 0.7).sin()).collect();
        let yaw: Vec<f64> = time.iter().map(|&t| (t * 23.0).rem_euclid(360.0)).collect();
        let sig: Vec<f64> = time.iter().map(|&t| 0.5 + 0.4 * (0.3 * t).sin()).collect();
        let mut cols: [Vec<f64>; 9] = Default::default();
        for k in 0..n {
            let e = mat_vec(&rot_nb(roll[k], pitch[k], yaw[k]), &field.ned_mg);
            // Invert truth: raw = (S·D)⁻¹ (e − mot·m) − ofs
            let mut v = [0, 1, 2].map(|a| e[a] - truth.mot[a] * sig[k]);
            v = mat_vec(&mat3_inv(&truth.iron()).unwrap(), &v);
            if scale_valid(truth.scale) {
                v = v.map(|x| x / truth.scale);
            }
            let raw = [0, 1, 2].map(|a| v[a] - truth.ofs[a]);
            let logged = logged_cal.apply(raw, sig[k]);
            for a in 0..3 {
                cols[a].push(logged[a]);
                cols[3 + a].push(logged_cal.ofs[a]);
                cols[6 + a].push(logged_cal.mot[a] * sig[k]);
            }
        }
        let names = ["MagX", "MagY", "MagZ", "OfsX", "OfsY", "OfsZ", "MOX", "MOY", "MOZ"];
        let mag_cols: Vec<(&str, Vec<f64>)> = names.iter().zip(cols).map(|(n, c)| (*n, c)).collect();
        log.messages
            .insert("ATT".into(), mk_table("ATT", &[("Roll", roll), ("Pitch", pitch), ("Yaw", yaw)], time.clone()));
        log.messages.insert("MAG".into(), mk_table("MAG", &mag_cols, time.clone()));
        if let Some(m) = motor {
            let (tbl, col) = if m == "BAT" { ("BAT", "Curr") } else { ("CTUN", "ThO") };
            log.messages.insert(tbl.into(), mk_table(tbl, &[(col, sig)], time));
        }
        let mut set = |k: &str, v: f64| {
            log.params.insert(k.into(), Param { name: k.into(), value: v, default: None, history: vec![] });
        };
        let ax = ["X", "Y", "Z"];
        for (a, n) in ax.iter().enumerate() {
            set(&format!("COMPASS_DIA_{n}"), logged_cal.dia[a]);
            set(&format!("COMPASS_ODI_{n}"), logged_cal.odi[a]);
            set(&format!("COMPASS_MOT_{n}"), logged_cal.mot[a]);
        }
        set("COMPASS_SCALE", logged_cal.scale);
        log
    }

    fn opts(motor: MotorSource) -> FitOptions {
        FitOptions { motor, armed_only: true, use_plot_range: false, ref_field_mg: 0, orient: None }
    }

    fn get(r: &FitResult, k: FitKind) -> &Evaluated {
        r.fits.iter().find(|f| f.kind == k).unwrap().result.as_ref().unwrap()
    }

    #[test]
    fn recovers_offsets_through_an_old_calibration() {
        let truth = Calibration { ofs: [120.0, -85.0, 60.0], ..Default::default() };
        // The vehicle flew with wrong offsets, an iron matrix, scale and motor comp: all undone.
        let old = Calibration {
            ofs: [30.0, 10.0, -20.0],
            scale: 1.05,
            dia: [1.02, 0.97, 1.01],
            odi: [0.01, -0.02, 0.015],
            mot: [5.0, -3.0, 2.0],
        };
        let log = synthetic_log(truth, old, Some("BAT"));
        let r = solve(&log, "MAG", 0, None, None, opts(MotorSource::None)).unwrap();
        assert!(matches!(r.source, FieldSource::Wmm { .. }));
        let o = get(&r, FitKind::Offsets);
        for a in 0..3 {
            assert!((o.cal.ofs[a] - truth.ofs[a]).abs() < 0.5, "ofs={:?}", o.cal.ofs);
        }
        assert!(o.rms_mg < 0.5 && o.heading_rms_deg < 0.2, "rms={} hdg={}", o.rms_mg, o.heading_rms_deg);
        assert!(r.logged.rms_mg > 20.0, "the old calibration was off: {}", r.logged.rms_mg);
        assert!(r.coverage > 0.5, "coverage={}", r.coverage);
    }

    #[test]
    fn throttle_compensation_only_where_the_firmware_applies_it() {
        let truth = Calibration { ofs: [95.0, -70.0, 45.0], ..Default::default() };
        let mut log = synthetic_log(truth, Calibration::default(), Some("CTUN"));
        log.vehicle = logcore::VehicleType::Plane;
        assert!(solve(&log, "MAG", 0, None, None, opts(MotorSource::Throttle)).is_err());
        assert!(solve(&log, "MAG", 0, None, None, opts(MotorSource::None)).is_ok());
        log.vehicle = logcore::VehicleType::Copter;
        assert!(solve(&log, "MAG", 0, None, None, opts(MotorSource::Throttle)).is_ok());
    }

    #[test]
    fn recovers_scale_iron_and_motor() {
        let truth = Calibration {
            ofs: [95.0, -70.0, 45.0],
            scale: 1.08,
            dia: [1.05, 0.96, 0.99],
            odi: [0.03, -0.02, 0.01],
            mot: [80.0, -55.0, 40.0],
        };
        let log = synthetic_log(truth, Calibration::default(), Some("CTUN"));
        let r = solve(&log, "MAG", 0, None, None, opts(MotorSource::Throttle)).unwrap();
        let i = get(&r, FitKind::Iron);
        // The model's iron matrix is normalized so its diagonal averages 1.
        let s_true = truth.scale * (truth.dia.iter().sum::<f64>() / 3.0);
        assert!((i.cal.scale - s_true).abs() < 1e-3, "scale {} vs {s_true}", i.cal.scale);
        for a in 0..3 {
            assert!((i.cal.ofs[a] - truth.ofs[a]).abs() < 0.5, "ofs={:?}", i.cal.ofs);
            assert!((i.cal.mot[a] - truth.mot[a]).abs() < 0.5, "mot={:?}", i.cal.mot);
            assert!((i.cal.dia[a] * i.cal.scale - truth.dia[a] * truth.scale).abs() < 1e-3, "dia={:?}", i.cal.dia);
            assert!((i.cal.odi[a] * i.cal.scale - truth.odi[a] * truth.scale).abs() < 1e-3, "odi={:?}", i.cal.odi);
        }
        assert!(i.rms_mg < 0.5);
        assert!(get(&r, FitKind::Offsets).rms_mg > get(&r, FitKind::Scale).rms_mg);
        assert!(get(&r, FitKind::Scale).rms_mg > i.rms_mg);
        let text = i.cal.to_param_text(0, MotorSource::Throttle, None, None);
        assert!(
            text.contains("COMPASS_MOTCT,1\n") && text.contains("COMPASS_DIA_X,") && text.contains("COMPASS_SCALE,")
        );
    }

    #[test]
    fn a_fit_applied_like_the_firmware_reproduces_the_expected_field() {
        let truth = Calibration { ofs: [10.0, 20.0, -30.0], scale: 0.95, ..Default::default() };
        let log = synthetic_log(truth, Calibration::default(), None);
        let r = solve(&log, "MAG", 0, None, None, opts(MotorSource::None)).unwrap();
        let s = get(&r, FitKind::Scale);
        assert!((s.cal.scale - 0.95).abs() < 1e-3, "scale={}", s.cal.scale);
        // Offsets-only must still clear old iron/scale on export.
        let o = get(&r, FitKind::Offsets).cal.to_param_text(0, MotorSource::None, None, Some(false));
        assert!(
            o.contains("COMPASS_SCALE,1.0000")
                && o.contains("COMPASS_DIA_X,1.0000")
                && o.contains("COMPASS_MOT_X,0.0000")
        );
        assert!(!o.contains("COMPASS_MOTCT"), "shared by every compass: left as it is");
        assert!(o.contains("COMPASS_USE,0\n"));
        let o2 = get(&r, FitKind::Offsets).cal.to_param_text(1, MotorSource::None, None, Some(true));
        assert!(o2.contains("COMPASS_USE2,1\n") && o2.contains("COMPASS_OFS2_X,"));
    }

    #[test]
    fn rejects_glitches_and_compares_other_compasses() {
        let truth = Calibration { ofs: [50.0, -40.0, 30.0], ..Default::default() };
        let mut log = synthetic_log(truth, truth, None);
        let mag = log.messages.get_mut("MAG").unwrap();
        if let Column::Num(x) = &mut mag.columns[0] {
            for &k in &[20usize, 400, 900] {
                x[k] += 5000.0;
            }
        }
        let mut m2 = log.messages.get("MAG").unwrap().clone();
        m2.name = "MAG[1]".into();
        m2.instance = Some(1);
        log.messages.insert("MAG[1]".into(), m2);
        let r = solve(&log, "MAG", 0, None, None, opts(MotorSource::None)).unwrap();
        assert!(r.outliers_rejected >= 3, "rejected {}", r.outliers_rejected);
        let o = get(&r, FitKind::Offsets);
        assert_eq!(o.multi.len(), 1);
        assert!(o.multi[0].rms_diff_deg < 0.5, "rms diff {}", o.multi[0].rms_diff_deg);
        assert!(r.logged.rms_mg < 1.0, "logged calibration was right: {}", r.logged.rms_mg);
    }

    #[test]
    fn without_a_position_the_field_is_estimated() {
        let truth = Calibration { ofs: [70.0, 15.0, -25.0], ..Default::default() };
        let mut log = synthetic_log(truth, Calibration::default(), None);
        log.messages.shift_remove("POS");
        let r = solve(&log, "MAG", 0, None, None, opts(MotorSource::None)).unwrap();
        assert!(matches!(r.source, FieldSource::Estimated));
        let o = get(&r, FitKind::Offsets);
        for a in 0..3 {
            assert!((o.cal.ofs[a] - truth.ofs[a]).abs() < 1.0, "ofs={:?}", o.cal.ofs);
        }
    }

    #[test]
    #[allow(clippy::needless_range_loop)]
    fn rotation_table_matches_its_names() {
        let rx = |a: f64| {
            let (s, c) = a.to_radians().sin_cos();
            [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
        };
        let ry = |a: f64| {
            let (s, c) = a.to_radians().sin_cos();
            [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
        };
        let rz = |a: f64| {
            let (s, c) = a.to_radians().sin_cos();
            [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
        };
        let mul = |a: [[f64; 3]; 3], b: [[f64; 3]; 3]| {
            let mut m = [[0.0; 3]; 3];
            for r in 0..3 {
                for c in 0..3 {
                    m[r][c] = (0..3).map(|k| a[r][k] * b[k][c]).sum();
                }
            }
            m
        };
        for (r, m) in ROTATIONS.iter().enumerate() {
            // A proper rotation: orthonormal, determinant +1.
            let mt = [[m[0][0], m[1][0], m[2][0]], [m[0][1], m[1][1], m[2][1]], [m[0][2], m[1][2], m[2][2]]];
            let id = mul(*m, mt);
            for a in 0..3 {
                for b in 0..3 {
                    assert!((id[a][b] - if a == b { 1.0 } else { 0.0 }).abs() < 1e-9, "rotation {r} not orthonormal");
                }
            }
            // Its name, read as Euler angles (roll, then pitch, then yaw), gives the same matrix.
            let (mut roll, mut pitch, mut yaw) = (0.0, 0.0, 0.0);
            let name = ROTATION_NAMES[r];
            if name != "None" {
                for part in name.split(", ") {
                    let (axis, deg) = part.split_once(' ').unwrap();
                    let deg: f64 = deg.parse().unwrap();
                    match axis {
                        "Roll" => roll = deg,
                        "Pitch" => pitch = deg,
                        _ => yaw = deg,
                    }
                }
            }
            let e = mul(rz(yaw), mul(ry(pitch), rx(roll)));
            let tol = if r == 38 { 2e-3 } else { 1e-9 }; // Its name rounds the angles.
            for a in 0..3 {
                for b in 0..3 {
                    assert!((e[a][b] - m[a][b]).abs() < tol, "rotation {r} ({name}): {m:?} vs {e:?}");
                }
            }
        }
        assert!(right_angle(2) && right_angle(36) && !right_angle(1) && !right_angle(42));
    }

    #[test]
    #[allow(clippy::needless_range_loop)]
    fn finds_a_wrong_external_compass_orientation() {
        let truth = Calibration { ofs: [40.0, -30.0, 25.0], ..Default::default() };
        let mut log = synthetic_log(truth, Calibration::default(), None);
        // Mounted Roll 180 (8), but COMPASS_ORIENT says None (0): the firmware logs the
        // sensor-frame field unrotated, i.e. `R8ᵀ · body`.
        let mag = log.messages.get_mut("MAG").unwrap();
        let cols: Vec<Vec<f64>> = (0..3).map(|a| mag.num(["MagX", "MagY", "MagZ"][a]).unwrap().to_vec()).collect();
        for k in 0..cols[0].len() {
            let v = mat_t_vec(&ROTATIONS[8], &[cols[0][k], cols[1][k], cols[2][k]]);
            for a in 0..3 {
                if let Column::Num(c) = &mut mag.columns[a] {
                    c[k] = v[a];
                }
            }
        }
        for (k, v) in [("COMPASS_EXTERNAL", 1.0), ("COMPASS_ORIENT", 0.0)] {
            log.params.insert(k.into(), Param { name: k.into(), value: v, default: None, history: vec![] });
        }
        let r = solve(&log, "MAG", 0, None, None, opts(MotorSource::None)).unwrap();
        let oc = r.orientation.as_ref().unwrap();
        assert_eq!(oc.ranked[0].0, 8, "ranked {:?}", &oc.ranked[..3]);
        assert_eq!(oc.suggestion(), Some(8));
        assert!(get(&r, FitKind::Offsets).rms_mg > 50.0);

        // Fitting with the fix recovers the offsets, and the export carries COMPASS_ORIENT.
        let fixed =
            solve(&log, "MAG", 0, None, None, FitOptions { orient: Some(8), ..opts(MotorSource::None) }).unwrap();
        let o = get(&fixed, FitKind::Offsets);
        for a in 0..3 {
            assert!((o.cal.ofs[a] - truth.ofs[a]).abs() < 0.5, "ofs={:?}", o.cal.ofs);
        }
        assert_eq!(fixed.orientation.as_ref().unwrap().suggestion(), None);
        let text = o.cal.to_param_text(0, MotorSource::None, fixed.orientation.as_ref().map(|o| o.used), None);
        assert!(text.contains("COMPASS_ORIENT,8\n"), "{text}");
    }

    #[test]
    fn pct_change_and_range_norm_helpers() {
        assert!((pct_change(100.0, 13.0).unwrap() - -87.0).abs() < 1e-9);
        assert!(pct_change(0.0, 10.0).is_none());
        assert_eq!(range_norm(0.0, -1500.0, 1500.0), 0.5);
        assert_eq!(range_norm(1.2, 0.8, 1.2), 1.0);
        assert_eq!(range_norm(-5.0, -0.2, 0.2), 0.0);
    }
}
