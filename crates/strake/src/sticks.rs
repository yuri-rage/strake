//! The pilot's RC sticks at a time: two gimbals drawn from the RC inputs the log holds
//! (`RCIN` in a DataFlash log, `RC_CHANNELS` or `RC_CHANNELS_RAW` in a telemetry log), as
//! ArduPilot reads them. Shown below the HUD and as a video overlay widget.
//!
//! The channels are those `RCMAP_ROLL`, `RCMAP_PITCH`, `RCMAP_THROTTLE` and `RCMAP_YAW`
//! name, scaled by each channel's `RCn_MIN`, `RCn_TRIM`, `RCn_MAX` and `RCn_REVERSED` in
//! effect at the time, as `RC_Channel::norm_input` (roll, pitch, yaw: -1 to 1 about trim) and
//! `pwm_to_range` (throttle: 0 to 1 from min to max) do in the firmware.

use egui::{pos2, vec2, Color32, Painter, Rect, Stroke};
use logcore::Log;

/// Which stick carries what: the four transmitter modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum StickMode {
    /// Left: pitch and yaw. Right: throttle and roll.
    Mode1,
    /// Left: throttle and yaw. Right: pitch and roll. The most common.
    #[default]
    Mode2,
    /// Left: pitch and roll. Right: throttle and yaw.
    Mode3,
    /// Left: throttle and roll. Right: pitch and yaw.
    Mode4,
}

impl StickMode {
    pub const ALL: [StickMode; 4] = [StickMode::Mode1, StickMode::Mode2, StickMode::Mode3, StickMode::Mode4];

    pub fn label(self) -> &'static str {
        match self {
            StickMode::Mode1 => "Mode 1",
            StickMode::Mode2 => "Mode 2",
            StickMode::Mode3 => "Mode 3",
            StickMode::Mode4 => "Mode 4",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            StickMode::Mode1 => "Left stick: pitch and yaw. Right stick: throttle and roll",
            StickMode::Mode2 => "Left stick: throttle and yaw. Right stick: pitch and roll",
            StickMode::Mode3 => "Left stick: pitch and roll. Right stick: throttle and yaw",
            StickMode::Mode4 => "Left stick: throttle and roll. Right stick: pitch and yaw",
        }
    }
}

/// The HUD pane's sticks: shown or not, and in which mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HudSticks {
    pub on: bool,
    pub mode: StickMode,
}

/// The sticks at one time. Roll, pitch and yaw from -1 to 1 (right, nose up, right),
/// throttle from 0 to 1. A channel the log has no value for is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sticks {
    pub roll: Option<f64>,
    pub pitch: Option<f64>,
    pub yaw: Option<f64>,
    pub throttle: Option<f64>,
}

impl Sticks {
    fn any(&self) -> bool {
        self.roll.is_some() || self.pitch.is_some() || self.yaw.is_some() || self.throttle.is_some()
    }
}

/// A channel's input at `t` (its last sample at or before it), in microseconds; 0 and
/// 65535 (not sent, in MAVLink) are no value.
fn pwm(log: &Log, t: f64, ch: u32) -> Option<f64> {
    // Each name is built only when the one before it is missing.
    let paths = [
        |ch| format!("RCIN.C{ch}"),
        |ch| format!("RC_CHANNELS.chan{ch}_raw"),
        |ch| format!("RC_CHANNELS_RAW.chan{ch}_raw"),
    ];
    paths.iter().find_map(|path| {
        let (tb, c) = log.field_column(&path(ch))?;
        let i = tb.time.partition_point(|&x| logcore::at_or_before(x, t)).checked_sub(1)?;
        c.num_at(i).filter(|v| v.is_finite() && *v > 0.0 && *v < 65535.0)
    })
}

