//! The 3D view's vehicle model. Bodies come from OBJ files (`assets/models`, made by
//! `scripts/models/make_models.py` or drawn in any modeling tool; see the README there);
//! a multirotor's arms, motors and props are built here from its frame's motor layout, as
//! are a quadplane's lift motors on booms. Props spin by their motor's output at the
//! cursor, nav lights glow, and a soft shadow sits on the ground under the vehicle.
//!
//! Model space: x right, y forward, z up, about -1..1 along the longest horizontal axis.
//! Drawn on the GPU when there is one (`terrain::gpu`), otherwise as sorted triangles on
//! egui's painter ([`paint`]).

mod obj;

use crate::vehicle_icon::{kind, Kind};
use egui::{Color32, Painter, Pos2};
use logcore::Log;

pub type P3 = [f32; 3];

/// One corner of a triangle: position, unit normal (zero: unlit, as for a light or a prop
/// disc), the direction an outline grows outward (zero: no outline), color and alpha.
/// In the solid model the alpha is how glossy the surface is; elsewhere it is opacity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vert {
    pub p: P3,
    pub n: P3,
    pub o: P3,
    pub c: [u8; 4],
}

pub type Tri = [Vert; 3];

/// Where a prop's speed comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spin {
    /// An output channel (1..=32) and its PWM range.
    Output { ch: u8, min: f64, max: f64 },
    /// No output known: drawn turning, in a neutral color.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    pub center: P3,
    /// Unit vector along the shaft.
    pub axis: P3,
    pub radius: f32,
    pub spin: Spin,
    /// The blades' angle when stopped (radians), so stopped props don't all line up.
    pub phase: f32,
}

/// A jet's nozzle: it glows, and a plume grows behind it, with the throttle.
#[derive(Clone, Debug, PartialEq)]
pub struct Exhaust {
    pub center: P3,
    /// Unit vector out of the nozzle (aft).
    pub axis: P3,
    /// Half the nozzle's width (level) and height.
    pub half: [f32; 2],
    pub spin: Spin,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub p: P3,
    pub color: [u8; 3],
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    /// The solid parts, lights' bulbs included.
    pub tris: Vec<Tri>,
    pub props: Vec<Prop>,
    pub exhausts: Vec<Exhaust>,
    pub lights: Vec<Light>,
    /// Half the footprint: across (x) and along (y), props included.
    pub half: [f32; 2],
    /// Meters per model unit: about the vehicle's real size, so it sits on the terrain to
    /// scale (the 3D view keeps it a few dozen pixels across at the least).
    pub meters: f32,
}

// ---------------------------------------------------------------------------------------
// Vector helpers.

fn add(a: P3, b: P3) -> P3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: P3, k: f32) -> P3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: P3, b: P3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
use obj::normalized as unit;

