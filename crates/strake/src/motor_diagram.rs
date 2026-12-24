//! Live top-down motor diagram for Copter and QuadPlane logs, built from ArduPilot's
//! merged motor layout table (`data/motor_layouts.json`), cross-referenced against
//! `SERVO*_FUNCTION` (`Motor1..Motor12`) and shaded by mean armed or cursor output (`RCOU`/`RCO2`/`RCO3`) %.

use crate::state::AppState;
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke};
use logcore::{Log, VehicleType};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Deserialize)]
pub struct MotorDef {
    pub number: u8,
    /// The motor's letter in ArduPilot's motor test (1 = A), clockwise from the front.
    pub test_order: u8,
    pub rotation: String,
    pub roll: f32,
    pub pitch: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Layout {
    pub class: i32,
    #[serde(rename = "type")]
    pub frame_type: i32,
    pub class_name: String,
    pub type_name: String,
    #[serde(default)]
    pub frame_lines: Vec<[f32; 4]>,
    pub motors: Vec<MotorDef>,
}

impl Layout {
    /// The motors that turn props: a tricopter's tail servo (output 7) is in the layout, for
    /// the diagram, but has no prop.
    pub fn props(&self) -> impl Iterator<Item = &MotorDef> {
        self.motors.iter().filter(|m| m.rotation != "tail-servo")
    }

    /// "QUAD · X", or the class alone where the type has no name of its own (TRICOPTER).
    pub fn name(&self) -> String {
        if self.type_name.is_empty() {
            self.class_name.clone()
        } else {
            format!("{} · {}", self.class_name, self.type_name)
        }
    }
}

pub(crate) fn layouts() -> &'static [Layout] {
    static TABLE: OnceLock<Vec<Layout>> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../data/motor_layouts.json")).expect("bundled motor_layouts.json is valid")
    })
}

pub fn lookup(class: i32, frame_type: i32) -> Option<&'static Layout> {
    layouts().iter().find(|l| l.class == class && l.frame_type == frame_type)
}

/// Find the motor layout for `log` from `FRAME_CLASS`/`FRAME_TYPE` (Copter) or
/// `Q_FRAME_CLASS`/`Q_FRAME_TYPE` (QuadPlane when `Q_ENABLE != 0`).
/// Other vehicles have no motor layout, even where they share the parameter names (Rover's
/// `FRAME_CLASS` 1 is a rover, not a quad).
pub fn frame_for(log: &Log) -> Option<&'static Layout> {
    let get = |name: &str| log.params.get(name).map(|p| p.value.round() as i32);
    match log.vehicle {
        VehicleType::Copter => {
            let fc = get("FRAME_CLASS").filter(|&c| c > 0)?;
            lookup(fc, get("FRAME_TYPE").unwrap_or(1))
        }
        VehicleType::Plane if get("Q_ENABLE").is_some_and(|e| e != 0) => {
            let fc = get("Q_FRAME_CLASS").filter(|&c| c > 0)?;
            lookup(fc, get("Q_FRAME_TYPE").unwrap_or(1))
        }
        _ => None,
    }
}

/// Map motor number (`1..=12`) → `(output channel 1..=32, min PWM, max PWM)` from `SERVO*_FUNCTION`.
pub fn motor_channel_map(log: &Log) -> HashMap<u8, (u8, f64, f64)> {
    let mut map = HashMap::new();
    for ch in 1..=32u8 {
        let Some(p) = log.params.get(&format!("SERVO{ch}_FUNCTION")) else { continue };
        let fn_num = p.value.round() as i32;
        let motor = match fn_num {
            33..=40 => (fn_num - 32) as u8, // Motor1..=Motor8
            82..=85 => (fn_num - 73) as u8, // Motor9..=Motor12
            _ => continue,
        };
        let min = log.params.get(&format!("SERVO{ch}_MIN")).map_or(1000.0, |p| p.value);
        let max = log.params.get(&format!("SERVO{ch}_MAX")).map_or(2000.0, |p| p.value);
        map.entry(motor).or_insert((ch, min, max));
    }
    map
}

