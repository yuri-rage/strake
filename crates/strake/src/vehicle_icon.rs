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
enum Kind {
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

fn kind(log: &Log) -> Kind {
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
            Some(l) if !l.motors.is_empty() => {
                multirotor(&l.motors.iter().map(|m| (m.roll, m.pitch)).collect::<Vec<_>>())
            }
            _ => quad_x(),
        },
        Kind::Rover => rover(),
        Kind::Boat => boat(),
        Kind::Sub => sub(),
        Kind::Blimp => blimp(),
    }
}

/// A point of the 3D model in local units: x right, y forward, z up.
pub type P3 = [f32; 3];

/// Half the thickness of the 3D model's body: the icon's pieces as slabs.
const HALF_THICK: f32 = 0.05;

/// A vertical face in the fore-aft plane, from (forward, up) points.
fn fin(pts: &[(f32, f32)]) -> Vec<P3> {
    pts.iter().map(|&(y, z)| [0.0, y, z]).collect()
}

/// The faces of a box from corner `a` to corner `b`.
fn cuboid(a: P3, b: P3) -> Vec<Vec<P3>> {
    let c = |i: usize| {
        [
            if i & 1 == 0 { a[0] } else { b[0] },
            if i & 2 == 0 { a[1] } else { b[1] },
            if i & 4 == 0 { a[2] } else { b[2] },
        ]
    };
    [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]]
        .iter()
        .map(|f| f.iter().map(|&i| c(i)).collect())
        .collect()
}