/// Two unit vectors square to `axis` and to each other.
fn basis(axis: P3) -> (P3, P3) {
    let helper = if axis[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let u = unit(cross(axis, helper));
    (u, cross(axis, u))
}

/// Two unit vectors square to `axis`: the first level (no z), the second up as far as it goes.
fn level_basis(axis: P3) -> (P3, P3) {
    let u = unit(cross(axis, [0.0, 0.0, 1.0]));
    let u = if dot(u, u) < 0.5 { [1.0, 0.0, 0.0] } else { u };
    let w = cross(u, axis);
    (u, if w[2] < 0.0 { mul(w, -1.0) } else { w })
}

// ---------------------------------------------------------------------------------------
// Materials.

/// Gray parts' colors, and the glossiness of each material (0..255).
const TRIM: [u8; 3] = [48, 50, 55];
const ACCENT: [u8; 3] = [222, 224, 228];
const METAL: [u8; 3] = [150, 154, 162];
const GLASS: [u8; 3] = [38, 56, 76];

/// A material's color and glossiness, `None` for markers (mounts) and lights.
fn material(name: &str, body: [u8; 3]) -> Option<[u8; 4]> {
    let dark = body.map(|c| (c as f32 * 0.68) as u8);
    let [r, g, b, gloss] = match name {
        "body" => [body[0], body[1], body[2], 110],
        "body_dark" => [dark[0], dark[1], dark[2], 90],
        "trim" => [TRIM[0], TRIM[1], TRIM[2], 50],
        "accent" => [ACCENT[0], ACCENT[1], ACCENT[2], 120],
        "metal" => [METAL[0], METAL[1], METAL[2], 200],
        "glass" => [GLASS[0], GLASS[1], GLASS[2], 255],
        "marker" | "light" => return None,
        // An unknown material: like trim, so a model from elsewhere still shows.
        _ => [TRIM[0], TRIM[1], TRIM[2], 50],
    };
    Some([r, g, b, gloss])
}

/// A nav light's color by its object's name: `navlight_red`, `navlight_green`, else white.
fn light_color(name: &str) -> [u8; 3] {
    if name.contains("red") {
        NAV_RED
    } else if name.contains("green") {
        NAV_GREEN
    } else {
        NAV_WHITE
    }
}

const NAV_RED: [u8; 3] = [255, 50, 40];
const NAV_GREEN: [u8; 3] = [40, 255, 90];
const NAV_WHITE: [u8; 3] = [255, 255, 245];

// ---------------------------------------------------------------------------------------
// Building.

/// Triangles with normals, of one color, gathered before outline directions are worked out.
struct Piece {
    tris: Vec<[(P3, P3); 3]>,
    color: [u8; 4],
    emissive: bool,
}

#[derive(Default)]
struct Builder {
    pieces: Vec<Piece>,
    props: Vec<Prop>,
    exhausts: Vec<Exhaust>,
    lights: Vec<Light>,
}

impl Builder {
    fn piece(&mut self, tris: Vec<[(P3, P3); 3]>, color: [u8; 4]) {
        self.pieces.push(Piece { tris, color, emissive: false });
    }

    fn light(&mut self, p: P3, color: [u8; 3], r: f32) {
        let mut tris = Vec::new();
        sphere(&mut tris, p, r, 8, 4);
        self.pieces.push(Piece { tris, color: [color[0], color[1], color[2], 0], emissive: true });
        self.lights.push(Light { p, color });
    }

    /// Outline directions: each corner's normal averaged over the piece's corners at the same
    /// place, so the outline closes over hard edges.
    fn finish(self) -> Model {
        let mut tris = Vec::new();
        for pc in self.pieces {
            let key = |p: P3| p.map(|c| (c * 4096.0).round() as i32);
            let mut sums: std::collections::HashMap<[i32; 3], P3> = std::collections::HashMap::new();
            if !pc.emissive {
                for t in &pc.tris {
                    for &(p, n) in t {
                        let e = sums.entry(key(p)).or_insert([0.0; 3]);
                        *e = add(*e, n);
                    }
                }
            }
            for t in &pc.tris {
                tris.push(t.map(|(p, n)| Vert {
                    p,
                    n: if pc.emissive { [0.0; 3] } else { n },
                    o: sums.get(&key(p)).map_or([0.0; 3], |&s| unit(s)),
                    c: pc.color,
                }));
            }
        }
        let mut half = [0.0f32; 2];
        for t in &tris {
            for v in t {
                half[0] = half[0].max(v.p[0].abs());
                half[1] = half[1].max(v.p[1].abs());
            }
        }
        for p in &self.props {
            let (u, w) = basis(p.axis);
            for k in 0..8 {
                let a = k as f32 / 8.0 * std::f32::consts::TAU;
                let q = add(p.center, add(mul(u, p.radius * a.cos()), mul(w, p.radius * a.sin())));
                half[0] = half[0].max(q[0].abs());
                half[1] = half[1].max(q[1].abs());
            }
        }
        Model { tris, props: self.props, exhausts: self.exhausts, lights: self.lights, half, meters: 1.0 }
    }
}

/// Join rings (closed loops of equal length) into a tube, with flat caps at the ends.
/// Side normals point from each ring's center, so tubes and discs shade smoothly.
fn loft(out: &mut Vec<[(P3, P3); 3]>, rings: &[Vec<P3>], caps: bool) {
    let center = |r: &Vec<P3>| mul(r.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / r.len() as f32);
    let centers: Vec<P3> = rings.iter().map(center).collect();
    let m = rings[0].len();
    for i in 0..rings.len() - 1 {
        let mid = mul(add(centers[i], centers[i + 1]), 0.5);
        for j in 0..m {
            let k = (j + 1) % m;
            let c = [(rings[i][j], i), (rings[i][k], i), (rings[i + 1][k], i + 1), (rings[i + 1][j], i + 1)];
            let corner = |(p, r): (P3, usize)| (p, unit(sub(p, centers[r])));
            let quad = c.map(corner);
            let n = cross(sub(quad[1].0, quad[0].0), sub(quad[2].0, quad[0].0));
            let quad = if dot(n, sub(quad[0].0, mid)) < 0.0 { [quad[3], quad[2], quad[1], quad[0]] } else { quad };
            out.push([quad[0], quad[1], quad[2]]);
            out.push([quad[0], quad[2], quad[3]]);
        }
    }
    if caps {
        let whole = mul(centers.iter().fold([0.0; 3], |a, &p| add(a, p)), 1.0 / centers.len() as f32);
        for i in [0, rings.len() - 1] {
            let out_dir = unit(sub(centers[i], whole));
            for j in 0..m {
                let (a, b) = (rings[i][j], rings[i][(j + 1) % m]);
                let n = cross(sub(a, centers[i]), sub(b, centers[i]));
                let (a, b) = if dot(n, out_dir) < 0.0 { (b, a) } else { (a, b) };
                out.push([(centers[i], out_dir), (a, out_dir), (b, out_dir)]);
            }
        }
    }
}

/// A ring around `axis` through `c`: radii `ru` and `rw`, rounder toward a box as `p` grows.
fn ring(c: P3, axis: P3, ru: f32, rw: f32, n: usize, p: f32) -> Vec<P3> {
    let (u, w) = basis(axis);
    (0..n)
        .map(|k| {
            let a = k as f32 / n as f32 * std::f32::consts::TAU;
            let (s, co) = a.sin_cos();
            let e = 2.0 / p;
            let cu = co.abs().powf(e).copysign(co);
            let sw = s.abs().powf(e).copysign(s);
            add(c, add(mul(u, ru * cu), mul(w, rw * sw)))
        })
        .collect()
}

fn cylinder(out: &mut Vec<[(P3, P3); 3]>, a: P3, b: P3, r: f32, n: usize) {
    let axis = unit(sub(b, a));
    loft(out, &[ring(a, axis, r, r, n, 2.0), ring(b, axis, r, r, n, 2.0)], true);
}

fn sphere(out: &mut Vec<[(P3, P3); 3]>, c: P3, r: f32, n: usize, stacks: usize) {
    let rings: Vec<Vec<P3>> = (0..=stacks)
        .map(|k| {
            let t = (k as f32 / stacks as f32 * 2.0 - 1.0) * std::f32::consts::FRAC_PI_2;
            ring(add(c, [0.0, 0.0, r * t.sin()]), [0.0, 0.0, 1.0], r * t.cos(), r * t.cos(), n, 2.0)
        })
        .collect();
    // Normals from the center: smooth over the whole ball.
    let mut tris = Vec::new();
    loft(&mut tris, &rings, false);
    out.extend(tris.into_iter().map(|t| t.map(|(p, _)| (p, unit(sub(p, c))))));
}

/// An output channel by `SERVOn_FUNCTION`, with its PWM range.
fn output_for(log: &Log, function: i32) -> Option<Spin> {
    (1..=32u8).find_map(|ch| {
        let f = log.params.get(&format!("SERVO{ch}_FUNCTION"))?;
        (f.value.round() as i32 == function).then(|| Spin::Output {
            ch,
            min: log.params.get(&format!("SERVO{ch}_MIN")).map_or(1000.0, |p| p.value),
            max: log.params.get(&format!("SERVO{ch}_MAX")).map_or(2000.0, |p| p.value),
        })
    })
}

/// `SERVOn_FUNCTION` numbers.
const THROTTLE: i32 = 70;
const THROTTLE_LEFT: i32 = 73;
const HELI_RSC: i32 = 31;
const HELI_TAIL_RSC: i32 = 32;

fn obj_source(k: Kind) -> &'static str {
    match k {
        Kind::Dart => include_str!("../assets/models/dart.obj"),
        Kind::Plane => include_str!("../assets/models/plane.obj"),
        Kind::Heli => include_str!("../assets/models/heli.obj"),
        Kind::Multirotor => include_str!("../assets/models/copter.obj"),
        Kind::Rover => include_str!("../assets/models/rover.obj"),
        Kind::Boat => include_str!("../assets/models/boat.obj"),
        Kind::Sub => include_str!("../assets/models/sub.obj"),
        Kind::Blimp => include_str!("../assets/models/blimp.obj"),
    }
}

/// Where a multirotor's motors sit (model units), and its props' largest radius: the map
/// icon draws its rotors the same way.
pub(crate) const ARM_REACH: f32 = 0.72;
pub(crate) const PROP_MAX: f32 = 0.28;

/// The model's top view, for the map icon: each part's connected pieces as convex outlines
/// (glass ones, a canopy or windows, as accents), and a helicopter's rotor as crossed
/// blades. Left out: lights, pieces too small to see at icon size, and pieces with little
/// top surface for their outline (skids, landing gear, upright fins), which would read as
/// solid blocks; glass only where nothing stands over it (a canopy, not windows under a
/// cabin's roof). A piece notched in the middle (the dart's tail) is outlined in halves,
/// left and right, which keeps the notch.
pub(crate) fn top_view(k: Kind) -> Vec<crate::vehicle_icon::Piece> {
    use crate::vehicle_icon::Piece;
    let mut out = Vec::new();
    // Outlines with their triangles, glass apart, to see what stands over a canopy.
    type Outlined = (Vec<[f32; 2]>, Vec<[(P3, P3); 3]>);
    let mut solids: Vec<Outlined> = Vec::new();
    let mut glasses: Vec<Outlined> = Vec::new();
    for p in obj::parse(obj_source(k)).expect("bundled vehicle models are valid OBJ") {
        match p.material.as_str() {
            "light" => continue,
            "marker" => {
                if p.name == "mount_rotor" {
                    let pts: Vec<P3> = p.tris.iter().flat_map(|t| t.iter().map(|c| c.0)).collect();
                    let c = mul(pts.iter().fold([0.0; 3], |a, &q| add(a, q)), 1.0 / pts.len().max(1) as f32);
                    let r = pts.iter().map(|q| (q[0] - c[0]).hypot(q[1] - c[1])).fold(0.0, f32::max);
                    let c = egui::vec2(c[0], c[1]);
                    // Inside the icon's unit circle, like the rest of it.
                    let half = r.min(0.95 - c.length()) * std::f32::consts::FRAC_1_SQRT_2;
                    for d in [egui::vec2(half, half), egui::vec2(half, -half)] {
                        out.push(crate::vehicle_icon::bar(c - d, c + d, 0.07));
                    }
                }
                continue;
            }
            _ => {}
        }
        let glass = p.material == "glass";
        for tris in connected(&p.tris).into_iter().flat_map(split_if_notched) {
            let pts: Vec<[f32; 2]> = tris.iter().flat_map(|t| t.iter().map(|c| [c.0[0], c.0[1]])).collect();
            let hull = convex_hull(pts);
            let span = |i: usize| {
                let (lo, hi) = hull.iter().fold((f32::MAX, f32::MIN), |(lo, hi), q| (lo.min(q[i]), hi.max(q[i])));
                hi - lo
            };
            if span(0).max(span(1)) < 0.1 {
                continue;
            }
            let top = top_area(&tris);
            if top < 0.5 * area(&hull) {
                continue;
            }
            if glass { &mut glasses } else { &mut solids }.push((hull, tris));
        }
    }
    let to_vec = |h: &[[f32; 2]]| h.iter().map(|q| egui::vec2(q[0], q[1])).collect::<Vec<_>>();
    for (h, _) in &solids {
        out.push(Piece::Poly(to_vec(h)));
    }
    for (h, tris) in &glasses {
        let mid = h.iter().fold([0.0, 0.0], |a, q| [a[0] + q[0], a[1] + q[1]]).map(|v| v / h.len() as f32);
        let glass_z = height_at(tris, mid).unwrap_or(f32::MIN);
        let covered = solids.iter().any(|(_, t)| height_at(t, mid).is_some_and(|z| z > glass_z + 0.01));
        if !covered {
            out.push(Piece::Accent(to_vec(h)));
        }
    }
    out
}