/// A channel's calibration at `t`: min, trim, max and reversed (ArduPilot's defaults where
/// the log has no parameter, or not a number).
fn calibration(log: &Log, t: f64, ch: u32) -> (f64, f64, f64, bool) {
    let p = |name: &str, default: f64| {
        log.param_at(&format!("RC{ch}_{name}"), t).filter(|v| v.is_finite()).unwrap_or(default)
    };
    (p("MIN", 1100.0), p("TRIM", 1500.0), p("MAX", 1900.0), p("REVERSED", 0.0) != 0.0)
}

/// `RC_Channel::norm_input`: -1 to 1 about trim.
pub fn norm_input(pwm: f64, (min, trim, max, reversed): (f64, f64, f64, bool)) -> f64 {
    let sign = if reversed { -1.0 } else { 1.0 };
    let r = if pwm < trim {
        if min >= trim {
            return 0.0;
        }
        sign * (pwm - trim) / (trim - min)
    } else {
        if max <= trim {
            return 0.0;
        }
        sign * (pwm - trim) / (max - trim)
    };
    r.clamp(-1.0, 1.0)
}

/// `RC_Channel::pwm_to_range` without the dead zone, as a fraction: 0 at min, 1 at max.
pub fn range_input(pwm: f64, (min, _, max, reversed): (f64, f64, f64, bool)) -> f64 {
    // Not NaN bounds either, which `clamp` panics on.
    if !(min.is_finite() && max.is_finite()) || max <= min {
        return 0.0;
    }
    let r = pwm.clamp(min, max);
    let r = if reversed { max - (r - min) } else { r };
    (r - min) / (max - min)
}

/// The sticks at log time `t`; `None` when the log has no RC inputs.
pub fn at(log: &Log, t: f64) -> Option<Sticks> {
    // NaN sorts after every time: it would read the last samples.
    if t.is_nan() {
        return None;
    }
    // RCMAP's defaults: roll 1, pitch 2, throttle 3, yaw 4.
    let map = |name: &str, default: u32| {
        log.param_at(name, t).map(|v| v.round()).filter(|v| (1.0..=32.0).contains(v)).map_or(default, |v| v as u32)
    };
    let angle = |ch: u32| pwm(log, t, ch).map(|v| norm_input(v, calibration(log, t, ch)));
    let s = Sticks {
        roll: angle(map("RCMAP_ROLL", 1)),
        // A high pitch input is nose up (stick back, on the drawing down: see `draw`).
        pitch: angle(map("RCMAP_PITCH", 2)),
        yaw: angle(map("RCMAP_YAW", 4)),
        throttle: {
            let ch = map("RCMAP_THROTTLE", 3);
            pwm(log, t, ch).map(|v| range_input(v, calibration(log, t, ch)))
        },
    };
    s.any().then_some(s)
}

