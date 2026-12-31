//! HUD: the vehicle's state at the cursor, drawn as a ground station's heads-up display
//! (after MAVLink Glareshield's): pitch ladder and horizon, flight path marker, roll arc,
//! heading tape, speed and altitude boxes with ground speed and climb, waypoint, throttle,
//! load factor, home vector, mode and arming. Values come from whichever messages the log
//! has (DataFlash or telemetry); what it lacks shows as `--`.

use crate::state::AppState;
use crate::terrain::gpu::{Callback, Instance};
use crate::terrain::loader::Recipe;
use crate::terrain::source::{Elevation, Imagery};
use crate::terrain::tile::Enu;
use crate::terrain::{Camera, Engine, Frame};
use eframe::egui_wgpu;
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, RichText, Shape, Stroke};
use logcore::{EventKind, Log, PlanKind, VehicleType};
use std::sync::Arc;

/// HUD symbology color choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SymbologyColor {
    #[default]
    Green,
    Amber,
    Cyan,
    White,
}

impl SymbologyColor {
    pub const ALL: [SymbologyColor; 4] =
        [SymbologyColor::Green, SymbologyColor::Amber, SymbologyColor::Cyan, SymbologyColor::White];

    pub fn label(self) -> &'static str {
        match self {
            SymbologyColor::Green => "Green",
            SymbologyColor::Amber => "Amber",
            SymbologyColor::Cyan => "Cyan",
            SymbologyColor::White => "White",
        }
    }

    fn base_rgb(self) -> ([u8; 3], [u8; 3], [u8; 3]) {
        // (main, bright, highlight)
        match self {
            SymbologyColor::Green => ([34, 197, 94], [74, 222, 128], [134, 239, 172]),
            SymbologyColor::Amber => ([245, 158, 11], [251, 191, 36], [253, 230, 138]),
            SymbologyColor::Cyan => ([34, 211, 238], [103, 232, 249], [165, 243, 252]),
            SymbologyColor::White => ([226, 232, 240], [241, 245, 249], [255, 255, 255]),
        }
    }
}

/// Persisted HUD symbology settings (matching Glareshield's brightness model:
/// `< 1.0` dims alpha for night, `> 1.0` drives colors toward white for daylight/terrain).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub color: SymbologyColor,
    pub brightness: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { color: SymbologyColor::Green, brightness: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Palette {
    main: Color32,
    dim: Color32,
    bright: Color32,
    highlight: Color32,
}

impl Palette {
    fn from_settings(s: Settings) -> Self {
        let raw = s.brightness.clamp(0.1, 2.0);
        let alpha = raw.min(1.0);
        let whiteness = (raw - 1.0).clamp(0.0, 1.0);
        let lerp = |[r, g, b]: [u8; 3], a: f32| {
            let nr = (r as f32 + (255.0 - r as f32) * whiteness).round() as u8;
            let ng = (g as f32 + (255.0 - g as f32) * whiteness).round() as u8;
            let nb = (b as f32 + (255.0 - b as f32) * whiteness).round() as u8;
            Color32::from_rgba_unmultiplied(nr, ng, nb, (a * 255.0).round() as u8)
        };
        let (main, bright, highlight) = s.color.base_rgb();
        let dim_a = (0.35 + (0.55 - 0.35) * whiteness) * alpha;
        Self {
            main: lerp(main, alpha),
            dim: lerp(main, dim_a),
            bright: lerp(bright, alpha),
            highlight: lerp(highlight, alpha),
        }
    }
}

#[derive(Default)]
pub struct HudState {
    frame: Option<(crate::state::LogKey, Enu)>,
    engine: Option<Engine>,
}

pub(crate) enum Background<'a> {
    Glass,
    /// Nothing: the HUD over a picture drawn already (a video).
    Clear,
    Gpu(Callback),
    Wireframe {
        tf: &'a Frame,
        cam: &'a Camera,
        radius: f64,
    },
}

/// The state at one time; `None` where the log has nothing.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct HudData {
    /// Roll, pitch, yaw in degrees.
    pub att: Option<(f64, f64, f64)>,
    pub ground_speed: Option<f64>,
    /// Course over ground, degrees.
    pub track: Option<f64>,
    pub airspeed: Option<f64>,
    /// Above sea level, and above home, in meters.
    pub alt: Option<f64>,
    pub rel_alt: Option<f64>,
    /// Meters per second, up positive.
    pub climb: Option<f64>,
    /// Percent.
    pub throttle: Option<f64>,
    /// Normal load factor, in g.
    pub nz: Option<f64>,
    /// Bearing (degrees) and distance (meters) from the vehicle to home.
    pub home: Option<(f64, f64)>,
    /// Mission item being flown (if the log records it), the mission's length (home not
    /// counted; 0 if unknown), and the distance to the item in meters.
    pub wp: (Option<u32>, usize, Option<f64>),
    pub volt: Option<f64>,
    pub curr: Option<f64>,
    pub used_mah: Option<f64>,
    pub remaining: Option<f64>,
    pub mode: Option<String>,
    pub armed: Option<bool>,
}

/// The first of `paths` (`MSG.Field`, scale) the log has a finite value for at `t` (its
/// last sample at or before it), scaled.
fn first(log: &Log, t: f64, paths: &[(&str, f64)]) -> Option<f64> {
    paths.iter().find_map(|&(p, k)| {
        let (tb, c) = log.field_column(p)?;
        let i = tb.time.partition_point(|&x| logcore::at_or_before(x, t)).checked_sub(1)?;
        c.num_at(i).map(|x| x * k).filter(|x| x.is_finite())
    })
}

/// As [`first`], but between two samples the value the way between them: for what the HUD
/// draws as moving (the tapes), so it moves smoothly at the video's or the screen's rate.
fn first_smooth(log: &Log, t: f64, paths: &[(&str, f64)]) -> Option<f64> {
    paths.iter().find_map(|&(p, k)| {
        let (tb, c) = log.field_column(p)?;
        let i = tb.time.partition_point(|&x| logcore::at_or_before(x, t)).checked_sub(1)?;
        let a = c.num_at(i).filter(|x| x.is_finite())?;
        let b = crate::util::between(&tb.time, i, t).zip(c.num_at(i + 1).filter(|x| x.is_finite()));
        Some(b.map_or(a, |(f, b)| a + (b - a) * f) * k)
    })
}