/// The highest of `tris` straight above or below `q` (x, y), if any is.
fn height_at(tris: &[[(P3, P3); 3]], q: [f32; 2]) -> Option<f32> {
    tris.iter()
        .filter_map(|t| {
            let (a, b, c) = (t[0].0, t[1].0, t[2].0);
            let d = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if d.abs() < 1e-9 {
                return None;
            }
            // Barycentric weights of q.
            let u = ((b[0] - q[0]) * (c[1] - q[1]) - (b[1] - q[1]) * (c[0] - q[0])) / d;
            let v = ((c[0] - q[0]) * (a[1] - q[1]) - (c[1] - q[1]) * (a[0] - q[0])) / d;
            let w = 1.0 - u - v;
            (u >= 0.0 && v >= 0.0 && w >= 0.0).then(|| u * a[2] + v * b[2] + w * c[2])
        })
        .reduce(f32::max)
}

/// The area of the triangles facing up, seen from above.
fn top_area(tris: &[[(P3, P3); 3]]) -> f32 {
    tris.iter()
        .map(|t| {
            let (a, b, c) = (t[0].0, t[1].0, t[2].0);
            ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).max(0.0) / 2.0
        })
        .sum()
}

/// A piece across the middle whose outline it fills well short of (a notch, as at the
/// dart's tail), as its left and right halves; any other as it is.
fn split_if_notched(tris: Vec<[(P3, P3); 3]>) -> Vec<Vec<[(P3, P3); 3]>> {
    let pts: Vec<[f32; 2]> = tris.iter().flat_map(|t| t.iter().map(|c| [c.0[0], c.0[1]])).collect();
    let across = pts.iter().any(|q| q[0] < -0.02) && pts.iter().any(|q| q[0] > 0.02);
    if !across || top_area(&tris) >= 0.85 * area(&convex_hull(pts)) {
        return vec![tris];
    }
    let (left, right): (Vec<_>, Vec<_>) = tris.into_iter().partition(|t| t[0].0[0] + t[1].0[0] + t[2].0[0] < 0.0);
    vec![left, right].into_iter().filter(|h| !h.is_empty()).collect()
}

