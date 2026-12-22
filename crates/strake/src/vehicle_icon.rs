//! Top-down vehicle icons for the map marker: a multirotor drawn from the log's own motor
//! layout, a helicopter, a plane, a rover or boat, a sub, a blimp, or a plain dart.
//!
//! An icon is a set of convex pieces (egui fills only convex polygons) in local units: x to
//! the right, y forward, about one unit from the center to the tip. Every piece is drawn in
//! the outline color a little larger first, then the fill on top, so overlapping pieces
//! share one outline.

use egui::{vec2, Color32, Painter, Pos2, Shape, Stroke, Vec2};
use logcore::{Log, VehicleType};

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Convex, in local units.
    Poly(Vec<Vec2>),
    Circle(Vec2, f32),
    /// Drawn in the outline color over the fill: marks the nose where the outline alone
    /// doesn't show which way is forward.
    Accent(Vec<Vec2>),
}

/// A rectangle from `a` to `b` (local units), `w` wide.
fn bar(a: Vec2, b: Vec2, w: f32) -> Piece {
    let d = (b - a).normalized();
    let n = vec2(-d.y, d.x) * (w / 2.0);
    Piece::Poly(vec![a + n, b + n, b - n, a - n])
}

fn poly(pts: &[(f32, f32)]) -> Piece {
    Piece::Poly(pts.iter().map(|&(x, y)| vec2(x, y)).collect())
}

/// `pts` and their mirror image across the fore-aft axis, as two pieces.
fn mirrored(pts: &[(f32, f32)]) -> [Piece; 2] {
    [poly(pts), Piece::Poly(pts.iter().rev().map(|&(x, y)| vec2(-x, y)).collect())]
}

/// How much a vehicle with a caret is shrunk (its 3D up cue too).
const CARET_SCALE: f32 = 0.78;

/// `pieces` shrunk to make room for a caret ahead of them: the heading of a vehicle whose
/// outline reads nearly the same both ways. Apart from the body, so no arm or rotor hides
/// it, and in the vehicle's color, so it reads on any color the user picks.
fn with_caret(pieces: Vec<Piece>) -> Vec<Piece> {
    const K: f32 = CARET_SCALE;
    let mut v: Vec<Piece> = pieces
        .into_iter()
        .map(|p| match p {
            Piece::Poly(v) => Piece::Poly(v.into_iter().map(|q| q * K).collect()),
            Piece::Circle(q, r) => Piece::Circle(q * K, r * K),
            Piece::Accent(v) => Piece::Accent(v.into_iter().map(|q| q * K).collect()),
        })
        .collect();
    v.push(poly(&[(0.0, 1.05), (0.24, 0.8), (-0.24, 0.8)]));
    v
}

fn nose_accent(y: f32, half_w: f32, len: f32) -> Piece {
    Piece::Accent(vec![vec2(0.0, y + len), vec2(half_w, y), vec2(-half_w, y)])
}

fn dart() -> Vec<Piece> {
    // The old marker's arrowhead, as two convex halves around its notch.
    mirrored(&[(0.0, 1.0), (0.0, -0.3), (0.57, -0.57)]).into()
}

fn plane() -> Vec<Piece> {
    let mut v = vec![poly(&[(0.0, 1.0), (0.11, 0.78), (0.09, -0.85), (-0.09, -0.85), (-0.11, 0.78)])];
    v.extend(mirrored(&[(0.08, 0.3), (0.08, 0.0), (0.98, -0.12), (0.98, 0.04)]));
    v.extend(mirrored(&[(0.06, -0.58), (0.06, -0.82), (0.4, -0.88), (0.4, -0.76)]));
    v
}

fn heli() -> Vec<Piece> {
    let mut v = vec![
        poly(&[(0.0, 0.62), (0.2, 0.48), (0.22, 0.0), (0.12, -0.2), (-0.12, -0.2), (-0.22, 0.0), (-0.2, 0.48)]),
        bar(vec2(0.0, -0.1), vec2(0.0, -0.95), 0.08),
        bar(vec2(-0.2, -0.88), vec2(0.2, -0.88), 0.07),
    ];
    // Main rotor blades.
    v.push(bar(vec2(-0.75, 0.75), vec2(0.75, -0.75), 0.07));
    v.push(bar(vec2(-0.75, -0.75), vec2(0.75, 0.75), 0.07));
    v.push(nose_accent(0.24, 0.1, 0.24));
    v
}