/// Bearing (degrees from north) and distance (meters) from `a` to `b`, both (lat, lon) in
/// degrees: flat-earth, which is exact enough over the distances a vehicle is from home.
pub(crate) fn bearing_distance(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    const R: f64 = 6_371_000.0;
    let dn = (b.0 - a.0).to_radians() * R;
    // Across the antimeridian too: the short way round.
    let de = crate::util::dlon(a.1, b.1).to_radians() * R * ((a.0 + b.0) / 2.0).to_radians().cos();
    (de.atan2(dn).to_degrees().rem_euclid(360.0), dn.hypot(de))
}

/// The state at `t` (log time). `pos` is the vehicle's (lat, lon) then, if known.
pub(crate) fn at(log: &Log, t: f64, pos: Option<(f64, f64)>) -> HudData {
    // The last arming change at or before `t`; before the first, the opposite of the first
    // (a log that starts armed has a disarm first).
    let arming: Vec<_> = log.events.iter().filter(|e| matches!(e.kind, EventKind::Arm | EventKind::Disarm)).collect();
    let i = arming.partition_point(|e| logcore::at_or_before(e.time, t));
    let armed = match i.checked_sub(1) {
        Some(i) => Some(arming[i].kind == EventKind::Arm),
        None => arming.first().map(|e| e.kind == EventKind::Disarm),
    };
    // A battery's remaining percentage needs its capacity: without one (10 mAh or less, as
    // the firmware judges it) the logged value means nothing; 255 is "unknown".
    let capacity_known = log.param_at("BATT_CAPACITY", t).is_none_or(|c| c > 10.0);
    let remaining = first(log, t, &[("BAT.RemPct", 1.0), ("SYS_STATUS.battery_remaining", 1.0)])
        .filter(|r| capacity_known && (0.0..=100.0).contains(r));
    // Copter and Sub log CTUN.ThO from 0 to 1, Plane in percent; Rover logs THR.ThrOut
    // from -100 to 100.
    let ctun = match log.vehicle {
        VehicleType::Copter | VehicleType::Sub => 100.0,
        _ => 1.0,
    };
    let total_wp = log
        .plans
        .at(PlanKind::Mission, t)
        .or_else(|| (!log.plans.get(PlanKind::Mission).is_empty()).then_some(0))
        .map(|k| log.plans.get(PlanKind::Mission)[k].items.len().saturating_sub(1))
        .or_else(|| log.param_at("MIS_TOTAL", t).map(|v| (v.round() as usize).saturating_sub(1)))
        .unwrap_or(0);
    let wp_seq = log.mission_seq_at(t);
    let wp_dist = first(log, t, &[("NTUN.WpDist", 1.0), ("NTUN.Dist", 1.0), ("NAV_CONTROLLER_OUTPUT.wp_dist", 1.0)]);
    let vn = first(log, t, &[("XKF1.VN", 1.0), ("NKF1.VN", 1.0), ("GLOBAL_POSITION_INT.vx", 1e-2)]);
    let ve = first(log, t, &[("XKF1.VE", 1.0), ("NKF1.VE", 1.0), ("GLOBAL_POSITION_INT.vy", 1e-2)]);
    let ground_speed = first_smooth(log, t, &[("GPS.Spd", 1.0), ("VFR_HUD.groundspeed", 1.0)])
        .or_else(|| vn.zip(ve).map(|(n, e)| n.hypot(e)));
    let track = first(log, t, &[("GPS.GCrs", 1.0), ("GPS_RAW_INT.cog", 0.01)]).or_else(|| {
        vn.zip(ve).filter(|(n, e)| n.hypot(*e) > 0.2).map(|(n, e)| e.atan2(n).to_degrees().rem_euclid(360.0))
    });
    HudData {
        att: crate::util::attitude_at(log, t),
        ground_speed,
        track,
        airspeed: first_smooth(log, t, &[("ARSP.Airspeed", 1.0), ("CTUN.As", 1.0), ("VFR_HUD.airspeed", 1.0)]),
        alt: first_smooth(log, t, &[("POS.Alt", 1.0), ("GLOBAL_POSITION_INT.alt", 1e-3), ("GPS.Alt", 1.0)]),
        rel_alt: first_smooth(log, t, &[("POS.RelHomeAlt", 1.0), ("GLOBAL_POSITION_INT.relative_alt", 1e-3)]),
        // NED down velocity, as the EKF or the GPS has it: negated, up is positive.
        climb: first_smooth(log, t, &[("XKF1.VD", -1.0), ("NKF1.VD", -1.0), ("GPS.VZ", -1.0), ("VFR_HUD.climb", 1.0)]),
        throttle: first(log, t, &[("CTUN.ThO", ctun), ("THR.ThrOut", 1.0), ("VFR_HUD.throttle", 1.0)]),
        // Specific force along body Z is -g in level flight.
        nz: first(log, t, &[("IMU.AccZ", -1.0 / 9.80665), ("SCALED_IMU.zacc", -1e-3)]),
        home: pos.zip(log.home_at(t)).map(|(p, h)| bearing_distance(p, h)),
        wp: (wp_seq, total_wp, wp_dist),
        volt: first(log, t, &[("BAT.Volt", 1.0), ("SYS_STATUS.voltage_battery", 1e-3)]),
        curr: first(log, t, &[("BAT.Curr", 1.0), ("SYS_STATUS.current_battery", 1e-2)]),
        used_mah: first(log, t, &[("BAT.CurrTot", 1.0), ("BATTERY_STATUS.current_consumed", 1.0)]),
        remaining,
        mode: log.mode_at(t).map(|m| m.name.clone()),
        armed,
    }
}

// Glareshield's default dark glass background and warning amber.
const BG: Color32 = Color32::from_rgb(5, 21, 9);
const AMBER: Color32 = Color32::from_rgb(253, 230, 138);

/// Pixels per degree of pitch.
const PITCH_SCALE: f32 = 4.2;

/// `rect` less the `holes`, as rectangles that cover the rest exactly (egui clips only to
/// rectangles; this is how the pitch ladder is kept out from behind the readouts).
pub(crate) fn subtract(rect: Rect, holes: &[Rect]) -> Vec<Rect> {
    let holes: Vec<Rect> = holes.iter().map(|h| h.intersect(rect)).filter(|h| h.is_positive()).collect();
    let mut ys: Vec<f32> =
        holes.iter().flat_map(|h| [h.top(), h.bottom()]).chain([rect.top(), rect.bottom()]).collect();
    ys.sort_by(f32::total_cmp);
    ys.dedup();
    let mut out = Vec::new();
    for w in ys.windows(2) {
        let (y0, y1) = (w[0], w[1]);
        if y1 <= y0 {
            continue;
        }
        let mut cuts: Vec<(f32, f32)> =
            holes.iter().filter(|h| h.top() < y1 && h.bottom() > y0).map(|h| (h.left(), h.right())).collect();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut x = rect.left();
        for (a, b) in cuts {
            if a > x {
                out.push(Rect::from_min_max(pos2(x, y0), pos2(a, y1)));
            }
            x = x.max(b);
        }
        if x < rect.right() {
            out.push(Rect::from_min_max(pos2(x, y0), pos2(rect.right(), y1)));
        }
    }
    out
}