/// Triangles grouped by shared corners: the separate pieces of one part (four tires).
fn connected(tris: &[[(P3, P3); 3]]) -> Vec<Vec<[(P3, P3); 3]>> {
    let key = |p: P3| p.map(|x| (x * 1e4).round() as i64);
    let mut root: Vec<usize> = (0..tris.len()).collect();
    fn find(root: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    let mut first: std::collections::HashMap<[i64; 3], usize> = std::collections::HashMap::new();
    for (i, t) in tris.iter().enumerate() {
        for c in t {
            let j = *first.entry(key(c.0)).or_insert(i);
            let (a, b) = (find(&mut root, i), find(&mut root, j));
            root[a] = b;
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<[(P3, P3); 3]>> = std::collections::BTreeMap::new();
    for (i, t) in tris.iter().enumerate() {
        let r = find(&mut root, i);
        groups.entry(r).or_default().push(*t);
    }
    groups.into_values().collect()
}

/// The convex hull, counterclockwise (Andrew's monotone chain).
fn convex_hull(mut pts: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5);
    if pts.len() < 3 {
        return pts;
    }
    let turn = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<[f32; 2]> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f32; 2]>> =
            if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in iter {
            while hull.len() >= start + 2 && turn(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 1e-7 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

fn area(poly: &[[f32; 2]]) -> f32 {
    (0..poly.len())
        .map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f32>()
        .abs()
        / 2.0
}

/// A mount from the OBJ: a flat circle that says where a prop or rotor goes.
struct Mount {
    name: String,
    center: P3,
    radius: f32,
    /// Square to the marker (either way).
    axis: P3,
    points: Vec<P3>,
}

/// The OBJ's body into `b`, lights included; its mounts returned.
fn add_obj(b: &mut Builder, src: &str, body: [u8; 3]) -> Vec<Mount> {
    let parts = obj::parse(src).expect("bundled vehicle models are valid OBJ");
    let mut mounts = Vec::new();
    for p in parts {
        let pts: Vec<P3> = p.tris.iter().flat_map(|t| t.iter().map(|c| c.0)).collect();
        let center = mul(pts.iter().fold([0.0; 3], |a, &q| add(a, q)), 1.0 / pts.len().max(1) as f32);
        match p.material.as_str() {
            "marker" => {
                let radius = pts.iter().map(|&q| dot(sub(q, center), sub(q, center)).sqrt()).fold(0.0, f32::max);
                let axis = p.tris.first().map_or([0.0, 1.0, 0.0], |t| unit(t[0].1));
                mounts.push(Mount { name: p.name, center, radius, axis, points: pts });
            }
            "light" => {
                let r = pts.iter().map(|&q| dot(sub(q, center), sub(q, center)).sqrt()).fold(0.0, f32::max);
                b.light(center, light_color(&p.name), r.max(0.01));
            }
            m => b.piece(p.tris, material(m, body).expect("not a marker or light")),
        }
    }
    mounts
}

/// The model for `log`'s vehicle, its body in `body` color.
pub fn build(log: &Log, body: [u8; 3]) -> Model {
    let k = kind(log);
    let mut b = Builder::default();
    let mounts = add_obj(&mut b, obj_source(k), body);
    let motors = crate::motor_diagram::motor_channel_map(log);
    let motor_spin = |n: u8| motors.get(&n).map_or(Spin::Unknown, |&(ch, min, max)| Spin::Output { ch, min, max });
    let throttle = || output_for(log, THROTTLE).or_else(|| output_for(log, THROTTLE_LEFT));
    for (i, m) in mounts.iter().enumerate() {
        if m.name.starts_with("mount_exhaust") {
            // Out of the model, whichever way the marker was wound.
            let axis = if dot(m.axis, m.center) < 0.0 { mul(m.axis, -1.0) } else { m.axis };
            let (u, w) = level_basis(axis);
            let half = [0, 1].map(|k| {
                let d = if k == 0 { u } else { w };
                m.points.iter().map(|&q| dot(sub(q, m.center), d).abs()).fold(0.0, f32::max)
            });
            b.exhausts.push(Exhaust { center: m.center, axis, half, spin: throttle().unwrap_or(Spin::Unknown) });
            continue;
        }
        let spin = match m.name.as_str() {
            "mount_rotor" => output_for(log, HELI_RSC),
            "mount_tail" => output_for(log, HELI_TAIL_RSC).or_else(|| output_for(log, HELI_RSC)),
            _ => throttle(),
        };
        b.props.push(Prop {
            center: m.center,
            axis: m.axis,
            radius: m.radius,
            spin: spin.unwrap_or(Spin::Unknown),
            phase: 0.4 + i as f32,
        });
    }
    let layout = crate::motor_diagram::frame_for(log);
    let mut layout_motors: Vec<(u8, f32, f32)> =
        layout.map(|l| l.motors.iter().map(|m| (m.number, -m.roll, m.pitch)).collect()).unwrap_or_default();
    match k {
        Kind::Multirotor => {
            if layout_motors.is_empty() {
                // ArduPilot's quad X.
                layout_motors = vec![(1, 0.5, 0.5), (2, -0.5, -0.5), (3, -0.5, 0.5), (4, 0.5, -0.5)];
            }
            multirotor_arms(&mut b, &layout_motors, body, &motor_spin);
        }
        Kind::Plane if !layout_motors.is_empty() => quadplane_booms(&mut b, &layout_motors, body, &motor_spin),
        _ => {}
    }
    let mut m = b.finish();
    m.meters = meters(k);
    m
}

/// Meters per model unit (half the vehicle's longest size), typical of each kind.
fn meters(k: Kind) -> f32 {
    match k {
        Kind::Multirotor | Kind::Rover | Kind::Dart => 0.5,
        Kind::Sub => 0.4,
        Kind::Heli | Kind::Boat => 1.0,
        Kind::Plane => 1.2,
        Kind::Blimp => 2.0,
    }
}

/// Motor positions (x right, y forward) scaled so the farthest sits at `reach`, motors at the
/// same place (coaxial pairs) grouped, first motor on top. Motors at the center (a
/// tricopter's yaw servo is listed there) are left out.
pub(crate) fn stations(motors: &[(u8, f32, f32)], reach: f32) -> Vec<([f32; 2], Vec<u8>)> {
    let ext = motors.iter().map(|&(_, x, y)| x.hypot(y)).fold(0.0f32, f32::max).max(1e-3);
    let mut out: Vec<([f32; 2], Vec<u8>)> = Vec::new();
    for &(n, x, y) in motors {
        if x.hypot(y) < ext * 0.05 {
            continue;
        }
        let q = [x / ext * reach, y / ext * reach];
        match out.iter_mut().find(|(p, _)| (p[0] - q[0]).hypot(p[1] - q[1]) < reach * 0.07) {
            Some((_, ns)) => ns.push(n),
            None => out.push((q, vec![n])),
        }
    }
    out
}

/// A prop radius that leaves room between neighbors.
pub(crate) fn prop_radius(st: &[([f32; 2], Vec<u8>)], max: f32) -> f32 {
    let mut gap = f32::MAX;
    for (i, (a, _)) in st.iter().enumerate() {
        for (b, _) in &st[i + 1..] {
            gap = gap.min((a[0] - b[0]).hypot(a[1] - b[1]));
        }
    }
    (gap * 0.46).clamp(0.10, max)
}

/// A motor on a mount at `at` (its top face), bell up (`up` 1) or down (-1), and its prop.
fn motor(b: &mut Builder, at: P3, up: f32, body: [u8; 3], spin: Spin, radius: f32, phase: f32) {
    let dark = material("body_dark", body).unwrap();
    let z = |dz: f32| add(at, [0.0, 0.0, dz * up]);
    let mut bell = Vec::new();
    cylinder(&mut bell, z(0.0), z(0.04), 0.036, 16);
    b.piece(bell, dark);
    let mut cap = Vec::new();
    cylinder(&mut cap, z(0.04), z(0.055), 0.011, 10);
    b.piece(cap, material("metal", body).unwrap());
    b.props.push(Prop { center: z(0.062), axis: [0.0, 0.0, 1.0], radius, spin, phase });
}

fn multirotor_arms(b: &mut Builder, motors: &[(u8, f32, f32)], body: [u8; 3], spin: &dyn Fn(u8) -> Spin) {
    let st = stations(motors, ARM_REACH);
    let r = prop_radius(&st, PROP_MAX);
    let trim = material("trim", body).unwrap();
    for (i, (q, ns)) in st.iter().enumerate() {
        let tip = [q[0], q[1], 0.0];
        let d = unit(tip);
        let mut arm = Vec::new();
        loft(&mut arm, &[ring(mul(d, 0.08), d, 0.017, 0.012, 12, 4.0), ring(tip, d, 0.015, 0.011, 12, 4.0)], true);
        cylinder(&mut arm, add(tip, [0.0, 0.0, -0.012]), add(tip, [0.0, 0.0, 0.012]), 0.045, 18);
        b.piece(arm, trim);
        let phase = i as f32 * 0.9;
        motor(b, add(tip, [0.0, 0.0, 0.012]), 1.0, body, spin(ns[0]), r, phase);
        if let Some(&n) = ns.get(1) {
            motor(b, add(tip, [0.0, 0.0, -0.012]), -1.0, body, spin(n), r, phase + 0.8);
        }
    }
}

/// A quadplane's lift motors: on booms fore and aft under the wing, or (a motor alone at its
/// x, such as a tri-quadplane's tail) on a strut to the fuselage.
fn quadplane_booms(b: &mut Builder, motors: &[(u8, f32, f32)], body: [u8; 3], spin: &dyn Fn(u8) -> Spin) {
    let st = stations(motors, 0.74);
    let r = prop_radius(&st, 0.26);
    let trim = material("trim", body).unwrap();
    let z0 = 0.035;
    let mut done = vec![false; st.len()];
    let mut booms = Vec::new();
    for i in 0..st.len() {
        if done[i] {
            continue;
        }
        let x = st[i].0[0];
        let same: Vec<usize> = (i..st.len()).filter(|&j| !done[j] && (st[j].0[0] - x).abs() < 0.08).collect();
        for &j in &same {
            done[j] = true;
        }
        let ys: Vec<f32> = same.iter().map(|&j| st[j].0[1]).collect();
        let (lo, hi) = ys.iter().fold((f32::MAX, f32::MIN), |(a, c), &y| (a.min(y), c.max(y)));
        if same.len() > 1 && x.abs() > 0.1 {
            loft(
                &mut booms,
                &[
                    ring([x, hi + 0.06, z0], [0.0, 1.0, 0.0], 0.022, 0.022, 14, 2.0),
                    ring([x, lo - 0.08, z0], [0.0, 1.0, 0.0], 0.018, 0.018, 14, 2.0),
                ],
                true,
            );
        } else {
            for &y in &ys {
                cylinder(&mut booms, [x, y, z0], [0.0, y, z0], 0.016, 10);
            }
        }
    }
    b.piece(booms, trim);
    for (i, (q, ns)) in st.iter().enumerate() {
        let at = [q[0], q[1], z0 + 0.02];
        motor(b, at, 1.0, body, spin(ns[0]), r, i as f32 * 0.9);
        if let Some(&n) = ns.get(1) {
            motor(b, [q[0], q[1], z0 - 0.02], -1.0, body, spin(n), r, i as f32 * 0.9 + 0.8);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Posing.

/// Model space into the scene: `origin` plus the model's x, y and z along `axes` (square to
/// each other, all as long as the model's scale).
#[derive(Clone, Copy, Debug)]
pub struct Xf {
    pub origin: P3,
    pub axes: [P3; 3],
}

impl Xf {
    pub fn point(&self, p: P3) -> P3 {
        add(self.origin, add(add(mul(self.axes[0], p[0]), mul(self.axes[1], p[1])), mul(self.axes[2], p[2])))
    }
    pub fn dir(&self, n: P3) -> P3 {
        unit(add(add(mul(self.axes[0], n[0]), mul(self.axes[1], n[1])), mul(self.axes[2], n[2])))
    }
}

/// The posed vehicle, in the scene.
#[derive(Debug, Default)]
pub struct Posed {
    pub solid: Vec<Tri>,
    /// Prop discs and the lights' glow, drawn blended over the solid.
    pub glow: Vec<Tri>,
}

fn unlit(p: P3, c: [u8; 4]) -> Vert {
    Vert { p, n: [0.0; 3], o: [0.0; 3], c }
}

/// A disc (or a ring, from `r0` out) around `c` in the plane of `u` and `w`: `color` at the inside, `outer` alpha at the edge.
fn disc(out: &mut Vec<Tri>, (c, u, w): (P3, P3, P3), (r0, r1): (f32, f32), color: [u8; 4], outer: u8, n: usize) {
    let at = |r: f32, k: usize| {
        let a = k as f32 / n as f32 * std::f32::consts::TAU;
        add(c, add(mul(u, r * a.cos()), mul(w, r * a.sin())))
    };
    let edge = [color[0], color[1], color[2], outer];
    for k in 0..n {
        let (a, b) = (at(r1, k), at(r1, k + 1));
        if r0 <= 0.0 {
            out.push([unlit(c, color), unlit(a, edge), unlit(b, edge)]);
        } else {
            let (ia, ib) = (at(r0, k), at(r0, k + 1));
            out.push([unlit(ia, color), unlit(a, edge), unlit(b, edge)]);
            out.push([unlit(ia, color), unlit(b, edge), unlit(ib, color)]);
        }
    }
}

/// Two blades, stopped, in the scene.
fn blades(out: &mut Vec<Tri>, xf: &Xf, p: &Prop) {
    let (u0, w0) = basis(p.axis);
    let (s, c) = p.phase.sin_cos();
    let u = add(mul(u0, c), mul(w0, s));
    let w = cross(p.axis, u);
    let color = [TRIM[0], TRIM[1], TRIM[2], 60];
    for side in [1.0f32, -1.0] {
        let along = mul(u, side);
        let q = |t: f32, half_w: f32| add(p.center, add(mul(along, p.radius * t), mul(w, p.radius * half_w)));
        let quad = [q(0.08, 0.07), q(1.0, 0.035), q(1.0, -0.035), q(0.08, -0.07)];
        for n in [p.axis, mul(p.axis, -1.0)] {
            let v = |k: usize| Vert { p: xf.point(quad[k]), n: xf.dir(n), o: [0.0; 3], c: color };
            out.push([v(0), v(1), v(2)]);
            out.push([v(0), v(2), v(3)]);
        }
    }
}

/// The vehicle in the scene through `xf`. `output` gives a prop's output (0..1) at the cursor,
/// `None` where it isn't logged; the lights' glow faces the camera (`cam_right`, `cam_up`)
/// and is `glow_r` across, in scene units.
pub fn pose(
    m: &Model,
    xf: &Xf,
    output: &dyn Fn(&Spin) -> Option<f32>,
    cam_right: P3,
    cam_up: P3,
    glow_r: f32,
    dark: bool,
) -> Posed {
    let mut solid: Vec<Tri> =
        m.tris.iter().map(|t| t.map(|v| Vert { p: xf.point(v.p), n: xf.dir(v.n), o: xf.dir(v.o), c: v.c })).collect();
    let mut glow = Vec::new();
    for p in &m.props {
        // Not logged (or no output known): turning, in a neutral color.
        let out = match p.spin {
            Spin::Unknown => None,
            s => output(&s),
        };
        if out.is_some_and(|o| o < 0.02) {
            blades(&mut solid, xf, p);
            continue;
        }
        let (u, w) = basis(p.axis);
        let (c, u, w) = (xf.point(p.center), xf.dir(u), xf.dir(w));
        let s = dot(xf.axes[0], xf.axes[0]).sqrt();
        let r = p.radius * s;
        let (rgb, a) = match out {
            Some(o) => {
                let col = crate::motor_diagram::load_color(o as f64 * 100.0, dark);
                ([col.r(), col.g(), col.b()], 0.45 + 0.35 * o)
            }
            None => ([160, 165, 172], 0.45),
        };
        let a = (a * 255.0) as u8;
        disc(&mut glow, (c, u, w), (0.0, r * 0.88), [rgb[0], rgb[1], rgb[2], (a as u32 * 3 / 5) as u8], a, 28);
        disc(&mut glow, (c, u, w), (r * 0.88, r), [rgb[0], rgb[1], rgb[2], a.saturating_add(40)], a / 3, 28);
    }
    for e in &m.exhausts {
        exhaust(&mut glow, xf, e, output(&e.spin));
    }
    for l in &m.lights {
        let c = l.color;
        disc(&mut glow, (xf.point(l.p), cam_right, cam_up), (0.0, glow_r), [c[0], c[1], c[2], 170], 0, 16);
    }
    Posed { solid, glow }
}

/// The exhaust's color at throttle `o` (0..1): dull red-orange, orange, then blue-white.
fn exhaust_color(o: f32) -> [u8; 3] {
    let stops = [(0.0, [200.0, 60.0, 20.0]), (0.5, [255.0, 160.0, 50.0]), (1.0, [185.0, 210.0, 255.0])];
    let o = o.clamp(0.0, 1.0);
    let k = if o < 0.5 { 0 } else { 1 };
    let (a, b) = (stops[k], stops[k + 1]);
    let t = (o - a.0) / (b.0 - a.0);
    [0, 1, 2].map(|i| (a.1[i] + (b.1[i] - a.1[i]) * t) as u8)
}

/// A nozzle's glow and plume: `out` its throttle (`None`: not logged, drawn at half).
fn exhaust(out: &mut Vec<Tri>, xf: &Xf, e: &Exhaust, o: Option<f32>) {
    let o = o.unwrap_or(0.5);
    if o < 0.02 {
        return;
    }
    let (u, w) = level_basis(e.axis);
    let at = |along: f32, across: f32, up: f32| {
        xf.point(add(e.center, add(mul(e.axis, along), add(mul(u, across), mul(w, up)))))
    };
    let [hw, hh] = e.half;
    let c = exhaust_color(o);
    let hot = exhaust_color((o + 0.35).min(1.0));
    let rgba = |c: [u8; 3], a: f32| [c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8];
    // The nozzle itself, just behind its face.
    let face = [at(0.002, -hw, -hh), at(0.002, hw, -hh), at(0.002, hw, hh), at(0.002, -hw, hh)];
    let fc = rgba(hot, 0.55 + 0.45 * o);
    out.push([unlit(face[0], fc), unlit(face[1], fc), unlit(face[2], fc)]);
    out.push([unlit(face[0], fc), unlit(face[2], fc), unlit(face[3], fc)]);
    // The plume: a level sheet and an upright one, fading out behind.
    let len = 0.08 + 0.40 * o;
    let a0 = 0.35 + 0.45 * o;
    let mut sheet = |p: [P3; 4], c0: [u8; 4], c1: [u8; 4]| {
        out.push([unlit(p[0], c0), unlit(p[1], c0), unlit(p[2], c1)]);
        out.push([unlit(p[0], c0), unlit(p[2], c1), unlit(p[3], c1)]);
    };
    sheet(
        [at(0.0, -hw, 0.0), at(0.0, hw, 0.0), at(len, hw * 0.45, 0.0), at(len, -hw * 0.45, 0.0)],
        rgba(c, a0),
        rgba(c, 0.0),
    );
    sheet(
        [at(0.0, 0.0, -hh * 1.6), at(0.0, 0.0, hh * 1.6), at(len, 0.0, hh * 0.5), at(len, 0.0, -hh * 0.5)],
        rgba(c, a0 * 0.8),
        rgba(c, 0.0),
    );
    // A hotter core.
    let core = len * 0.55;
    sheet(
        [at(0.0, -hw * 0.6, 0.0), at(0.0, hw * 0.6, 0.0), at(core, hw * 0.15, 0.0), at(core, -hw * 0.15, 0.0)],
        rgba(hot, 0.9 * a0),
        rgba(hot, 0.0),
    );
}

/// A soft shadow on the ground: an ellipse at `center` in the plane square to `normal`, its
/// long axis along `along`, `half` its half sizes (across, along), `alpha` at its middle.
pub fn shadow(center: P3, normal: P3, along: P3, half: [f32; 2], alpha: f32) -> Vec<Tri> {
    let n = unit(normal);
    let a = unit(sub(along, mul(n, dot(along, n))));
    let a = if dot(a, a) < 0.5 { basis(n).0 } else { a };
    let x = cross(a, n);
    let ell = |r: f32, k: usize| {
        let t = k as f32 / 32.0 * std::f32::consts::TAU;
        add(center, add(mul(x, half[0] * r * t.cos()), mul(a, half[1] * r * t.sin())))
    };
    let al = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
    let mid = (al as f32 * 0.8) as u8;
    let mut out = Vec::new();
    for k in 0..32 {
        out.push([
            unlit(center, [0, 0, 0, al]),
            unlit(ell(0.6, k), [0, 0, 0, mid]),
            unlit(ell(0.6, k + 1), [0, 0, 0, mid]),
        ]);
        let (p, q) = (ell(0.6, k), ell(0.6, k + 1));
        let (pp, qq) = (ell(1.0, k), ell(1.0, k + 1));
        out.push([unlit(p, [0, 0, 0, mid]), unlit(pp, [0, 0, 0, 0]), unlit(qq, [0, 0, 0, 0])]);
        out.push([unlit(p, [0, 0, 0, mid]), unlit(qq, [0, 0, 0, 0]), unlit(q, [0, 0, 0, mid])]);
    }
    out
}

// ---------------------------------------------------------------------------------------
// Shading and drawing without the GPU (the shader in `terrain::gpu` does the same).

/// A lit corner's color: `view` from the corner toward the eye, `sun` toward the sun (units).
pub fn shade(v: &Vert, view: P3, sun: P3) -> [f32; 3] {
    let base = v.c.map(|c| c as f32 / 255.0);
    if dot(v.n, v.n) < 0.25 {
        return [base[0], base[1], base[2]];
    }
    let n = if dot(v.n, view) < 0.0 { mul(v.n, -1.0) } else { v.n };
    let diff = dot(n, sun).max(0.0);
    let hemi = 0.5 + 0.5 * n[2];
    let h = unit(add(sun, view));
    let spec = dot(n, h).max(0.0).powf(28.0) * base[3] * 0.55;
    let rim = (1.0 - dot(n, view).max(0.0)).powi(3) * 0.15;
    let k = 0.30 + 0.22 * hemi + 0.58 * diff;
    [0, 1, 2].map(|i| (base[i] * k + spec + rim).min(1.0))
}

/// Draw without the GPU: `under` first (the shadow), then the solid and glow by depth, far
/// first. `place` gives a scene point's screen position and depth (`None`: behind the
/// camera); `eye` is the camera's place and `sun` the direction toward the sun.
pub fn paint(
    painter: &Painter,
    under: &[Tri],
    posed: &Posed,
    place: impl Fn(P3) -> Option<(Pos2, f32)>,
    eye: P3,
    sun: P3,
) {
    let sun = unit(sun);
    let mut mesh = egui::Mesh::default();
    let mut push = |pts: [(Pos2, f32); 3], cols: [Color32; 3]| {
        let i = mesh.vertices.len() as u32;
        for k in 0..3 {
            mesh.colored_vertex(pts[k].0, cols[k]);
        }
        mesh.add_triangle(i, i + 1, i + 2);
    };
    let straight = |v: &Vert| Color32::from_rgba_unmultiplied(v.c[0], v.c[1], v.c[2], v.c[3]);
    for t in under {
        if let (Some(a), Some(b), Some(c)) = (place(t[0].p), place(t[1].p), place(t[2].p)) {
            push([a, b, c], t.each_ref().map(straight));
        }
    }
    // Depth, corners on the screen with their depths, colors.
    type Sorted = (f32, [(Pos2, f32); 3], [Color32; 3]);
    let mut tris: Vec<Sorted> = Vec::new();
    for t in &posed.solid {
        let (Some(a), Some(b), Some(c)) = (place(t[0].p), place(t[1].p), place(t[2].p)) else { continue };
        // Faces turned away are hidden behind the near ones: skipped (bulbs and blades have
        // both sides, or none).
        let fnorm = cross(sub(t[1].p, t[0].p), sub(t[2].p, t[0].p));
        if dot(t[0].n, t[0].n) > 0.25 && dot(fnorm, sub(eye, t[0].p)) < 0.0 {
            continue;
        }
        let cols = t.each_ref().map(|v| {
            let s = shade(v, unit(sub(eye, v.p)), sun).map(|x| (x * 255.0) as u8);
            Color32::from_rgb(s[0], s[1], s[2])
        });
        tris.push(((a.1 + b.1 + c.1) / 3.0, [a, b, c], cols));
    }
    for t in &posed.glow {
        let (Some(a), Some(b), Some(c)) = (place(t[0].p), place(t[1].p), place(t[2].p)) else { continue };
        tris.push(((a.1 + b.1 + c.1) / 3.0, [a, b, c], t.each_ref().map(straight)));
    }
    tris.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, pts, cols) in tris {
        push(pts, cols);
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{LogFormat, Param, VehicleType};

    fn log_of(v: VehicleType, params: &[(&str, f64)]) -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.vehicle = v;
        for &(n, x) in params {
            log.params.insert(n.into(), Param { name: n.into(), value: x, default: None, history: vec![] });
        }
        log
    }

    #[test]
    fn every_bundled_model_reads_and_fits() {
        for k in
            [Kind::Dart, Kind::Plane, Kind::Heli, Kind::Multirotor, Kind::Rover, Kind::Boat, Kind::Sub, Kind::Blimp]
        {
            let mut b = Builder::default();
            let mounts = add_obj(&mut b, obj_source(k), [255, 220, 0]);
            let m = b.finish();
            assert!(m.tris.len() >= 6, "{k:?}");
            assert!(m.half[0] <= 1.1 && m.half[1] <= 1.1, "{k:?} is {:?}", m.half);
            for t in &m.tris {
                for v in t {
                    assert!(v.p.iter().chain(&v.n).all(|x| x.is_finite()), "{k:?}");
                }
            }
            match k {
                Kind::Plane => {
                    assert_eq!(mounts.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["mount_exhaust"])
                }
                Kind::Heli => assert_eq!(mounts.len(), 2),
                _ => assert!(mounts.is_empty(), "{k:?}"),
            }
        }
    }

    /// Faces wind counterclockwise seen from outside: the outward side of each triangle (by
    /// its winding) agrees with its normals, which the painter's culling relies on.
    #[test]
    fn faces_wind_outward() {
        for v in [VehicleType::Plane, VehicleType::Copter, VehicleType::Rover, VehicleType::Sub, VehicleType::Blimp] {
            let m = build(&log_of(v, &[]), [255, 220, 0]);
            let (mut agree, mut all) = (0, 0);
            for t in &m.tris {
                if dot(t[0].n, t[0].n) < 0.25 {
                    continue;
                }
                let f = cross(sub(t[1].p, t[0].p), sub(t[2].p, t[0].p));
                if dot(f, f) < 1e-12 {
                    continue;
                }
                all += 1;
                if dot(f, add(add(t[0].n, t[1].n), t[2].n)) > 0.0 {
                    agree += 1;
                }
            }
            assert!(agree as f32 > all as f32 * 0.98, "{v:?}: {agree} of {all}");
        }
    }

    #[test]
    fn multirotor_props_follow_the_frame() {
        // Hexa X: six props, each on its motor's output.
        let mut p: Vec<(String, f64)> = vec![("FRAME_CLASS".into(), 2.0), ("FRAME_TYPE".into(), 1.0)];
        for ch in 1..=6 {
            p.push((format!("SERVO{ch}_FUNCTION"), 32.0 + ch as f64));
        }
        let refs: Vec<(&str, f64)> = p.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        let m = build(&log_of(VehicleType::Copter, &refs), [255, 220, 0]);
        assert_eq!(m.props.len(), 6);
        assert!(m.props.iter().all(|p| matches!(p.spin, Spin::Output { .. })));
        // Port light red, starboard green, on the body where props don't cover them.
        assert!(m.lights.iter().all(|l| (l.p[0] < -0.01) == (l.color == NAV_RED)));
        assert!(m.lights.iter().all(|l| l.p[0].hypot(l.p[1]) < 0.3), "{:?}", m.lights);
        // Octa quad: coaxial pairs, one above the other.
        let m = build(&log_of(VehicleType::Copter, &[("FRAME_CLASS", 4.0), ("FRAME_TYPE", 1.0)]), [255, 220, 0]);
        assert_eq!(m.props.len(), 8);
        assert_eq!(m.props.iter().filter(|p| p.center[2] < 0.0).count(), 4);
        assert!(m.props.iter().all(|p| p.spin == Spin::Unknown));
        // No frame: a quad X.
        assert_eq!(build(&log_of(VehicleType::Copter, &[]), [0; 3]).props.len(), 4);
    }

    /// Every frame in ArduPilot's motor layout table builds a sound model: one prop per
    /// motor, each on its motor's output, coaxial pairs one above the other, props clear of
    /// each other, all inside the footprint.
    #[test]
    fn every_copter_frame_builds() {
        for l in crate::motor_diagram::layouts() {
            let name = format!("{} {} ({}/{})", l.class_name, l.type_name, l.class, l.frame_type);
            let mut params: Vec<(String, f64)> =
                vec![("FRAME_CLASS".into(), l.class as f64), ("FRAME_TYPE".into(), l.frame_type as f64)];
            for (ch, m) in l.motors.iter().enumerate() {
                let f = if m.number <= 8 { 32 + m.number as i32 } else { 73 + m.number as i32 };
                params.push((format!("SERVO{}_FUNCTION", ch + 1), f as f64));
            }
            let refs: Vec<(&str, f64)> = params.iter().map(|(n, v)| (n.as_str(), *v)).collect();
            let log = log_of(VehicleType::Copter, &refs);
            assert_eq!(crate::motor_diagram::frame_for(&log).map(|f| f.motors.len()), Some(l.motors.len()), "{name}");
            let m = build(&log, [255, 220, 0]);
            // Motors at the center (a tricopter's yaw servo) get no prop.
            let off_center = l.motors.iter().filter(|mm| mm.roll.hypot(mm.pitch) > 0.05).count();
            assert_eq!(m.props.len(), off_center, "{name}");
            assert!(m.props.iter().all(|p| matches!(p.spin, Spin::Output { .. })), "{name}");
            let chans: std::collections::HashSet<u8> = m
                .props
                .iter()
                .filter_map(|p| if let Spin::Output { ch, .. } = p.spin { Some(ch) } else { None })
                .collect();
            assert_eq!(chans.len(), m.props.len(), "{name}: two props on one output");
            for (i, a) in m.props.iter().enumerate() {
                for b in &m.props[i + 1..] {
                    let d = (a.center[0] - b.center[0]).hypot(a.center[1] - b.center[1]);
                    if d < 0.01 {
                        assert!((a.center[2] - b.center[2]).abs() > 0.1, "{name}: coaxial props at one height");
                    } else if (a.center[2] - b.center[2]).abs() < 0.01 {
                        assert!(d >= (a.radius + b.radius) * 0.9, "{name}: props overlap ({d:.2} apart)");
                    }
                }
            }
            assert!(m.half[0] <= 1.05 && m.half[1] <= 1.05, "{name}: footprint {:?}", m.half);
            assert!(
                m.tris.iter().flatten().all(|v| v.p.iter().chain(&v.n).chain(&v.o).all(|x| x.is_finite())),
                "{name}"
            );
            assert!(!m.lights.is_empty(), "{name}");
        }
    }

    #[test]
    fn plane_prop_and_quadplane_lift_motors() {
        // The jet's exhaust: aft, level, on the throttle.
        let m = build(&log_of(VehicleType::Plane, &[("SERVO3_FUNCTION", 70.0)]), [255, 220, 0]);
        assert!(m.props.is_empty());
        assert_eq!(m.exhausts.len(), 1);
        let e = &m.exhausts[0];
        assert_eq!(e.spin, Spin::Output { ch: 3, min: 1000.0, max: 2000.0 });
        assert!(e.axis[1] < -0.99, "{:?}", e.axis);
        assert!(e.half[0] > e.half[1] * 3.0, "{:?}", e.half);
        let xf = Xf { origin: [0.0; 3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
        let glow = |o: f32| pose(&m, &xf, &|_| Some(o), [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.05, true).glow.len();
        assert_eq!(glow(0.0), m.lights.len() * 16);
        assert_eq!(glow(0.8), m.lights.len() * 16 + 8);
        let q = [("Q_ENABLE", 1.0), ("Q_FRAME_CLASS", 1.0), ("Q_FRAME_TYPE", 1.0)];
        let m = build(&log_of(VehicleType::Plane, &q), [255, 220, 0]);
        assert_eq!(m.props.len(), 4);
        assert!(m.props.iter().all(|p| p.axis[2] > 0.99));
    }

    #[test]
    fn heli_rotors_take_the_rsc_output() {
        let m = build(&log_of(VehicleType::Copter, &[("FRAME_CLASS", 6.0), ("SERVO8_FUNCTION", 31.0)]), [9; 3]);
        assert_eq!(m.props.len(), 2);
        assert!(m.props.iter().all(|p| matches!(p.spin, Spin::Output { ch: 8, .. })));
        let main = m.props.iter().max_by(|a, b| a.radius.total_cmp(&b.radius)).unwrap();
        assert!(main.axis[2] > 0.99 && main.radius > 0.8);
    }

    #[test]
    fn stopped_props_show_blades_and_turning_ones_discs() {
        let m = build(&log_of(VehicleType::Copter, &[("SERVO1_FUNCTION", 33.0)]), [255, 220, 0]);
        let xf = Xf { origin: [0.0; 3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
        let lit = m.lights.len() * 16;
        let stopped = pose(&m, &xf, &|_| Some(0.0), [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.05, true);
        let turning = pose(&m, &xf, &|_| Some(0.6), [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.05, true);
        // Motor 1 is known: blades when stopped; the other three are unknown, always discs.
        assert_eq!(stopped.solid.len(), m.tris.len() + 8);
        assert_eq!(stopped.glow.len(), lit + 3 * 28 * 3);
        assert_eq!(turning.solid.len(), m.tris.len());
        assert_eq!(turning.glow.len(), lit + 4 * 28 * 3);
    }

    #[test]
    fn shadow_lies_in_the_ground_plane() {
        let n = unit([0.1, -0.2, 1.0]);
        let s = shadow([5.0, 5.0, 2.0], n, [0.0, 1.0, 0.0], [1.0, 2.0], 0.5);
        for t in &s {
            for v in t {
                assert!(dot(sub(v.p, [5.0, 5.0, 2.0]), n).abs() < 1e-4);
            }
        }
        assert_eq!(s[0][0].c[3], 127);
    }

    /// A picture of every model, for checking them by eye:
    /// `STRAKE_MODEL_SHEET=/tmp/models.png cargo test -p strake model_sheet -- --ignored`
    /// (`STRAKE_MODEL_SHEET_COLOR=R,G,B`, `STRAKE_MODEL_SHEET_ONLY=N`, `STRAKE_MODEL_SHEET_FRAMES=1`).
    #[test]
    #[ignore]
    fn model_sheet() {
        let Ok(path) = std::env::var("STRAKE_MODEL_SHEET") else { return };
        let q = [("Q_ENABLE", 1.0), ("Q_FRAME_CLASS", 1.0), ("Q_FRAME_TYPE", 1.0)];
        let logs = [
            log_of(VehicleType::Copter, &[("FRAME_CLASS", 1.0), ("FRAME_TYPE", 1.0), ("SERVO1_FUNCTION", 33.0)]),
            log_of(VehicleType::Copter, &[("FRAME_CLASS", 4.0), ("FRAME_TYPE", 1.0)]),
            log_of(VehicleType::Copter, &[("FRAME_CLASS", 5.0), ("FRAME_TYPE", 10.0)]),
            log_of(VehicleType::Copter, &[("FRAME_CLASS", 6.0)]),
            log_of(VehicleType::Plane, &[("SERVO3_FUNCTION", 70.0)]),
            log_of(VehicleType::Plane, &q),
            log_of(VehicleType::Rover, &[]),
            log_of(VehicleType::Rover, &[("FRAME_CLASS", 2.0)]),
            log_of(VehicleType::Sub, &[]),
            log_of(VehicleType::Blimp, &[]),
            log_of(VehicleType::Unknown, &[]),
        ];
        // STRAKE_MODEL_SHEET_COLOR=R,G,B: the body color (default the app's).
        let color: [u8; 3] = std::env::var("STRAKE_MODEL_SHEET_COLOR")
            .ok()
            .and_then(|v| v.split(',').map(|x| x.trim().parse().ok()).collect::<Option<Vec<u8>>>())
            .and_then(|v| v.try_into().ok())
            .unwrap_or(crate::vehicle_icon::DEFAULT_COLOR);
        // STRAKE_MODEL_SHEET_FRAMES=1: every distinct multirotor frame instead.
        let logs: Vec<Log> = if std::env::var("STRAKE_MODEL_SHEET_FRAMES").is_ok() {
            let mut seen: Vec<Vec<(i32, i32)>> = Vec::new();
            crate::motor_diagram::layouts()
                .iter()
                .filter(|l| {
                    let key: Vec<(i32, i32)> =
                        l.motors.iter().map(|m| ((m.roll * 100.0) as i32, (m.pitch * 100.0) as i32)).collect();
                    let new = !seen.contains(&key);
                    seen.push(key);
                    new
                })
                .map(|l| {
                    log_of(VehicleType::Copter, &[("FRAME_CLASS", l.class as f64), ("FRAME_TYPE", l.frame_type as f64)])
                })
                .collect()
        } else {
            logs.into()
        };
        // STRAKE_MODEL_SHEET_ONLY=4: one model (by its place in `logs`), larger.
        let only: Option<usize> = std::env::var("STRAKE_MODEL_SHEET_ONLY").ok().and_then(|s| s.parse().ok());
        let logs: Vec<&Log> =
            logs.iter().enumerate().filter(|(i, _)| only.is_none_or(|o| o == *i)).map(|(_, l)| l).collect();
        let views = [(-2.4f32, 0.5f32), (-0.5, 0.25), (0.0, 1.5)];
        let cell = if only.is_some() { 640u32 } else { 300 };
        let cols = if only.is_some() { 1 } else { 4u32 };
        let rows = (logs.len() as u32).div_ceil(cols);
        let nv = views.len() as u32;
        let mut img = image::RgbaImage::from_pixel(cell * cols, cell * rows * nv, image::Rgba([60, 72, 88, 255]));
        let mut zbuf = vec![f32::MAX; (img.width() * img.height()) as usize];
        let sun = unit([-0.45, 0.55, 0.7]);
        for (i, log) in logs.iter().enumerate() {
            let m = build(log, color);
            for (view, &(yaw, pitch)) in views.iter().enumerate() {
                let ox = (i as u32 % cols) * cell;
                let oy = (i as u32 / cols * nv + view as u32) * cell;
                // Camera on a sphere around the model.
                let eye = mul([yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin()], 2.6);
                let fwd = unit(mul(eye, -1.0));
                let right = unit(cross(fwd, if pitch > 1.4 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] }));
                let up = cross(right, fwd);
                let xf = Xf { origin: [0.0; 3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };
                let posed = pose(&m, &xf, &|_| Some(if view == 0 { 0.0 } else { 0.5 }), right, up, 0.06, true);
                let proj = |p: P3| {
                    let v = sub(p, eye);
                    let z = dot(v, fwd);
                    let f = cell as f32 * 1.1;
                    (
                        ox as f32 + cell as f32 / 2.0 + f * dot(v, right) / z,
                        oy as f32 + cell as f32 / 2.0 - f * dot(v, up) / z,
                        z,
                    )
                };
                let raster =
                    |t: &Tri, cols: [[f32; 4]; 3], zbuf: &mut Vec<f32>, img: &mut image::RgbaImage, write: bool| {
                        let p = t.map(|v| proj(v.p));
                        let (x0, x1) = (
                            p.iter().map(|q| q.0).fold(f32::MAX, f32::min),
                            p.iter().map(|q| q.0).fold(f32::MIN, f32::max),
                        );
                        let (y0, y1) = (
                            p.iter().map(|q| q.1).fold(f32::MAX, f32::min),
                            p.iter().map(|q| q.1).fold(f32::MIN, f32::max),
                        );
                        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
                        if area.abs() < 1e-6 {
                            return;
                        }
                        for y in (y0.floor().max(oy as f32) as u32)..(y1.ceil().min((oy + cell) as f32) as u32) {
                            for x in (x0.floor().max(ox as f32) as u32)..(x1.ceil().min((ox + cell) as f32) as u32) {
                                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                                let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
                                let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
                                let w2 = 1.0 - w0 - w1;
                                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                                    continue;
                                }
                                let z = w0 * p[0].2 + w1 * p[1].2 + w2 * p[2].2;
                                let k = (y * img.width() + x) as usize;
                                if z > zbuf[k] {
                                    continue;
                                }
                                if write {
                                    zbuf[k] = z;
                                }
                                let c: [f32; 4] =
                                    [0, 1, 2, 3].map(|j| w0 * cols[0][j] + w1 * cols[1][j] + w2 * cols[2][j]);
                                let px = img.get_pixel_mut(x, y);
                                for j in 0..3 {
                                    px.0[j] = (px.0[j] as f32 * (1.0 - c[3]) + c[j] * 255.0 * c[3]) as u8;
                                }
                            }
                        }
                    };
                for t in &posed.solid {
                    let cols = t.each_ref().map(|v| {
                        let s = shade(v, unit(sub(eye, v.p)), sun);
                        [s[0], s[1], s[2], 1.0]
                    });
                    raster(t, cols, &mut zbuf, &mut img, true);
                }
                for t in &posed.glow {
                    let cols = t.each_ref().map(|v| v.c.map(|c| c as f32 / 255.0));
                    raster(t, cols, &mut zbuf, &mut img, false);
                }
            }
        }
        img.save(&path).unwrap();
    }
}