pub(crate) fn pwm_to_pct(pwm: f64, min: f64, max: f64) -> f64 {
    // (a NaN or infinite SERVOn_MIN/MAX would make every output NaN)
    if !pwm.is_finite() || !min.is_finite() || !max.is_finite() || max <= min {
        return 0.0;
    }
    ((pwm - min) / (max - min) * 100.0).clamp(0.0, 100.0)
}

/// Mean armed PWM of output `ch` (or whole-log mean if there are no armed spans).
fn mean_output(log: &Log, ch: u8, armed: &[(f64, f64)]) -> Option<f64> {
    let (time, v) = crate::diagnostics::servo_output(log, ch as usize)?;
    let (mut sum, mut n) = (0.0, 0usize);
    if armed.is_empty() {
        for &x in v.iter() {
            if x.is_finite() {
                sum += x;
                n += 1;
            }
        }
    } else {
        let mut s = 0usize;
        for (&t, &x) in time.iter().zip(v.iter()) {
            while s < armed.len() && armed[s].1 < t {
                s += 1;
            }
            if s >= armed.len() {
                break;
            }
            if t >= armed[s].0 && x.is_finite() {
                sum += x;
                n += 1;
            }
        }
    }
    (n > 0).then_some(sum / n as f64)
}

/// Mean armed PWM per output channel of `ch_map`, for channels that have samples.
fn flight_averages(log: &Log, ch_map: &HashMap<u8, (u8, f64, f64)>) -> HashMap<u8, f64> {
    let armed = crate::pid_review::armed_spans(log);
    ch_map.values().filter_map(|&(ch, _, _)| Some((ch, mean_output(log, ch, &armed)?))).collect()
}

/// PWM of output `ch` at log time `t`.
pub(crate) fn output_at(log: &Log, ch: u8, t: f64) -> Option<f64> {
    let (time, v) = crate::diagnostics::servo_output(log, ch as usize)?;
    let i = time.partition_point(|&x| logcore::at_or_before(x, t)).checked_sub(1)?;
    v.get(i).copied().filter(|x| x.is_finite())
}

/// Load percentage (0..100) to disc fill color: teal/green → amber → red.
pub(crate) fn load_color(pct: f64, dark: bool) -> Color32 {
    let t = (pct / 100.0).clamp(0.0, 1.0) as f32;
    let lerp = |a: f32, b: f32, u: f32| (a + (b - a) * u).round() as u8;
    let (low, mid, high) = if dark {
        ((38.0, 118.0, 96.0), (195.0, 150.0, 42.0), (210.0, 68.0, 62.0))
    } else {
        ((72.0, 168.0, 132.0), (235.0, 185.0, 64.0), (220.0, 82.0, 74.0))
    };
    let (c0, c1, u) = if t < 0.6 { (low, mid, t / 0.6) } else { (mid, high, (t - 0.6) / 0.4) };
    Color32::from_rgb(lerp(c0.0, c1.0, u), lerp(c0.1, c1.1, u), lerp(c0.2, c1.2, u))
}

/// ArduPilot's motor diagram colors (the Copter wiki's "Connect ESCs and motors" page):
/// clockwise props green, counterclockwise blue, test-order letters red, the frame purple.
const CW_GREEN: Color32 = Color32::from_rgb(0x33, 0xcc, 0x33);
const CCW_BLUE: Color32 = Color32::from_rgb(0x00, 0xb8, 0xe6);
const LETTER_RED: Color32 = Color32::from_rgb(0xe8, 0x30, 0x30);

/// The color for a motor's rotation: "CW" or "CCW", with the wiki's own suffixes (CW-normal
/// for a QUAD Y4A's middle layer). None for one the frame doesn't fix (`?`) or a servo.
fn rotation_color(rotation: &str) -> Option<Color32> {
    match rotation.split('-').next() {
        Some("CW") => Some(CW_GREEN),
        Some("CCW") => Some(CCW_BLUE),
        _ => None,
    }
}