/// Dark glass, darker toward the corners: a mesh of rings from a clear center.
fn glass(p: &Painter, rect: Rect) {
    p.rect_filled(rect, 0.0, BG);
    let c = rect.center();
    let r = (rect.width().hypot(rect.height())) / 2.0;
    let stops = [(0.0, 0.0), (0.45, 0.08), (0.75, 0.45), (1.0, 0.88)];
    const N: u32 = 64;
    let mut mesh = egui::Mesh::default();
    for &(f, a) in &stops {
        let col = Color32::from_black_alpha((a * 255.0) as u8);
        for k in 0..N {
            let th = k as f32 / N as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(c + vec2(th.cos(), th.sin()) * r * f, col);
        }
    }
    for ring in 0..stops.len() as u32 - 1 {
        for k in 0..N {
            let (a, b) = (ring * N + k, ring * N + (k + 1) % N);
            mesh.add_triangle(a, b, a + N);
            mesh.add_triangle(b, b + N, a + N);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// Translucent dark vignette over terrain so green HUD symbology stays legible.
fn scrim(p: &Painter, rect: Rect) {
    let c = rect.center();
    let r = (rect.width().hypot(rect.height())) / 2.0;
    let stops = [(0.0, 0.16), (0.55, 0.24), (0.85, 0.42), (1.0, 0.55)];
    const N: u32 = 64;
    let mut mesh = egui::Mesh::default();
    for &(f, a) in &stops {
        let col = Color32::from_black_alpha((a * 255.0) as u8);
        for k in 0..N {
            let th = k as f32 / N as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(c + vec2(th.cos(), th.sin()) * r * f, col);
        }
    }
    for ring in 0..stops.len() as u32 - 1 {
        for k in 0..N {
            let (a, b) = (ring * N + k, ring * N + (k + 1) % N);
            mesh.add_triangle(a, b, a + N);
            mesh.add_triangle(b, b + N, a + N);
        }
    }
    p.add(Shape::mesh(mesh));
}

fn hud_camera(frame: &Enu, lat: f64, lon: f64, eye_alt: f64, att: (f64, f64, f64), rect: Rect, ppp: f32) -> Camera {
    let eye = frame.to_local(lat, lon, eye_alt);
    let (fwd, right, up) = crate::terrain::attitude_basis(att.0, att.1, att.2);
    let focal_pt = PITCH_SCALE as f64 / 1f64.to_radians();
    let tan_half_fov = (rect.height() as f64 / (2.0 * focal_pt)).clamp(0.15, 2.5);
    let size = [(rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32];
    Camera { eye, fwd, right, up, tan_half_fov, size, near: 0.5 }
}

struct Hud<'a> {
    p: &'a Painter,
    /// Text scale: 0.8 to 1.3 with the HUD's size.
    ts: f32,
}

impl Hud<'_> {
    fn font(&self, px: f32) -> FontId {
        FontId::monospace(px * self.ts)
    }
    fn text(&self, pos: Pos2, align: Align2, s: &str, px: f32, color: Color32) {
        self.p.text(pos, align, s, self.font(px), color);
    }
    fn width(&self, s: &str, px: f32) -> f32 {
        self.p.layout_no_wrap(s.to_string(), self.font(px), Color32::WHITE).size().x
    }
    fn frame(&self, r: Rect, color: Color32, w: f32) {
        self.p.rect_stroke(r, 0.0, Stroke::new(w, color), egui::StrokeKind::Middle);
    }
    fn line(&self, pts: [Pos2; 2], w: f32, color: Color32) {
        self.p.line_segment(pts, Stroke::new(w, color));
    }
}

fn fmt_speed(v: f64) -> String {
    if v.abs() >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// Draw the HUD for `d` in `rect`.
pub(crate) fn draw(
    p: &Painter,
    rect: Rect,
    d: &HudData,
    bg: Background<'_>,
    attribution: Option<&str>,
    settings: Settings,
    units: crate::units::Units,
) {
    let fmt_dist = |m: f64| units.fmt_dist(m).to_uppercase();
    let pal = Palette::from_settings(settings);
    let p = &p.with_clip_rect(rect.intersect(p.clip_rect()));
    // Over a picture, the readouts get a dark box of their own.
    let over_picture = matches!(bg, Background::Gpu(_) | Background::Clear);
    match bg {
        Background::Glass => glass(p, rect),
        Background::Clear => {}
        Background::Gpu(cb) => {
            p.add(egui_wgpu::Callback::new_paint_callback(rect, cb));
            scrim(p, rect);
        }
        Background::Wireframe { tf, cam, radius } => {
            glass(p, rect);
            crate::terrain::draw_wireframe(p, rect, tf, cam, radius, 1.0);
        }
    }
    let box_bg = over_picture.then_some(Color32::from_rgba_unmultiplied(5, 21, 9, 150));
    let (w, h) = (rect.width(), rect.height());
    let o = rect.min;
    let c = rect.center();
    let ts = (w / 520.0).min(h / 380.0).clamp(0.8, 1.3);
    let hud = Hud { p, ts };
    let (roll, pitch, yaw) = d.att.unwrap_or((0.0, 0.0, d.track.unwrap_or(0.0)));
    let (roll, pitch) = (roll as f32, pitch as f32);
    let disarm_y = (c.y - 18.0 * PITCH_SCALE).max(o.y + 54.0 * ts);

    // Layout: the speed and altitude boxes flank the horizon within a core about as wide as
    // the HUD is tall.
    let core = (w / 2.0 - 10.0).min((260.0 * ts).max(h * 0.9));
    let (box_w, box_h) = (62.0 * ts, 30.0 * ts);
    let spd = Rect::from_min_size(pos2(c.x - core, c.y - box_h / 2.0), vec2(box_w, box_h));
    let alt = Rect::from_min_size(pos2(c.x + core - box_w, c.y - box_h / 2.0), vec2(box_w, box_h));
    let tape_w = (w - 110.0).min(w - 2.0 * (140.0 * ts + 12.0)).clamp(120.0, 280.0);

    // The corner readouts, laid out first: the ladder is kept out from behind them.
    let pad = 7.0;
    let corner_h = 20.0 * ts;
    let corner_y = o.y + 16.0 * ts - corner_h / 2.0;
    let nz_text = match d.nz {
        Some(n) => format!("{n:.1} G"),
        None => "-- G".into(),
    };
    let nz_box = Rect::from_min_size(pos2(o.x + 10.0, corner_y), vec2(hud.width(&nz_text, 11.0) + 2.0 * pad, corner_h));
    let home_text = d.home.map(|(b, m)| format!("H {}/{}", crate::util::fmt_heading(b), fmt_dist(m)));
    let home_box = home_text.as_ref().map(|s| {
        let bw = hud.width(s, 11.0) + 2.0 * pad;
        Rect::from_min_size(pos2(rect.right() - bw - 10.0, corner_y), vec2(bw, corner_h))
    });
    let thr_text = match d.throttle {
        Some(t) => format!("THR: {t:.0}%"),
        None => "THR: --%".into(),
    };
    let thr_w = hud.width(&thr_text, 11.0) + 2.0 * pad;
    let thr_box =
        Rect::from_min_size(pos2(rect.right() - thr_w - 10.0, rect.bottom() - corner_h - 8.0), vec2(thr_w, corner_h));
    let (seq, total, wp_dist) = d.wp;
    let dash = || "--".to_string();
    let wp_l1 = format!(
        "WP {}/{}",
        seq.map_or_else(dash, |s| s.to_string()),
        if total > 0 { total.to_string() } else { dash() }
    );
    let wp_l2 = match wp_dist.filter(|m| *m > 0.0) {
        Some(m) => {
            let eta = d.ground_speed.filter(|v| *v > 0.8).map(|v| (m / v).round() as u64);
            Some(match eta {
                Some(s) if s >= 60 => format!("{} · {}m{:02}s", fmt_dist(m), s / 60, s % 60),
                Some(s) => format!("{} · {s}s", fmt_dist(m)),
                None => fmt_dist(m),
            })
        }
        None if total > 0 || seq.is_some() => Some("--".into()),
        None => None,
    };
    let wp_box = {
        let bw = hud.width(&wp_l1, 10.0).max(wp_l2.as_ref().map_or(0.0, |s| hud.width(s, 9.5))) + 2.0 * pad;
        let bh = if wp_l2.is_some() { 32.0 } else { 20.0 } * ts;
        Rect::from_min_size(pos2(o.x + 10.0, rect.bottom() - bh - 8.0), vec2(bw, bh))
    };
    let mode_text = d.mode.clone().unwrap_or_default();
    let mode_box = Rect::from_center_size(
        pos2(c.x, rect.bottom() - 18.0 * ts),
        vec2(hud.width(&mode_text, 13.0) + 2.0 * pad, 20.0 * ts),
    );
    let disarm_box = Rect::from_center_size(pos2(c.x, disarm_y), vec2(112.0 * ts, 22.0 * ts));

    // 1. Horizon and pitch ladder, turned by roll and moved by pitch.
    let (sn, cs) = (-roll.to_radians()).sin_cos();
    let rot = |x: f32, y: f32| pos2(c.x + x * cs - y * sn, c.y + x * sn + y * cs);
    let at = |x: f32, deg: f32| rot(x, (pitch - deg) * PITCH_SCALE);
    let mut ladder: Vec<Shape> = Vec::new();
    let hz = Stroke::new(1.8, pal.main);
    ladder.push(Shape::line_segment([at(-w * 0.45, 0.0), at(-24.0, 0.0)], hz));
    ladder.push(Shape::line_segment([at(24.0, 0.0), at(w * 0.45, 0.0)], hz));
    let mut labels: Vec<(Pos2, String)> = Vec::new();
    for deg in (-50i32..=50).step_by(5).filter(|d| *d != 0) {
        let df = deg as f32;
        let major = deg % 10 == 0;
        let (arm, tick) = if major { (32.0, 6.0) } else { (18.0, 4.0) };
        // Above the horizon solid, ticks toward it; below dashed, ticks up.
        let t = if deg > 0 { tick } else { -tick };
        for s in [-1.0, 1.0] {
            let pts = [at(s * (arm + 14.0), df), at(s * 14.0, df), rot(s * 14.0, (pitch - df) * PITCH_SCALE + t)];
            if deg > 0 {
                ladder.push(Shape::line(pts.to_vec(), Stroke::new(1.4, pal.main)));
            } else {
                ladder.extend(Shape::dashed_line(&pts, Stroke::new(1.2, pal.main), 4.0, 3.0));
            }
            if major {
                labels.push((at(s * (arm + 24.0), df), deg.abs().to_string()));
            }
        }
    }
    let mut holes = vec![
        // The speed and altitude corridors, the heading tape, the corner readouts.
        Rect::from_min_max(pos2(o.x, c.y - 68.0 * ts), pos2(spd.right() + 8.0, c.y + 68.0 * ts)),
        Rect::from_min_max(pos2(alt.left() - 8.0, c.y - 68.0 * ts), pos2(rect.right(), c.y + 68.0 * ts)),
        Rect::from_min_size(pos2(c.x - tape_w / 2.0 - 2.0, o.y), vec2(tape_w + 4.0, 48.0 * ts)),
        nz_box.expand(2.0),
        thr_box.expand(2.0),
        wp_box.expand(2.0),
    ];
    holes.extend(home_box.map(|r| r.expand(2.0)));
    if !mode_text.is_empty() {
        holes.push(mode_box);
    }
    if d.armed == Some(false) {
        holes.push(disarm_box);
    }
    // Laid out once, and each piece drawn only into the clip rects it reaches (there are
    // 20–30 of them around the readouts).
    let ladder: Vec<(Rect, Shape)> = ladder.into_iter().map(|sh| (sh.visual_bounding_rect(), sh)).collect();
    let labels: Vec<(Rect, std::sync::Arc<egui::Galley>)> = labels
        .into_iter()
        .map(|(pos, s)| {
            let g = p.layout_no_wrap(s, hud.font(10.0), pal.bright);
            (Align2::CENTER_CENTER.anchor_size(pos, g.size()), g)
        })
        .collect();
    for r in subtract(rect, &holes) {
        let clip = r.intersect(p.clip_rect());
        let pc = p.with_clip_rect(clip);
        pc.extend(ladder.iter().filter(|(b, _)| b.intersects(clip)).map(|(_, sh)| sh.clone()));
        for (at, g) in labels.iter().filter(|(b, _)| b.intersects(clip)) {
            pc.galley(at.min, g.clone(), pal.bright);
        }
    }

    // 2. Flight path marker: where the vehicle is going (climb angle, drift from heading),
    // smoothly clamped onto the waterline when stationary or without ground speed (as Glareshield does).
    let gs = d.ground_speed.unwrap_or(0.0);
    let climb = d.climb.unwrap_or(0.0);
    let (fpa, drift) = if gs > 0.2 {
        let drift = d.track.map_or(0.0, |tr| (tr - yaw + 180.0).rem_euclid(360.0) - 180.0);
        (climb.atan2(gs).to_degrees(), drift)
    } else {
        (0.0, 0.0)
    };
    let blend = ((gs - 0.4) / 0.8).clamp(0.0, 1.0);
    let gamma = ((1.0 - blend) * pitch as f64 + blend * fpa) as f32;
    let delta = (blend * drift) as f32;
    let (xr, yr) = (delta * PITCH_SCALE, (pitch - gamma) * PITCH_SCALE);
    let (dx, dy) = (xr * cs - yr * sn, xr * sn + yr * cs);
    let (mx, my) = (w * 0.34, h * 0.38);
    let caged = dx.abs() > mx || dy.abs() > my;
    let fpm = pos2(c.x + dx.clamp(-mx, mx), c.y + dy.clamp(-my, my));
    let fcol = if caged { pal.main } else { pal.highlight };
    p.circle_stroke(fpm, 5.0, Stroke::new(1.8, fcol));
    hud.line([fpm - vec2(5.0, 0.0), fpm - vec2(12.0, 0.0)], 1.8, fcol);
    hud.line([fpm + vec2(5.0, 0.0), fpm + vec2(12.0, 0.0)], 1.8, fcol);
    hud.line([fpm - vec2(0.0, 5.0), fpm - vec2(0.0, 10.0)], 1.8, fcol);

    // 3. Waterline: the vehicle's own axis.
    let wl = Stroke::new(2.0, pal.bright);
    p.add(Shape::line(vec![c + vec2(-5.0, 0.0), c + vec2(0.0, 4.0), c + vec2(5.0, 0.0)], wl));
    hud.line([c - vec2(30.0, 0.0), c - vec2(10.0, 0.0)], 2.0, pal.bright);
    hud.line([c + vec2(10.0, 0.0), c + vec2(30.0, 0.0)], 2.0, pal.bright);
    p.circle_filled(c, 1.5, pal.bright);

    // 4. Roll arc below, ±60°, with a pointer at the bank angle.
    let rr = (w / 2.0 * 0.72).min(h / 2.0 - 40.0).max(20.0);
    let arc: Vec<Pos2> =
        (30..=150).step_by(3).map(|a| (a as f32).to_radians()).map(|a| c + vec2(a.cos(), a.sin()) * rr).collect();
    p.add(Shape::line(arc, Stroke::new(1.3, pal.dim)));
    for ang in [-60, -45, -30, -20, -10, 0, 10, 20, 30, 45, 60] {
        let major = matches!(ang, -60 | -30 | 0 | 30 | 60);
        let a = ((ang + 90) as f32).to_radians();
        let u = vec2(a.cos(), a.sin());
        let r1 = rr - if major { 7.0 } else { 4.0 };
        let (lw, col) = if major { (1.4, pal.main) } else { (1.0, pal.dim) };
        p.line_segment([c + u * r1, c + u * rr], Stroke::new(lw, col));
    }
    let ptr = [(0.0, rr - 2.0), (-4.0, rr - 10.0), (4.0, rr - 10.0)].map(|(x, y)| rot(x, y));
    p.add(Shape::convex_polygon(ptr.to_vec(), pal.highlight, Stroke::NONE));

    // 5. Heading tape across the top.
    let tape_y = o.y + 20.0 * ts;
    let tape = Rect::from_min_size(pos2(c.x - tape_w / 2.0, o.y), vec2(tape_w, 48.0 * ts));
    let pt = p.with_clip_rect(tape.intersect(p.clip_rect()));
    let hdg = yaw.rem_euclid(360.0) as f32;
    let deg_px = 4.0;
    let span = (tape_w / 2.0 / deg_px).ceil() + 5.0;
    let mut dd = ((hdg - span) / 5.0).floor() as i32 * 5;
    while dd as f32 <= hdg + span {
        let n = dd.rem_euclid(360);
        let x = c.x + (dd as f32 - hdg) * deg_px;
        let (card, major, ten) = (n % 90 == 0, n % 30 == 0, n % 10 == 0);
        let len = if card {
            10.0
        } else if major {
            8.0
        } else if ten {
            5.0
        } else {
            3.0
        };
        let (col, lw) = if card {
            (pal.highlight, 2.0)
        } else if major {
            (pal.bright, 1.4)
        } else {
            (pal.dim, 1.0)
        };
        pt.line_segment([pos2(x, tape_y), pos2(x, tape_y + len)], Stroke::new(lw, col));
        let label = match n {
            0 => Some("N".to_string()),
            90 => Some("E".into()),
            180 => Some("S".into()),
            270 => Some("W".into()),
            _ if major => Some(format!("{:02}", n / 10)),
            _ => None,
        };
        if let Some(l) = label {
            pt.text(
                pos2(x, tape_y + 11.0 * ts),
                Align2::CENTER_TOP,
                l,
                hud.font(10.0),
                if card { pal.highlight } else { pal.bright },
            );
        }
        dd += 5;
    }
    p.add(Shape::convex_polygon(
        vec![pos2(c.x, tape_y + 3.0), pos2(c.x - 4.0, tape_y - 4.0), pos2(c.x + 4.0, tape_y - 4.0)],
        pal.bright,
        Stroke::NONE,
    ));
    let hb = Rect::from_min_size(pos2(c.x - 24.0 * ts, o.y + 2.0), vec2(48.0 * ts, 14.0 * ts));
    p.rect_filled(hb, 0.0, BG);
    hud.frame(hb, pal.main, 1.2);
    let hdg_text =
        if d.att.is_some() || d.track.is_some() { crate::util::fmt_heading(hdg.into()) } else { "---°".into() };
    hud.text(hb.center(), Align2::CENTER_CENTER, &hdg_text, 10.0, pal.highlight);

    // 6. Speed, left: airspeed if the log has it (ground speed below), else ground speed.
    if let Some(bg_col) = box_bg {
        p.rect_filled(spd, 0.0, bg_col);
    }
    hud.frame(spd, pal.bright, 1.5);
    let spd_unit = units.speed_unit().to_uppercase();
    let (sv, su) = match (d.airspeed, d.ground_speed) {
        (Some(a), _) => (fmt_speed(units.speed(a)), format!("IAS {spd_unit}")),
        (None, Some(g)) => (fmt_speed(units.speed(g)), format!("GS {spd_unit}")),
        (None, None) => ("--.-".into(), format!("GS {spd_unit}")),
    };
    hud.text(pos2(spd.center().x, spd.top() + 10.0 * ts), Align2::CENTER_CENTER, &sv, 14.0, pal.highlight);
    hud.text(pos2(spd.center().x, spd.top() + 22.0 * ts), Align2::CENTER_CENTER, &su, 10.0, pal.bright);
    if let (Some(_), Some(g)) = (d.airspeed, d.ground_speed) {
        let y = spd.bottom() + 4.0 + 7.5 * ts;
        hud.text(
            pos2(spd.left() + 4.0, y),
            Align2::LEFT_CENTER,
            &format!("GS {} {spd_unit}", fmt_speed(units.speed(g))),
            10.0,
            pal.bright,
        );
    }

    // 7. Altitude, right: above home if known, else above sea level; climb below.
    if let Some(bg_col) = box_bg {
        p.rect_filled(alt, 0.0, bg_col);
    }
    hud.frame(alt, pal.bright, 1.5);
    let alt_unit = units.alt_unit().to_uppercase();
    let (av, au) = match (d.rel_alt, d.alt) {
        (Some(a), _) => (format!("{:.1}", units.alt(a)), format!("{alt_unit} REL")),
        (None, Some(a)) => (format!("{:.1}", units.alt(a)), format!("{alt_unit} MSL")),
        _ => ("--.-".into(), alt_unit),
    };
    hud.text(pos2(alt.center().x, alt.top() + 10.0 * ts), Align2::CENTER_CENTER, &av, 14.0, pal.highlight);
    hud.text(pos2(alt.center().x, alt.top() + 22.0 * ts), Align2::CENTER_CENTER, &au, 10.0, pal.bright);
    let climb_text = d
        .climb
        .map_or_else(|| format!("-- {}", units.climb_unit().to_uppercase()), |v| units.fmt_climb(v).to_uppercase());
    let climb_col = if d.climb.is_some_and(|v| v.abs() > 0.3) { pal.highlight } else { pal.bright };
    hud.text(
        pos2(alt.right() - 4.0, alt.bottom() + 4.0 + 7.5 * ts),
        Align2::RIGHT_CENTER,
        &climb_text,
        10.0,
        climb_col,
    );

    // 8. Corners: load factor, home vector, waypoint, throttle.
    if let Some(bg_col) = box_bg {
        p.rect_filled(nz_box, 0.0, bg_col);
    }
    hud.frame(nz_box, pal.main, 1.2);
    hud.text(pos2(nz_box.left() + pad, nz_box.center().y), Align2::LEFT_CENTER, &nz_text, 11.0, pal.highlight);
    if let (Some(r), Some(s)) = (home_box, &home_text) {
        if let Some(bg_col) = box_bg {
            p.rect_filled(r, 0.0, bg_col);
        }
        hud.frame(r, pal.main, 1.2);
        hud.text(pos2(r.left() + pad, r.center().y), Align2::LEFT_CENTER, s, 11.0, pal.highlight);
    }
    if let Some(bg_col) = box_bg {
        p.rect_filled(wp_box, 0.0, bg_col);
    }
    hud.frame(wp_box, pal.main, 1.2);
    if let Some(l2) = &wp_l2 {
        hud.text(pos2(wp_box.left() + pad, wp_box.top() + 9.0 * ts), Align2::LEFT_CENTER, &wp_l1, 10.0, pal.highlight);
        hud.text(pos2(wp_box.left() + pad, wp_box.top() + 22.0 * ts), Align2::LEFT_CENTER, l2, 9.5, pal.bright);
    } else {
        hud.text(pos2(wp_box.left() + pad, wp_box.center().y), Align2::LEFT_CENTER, &wp_l1, 10.0, pal.highlight);
    }
    if let Some(bg_col) = box_bg {
        p.rect_filled(thr_box, 0.0, bg_col);
    }
    hud.frame(thr_box, pal.main, 1.2);
    hud.text(pos2(thr_box.left() + pad, thr_box.center().y), Align2::LEFT_CENTER, &thr_text, 11.0, pal.highlight);

    // 9. Mode, bottom center; DISARMED above the horizon; no attitude in the log.
    if !mode_text.is_empty() {
        if let Some(bg_col) = box_bg {
            p.rect_filled(mode_box, 0.0, bg_col);
        }
        hud.text(mode_box.center(), Align2::CENTER_CENTER, &mode_text, 13.0, pal.highlight);
    }
    if let Some(attr) = attribution {
        let font = FontId::proportional(9.0);
        let galley = p.layout_no_wrap(attr.to_string(), font, Color32::from_gray(230));
        let anchor = pos2(rect.right() - 10.0, thr_box.top() - 4.0);
        let r = Align2::RIGHT_BOTTOM.anchor_size(anchor, galley.size());
        p.rect_filled(r.expand(2.0), 2.0, Color32::from_black_alpha(150));
        p.galley(r.min, galley, Color32::from_gray(230));
    }
    if d.armed == Some(false) {
        hud.text(disarm_box.center(), Align2::CENTER_CENTER, "DISARMED", 18.0, pal.bright);
    }
    if d.att.is_none() {
        let s = "NO ATTITUDE IN LOG";
        let r = Rect::from_center_size(pos2(c.x, o.y + 53.0 * ts), vec2(hud.width(s, 11.0) + 20.0, 22.0 * ts));
        p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(9, 9, 11, 225));
        hud.frame(r, Color32::from_rgb(245, 158, 11), 1.4);
        hud.text(r.center(), Align2::CENTER_CENTER, s, 11.0, AMBER);
    }
}

/// The symbology's color and brightness, as menu items (the HUD's, and the video's HUD).
pub(crate) fn symbology_items(ui: &mut egui::Ui, settings: &mut Settings) {
    ui.label(RichText::new("Color").weak());
    for c in SymbologyColor::ALL {
        ui.radio_value(&mut settings.color, c, c.label());
    }
    ui.separator();
    ui.add(egui::Slider::new(&mut settings.brightness, 0.1..=2.0).fixed_decimals(1).text("Brightness"))
        .on_hover_text("Symbology brightness (< 1.0 dims for night; > 1.0 drives toward white for daylight/terrain)");
    let is_default = *settings == Settings::default();
    if ui
        .add_enabled(!is_default, egui::Button::new("Reset"))
        .on_hover_text("Restore the default symbology color (Green) and brightness (1.0)")
        .clicked()
    {
        *settings = Settings::default();
    }
}

/// The Sticks menu: shown or not, and the transmitter mode.
fn sticks_items(ui: &mut egui::Ui, s: &mut crate::sticks::HudSticks) {
    ui.checkbox(&mut s.on, "Show the RC sticks")
        .on_hover_text("Two gimbals under the HUD, from the log's RC inputs (RCIN, or RC_CHANNELS in a .tlog)");
    ui.separator();
    for m in crate::sticks::StickMode::ALL {
        ui.radio_value(&mut s.mode, m, m.label()).on_hover_text(m.describe());
    }
}

/// The sticks at `t`, on the HUD's glass in its color, or why there are none.
fn sticks_band(p: &Painter, band: Rect, log: &Log, t: f64, mode: crate::sticks::StickMode, settings: Settings) {
    // Clipped as the HUD is: the glass's vignette is a circle around the band's corners.
    let p = &p.with_clip_rect(band.intersect(p.clip_rect()));
    glass(p, band);
    let pal = Palette::from_settings(settings);
    let r = band.shrink(6.0);
    match crate::sticks::at(log, t) {
        Some(s) => crate::sticks::draw(p, r, &s, mode, pal.main),
        None => {
            let font = FontId::proportional(12.0);
            p.text(r.center(), Align2::CENTER_CENTER, "No RC inputs in this log", font, pal.dim);
        }
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    let Some(t) = st.shared.time() else {
        ui.label(
            RichText::new("Place the cursor on a plot, or press ▶ (top right), to see the vehicle's state there.")
                .weak(),
        );
        return;
    };
    let gpu = st.wgpu.is_some();
    let li = st.current;
    let lt = t - st.logs[li].offset();
    let pos3 = st.logs[li].track.at(lt);
    let d = at(&st.logs[li].log, lt, pos3.map(|(la, lo, _)| (la, lo)));
    let clock_text = st.clock().fmt(t);
    // Controls first, then a readout line (time and battery), so data and controls don't mix.
    ui.horizontal_wrapped(|ui| {
        crate::plot::toolbar_menu(ui, true, "Terrain", |ui| {
            crate::terrain::menu_items(ui, &mut st.settings.terrain, true, gpu);
        })
        .on_hover_text("Terrain behind the HUD: elevation and imagery");
        crate::plot::toolbar_menu(ui, true, "Symbology", |ui| symbology_items(ui, &mut st.settings.hud))
            .on_hover_text("The HUD's color and brightness");
        crate::plot::toolbar_menu(ui, true, "Sticks", |ui| sticks_items(ui, &mut st.settings.hud_sticks))
            .on_hover_text("The pilot's RC sticks, under the HUD");
        if st.settings.terrain.hud {
            crate::terrain::status(ui, st.hud.engine.as_ref());
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(clock_text).monospace().small().weak());
        let v = |x: Option<f64>, unit: &str, dec: usize| x.map(|x| format!("{x:.dec$} {unit}"));
        let bat: Vec<String> =
            [v(d.volt, "V", 2), v(d.curr, "A", 1), v(d.used_mah, "mAh", 0), d.remaining.map(|r| format!("{r:.0}%"))]
                .into_iter()
                .flatten()
                .collect();
        if !bat.is_empty() {
            ui.label(RichText::new(format!("· battery {}", bat.join("  "))).monospace().small().weak())
                .on_hover_text("Battery: voltage, current, used, remaining");
        }
    });
    let tset = st.settings.terrain;
    let hset = st.settings.hud;
    let units = st.settings.units;
    let sticks = st.settings.hud_sticks;
    let full = vec2(ui.available_width(), ui.available_height().max(160.0));
    // The sticks take a band along the bottom, a quarter of the height at most.
    let band_h = if sticks.on { (full.y * 0.25).clamp(48.0, 120.0) } else { 0.0 };
    // One allocation, split in two: a second one would add item spacing between them.
    let (whole, _) = ui.allocate_exact_size(full, egui::Sense::hover());
    let (rect, band) = whole.split_top_bottom_at_y(whole.bottom() - band_h);
    if sticks.on {
        sticks_band(ui.painter(), band, &st.logs[li].log, lt, sticks.mode, hset);
    }

    if tset.hud {
        if let Some((lat, lon, alt)) = pos3 {
            let l = &st.logs[li];
            let fkey = l.data_key();
            let frame = match st.hud.frame {
                Some((k, f)) if k == fkey => f,
                _ => {
                    let tr = &l.track;
                    let alt_min = tr.alt.iter().copied().fold(f64::INFINITY, f64::min);
                    let prev = st.hud.frame.filter(|(k, _)| k.0 == fkey.0).map(|(_, f)| f);
                    let f = Enu::for_track(prev, tr.lat[0], tr.lon[0], alt_min);
                    st.hud.frame = Some((fkey, f));
                    f
                }
            };
            let engine = st.hud.engine.get_or_insert_with(|| Engine::new(ui.ctx()));
            let eye_alt = engine.height_at(lat, lon).map_or(alt, |g| alt.max(g as f64 + 1.5));
            let att = d.att.unwrap_or((0.0, 0.0, d.track.unwrap_or(0.0)));
            let cam = hud_camera(&frame, lat, lon, eye_alt, att, rect, ui.ctx().pixels_per_point());
            let above = engine.above_ground(&frame, cam.eye, 1.0);
            let view = cam.view(above, tset.imagery.max_zoom(), 1.0);
            let imagery = if gpu { tset.imagery } else { Imagery::None };
            let tf = engine.update(Recipe { frame, elevation: tset.elevation, imagery }, &view);
            let elev = match tset.elevation {
                Elevation::Terrarium => "Elevation: AWS Terrain Tiles",
                Elevation::Srtm => "Elevation: SRTM (ArduPilot), AWS Terrain Tiles",
            };
            let img = match tset.imagery {
                Imagery::Satellite if gpu => "Imagery © Esri, Maxar, Earthstar Geographics · ",
                _ => "",
            };
            let attr = format!("{img}{elev}");
            if gpu {
                let scene =
                    crate::terrain::scene(&tf, &cam, frame.h0, view.radius, 1.0, &tset, [0.14, 0.21, 0.30], Vec::new());
                let cb = Callback { instance: Instance::Hud, scene: Arc::new(scene), size: cam.size };
                draw(ui.painter(), rect, &d, Background::Gpu(cb), Some(&attr), hset, units);
            } else {
                draw(
                    ui.painter(),
                    rect,
                    &d,
                    Background::Wireframe { tf: &tf, cam: &cam, radius: view.radius },
                    Some(elev),
                    hset,
                    units,
                );
            }
            return;
        }
    }
    draw(ui.painter(), rect, &d, Background::Glass, None, hset, units);
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, Event, FieldMeta, LogFormat, ModeChange, MsgTable};

    fn table(name: &str, fields: &[(&str, Vec<f64>)], time: Vec<f64>) -> MsgTable {
        MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        }
    }

    #[test]
    fn values_from_whichever_source_the_log_has() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages
            .insert("GPS".into(), table("GPS", &[("Spd", vec![1.0, 2.0]), ("VZ", vec![0.5, -1.5])], vec![1.0, 2.0]));
        log.messages.insert("CTUN".into(), table("CTUN", &[("ThO", vec![0.4])], vec![1.0]));
        log.vehicle = VehicleType::Copter;
        log.messages
            .insert("SYS_STATUS".into(), table("SYS_STATUS", &[("voltage_battery", vec![12_600.0])], vec![0.0]));
        log.modes = vec![ModeChange { time: 0.5, num: 3, name: "AUTO".into(), reason: None }];
        log.events = vec![
            Event { time: 0.8, kind: EventKind::Arm, desc: "ARMED".into() },
            Event { time: 5.0, kind: EventKind::Disarm, desc: "DISARMED".into() },
        ];
        let d = at(&log, 2.5, None);
        assert_eq!(d.ground_speed, Some(2.0));
        assert_eq!(d.climb, Some(1.5), "GPS VZ is down: negated");
        assert_eq!(d.throttle, Some(40.0));
        assert_eq!(d.volt, Some(12.6));
        assert_eq!((d.mode.as_deref(), d.armed), (Some("AUTO"), Some(true)));
        assert_eq!(d.airspeed, None);
        let before = at(&log, 0.1, None);
        assert_eq!((before.ground_speed, before.armed, before.mode), (None, Some(false), None));
        assert_eq!(at(&log, 6.0, None).armed, Some(false));
        // A log that starts armed: its first change is a disarm.
        log.events.remove(0);
        assert_eq!(at(&log, 0.1, None).armed, Some(true));
        log.events.clear();
        assert_eq!(at(&log, 0.1, None).armed, None);
    }

    #[test]
    fn home_bearing_and_distance() {
        // 0.001° of latitude is about 111 m.
        let (b, m) = bearing_distance((30.0, -97.0), (30.001, -97.0));
        assert!(b.abs() < 1e-6 && (m - 111.2).abs() < 0.5, "{b} {m}");
        let (b, _) = bearing_distance((30.0, -97.0), (30.0, -97.001));
        assert!((b - 270.0).abs() < 1e-6);
    }

    #[test]
    fn holes_are_cut_from_a_rect() {
        let r = Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0));
        let hole = Rect::from_min_size(pos2(40.0, 40.0), vec2(20.0, 20.0));
        let parts = subtract(r, &[hole, Rect::from_min_size(pos2(-10.0, 90.0), vec2(20.0, 30.0))]);
        let area: f32 = parts.iter().map(|p| p.area()).sum();
        assert!((area - (10_000.0 - 400.0 - 100.0)).abs() < 1e-3, "{area}");
        assert!(parts.iter().all(|p| !p.intersects(hole) || p.intersect(hole).area() <= 0.0));
    }

    #[test]
    fn hud_camera_matches_pitch_and_roll_ladder() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        let c = rect.center();
        let frame = Enu::new(30.0, -97.0, 100.0);
        let project = |cam: &Camera, p: [f64; 3]| -> Pos2 {
            let v = [p[0] - cam.eye[0], p[1] - cam.eye[1], p[2] - cam.eye[2]];
            let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
            let z = dot(v, cam.fwd);
            let focal = rect.height() as f64 / (2.0 * cam.tan_half_fov);
            pos2(c.x + (focal * dot(v, cam.right) / z) as f32, c.y - (focal * dot(v, cam.up) / z) as f32)
        };
        // Pitched up 10° facing north: the level horizon ahead sits 10° below center.
        let cam = hud_camera(&frame, 30.0, -97.0, 100.0, (0.0, 10.0, 0.0), rect, 1.0);
        let horizon = project(&cam, [0.0, 100_000.0, 0.0]);
        let expected_y = c.y + 10.0 * PITCH_SCALE;
        assert!((horizon.y - expected_y).abs() < 1.0, "got {} expected {expected_y}", horizon.y);

        // Rolled right 15° facing north: the right side of the level horizon appears higher (smaller y).
        let cam = hud_camera(&frame, 30.0, -97.0, 100.0, (15.0, 0.0, 0.0), rect, 1.0);
        let right_hz = project(&cam, [20_000.0, 100_000.0, 0.0]);
        let left_hz = project(&cam, [-20_000.0, 100_000.0, 0.0]);
        assert!(right_hz.y < left_hz.y, "right {right_hz:?} should be above left {left_hz:?}");
    }

    #[test]
    fn palette_brightness_dims_and_overdrives() {
        let night = Palette::from_settings(Settings { color: SymbologyColor::Green, brightness: 0.5 });
        assert_eq!(night.main.a(), 128);
        let day = Palette::from_settings(Settings { color: SymbologyColor::Green, brightness: 2.0 });
        assert_eq!(day.main.r(), 255);
        assert_eq!(day.main.g(), 255);
        assert_eq!(day.main.b(), 255);
        assert_eq!(day.main.a(), 255);
    }

    /// Home across the antimeridian is a few hundred meters west, not around the world, and
    /// a gap in ATT is no attitude rather than NaN degrees.
    #[test]
    fn bearing_across_antimeridian_and_nan_attitude() {
        let (brg, dist) = bearing_distance((0.0, 179.999), (0.0, -179.999));
        assert!((brg - 90.0).abs() < 1e-6 && (dist - 222.4).abs() < 1.0, "{brg} {dist}");
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "ATT".into(),
            table(
                "ATT",
                &[("Roll", vec![1.0, f64::NAN]), ("Pitch", vec![2.0, 2.0]), ("Yaw", vec![3.0, 3.0])],
                vec![0.0, 1.0],
            ),
        );
        assert_eq!(at(&log, 0.5, None).att, Some((1.0, 2.0, 3.0)));
        assert_eq!(at(&log, 1.5, None).att, None);
    }

    #[test]
    fn wp_count_falls_back_to_mis_total() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.params.insert(
            "MIS_TOTAL".into(),
            logcore::Param { name: "MIS_TOTAL".into(), value: 5.0, default: None, history: vec![] },
        );
        let d = at(&log, 1.0, None);
        assert_eq!(d.wp, (None, 4, None));
    }
}