/// What stands up from the 3D model's top, so its top side and attitude read from any
/// angle: a tail fin, a mast, a sail, a cabin or a roof.
pub fn up_cue(log: &Log) -> Vec<Vec<P3>> {
    let h = HALF_THICK;
    match kind(log) {
        Kind::Dart => vec![fin(&[(-0.1, h), (-0.45, h), (-0.45, 0.38)])],
        Kind::Plane => vec![fin(&[(-0.55, h), (-0.86, h), (-0.88, 0.42), (-0.76, 0.42)])],
        Kind::Heli => vec![fin(&[(-0.78, h), (-0.95, h), (-0.97, 0.3), (-0.88, 0.3)])],
        // A crossed mast, as four half-fins from its axis: two whole fins pass through each
        // other, and sorted by their centers (which coincide) they swapped places as the
        // view moved, flickering.
        Kind::Multirotor => {
            let (w, t, top) = (0.07, 0.04, 0.32);
            [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
                .map(|(x, y): (f32, f32)| vec![[0.0, 0.0, h], [x * w, y * w, h], [x * t, y * t, top], [0.0, 0.0, top]])
                .to_vec()
        }
        Kind::Rover => shrunk(cuboid([-0.2, -0.55, h], [0.2, 0.25, h + 0.2])),
        Kind::Boat => cuboid([-0.14, -0.4, h], [0.14, 0.05, h + 0.22]),
        Kind::Sub => shrunk(vec![fin(&[(0.32, h), (0.0, h), (0.05, 0.3), (0.27, 0.3)])]),
        Kind::Blimp => shrunk(vec![fin(&[(-0.55, h), (-0.88, h), (-0.9, 0.35), (-0.7, 0.35)])]),
    }
}

/// An up cue on a body shrunk for its caret (`with_caret`), shrunk across to match.
fn shrunk(faces: Vec<Vec<P3>>) -> Vec<Vec<P3>> {
    faces.into_iter().map(|f| f.into_iter().map(|[x, y, z]| [x * CARET_SCALE, y * CARET_SCALE, z]).collect()).collect()
}

/// The vehicle's color unless Preferences change it.
pub const DEFAULT_COLOR: [u8; 3] = [255, 220, 0];

/// Shades of the 3D model from the vehicle's color: the top as on the map, a dark
/// underside so a view from below is told apart, sides between, the cue just off the top.
#[derive(Clone, Copy)]
struct Shades {
    top: Color32,
    side: Color32,
    underside: Color32,
    cue: Color32,
}

impl Shades {
    fn of([r, g, b]: [u8; 3]) -> Shades {
        let scale = |k: f32, add: f32| {
            let c = |v: u8| (v as f32 * k + add).round().clamp(0.0, 255.0) as u8;
            Color32::from_rgb(c(r), c(g), c(b))
        };
        Shades { top: scale(1.0, 0.0), side: scale(0.74, 0.0), underside: scale(0.36, 18.0), cue: scale(0.93, 0.0) }
    }
}

/// Draw the 3D model: `pieces` as slabs with `cue` on top. `place` gives a local point's
/// screen position and depth from the camera (`None`: behind it); `top_toward_camera` says
/// which face of the slabs the camera sees. Drawn back to front: the far face, the side
/// walls and the cue by depth, then the near face (each face of the slabs is one flat
/// layer, drawn with one outline like the map icon).
pub fn draw_solid(
    painter: &Painter,
    pieces: &[Piece],
    cue: &[Vec<P3>],
    place: impl Fn(P3) -> Option<(Pos2, f32)>,
    top_toward_camera: bool,
    color: [u8; 3],
) {
    let sh = Shades::of(color);
    let h = HALF_THICK;
    let ring = |q: Vec2, r: f32| -> Vec<Vec2> {
        (0..16).map(|k| q + Vec2::angled(k as f32 / 16.0 * std::f32::consts::TAU) * r).collect()
    };
    let outlines: Vec<Vec<Vec2>> = pieces
        .iter()
        .filter_map(|p| match p {
            Piece::Poly(v) => Some(v.clone()),
            Piece::Circle(q, r) => Some(ring(*q, *r)),
            Piece::Accent(_) => None,
        })
        .collect();
    let body: Vec<Piece> = pieces.iter().filter(|p| !matches!(p, Piece::Accent(_))).cloned().collect();
    let layer = |z: f32, with_accents: bool, fill: Color32| {
        let ps = if with_accents { pieces } else { &body[..] };
        draw_layer(painter, ps, |q| place([q.x, q.y, z]).map(|(p, _)| p), fill);
    };

    // Side walls and the cue, sorted far to near.
    let mut faces: Vec<(f32, Vec<Pos2>, Color32, bool)> = Vec::new();
    let mut add = |pts: Vec<P3>, fill: Color32| {
        let placed: Option<Vec<(Pos2, f32)>> = pts.into_iter().map(&place).collect();
        if let Some(v) = placed {
            let depth = v.iter().map(|(_, d)| d).sum::<f32>() / v.len() as f32;
            faces.push((depth, v.into_iter().map(|(p, _)| p).collect(), fill, false));
        }
    };
    for v in &outlines {
        for (i, a) in v.iter().enumerate() {
            let b = v[(i + 1) % v.len()];
            add(vec![[a.x, a.y, h], [b.x, b.y, h], [b.x, b.y, -h], [a.x, a.y, -h]], sh.side);
        }
    }
    // The cue stands on the top: behind the body when the camera is below.
    let mut cue_faces: Vec<(f32, Vec<Pos2>, Color32, bool)> = Vec::new();
    for f in cue {
        let placed: Option<Vec<(Pos2, f32)>> = f.iter().map(|&q| place(q)).collect();
        if let Some(v) = placed {
            let depth = v.iter().map(|(_, d)| d).sum::<f32>() / v.len() as f32;
            cue_faces.push((depth, v.into_iter().map(|(p, _)| p).collect(), sh.cue, true));
        }
    }
    let far_first = |v: &mut Vec<(f32, Vec<Pos2>, Color32, bool)>| v.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Walls are told apart by their shade; the cue's faces get a thin outline.
    let paint = |v: Vec<(f32, Vec<Pos2>, Color32, bool)>| {
        for (_, pts, fill, is_cue) in v {
            fill_poly(painter, &pts, fill);
            if is_cue {
                round_edges(painter, &pts, 1.0, Color32::BLACK);
            }
        }
    };
    far_first(&mut faces);
    far_first(&mut cue_faces);
    if top_toward_camera {
        layer(-h, false, sh.underside);
        paint(faces);
        layer(h, true, sh.top);
        paint(cue_faces);
    } else {
        paint(cue_faces);
        layer(h, false, sh.top);
        paint(faces);
        layer(-h, false, sh.underside);
    }
}

/// One flat layer of `pieces`: all in black grown by a 2 px stroke, then the fills, so
/// overlapping pieces share one outline; accents in black on top.
fn draw_layer(painter: &Painter, pieces: &[Piece], at: impl Fn(Vec2) -> Option<Pos2>, fill: Color32) {
    draw_mapped_edge(painter, pieces, at, fill, Color32::BLACK, 2.0);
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
    fn up_cue_faces_are_flat_and_convex() {
        let sub3 = |a: P3, b: P3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let cross = |a: P3, b: P3| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        for v in [
            VehicleType::Plane,
            VehicleType::Copter,
            VehicleType::Rover,
            VehicleType::Sub,
            VehicleType::Blimp,
            VehicleType::Unknown,
        ] {
            let mut log = Log::new(LogFormat::DataFlashBin);
            log.vehicle = v;
            let cue = up_cue(&log);
            assert!(!cue.is_empty(), "{v:?}");
            for f in cue {
                let n = cross(sub3(f[1], f[0]), sub3(f[2], f[0]));
                for q in &f {
                    let d = sub3(*q, f[0]);
                    assert!((n[0] * d[0] + n[1] * d[1] + n[2] * d[2]).abs() < 1e-5, "{v:?}: not flat {f:?}");
                }
                // Convex in the plane: seen along the normal's largest axis.
                let axis = (0..3).max_by(|&i, &j| n[i].abs().total_cmp(&n[j].abs())).unwrap();
                let flat: Vec<Vec2> = f
                    .iter()
                    .map(|q| match axis {
                        0 => vec2(q[1], q[2]),
                        1 => vec2(q[0], q[2]),
                        _ => vec2(q[0], q[1]),
                    })
                    .collect();
                assert!(convex(&flat), "{v:?}: {f:?}");
            }
        }
    }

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
}