/// A multirotor from its motor positions (`roll`, `pitch` factors as in ArduPilot's layout
/// table: right is -roll, forward is +pitch).
fn multirotor(motors: &[(f32, f32)]) -> Vec<Piece> {
    let ext = motors.iter().map(|&(r, p)| r.hypot(p)).fold(0.0f32, f32::max).max(1e-3);
    let mut pos: Vec<Vec2> = Vec::new();
    for &(r, p) in motors {
        let q = vec2(-r, p) / ext * 0.72;
        if !pos.iter().any(|o| (*o - q).length() < 0.05) {
            pos.push(q);
        }
    }
    let rotor = if pos.len() > 6 { 0.17 } else { 0.24 };
    let mut v: Vec<Piece> = pos.iter().map(|&q| bar(Vec2::ZERO, q, 0.09)).collect();
    v.extend(pos.iter().map(|&q| Piece::Circle(q, rotor)));
    v.push(Piece::Circle(Vec2::ZERO, 0.22));
    // The rotors alone read the same both ways, and a pointer between the front arms hid
    // under a + frame's front arm.
    with_caret(v)
}

fn quad_x() -> Vec<Piece> {
    multirotor(&[(-0.5, 0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, -0.5)])
}

fn rover() -> Vec<Piece> {
    // Four wheels standing out from a narrow body, on axles.
    let mut v: Vec<Piece> = Vec::new();
    for y in [0.55, -0.55] {
        v.push(bar(vec2(-0.5, y), vec2(0.5, y), 0.08));
        for x in [0.5, -0.5] {
            v.push(bar(vec2(x, y + 0.24), vec2(x, y - 0.24), 0.24));
        }
    }
    v.push(poly(&[(0.16, 0.95), (0.28, 0.82), (0.28, -0.88), (-0.28, -0.88), (-0.28, 0.82), (-0.16, 0.95)]));
    v.push(nose_accent(0.4, 0.13, 0.32));
    with_caret(v)
}

fn boat() -> Vec<Piece> {
    vec![
        poly(&[(0.0, 1.0), (0.3, 0.55), (0.38, 0.05), (0.34, -0.85), (-0.34, -0.85), (-0.38, 0.05), (-0.3, 0.55)]),
        Piece::Accent(vec![vec2(0.14, 0.05), vec2(0.14, -0.4), vec2(-0.14, -0.4), vec2(-0.14, 0.05)]),
    ]
}

fn sub() -> Vec<Piece> {
    let mut v = vec![poly(&[
        (0.0, 0.95),
        (0.18, 0.82),
        (0.24, 0.5),
        (0.24, -0.55),
        (0.1, -0.78),
        (-0.1, -0.78),
        (-0.24, -0.55),
        (-0.24, 0.5),
        (-0.18, 0.82),
    ])];
    v.extend(mirrored(&[(0.2, -0.45), (0.2, -0.75), (0.45, -0.85), (0.45, -0.65)]));
    v.push(nose_accent(0.5, 0.1, 0.25));
    with_caret(v)
}

fn blimp() -> Vec<Piece> {
    let hull: Vec<Vec2> = (0..20)
        .map(|k| {
            let a = k as f32 / 20.0 * std::f32::consts::TAU;
            vec2(0.34 * a.cos(), 0.9 * a.sin())
        })
        .collect();
    let mut v = vec![Piece::Poly(hull)];
    v.extend(mirrored(&[(0.15, -0.6), (0.2, -0.85), (0.5, -0.95), (0.42, -0.72)]));
    v.push(nose_accent(0.45, 0.12, 0.3));
    with_caret(v)
}

/// Which icon a vehicle gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Dart,
    Plane,
    Heli,
    Multirotor,
    Rover,
    Boat,
    Sub,
    Blimp,
}

