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
    // A pointer out between the front arms: the rotors alone are symmetric.
    v.push(poly(&[(0.0, 0.62), (-0.13, 0.12), (0.13, 0.12)]));
    v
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
    v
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
    v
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
    v
}

/// The icon for `log`'s vehicle.
pub fn pieces(log: &Log) -> Vec<Piece> {
    let param = |n: &str| log.params.get(n).map(|p| p.value.round() as i32);
    match log.vehicle {
        VehicleType::Copter => match param("FRAME_CLASS") {
            Some(6 | 11 | 13) => heli(),
            _ => match crate::motor_diagram::frame_for(log) {
                Some(l) if !l.motors.is_empty() => {
                    multirotor(&l.motors.iter().map(|m| (m.roll, m.pitch)).collect::<Vec<_>>())
                }
                _ => quad_x(),
            },
        },
        VehicleType::Plane => plane(),
        VehicleType::Rover if param("FRAME_CLASS") == Some(2) => boat(),
        VehicleType::Rover => rover(),
        VehicleType::Sub => sub(),
        VehicleType::Blimp => blimp(),
        VehicleType::Tracker | VehicleType::Unknown => dart(),
    }
}

/// Draw `pieces` at `p`, `size` points from the center to the tip, heading `yaw`
/// (radians, clockwise from screen up).
pub fn draw(painter: &Painter, pieces: &[Piece], p: Pos2, yaw: f32, size: f32, fill: Color32, outline: Color32) {
    let (s, c) = yaw.sin_cos();
    let fwd = vec2(s, -c);
    let right = vec2(c, s);
    draw_mapped(painter, pieces, |q| Some(p + (right * q.x + fwd * q.y) * size), fill, outline);
}

/// Draw `pieces` with each local point placed on the screen by `at` (`None`: not drawable,
/// such as behind a 3D camera; a piece with such a point is left out). The 3D view places
/// them in the vehicle's attitude; a flat convex piece stays convex in any view of it.
pub fn draw_mapped(
    painter: &Painter,
    pieces: &[Piece],
    at: impl Fn(Vec2) -> Option<Pos2>,
    fill: Color32,
    outline: Color32,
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
    // The outline: every body piece in the outline color, grown by a stroke; then the
    // fills over it, so overlapping pieces share one outline.
    for (accent, pts) in &shapes {
        if !accent {
            painter.add(Shape::convex_polygon(pts.clone(), outline, Stroke::new(3.0, outline)));
        }
    }
    for (accent, pts) in shapes {
        painter.add(Shape::convex_polygon(pts, if accent { outline } else { fill }, Stroke::NONE));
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