/// The two gimbals, side by side and centered in `r`: each a square with center lines and
/// the stick as a dot. Throttle (0 to 1) runs from the bottom to the top; the rest from the
/// center. A channel without a value is drawn at the center, its dot hollow.
pub fn draw(p: &Painter, r: Rect, s: &Sticks, mode: StickMode, color: Color32) {
    // (x, y) of each stick, -1 to 1 with y up (forward); throttle mapped from 0..1. Stick
    // forward is nose down: the pitch input negated.
    let thr = s.throttle.map(|v| v * 2.0 - 1.0);
    let (left, right) = match mode {
        StickMode::Mode1 => ((s.yaw, s.pitch.map(|v| -v)), (s.roll, thr)),
        StickMode::Mode2 => ((s.yaw, thr), (s.roll, s.pitch.map(|v| -v))),
        StickMode::Mode3 => ((s.roll, s.pitch.map(|v| -v)), (s.yaw, thr)),
        StickMode::Mode4 => ((s.roll, thr), (s.yaw, s.pitch.map(|v| -v))),
    };
    let gap = r.height().min(r.width()) * 0.15;
    let side = ((r.width() - gap) / 2.0).min(r.height()).max(1.0);
    let c = r.center();
    let dim = color.gamma_multiply(0.45);
    let w = (side / 60.0).clamp(1.0, 2.0);
    for (k, (x, y)) in [left, right].into_iter().enumerate() {
        let cx = if k == 0 { c.x - gap / 2.0 - side / 2.0 } else { c.x + gap / 2.0 + side / 2.0 };
        let b = Rect::from_center_size(pos2(cx, c.y), vec2(side, side));
        p.rect_stroke(b, 3.0, Stroke::new(w, dim), egui::StrokeKind::Inside);
        p.line_segment([pos2(b.left(), b.center().y), pos2(b.right(), b.center().y)], Stroke::new(w * 0.5, dim));
        p.line_segment([pos2(b.center().x, b.top()), pos2(b.center().x, b.bottom())], Stroke::new(w * 0.5, dim));
        let inner = b.shrink(side * 0.1);
        let at = pos2(
            inner.center().x + x.unwrap_or(0.0) as f32 * inner.width() / 2.0,
            // The drawing's y runs down: stick up is a smaller y.
            inner.center().y - y.unwrap_or(0.0) as f32 * inner.height() / 2.0,
        );
        let rad = side * 0.08;
        if x.is_some() && y.is_some() {
            p.circle_filled(at, rad, color);
        } else {
            p.circle_stroke(at, rad, Stroke::new(w, color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAL: (f64, f64, f64, bool) = (1000.0, 1500.0, 2000.0, false);

    #[test]
    fn inputs_scale_as_the_firmware_scales_them() {
        // Bounds that aren't numbers give no input rather than a panic.
        assert_eq!(range_input(1500.0, (f64::NAN, 1500.0, 1900.0, false)), 0.0);
        assert_eq!(range_input(1500.0, (1100.0, 1500.0, f64::NAN, false)), 0.0);
        assert_eq!(norm_input(1500.0, CAL), 0.0);
        assert_eq!(norm_input(1750.0, CAL), 0.5);
        assert_eq!(norm_input(1250.0, CAL), -0.5);
        assert_eq!(norm_input(900.0, CAL), -1.0);
        assert_eq!(norm_input(1750.0, (1000.0, 1500.0, 2000.0, true)), -0.5);
        // Trim off center: each side scales to its own end.
        assert_eq!(norm_input(1200.0, (1100.0, 1300.0, 1900.0, false)), -0.5);
        assert_eq!(norm_input(1600.0, (1100.0, 1300.0, 1900.0, false)), 0.5);
        // A calibration with no room below trim (as a throttle has).
        assert_eq!(norm_input(1050.0, (1100.0, 1100.0, 1900.0, false)), 0.0);
        assert_eq!(range_input(1000.0, CAL), 0.0);
        assert_eq!(range_input(1750.0, CAL), 0.75);
        assert_eq!(range_input(2100.0, CAL), 1.0);
        assert_eq!(range_input(1750.0, (1000.0, 1500.0, 2000.0, true)), 0.25);
    }

    #[test]
    fn sticks_are_read_from_each_kind_of_log() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs");
        for name in ["copter.bin", "copter.tlog", "plane.bin", "plane.tlog"] {
            let log =
                crate::load::load(&dir.join(name), tlog::Dialect::bundled()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let mid = (log.t_min + log.t_max) / 2.0;
            let s = at(&log, mid).unwrap_or_else(|| panic!("{name}: no sticks"));
            for v in [s.roll, s.pitch, s.yaw] {
                let v = v.unwrap_or_else(|| panic!("{name}: a channel missing: {s:?}"));
                assert!((-1.0..=1.0).contains(&v), "{name}: {s:?}");
            }
            assert!(s.throttle.is_some_and(|v| (0.0..=1.0).contains(&v)), "{name}: {s:?}");
            assert!(at(&log, f64::NAN).is_none(), "{name}: no time, no sticks");
        }
    }
}