/// A boat: a Rover with `FRAME_CLASS` 2, or a telemetry log whose vehicle says it is a
/// surface boat (`MAV_TYPE` 11) when the log holds no `FRAME_CLASS`.
pub fn is_boat(log: &Log) -> bool {
    if log.vehicle != VehicleType::Rover {
        return false;
    }
    match log.params.get("FRAME_CLASS") {
        Some(p) => p.value.round() as i32 == 2,
        None => log
            .messages
            .get("HEARTBEAT")
            .and_then(|hb| hb.num("type"))
            .is_some_and(|t| t.iter().any(|&v| v as u32 == MAV_TYPE_SURFACE_BOAT)),
    }
}

const MAV_TYPE_SURFACE_BOAT: u32 = 11;

pub(crate) fn kind(log: &Log) -> Kind {
    let param = |n: &str| log.params.get(n).map(|p| p.value.round() as i32);
    match log.vehicle {
        VehicleType::Copter if matches!(param("FRAME_CLASS"), Some(6 | 11 | 13)) => Kind::Heli,
        VehicleType::Copter => Kind::Multirotor,
        VehicleType::Plane => Kind::Plane,
        VehicleType::Rover if is_boat(log) => Kind::Boat,
        VehicleType::Rover => Kind::Rover,
        VehicleType::Sub => Kind::Sub,
        VehicleType::Blimp => Kind::Blimp,
        VehicleType::Tracker | VehicleType::Unknown => Kind::Dart,
    }
}

/// The icon for `log`'s vehicle.
pub fn pieces(log: &Log) -> Vec<Piece> {
    match kind(log) {
        Kind::Dart => dart(),
        Kind::Plane => plane(),
        Kind::Heli => heli(),
        Kind::Multirotor => match crate::motor_diagram::frame_for(log) {
            Some(l) if l.props().next().is_some() => {
                multirotor(&l.props().map(|m| (m.roll, m.pitch)).collect::<Vec<_>>())
            }
            _ => quad_x(),
        },
        Kind::Rover => rover(),
        Kind::Boat => boat(),
        Kind::Sub => sub(),
        Kind::Blimp => blimp(),
    }
}

/// The vehicle's color unless Preferences change it: lime yellow, chosen for contrast on
/// satellite and street maps, the 3D view's backgrounds and the track's mode colors (see
/// docs/plot-colors.md and `vehicle_color_meets_its_design_checks`).
pub const DEFAULT_COLOR: [u8; 3] = [235, 254, 22];

/// The default before 0.2.0 (yellow). Settings store the color whether or not it was
/// chosen, so a stored old default becomes today's ([`saved_color`]).
const OLD_DEFAULT_COLOR: [u8; 3] = [255, 220, 0];

/// A stored vehicle color as it is used: the old default is today's.
pub fn saved_color(c: [u8; 3]) -> [u8; 3] {
    if c == OLD_DEFAULT_COLOR {
        DEFAULT_COLOR
    } else {
        c
    }
}

/// Draw `pieces` at `p`, `size` points from the center to the tip, heading `yaw`
/// (radians, clockwise from screen up).
pub fn draw(painter: &Painter, pieces: &[Piece], p: Pos2, yaw: f32, size: f32, fill: Color32, outline: Color32) {
    let (s, c) = yaw.sin_cos();
    let fwd = vec2(s, -c);
    let right = vec2(c, s);
    draw_mapped_edge(painter, pieces, |q| Some(p + (right * q.x + fwd * q.y) * size), fill, outline, 3.0);
}

/// Draw `pieces` with each local point placed on the screen by `at` (`None`: not drawable,
/// such as behind a 3D camera; a piece with such a point is left out). The outline: every
/// body piece in `outline`, grown by a stroke `edge` points wide, then the fills over it,
/// so overlapping pieces share one outline. A flat convex piece stays convex in any view.
fn draw_mapped_edge(
    painter: &Painter,
    pieces: &[Piece],
    at: impl Fn(Vec2) -> Option<Pos2>,
    fill: Color32,
    outline: Color32,
    edge: f32,
) {
    let ring = |q: Vec2, r: f32| -> Vec<Vec2> {
        (0..20).map(|k| q + Vec2::angled(k as f32 / 20.0 * std::f32::consts::TAU) * r).collect()
    };
    let shapes: Vec<(bool, Vec<Pos2>)> = pieces
        .iter()
        .filter_map(|piece| {
            let (accent, local) = match piece {
                Piece::Poly(v) => (false, v.clone()),
                Piece::Circle(q, r) => (false, ring(*q, *r)),
                Piece::Accent(v) => (true, v.clone()),
            };
            Some((accent, local.into_iter().map(&at).collect::<Option<Vec<Pos2>>>()?))
        })
        .collect();
    // The outline: every body piece in the outline color, grown by `edge`; then the fills
    // over it, so overlapping pieces share one outline.
    for (accent, pts) in &shapes {
        if !accent {
            fill_poly(painter, pts, outline);
            round_edges(painter, pts, edge, outline);
        }
    }
    for (accent, pts) in shapes {
        fill_poly(painter, &pts, if accent { outline } else { fill });
    }
}