/// The spin arrows around a prop, as on the wiki: two arcs, each with its arrowhead in the
/// direction of rotation (clockwise on screen for CW: the view is from above, nose up).
fn draw_spin_arcs(painter: &egui::Painter, center: Pos2, radius: f32, cw: bool, color: Color32) {
    use std::f32::consts::PI;
    let stroke = Stroke::new(2.0, color);
    for half in [0.0, PI] {
        // Each arc spans 140° of one side, with gaps at the front and back.
        let (from, to) = (half - 0.5 * PI + 0.11 * PI, half + 0.5 * PI - 0.11 * PI);
        let (a0, a1) = if cw { (from, to) } else { (to, from) };
        let steps = 12;
        let pts: Vec<Pos2> = (0..=steps)
            .map(|k| {
                let a = a0 + (a1 - a0) * (k as f32 / steps as f32);
                center + vec2(a.cos(), a.sin()) * radius
            })
            .collect();
        let tip = pts[steps];
        let dir = (tip - pts[steps - 1]).normalized();
        let nrm = vec2(-dir.y, dir.x);
        painter.add(Shape::line(pts, stroke));
        painter.add(Shape::convex_polygon(
            vec![tip + dir * 2.5, tip - dir * 4.0 + nrm * 3.6, tip - dir * 4.0 - nrm * 3.6],
            color,
            Stroke::NONE,
        ));
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(l) = st.current_log() else { return };
    let Some(layout) = frame_for(&l.log) else { return };
    let log = l.log.clone();
    let log_id = l.id;
    let data_key = l.data_key();
    let offset = l.offset();
    let cursor_t = st.shared.time().map(|t| t - offset);

    let mode_id = egui::Id::unique("motor-diag-cursor");
    let mut at_cursor = ui.data_mut(|d| *d.get_temp_mut_or_default::<bool>(mode_id));
    ui.horizontal_wrapped(|ui| {
        ui.label(layout.name());
        crate::util::segmented_value(ui, &mut at_cursor, &[(false, "Flight avg", ""), (true, "At cursor", "")]);
        crate::util::hint(ui, "motor-click", "Click a motor to plot its output");
    });
    ui.data_mut(|d| d.insert_temp(mode_id, at_cursor));

    let ch_map = motor_channel_map(&log);
    // The flight averages scan every output row: worked out once per log, not every frame.
    let avg_id = egui::Id::unique(("motor-diag-avg", data_key));
    let averages: Arc<HashMap<u8, f64>> = if at_cursor {
        Arc::default()
    } else if let Some(a) = ui.data(|d| d.get_temp::<Arc<HashMap<u8, f64>>>(avg_id)) {
        a
    } else {
        let a = Arc::new(flight_averages(&log, &ch_map));
        ui.data_mut(|d| d.insert_temp(avg_id, a.clone()));
        a
    };
    let dark = ui.visuals().dark_mode;

    let size = vec2(236.0, 236.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    let bg = if dark { Color32::from_gray(24) } else { Color32::from_gray(242) };
    painter.rect_filled(rect, 4.0, bg);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );

    // Fit motor positions and frame lines into the box with margin for discs + nose arrow.
    let mut max_ext = 0.25f32;
    for m in &layout.motors {
        max_ext = max_ext.max(m.roll.abs()).max(m.pitch.abs());
    }
    for seg in &layout.frame_lines {
        max_ext = max_ext.max(seg[0].abs()).max(seg[1].abs()).max(seg[2].abs()).max(seg[3].abs());
    }
    // Coaxial pairs (one motor above the other) are drawn side by side across their arm.
    let same_spot = |a: &MotorDef, b: &MotorDef| (a.roll - b.roll).abs() < 0.02 && (a.pitch - b.pitch).abs() < 0.02;
    let has_coax = layout.motors.iter().enumerate().any(|(i, a)| layout.motors[..i].iter().any(|b| same_spot(a, b)));
    let disc_r: f32 = if has_coax {
        15.0
    } else if layout.motors.len() >= 8 {
        17.0
    } else {
        20.0
    };
    let c = rect.center() + vec2(0.0, 4.0);
    let margin = if has_coax { 50.0 } else { 46.0 };
    let scale = (rect.width().min(rect.height()) * 0.5 - margin) / max_ext;
    let to_pt = |roll: f32, pitch: f32| pos2(c.x - roll * scale, c.y - pitch * scale);

    // Nose arrow (forward = +pitch = up).
    let nose_y = rect.top() + 8.0;
    painter.add(Shape::convex_polygon(
        vec![pos2(c.x, nose_y), pos2(c.x - 5.0, nose_y + 8.0), pos2(c.x + 5.0, nose_y + 8.0)],
        ui.visuals().weak_text_color(),
        Stroke::NONE,
    ));

    // Arms / frame lines, in the wiki's purple (lighter over a dark background).
    let frame_col = if dark { Color32::from_rgb(0x8c, 0x7b, 0xb5) } else { Color32::from_rgb(0x60, 0x50, 0x7f) };
    let arm_stroke = Stroke::new(3.0, frame_col);
    if !layout.frame_lines.is_empty() {
        for seg in &layout.frame_lines {
            painter.line_segment([to_pt(seg[0], seg[1]), to_pt(seg[2], seg[3])], arm_stroke);
        }
    } else {
        for m in &layout.motors {
            painter.line_segment([c, to_pt(m.roll, m.pitch)], arm_stroke);
        }
    }

    // The body: a rounded shield pointing forward, as on the wiki's diagrams.
    let body: Vec<Pos2> = [(0.0, -11.0), (8.0, -5.0), (8.0, 10.0), (-8.0, 10.0), (-8.0, -5.0)]
        .iter()
        .map(|&(x, y)| c + vec2(x, y))
        .collect();
    let body_fill = if dark { Color32::from_gray(60) } else { Color32::from_gray(235) };
    painter.add(Shape::convex_polygon(body, body_fill, Stroke::new(2.0, frame_col)));

    let mut placed: Vec<(Pos2, &MotorDef)> = Vec::with_capacity(layout.motors.len());
    for (i, m) in layout.motors.iter().enumerate() {
        let mut p = to_pt(m.roll, m.pitch);
        let partner = layout.motors.iter().enumerate().find(|&(j, o)| j != i && same_spot(m, o)).map(|(j, _)| j);
        if let Some(j) = partner {
            let out = p - c;
            let across = if out.length() > 1.0 { vec2(-out.y, out.x).normalized() } else { vec2(1.0, 0.0) };
            p += across * (disc_r + 3.0) * if i < j { -1.0 } else { 1.0 };
        }
        placed.push((p, m));
    }

    let pointer = resp.hover_pos();
    let mut hovered: Option<(u8, String)> = None;
    let mut clicked_ch: Option<u8> = None;

    for &(p, m) in &placed {
        let mapping = ch_map.get(&m.number).copied();
        let pwm = mapping.and_then(|(ch, _, _)| {
            if at_cursor {
                cursor_t.and_then(|t| output_at(&log, ch, t))
            } else {
                averages.get(&ch).copied()
            }
        });
        let pct = mapping.zip(pwm).map(|((_, lo, hi), w)| pwm_to_pct(w, lo, hi));
        // The disc in its rotation's color (as on the wiki) with the motor's number, the
        // output under it, the spin arrows around it, and the test-order letter outside.
        let rot_col = rotation_color(&m.rotation);
        let is_hov = pointer.is_some_and(|hp| (hp - p).length() <= disc_r + 3.0);
        if m.rotation == "tail-servo" {
            // A tricopter's tail servo: a small block on the tail arm, as on the wiki.
            let r = egui::Rect::from_center_size(p, vec2(16.0, 22.0));
            painter.rect_filled(r, 3.0, frame_col);
            let ring = if is_hov { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
            painter.rect_stroke(r, 3.0, Stroke::new(if is_hov { 2.0 } else { 1.0 }, ring), egui::StrokeKind::Outside);
            painter.text(p, Align2::CENTER_CENTER, m.number.to_string(), FontId::proportional(12.0), Color32::WHITE);
            if (1..=26).contains(&m.test_order) {
                let letter = char::from(b'@' + m.test_order).to_string();
                painter.text(
                    p + vec2(-20.0, 0.0),
                    Align2::CENTER_CENTER,
                    letter,
                    FontId::proportional(13.0),
                    LETTER_RED,
                );
            }
            if is_hov {
                let ch_text = mapping.map_or("unmapped".into(), |(ch, _, _)| format!("OUT{ch}"));
                hovered = Some((m.number, format!("Tail servo (output {}) · {ch_text}", m.number)));
                if resp.clicked() {
                    clicked_ch = mapping.map(|(ch, _, _)| ch);
                }
            }
            continue;
        }
        painter.circle_filled(p, disc_r, rot_col.unwrap_or(frame_col));
        if is_hov {
            painter.circle_stroke(p, disc_r + 1.0, Stroke::new(2.0, ui.visuals().strong_text_color()));
        } else if mapping.is_none() {
            painter.circle_stroke(p, disc_r + 1.0, Stroke::new(1.5, ui.visuals().warn_fg_color));
        }
        if let Some(col) = rot_col {
            draw_spin_arcs(&painter, p, disc_r + 4.5, m.rotation.starts_with("CW"), col);
        }
        let sub = match pct {
            Some(v) => format!("{v:.0}%"),
            None => mapping.map_or("?".into(), |(ch, _, _)| format!("C{ch}")),
        };
        let number = FontId::proportional((disc_r * 0.85).round());
        painter.text(
            p + vec2(0.0, -disc_r * 0.22),
            Align2::CENTER_CENTER,
            m.number.to_string(),
            number,
            Color32::WHITE,
        );
        painter.text(p + vec2(0.0, disc_r * 0.5), Align2::CENTER_CENTER, sub, FontId::monospace(8.5), Color32::WHITE);
        if (1..=26).contains(&m.test_order) {
            let out = p - c;
            let dir = if out.length() > 1.0 { out.normalized() } else { vec2(0.7, -0.7) };
            let letter = char::from(b'@' + m.test_order).to_string();
            let at = p + dir * (disc_r + 13.0);
            painter.text(at, Align2::CENTER_CENTER, letter, FontId::proportional(13.0), LETTER_RED);
        }

        if is_hov {
            let ch_text = mapping.map_or("unmapped".into(), |(ch, _, _)| format!("OUT{ch}"));
            let load_text = match (pct, pwm) {
                (Some(v), Some(w)) => format!(" · {v:.1}% ({w:.0} µs)"),
                _ => String::new(),
            };
            let click_hint = mapping.map_or("", |_| "\nClick to toggle its output on the active plot");
            let order = match m.test_order {
                1..=26 => format!(" · motor test {}", char::from(b'@' + m.test_order)),
                _ => String::new(),
            };
            let tip = format!("Motor {}{order} · {ch_text} · {}{load_text}{click_hint}", m.number, m.rotation);
            hovered = Some((m.number, tip));
            if resp.clicked() {
                clicked_ch = mapping.map(|(ch, _, _)| ch);
                crate::util::learn(ui.ctx(), "motor-click");
            }
        }
    }

    if let Some((_, tip)) = hovered {
        resp.on_hover_text(tip);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(egui::RichText::new("↻ CW").color(CW_GREEN).strong());
        ui.label(egui::RichText::new("↺ CCW").color(CCW_BLUE).strong());
        ui.label(egui::RichText::new("A, B, …").color(LETTER_RED).strong())
            .on_hover_text("The order of Mission Planner's motor test, clockwise from the front");
        ui.label(egui::RichText::new("motor test order").weak());
    });
    if let Some(ch) = clicked_ch {
        // RCOU, RCO2 or RCO3 by channel, or SERVO_OUTPUT_RAW in a .tlog.
        if let Some(field) = crate::diagnostics::servo_output_field(&log, ch as usize) {
            st.toggle_request = Some(st.spec(log_id, &field, false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{LogFormat, Param};

    #[test]
    fn output_percent_stays_finite() {
        assert_eq!(pwm_to_pct(1500.0, 1000.0, 2000.0), 50.0);
        assert_eq!(pwm_to_pct(2500.0, 1000.0, 2000.0), 100.0);
        for (pwm, min, max) in [
            (f64::NAN, 1000.0, 2000.0),
            (1500.0, f64::NAN, 2000.0),
            (1500.0, 1000.0, f64::NAN),
            (1500.0, f64::NEG_INFINITY, 2000.0),
            (1500.0, 1000.0, f64::INFINITY),
            (1500.0, 2000.0, 1000.0),
        ] {
            assert_eq!(pwm_to_pct(pwm, min, max), 0.0, "{pwm} {min} {max}");
        }
    }

    #[test]
    fn lookup_common_frames() {
        let qx = lookup(1, 1).expect("Quad X");
        assert_eq!(qx.class_name, "QUAD");
        assert_eq!(qx.motors.len(), 4);

        let qh = lookup(1, 3).expect("Quad H");
        assert!(!qh.frame_lines.is_empty());

        let octax = lookup(3, 1).expect("Octa X");
        assert_eq!(octax.motors.len(), 8);
    }

    #[test]
    fn frame_only_for_copter_and_quadplane() {
        let param =
            |n: &str, v: f64| (n.to_string(), Param { name: n.into(), value: v, default: None, history: vec![] });
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.params.extend([param("FRAME_CLASS", 1.0), param("FRAME_TYPE", 0.0)]);
        log.vehicle = VehicleType::Rover;
        assert!(frame_for(&log).is_none(), "Rover FRAME_CLASS 1 is not a quad");
        log.vehicle = VehicleType::Copter;
        assert_eq!(frame_for(&log).map(|l| l.type_name.as_str()), Some("PLUS"));
        let mut plane = Log::new(LogFormat::DataFlashBin);
        plane.vehicle = VehicleType::Plane;
        plane.params.extend([param("Q_ENABLE", 1.0), param("Q_FRAME_CLASS", 1.0), param("Q_FRAME_TYPE", 1.0)]);
        assert_eq!(frame_for(&plane).map(|l| l.type_name.as_str()), Some("X"));
    }

    /// Outputs past 14 are in RCO2 (15–18), as the firmware logs them.
    #[test]
    fn outputs_past_fourteen_read_from_rco2() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        let mk = |name: &str, field: &str, v: Vec<f64>| logcore::MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: vec![logcore::FieldMeta { name: field.into(), ..Default::default() }],
            columns: vec![logcore::Column::Num(v)],
            time: vec![1.0, 2.0],
        };
        log.messages.insert("RCOU".into(), mk("RCOU", "C1", vec![1100.0, 1200.0]));
        log.messages.insert("RCO2".into(), mk("RCO2", "C15", vec![1500.0, 1700.0]));
        assert_eq!((output_at(&log, 1, 1.5), output_at(&log, 15, 1.5)), (Some(1100.0), Some(1500.0)));
        assert_eq!(mean_output(&log, 15, &[]), Some(1600.0));
        assert_eq!(crate::diagnostics::servo_output_field(&log, 15).as_deref(), Some("RCO2.C15"));
    }

    #[test]
    fn maps_servo_functions_to_motors() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.params.insert(
            "SERVO1_FUNCTION".into(),
            Param { name: "SERVO1_FUNCTION".into(), value: 33.0, default: None, history: vec![] },
        );
        log.params.insert(
            "SERVO1_MIN".into(),
            Param { name: "SERVO1_MIN".into(), value: 1100.0, default: None, history: vec![] },
        );
        log.params.insert(
            "SERVO1_MAX".into(),
            Param { name: "SERVO1_MAX".into(), value: 1900.0, default: None, history: vec![] },
        );
        log.params.insert(
            "SERVO9_FUNCTION".into(),
            Param { name: "SERVO9_FUNCTION".into(), value: 82.0, default: None, history: vec![] },
        );
        let map = motor_channel_map(&log);
        assert_eq!(map.get(&1), Some(&(1, 1100.0, 1900.0)));
        assert_eq!(map.get(&9), Some(&(9, 1000.0, 2000.0)));
    }
}