/// Fill a convex polygon, unless it is a sliver (a face seen edge-on): egui's anti-aliased
/// fill and stroke join corners with miters, which on a sliver's near-zero angles reach
/// far out of it as spikes.
fn fill_poly(painter: &Painter, pts: &[Pos2], fill: Color32) {
    let n = pts.len();
    let area =
        (0..n).map(|i| pts[i].to_vec2().x * pts[(i + 1) % n].y - pts[(i + 1) % n].x * pts[i].y).sum::<f32>().abs()
            / 2.0;
    let perimeter: f32 = (0..n).map(|i| pts[i].distance(pts[(i + 1) % n])).sum();
    // The polygon's mean width.
    if n >= 3 && 2.0 * area / perimeter.max(1e-6) >= 0.4 {
        painter.add(Shape::convex_polygon(pts.to_vec(), fill, Stroke::NONE));
    }
}

/// A polygon's edges as `width`-wide segments with round ends: an outline that grows the
/// polygon by half the width, and has no miter joins to spike at sharp corners.
fn round_edges(painter: &Painter, pts: &[Pos2], width: f32, color: Color32) {
    for (i, &a) in pts.iter().enumerate() {
        painter.line_segment([a, pts[(i + 1) % pts.len()]], Stroke::new(width, color));
        painter.circle_filled(a, width / 2.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{LogFormat, Param};

    fn convex(v: &[Vec2]) -> bool {
        let n = v.len();
        let crosses: Vec<f32> = (0..n)
            .map(|i| {
                let (a, b, c) = (v[i], v[(i + 1) % n], v[(i + 2) % n]);
                (b - a).x * (c - b).y - (b - a).y * (c - b).x
            })
            .collect();
        n >= 3 && (crosses.iter().all(|&x| x >= -1e-6) || crosses.iter().all(|&x| x <= 1e-6))
    }

    fn all_icons() -> Vec<(&'static str, Vec<Piece>)> {
        vec![
            ("dart", dart()),
            ("plane", plane()),
            ("heli", heli()),
            ("quad", quad_x()),
            ("rover", rover()),
            ("boat", boat()),
            ("sub", sub()),
            ("blimp", blimp()),
        ]
    }

    /// A caret stands clear of the body it marks: nothing else reaches it, so no arm or
    /// rotor hides it (a pointer between the front arms did, on a + frame).
    #[test]
    fn carets_stand_clear_of_their_bodies() {
        let quad_plus = multirotor(&[(-0.5, 0.0), (0.5, 0.0), (0.0, 0.5), (0.0, -0.5)]);
        for (name, pieces) in
            [("quad +", quad_plus), ("quad X", quad_x()), ("rover", rover()), ("sub", sub()), ("blimp", blimp())]
        {
            let (caret, body) = pieces.split_last().unwrap();
            let Piece::Poly(c) = caret else { panic!("{name}: caret last") };
            let base = c.iter().map(|q| q.y).fold(f32::INFINITY, f32::min);
            let reach = body
                .iter()
                .map(|p| match p {
                    Piece::Poly(v) | Piece::Accent(v) => v.iter().map(|q| q.y).fold(f32::MIN, f32::max),
                    Piece::Circle(q, r) => q.y + r,
                })
                .fold(f32::MIN, f32::max);
            assert!(reach < base, "{name}: body reaches {reach}, caret starts at {base}");
        }
    }

    /// egui fills a polygon as a fan: a concave one comes out wrong.
    #[test]
    fn every_polygon_is_convex_and_fits() {
        for (name, pieces) in all_icons() {
            for piece in &pieces {
                if let Piece::Poly(v) | Piece::Accent(v) = piece {
                    assert!(convex(v), "{name}: {v:?}");
                    assert!(v.iter().all(|q| q.length() <= 1.1), "{name}: {v:?}");
                }
            }
        }
    }

    /// The 3D model's cue faces are flat and convex too (drawn as egui polygons).
    #[test]
    fn icon_follows_vehicle_and_frame() {
        let param =
            |n: &str, v: f64| (n.to_string(), Param { name: n.into(), value: v, default: None, history: vec![] });
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.vehicle = VehicleType::Rover;
        assert_eq!(pieces(&log), rover());
        log.params.extend([param("FRAME_CLASS", 2.0)]);
        assert_eq!(pieces(&log), boat());
        log.vehicle = VehicleType::Copter;
        log.params.extend([param("FRAME_CLASS", 2.0), param("FRAME_TYPE", 1.0)]);
        let hexa = pieces(&log);
        assert_eq!(hexa.iter().filter(|p| matches!(p, Piece::Circle(..))).count(), 6 + 1, "six rotors and a body");
        log.params.extend([param("FRAME_CLASS", 6.0)]);
        assert_eq!(pieces(&log), heli());
        log.vehicle = VehicleType::Plane;
        assert_eq!(pieces(&log), plane());
    }

    /// What the vehicle is drawn over, from `vehicle_color_survey` (k-means centers of 8×8
    /// blocks of cached tiles, with their shares): satellite imagery (Esri, on the map and
    /// the terrain) and street maps (OpenStreetMap, OpenTopoMap).
    const SATELLITE: [([u8; 3], f64); 8] = [
        ([95, 96, 72], 0.189),
        ([115, 110, 87], 0.188),
        ([75, 82, 58], 0.176),
        ([133, 126, 103], 0.164),
        ([54, 67, 42], 0.117),
        ([156, 147, 124], 0.097),
        ([32, 44, 28], 0.043),
        ([193, 182, 164], 0.026),
    ];
    const STREET: [([u8; 3], f64); 8] = [
        ([223, 221, 220], 0.275),
        ([241, 239, 233], 0.227),
        ([170, 211, 223], 0.144),
        ([147, 222, 192], 0.112),
        ([205, 234, 179], 0.107),
        ([212, 204, 199], 0.078),
        ([232, 230, 227], 0.042),
        ([252, 251, 251], 0.015),
    ];

    /// The default vehicle color's design checks (docs/plot-colors.md, Vehicle color), so a
    /// change is measured: OKLab ΔE ×100 with normal vision and simulated protanopia and
    /// deuteranopia (the least of the three) from each background and from the track's mode
    /// colors, and WCAG contrast with the black outline. Lime yellow (235, 254, 22) measures
    /// 22.9, 13.6, 19.4 and 24.0; the old yellow (255, 220, 0) 18.5, 12.0, 19.1 and 17.5.
    /// The floors sit just under lime's, so a change that makes any of them worse fails.
    #[test]
    fn vehicle_color_meets_its_design_checks() {
        use crate::color_check as cc;
        let c = DEFAULT_COLOR;
        let least = |bgs: &mut dyn Iterator<Item = [u8; 3]>| {
            bgs.map(|b| (cc::de_all(c, b), b)).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap()
        };
        let checks = [
            ("satellite", least(&mut SATELLITE.iter().map(|b| b.0)), 20.0),
            ("street maps", least(&mut STREET.iter().map(|b| b.0)), 12.0),
            ("3D backgrounds", least(&mut BACKGROUNDS_3D.into_iter()), 17.0),
            ("mode colors", least(&mut crate::util::PALETTE.iter().map(|m| [m.r(), m.g(), m.b()])), 20.0),
        ];
        for (what, (d, b), floor) in checks {
            println!("{what}: ΔE {d:.1} (closest {b:?})");
            assert!(d >= floor, "{c:?}: ΔE {d:.1} from {b:?} ({what}), under {floor}");
        }
        let outline = cc::contrast(c, [0, 0, 0]);
        assert!(outline >= 15.0, "{c:?}: {outline:.1}:1 with the black outline");
    }

    /// The 3D view's own backgrounds: sky (dark, light), shaded relief without imagery
    /// (lowland, rock, snow; `relief` in terrain/gpu.rs, lit), and the plain background
    /// without terrain (darkest and lightest themes).
    const BACKGROUNDS_3D: [[u8; 3]; 7] =
        [[56, 71, 92], [173, 199, 230], [84, 120, 66], [140, 122, 92], [235, 235, 240], [17, 17, 27], [255, 255, 255]];

    /// Survey of what the vehicle is drawn over, and a search for its default color:
    /// `cargo test -p strake --release vehicle_color_survey -- --ignored --nocapture`.
    /// Reads the map and terrain tiles in this machine's cache (a few hundred of each), in
    /// 8×8-pixel blocks (about the size of the icon's parts), and prints each set's k-means
    /// centers (for `BACKGROUNDS` below) and the best colors by the design checks.
    #[test]
    #[ignore]
    fn vehicle_color_survey() {
        use crate::color_check::{self as cc, Rgb};
        let Some(dirs) = directories::ProjectDirs::from("org", "ardupilot-tools", "strake") else { return };
        let cache = dirs.cache_dir().to_path_buf();
        let mut files = Vec::new();
        let mut walk = vec![cache.join("tiles/content-v2"), cache.join("terrain/esri")];
        while let Some(d) = walk.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk.push(p);
                } else {
                    files.push(p);
                }
            }
        }
        files.sort();
        // Satellite (JPEG: Esri, on the map and the terrain) and street maps (PNG:
        // OpenStreetMap, OpenTopoMap), found inside the map cache's HTTP records.
        let (mut sat, mut street): (Vec<Rgb>, Vec<Rgb>) = (Vec::new(), Vec::new());
        let (mut n_sat, mut n_street) = (0, 0);
        for (i, f) in files.iter().enumerate() {
            let Ok(bytes) = std::fs::read(f) else { continue };
            let find = |m: &[u8]| bytes.windows(m.len()).position(|w| w == m);
            let (start, is_png) = match (find(&[0x89, b'P', b'N', b'G']), find(&[0xFF, 0xD8, 0xFF])) {
                (Some(p), _) => (p, true),
                (None, Some(j)) => (j, false),
                _ => continue,
            };
            // A spread of tiles, a few hundred of each kind.
            if (is_png && n_street >= 400) || (!is_png && (n_sat >= 600 || i % 7 != 0)) {
                continue;
            }
            let Ok(img) = image::load_from_memory(&bytes[start..]) else { continue };
            let img = img.to_rgb8();
            let out = if is_png { &mut street } else { &mut sat };
            if is_png {
                n_street += 1
            } else {
                n_sat += 1
            }
            for by in (0..img.height().saturating_sub(7)).step_by(8) {
                for bx in (0..img.width().saturating_sub(7)).step_by(8) {
                    let mut acc = [0.0; 3];
                    for y in by..by + 8 {
                        for x in bx..bx + 8 {
                            let px = cc::lin(img.get_pixel(x, y).0);
                            (0..3).for_each(|k| acc[k] += px[k] / 64.0);
                        }
                    }
                    let enc = |v: f64| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
                    out.push(acc.map(|v| (enc(v) * 255.0).round() as u8));
                }
            }
        }
        println!("tiles: {n_sat} satellite ({} blocks), {n_street} street ({} blocks)", sat.len(), street.len());
        // Every 37th block: enough for percentiles, quick to search over.
        let thin = |v: &[Rgb]| v.iter().step_by(37).copied().collect::<Vec<_>>();
        let (sat_s, street_s) = (thin(&sat), thin(&street));
        let kmeans = |v: &[Rgb], k: usize| -> Vec<(Rgb, f64)> {
            let lab: Vec<[f64; 3]> = v.iter().map(|&c| cc::oklab(cc::lin(c))).collect();
            let mut by_l = lab.clone();
            by_l.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let mut centers: Vec<[f64; 3]> = (0..k).map(|i| by_l[(i * 2 + 1) * by_l.len() / (2 * k)]).collect();
            let mut members = vec![0usize; lab.len()];
            for _ in 0..30 {
                for (m, p) in members.iter_mut().zip(&lab) {
                    let d = |c: &[f64; 3]| (0..3).map(|j| (c[j] - p[j]).powi(2)).sum::<f64>();
                    *m = (0..k).min_by(|&a, &b| d(&centers[a]).total_cmp(&d(&centers[b]))).unwrap();
                }
                for (c, center) in centers.iter_mut().enumerate() {
                    let pts: Vec<&[f64; 3]> =
                        lab.iter().zip(&members).filter(|(_, &m)| m == c).map(|(p, _)| p).collect();
                    if !pts.is_empty() {
                        *center = [0, 1, 2].map(|j| pts.iter().map(|p| p[j]).sum::<f64>() / pts.len() as f64);
                    }
                }
            }
            // Back to sRGB (nearest in-gamut by search over the sample).
            let mut out: Vec<(Rgb, f64)> = (0..k)
                .map(|c| {
                    let near = lab
                        .iter()
                        .enumerate()
                        .min_by(|a, b| {
                            let d = |p: &[f64; 3]| (0..3).map(|j| (centers[c][j] - p[j]).powi(2)).sum::<f64>();
                            d(a.1).total_cmp(&d(b.1))
                        })
                        .unwrap()
                        .0;
                    (v[near], members.iter().filter(|&&m| m == c).count() as f64 / v.len() as f64)
                })
                .collect();
            out.sort_by(|a, b| b.1.total_cmp(&a.1));
            out
        };
        for (name, v) in [("satellite", &sat), ("street", &street)] {
            if v.is_empty() {
                continue;
            }
            println!("{name} centers:");
            for (c, w) in kmeans(&thin(v), 8) {
                println!("    ([{}, {}, {}], {:.3}),", c[0], c[1], c[2], w);
            }
        }
        let p10 = |c: Rgb, v: &[Rgb]| {
            let mut d: Vec<f64> = v.iter().map(|&b| cc::de_all(c, b)).collect();
            d.sort_by(f64::total_cmp);
            d[d.len() / 10]
        };
        let score = |c: Rgb| {
            let fixed = BACKGROUNDS_3D.iter().map(|&b| cc::de_all(c, b)).fold(f64::MAX, f64::min);
            let modes =
                crate::util::PALETTE.iter().map(|m| cc::de_all(c, [m.r(), m.g(), m.b()])).fold(f64::MAX, f64::min);
            let outline = cc::contrast(c, [0, 0, 0]);
            let (s, t) = (p10(c, &sat_s), p10(c, &street_s));
            // Each over its target; the worst decides.
            let worst = (s / 25.0).min(t / 25.0).min(fixed / 25.0).min(modes / 15.0).min(outline / 7.0);
            (worst, s, t, fixed, modes, outline)
        };
        let show = |label: &str, c: Rgb| {
            let (w, s, t, f, m, o) = score(c);
            let [l, ch, h] = cc::oklch(c);
            println!(
                "{label:>10} #{:02x}{:02x}{:02x}  L{l:.2} C{ch:.2} h{h:3.0}  worst {w:.2}  sat P10 {s:.1}  street P10 {t:.1}  3D {f:.1}  modes {m:.1}  black {o:.1}:1",
                c[0], c[1], c[2]
            );
        };
        show("current", DEFAULT_COLOR);
        show("docs blue", [75, 129, 177]);
        let mut cands: Vec<(f64, Rgb)> = Vec::new();
        for li in 50..=97 {
            for ci in 0..=24 {
                for hi in 0..72 {
                    if let Some(c) = cc::from_oklch(li as f64 / 100.0, ci as f64 * 0.0125, hi as f64 * 5.0) {
                        cands.push((score(c).0, c));
                    }
                }
            }
        }
        cands.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut shown: Vec<Rgb> = Vec::new();
        for &(_, c) in &cands {
            // Distinct suggestions only.
            if shown.iter().all(|&o| cc::de(cc::lin(o), cc::lin(c)) > 6.0) {
                show("candidate", c);
                shown.push(c);
            }
            if shown.len() == 15 {
                break;
            }
        }
    }
}
