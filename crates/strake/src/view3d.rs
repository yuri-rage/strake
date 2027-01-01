//! 3D flight path with an orbit camera and an attitude glyph at the time cursor, over
//! streamed terrain (on the GPU with wgpu; as a wireframe on egui's painter otherwise) or
//! a flat grid.

use crate::state::AppState;
use crate::terrain::gpu::{Callback, Instance, LineVertex, MeshVertex};
use crate::terrain::loader::Recipe;
use crate::terrain::source::{Elevation, Imagery};
use crate::terrain::tile::Enu;
use crate::terrain::{Camera, Engine};
use crate::util::{attitude_at, mode_color};
use crate::vehicle_model::{self, Spin, Xf};
use eframe::egui_wgpu;
use egui::{Color32, Pos2, RichText, Shape, Stroke};

pub struct View3dState {
    yaw: f32,
    pitch: f32,
    /// Distance as a multiple of the scene radius.
    dist: f32,
    pub z_scale: f32,
    pub curtain: bool,
    pub start_on_ground: bool,
    pub chase: bool,
    pan: [f32; 3],
    /// The scene's points, made once per log, scale and theme rather than every frame.
    geom: Option<Geom>,
    /// Terrain tiles, once terrain has been shown.
    engine: Option<Engine>,
    /// The vehicle model, made once per log and vehicle color.
    model: Option<ModelCache>,
    /// How the track meets the terrain, worked out once per log.
    rule: Option<(crate::state::LogKey, GroundRule)>,
    /// The track as drawn (shifted, meeting the terrain), for what it was worked out from:
    /// redone when the scene, the shift or the loaded terrain changes, not every frame.
    placed: Option<(PlacedKey, Vec<V3>)>,
    /// The vertical profile under the view.
    pub(crate) show_profile: bool,
    pub(crate) profile: crate::vertical_profile::Profile,
}

/// What the placed track depends on: the scene's key, the shift (bits), and the terrain
/// engine's revision (`None` without terrain).
type PlacedKey = ((crate::state::LogKey, u32, bool), u32, Option<u64>);

/// A vehicle model with the log and color it was made for.
type ModelCache = ((crate::state::LogKey, [u8; 3]), std::sync::Arc<vehicle_model::Model>);

/// The vehicle at the cursor, as drawn.
struct Vehicle {
    /// Log time, altitude as logged, the terrain's height under it, roll, pitch and yaw.
    t: f64,
    al: f64,
    h: Option<f32>,
    attitude: (f64, f64, f64),
    /// Its place in the scene and the ground under it.
    p: V3,
    below: V3,
    posed: vehicle_model::Posed,
    shadow: Vec<vehicle_model::Tri>,
}

impl View3dState {
    /// Place the camera (for screenshot runs): yaw and pitch in degrees, distance in scene radii.
    pub fn set_camera(&mut self, yaw: f32, pitch: f32, dist: f32) {
        (self.yaw, self.pitch, self.dist) = (yaw.to_radians(), pitch.to_radians(), dist);
    }
}

/// Track points in the local frame (decimated), their bounds and colors.
struct Geom {
    key: (crate::state::LogKey, u32, bool),
    /// The local frame: centered on the track's start, heights from its lowest point (or
    /// near them, in a live log).
    frame: Enu,
    pts: Vec<V3>,
    /// Each point's latitude and longitude.
    ll: Vec<(f64, f64)>,
    lo: [f32; 3],
    hi: [f32; 3],
    /// The height of the track's lowest point: the ground, without terrain.
    floor: f32,
    colors: Vec<Color32>,
}

impl Default for View3dState {
    fn default() -> Self {
        View3dState {
            yaw: -0.6,
            pitch: 0.5,
            dist: 2.2,
            z_scale: 1.0,
            curtain: true,
            start_on_ground: false,
            chase: false,
            pan: [0.0; 3],
            geom: None,
            engine: None,
            model: None,
            rule: None,
            placed: None,
            show_profile: false,
            profile: Default::default(),
        }
    }
}

type V3 = [f32; 3];

fn rot_zyx(roll: f32, pitch: f32, yaw: f32, v: V3) -> V3 {
    // Body (x fwd, y right, z down) → NED
    let (sr, cr) = roll.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let [x, y, z] = v;
    [
        cy * cp * x + (cy * sp * sr - sy * cr) * y + (cy * sp * cr + sy * sr) * z,
        sy * cp * x + (sy * sp * sr + cy * cr) * y + (sy * sp * cr - cy * sr) * z,
        -sp * x + cp * sr * y + cp * cr * z,
    ]
}

/// tan of half the vertical field of view: the view's focal length is 1.2 heights.
const TAN_HALF_FOV: f32 = 0.5 / 1.2;

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Camera eye and look-at target for chase mode: relative to the vehicle's heading
/// (`yaw_deg`, clockwise from north) using the user's orbit angles (`orbit_yaw`, `orbit_pitch`).
/// `orbit_yaw` turns the camera the same way it does around the scene center outside chase
/// mode (positive: counterclockwise seen from above), so a drag orbits the same way in both.
fn chase_eye_and_target(veh: V3, yaw_deg: f32, orbit_yaw: f32, orbit_pitch: f32, dist: f32) -> (V3, V3) {
    let (sy, cy) = (yaw_deg.to_radians() - orbit_yaw).sin_cos();
    let (sp, cp) = orbit_pitch.sin_cos();
    let eye = [veh[0] - dist * cp * sy, veh[1] - dist * cp * cy, veh[2] + dist * sp];
    (eye, veh)
}

/// How the track meets the terrain, by vehicle. Logged altitudes and elevation data disagree
/// by a few meters (GPS and EKF altitude error, the data's own error and resolution), which
/// buries a track flown near the ground.
#[derive(Clone, Copy, PartialEq, Debug)]
enum GroundRule {
    /// Land rovers: on the terrain, all the way. Their altitude is noise around the ground.
    Follow,
    /// Aircraft and boats: as logged, but never under the terrain. Over water the elevation
    /// data is the seafloor, which a boat stays above.
    Above,
    /// Subs: as logged, below the surface and the terrain alike.
    AsLogged,
}

impl GroundRule {
    fn of(log: &logcore::Log) -> GroundRule {
        use logcore::VehicleType;
        match log.vehicle {
            VehicleType::Sub => GroundRule::AsLogged,
            VehicleType::Rover if crate::vehicle_icon::is_boat(log) => GroundRule::Above,
            VehicleType::Rover => GroundRule::Follow,
            _ => GroundRule::Above,
        }
    }

    /// Scene point `p` (at `lat`, `lon`), moved to meet the terrain at `ground` meters.
    fn place(self, frame: &Enu, lat: f64, lon: f64, p: V3, ground: Option<f32>, z_scale: f32) -> V3 {
        let Some(g) = ground.filter(|_| self != GroundRule::AsLogged) else {
            return p;
        };
        // A little above the surface, so the line isn't cut by the terrain mesh between its
        // samples.
        let gz = scaled(frame, lat, lon, g as f64 + LIFT_M, z_scale)[2];
        match self {
            GroundRule::Follow => [p[0], p[1], gz],
            _ => [p[0], p[1], p[2].max(gz)],
        }
    }
}

/// How far above the terrain a track on the ground is drawn, in meters.
const LIFT_M: f64 = 0.5;

/// A point's height in the scene, `z_scale` exaggerating heights above the base.
fn scaled(frame: &Enu, lat: f64, lon: f64, alt: f64, z_scale: f32) -> V3 {
    let p = frame.to_local(lat, lon, alt);
    [p[0] as f32, p[1] as f32, p[2] as f32 + (z_scale - 1.0) * (alt - frame.h0) as f32]
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    let li = st.current;
    let l = &st.logs[li];
    let tr = &l.track;
    if tr.is_empty() {
        ui.label("This log has no position data.");
        return;
    }
    let gpu = st.wgpu.is_some();
    let log_id = st.logs[li].id;
    let has_terr = st.logs[li].log.has_field("TERR.TerrH");
    let dem_busy = st.dem_busy;
    let mut want_dem = false;
    let mut fit = false;
    let rule = match st.view3d.rule {
        Some((k, r)) if k == st.logs[li].data_key() => r,
        _ => {
            let r = GroundRule::of(&st.logs[li].log);
            st.view3d.rule = Some((st.logs[li].data_key(), r));
            r
        }
    };
    let prev_dz_m = if st.settings.terrain.show && st.view3d.start_on_ground {
        st.view3d.engine.as_ref().and_then(|e| e.height_at(tr.lat[0], tr.lon[0])).map(|g| g as f64 - tr.alt[0])
    } else {
        None
    };
    let vs = &mut st.view3d;
    let tset = &mut st.settings.terrain;
    ui.horizontal_wrapped(|ui| {
        crate::plot::toolbar_menu(ui, true, "Layers", |ui| {
            crate::terrain::menu_items(ui, tset, false, gpu);
            ui.add_enabled_ui(tset.show, |ui| {
                let btn_tip = if has_terr {
                    "Sample the selected DEM elevation along the track and plot DEM.Alt alongside TERR.TerrH"
                } else {
                    "Sample the selected DEM elevation along the track and plot DEM.Alt"
                };
                if ui.add_enabled(!dem_busy, egui::Button::new("Plot terrain")).on_hover_text(btn_tip).clicked() {
                    want_dem = true;
                    ui.close();
                }
            });
            ui.separator();
            ui.label(RichText::new("Track").weak());
            ui.horizontal(|ui| {
                ui.label("Vertical scale");
                ui.add(egui::Slider::new(&mut vs.z_scale, 1.0..=20.0).logarithmic(true));
            });
            ui.checkbox(&mut vs.curtain, "Curtain").on_hover_text("A wall from the track down to the ground");
            let tip = match prev_dz_m {
                Some(dz) => format!("Shift the track vertically so its start sits on the terrain ({dz:+.1} m)"),
                None => "Shift the track vertically so its start sits on the terrain".into(),
            };
            if rule == GroundRule::Follow {
                // A rover's track is on the terrain all the way: nothing to shift.
                let mut on = true;
                ui.add_enabled(false, egui::Checkbox::new(&mut on, "Start on ground"))
                    .on_disabled_hover_text("A rover's track follows the terrain");
            } else {
                ui.add_enabled(tset.show, egui::Checkbox::new(&mut vs.start_on_ground, "Start on ground"))
                    .on_hover_text(tip)
                    .on_disabled_hover_text("Needs terrain on");
            }
            ui.separator();
            ui.checkbox(&mut vs.show_profile, "Vertical profile").on_hover_text(
                "Under the view: the track's altitude as logged over the terrain, against the distance flown",
            );
        })
        .on_hover_text("Terrain, and how the track is drawn");
        if ui.button("Reset view").clicked() {
            fit = true;
            let engine = vs.engine.take();
            let profile = std::mem::take(&mut vs.profile);
            let (yaw, pitch) = if vs.chase { (0.0, 0.35) } else { (-0.6, 0.5) };
            *vs = View3dState {
                yaw,
                pitch,
                z_scale: vs.z_scale,
                curtain: vs.curtain,
                start_on_ground: vs.start_on_ground,
                chase: vs.chase,
                engine,
                show_profile: vs.show_profile,
                profile,
                ..Default::default()
            };
        }
        if ui
            .checkbox(&mut vs.chase, "Chase")
            .on_hover_text(
                "Follow the vehicle at the time cursor (drag to orbit for tail/profile/head-on views, scroll to zoom; pan disabled)",
            )
            .changed()
            && vs.chase
        {
            vs.yaw = 0.0;
            vs.pitch = 0.35;
        }
        if tset.show {
            crate::terrain::status(ui, vs.engine.as_ref());
        }
        if dem_busy {
            ui.spinner().on_hover_text("Sampling terrain along the track");
        }
        let hint = if vs.chase {
            "drag: orbit · wheel: zoom"
        } else {
            "drag: orbit · shift/right-drag: pan · wheel: zoom"
        };
        crate::util::hint(ui, "3d-camera", hint);
    });
    let tset = *tset;
    let vehicle_color = st.settings.vehicle_color;
    let units = st.settings.units;

    if vs.show_profile {
        // Altitudes as logged: Start on ground moves only the picture.
        let mut profile = std::mem::take(&mut vs.profile);
        let under = crate::vertical_profile::Under { pane: "3d", colors: None, fit, follow: vs.chase };
        let pointed = crate::vertical_profile::ui(ui, st, &mut profile, li, under);
        st.view3d.profile = profile;
        if let Some(t) = pointed.clicked {
            st.shared.center_on(st.to_timeline(t));
        }
        st.shared.set_hover(pointed.hovered.map(|t| st.to_timeline(t)));
    }
    let l = &st.logs[li];
    let tr = &l.track;
    let vs = &mut st.view3d;

    let dark = ui.visuals().dark_mode;
    let mkey = (l.data_key(), vehicle_color);
    if vs.model.as_ref().is_none_or(|(k, _)| *k != mkey) {
        vs.model = Some((mkey, std::sync::Arc::new(vehicle_model::build(&l.log, vehicle_color))));
    }
    let model = vs.model.as_ref().unwrap().1.clone();
    let key = (l.key(), vs.z_scale.to_bits(), dark);
    if vs.geom.as_ref().is_none_or(|g| g.key != key) {
        // Another log: start centered on it.
        if vs.geom.as_ref().is_some_and(|g| g.key.0 .0 != key.0 .0) {
            vs.pan = [0.0; 3];
        }
        let prev = vs.geom.as_ref().filter(|g| g.key.0 .0 == key.0 .0).map(|g| g.frame);
        vs.geom = Some(geometry(&l.log, tr, vs.z_scale, dark, key, prev));
    }
    let Geom { frame, pts, ll, lo, hi, floor: flat, colors, .. } = vs.geom.as_ref().expect("made above");
    let (lo, hi, frame, flat) = (*lo, *hi, *frame, *flat);
    // A rover is shifted as Start on ground does too, so the camera centers on the ground.
    let dz_m = if tset.show && (vs.start_on_ground || rule == GroundRule::Follow) {
        vs.engine.as_ref().and_then(|e| e.height_at(tr.lat[0], tr.lon[0])).map_or(0.0, |g| g as f64 - tr.alt[0])
    } else {
        0.0
    };
    let dz = (dz_m * vs.z_scale as f64) as f32;
    let shift = |p: V3| [p[0], p[1], p[2] + dz];
    let center =
        [(lo[0] + hi[0]) / 2.0 + vs.pan[0], (lo[1] + hi[1]) / 2.0 + vs.pan[1], (lo[2] + hi[2]) / 2.0 + vs.pan[2] + dz];
    let radius = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt().max(10.0) / 2.0;

    let (resp, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
    let rect = resp.rect;
    // (the style is shared: no copy of the visuals each frame)
    let style = ui.style().clone();
    let vis = &style.visuals;
    let shadow_color = if vis.dark_mode { Color32::from_gray(70) } else { Color32::from_gray(185) };
    painter.rect_filled(rect, 0.0, vis.extreme_bg_color);

    // Camera interaction (pan ignored while chasing the vehicle; orbit still works relative to heading)
    let pan_mode = ui.input(|i| i.modifiers.shift) || resp.dragged_by(egui::PointerButton::Secondary);
    if resp.dragged() {
        crate::util::learn(ui.ctx(), "3d-camera");
        let d = resp.drag_delta();
        if pan_mode {
            if !vs.chase {
                let s = radius * vs.dist / rect.height().max(1.0) * 1.2;
                let (sy, cy) = vs.yaw.sin_cos();
                // Grab and drag: the ground follows the pointer. On the ground plane the camera's
                // right is (cos yaw, sin yaw) and its forward is (-sin yaw, cos yaw); screen y grows down.
                vs.pan[0] -= (cy * d.x + sy * d.y) * s;
                vs.pan[1] -= (sy * d.x - cy * d.y) * s;
            }
        } else {
            vs.yaw -= d.x * 0.01;
            vs.pitch = (vs.pitch + d.y * 0.01).clamp(-0.1, 1.55);
        }
    }
    let max_dist = if tset.show { 60.0 } else { 20.0 };
    if resp.hovered() {
        let s = ui.input(|i| i.smooth_scroll_delta.y);
        if s != 0.0 {
            // The chase camera stops at three vehicle lengths (below that the scroll did
            // nothing, then had to be undone before zooming out did anything).
            let min_dist = if vs.chase { 1.0 } else { 0.2 };
            vs.dist = (vs.dist * (-s * 0.002).exp()).clamp(min_dist, max_dist);
        }
    }

    // Camera basis: chase behind the vehicle when enabled and cursor has a track point,
    // otherwise orbit around `center`.
    let chase_cam = vs
        .chase
        .then(|| {
            let lt = st.shared.time()? - l.offset();
            let (la, lo_, al) = tr.at(lt)?;
            // The terrain as last loaded: this frame's tiles are chosen from the camera.
            let g = (rule != GroundRule::AsLogged)
                .then(|| vs.engine.as_ref().filter(|_| tset.show)?.height_at(la, lo_))
                .flatten();
            let veh = rule.place(&frame, la, lo_, shift(scaled(&frame, la, lo_, al, vs.z_scale)), g, vs.z_scale);
            let yaw_deg = attitude_at(&l.log, lt).map_or(0.0, |(_, _, y)| y) as f32;
            // By the vehicle's size, not the flight's: it is drawn at its real size.
            let cd = (model.meters * 3.0 * vs.dist).clamp(model.meters * 3.0, 2000.0);
            Some(chase_eye_and_target(veh, yaw_deg, vs.yaw, vs.pitch, cd))
        })
        .flatten();
    let (eye, target) = match chase_cam {
        Some((e, t)) => (e, t),
        None => {
            let (sy, cy) = vs.yaw.sin_cos();
            let (sp, cp) = vs.pitch.sin_cos();
            let d = radius * vs.dist;
            ([center[0] + d * cp * sy, center[1] - d * cp * cy, center[2] + d * sp], center)
        }
    };
    let fwd = {
        let v = sub(target, eye);
        let l = dot(v, v).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let right = {
        let v = [fwd[1], -fwd[0], 0.0];
        let l = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-6);
        [v[0] / l, v[1] / l, 0.0]
    };
    let up = [
        right[1] * fwd[2] - right[2] * fwd[1],
        right[2] * fwd[0] - right[0] * fwd[2],
        right[0] * fwd[1] - right[1] * fwd[0],
    ];
    let focal = rect.height() * 1.2;
    let c = rect.center();
    // Close enough for the chase camera, which can sit a meter or two from a small vehicle.
    let near = if chase_cam.is_some() { (radius * 0.01).min(model.meters * 0.25) } else { (radius * 0.01).min(1.0) };
    let depth = |p: V3| dot(sub(p, eye), fwd);
    let project = |p: V3| -> Option<Pos2> {
        let v = sub(p, eye);
        let z = dot(v, fwd);
        if z < near {
            return None;
        }
        Some(Pos2::new(c.x + focal * dot(v, right) / z, c.y - focal * dot(v, up) / z))
    };
    // A segment cut where it passes behind the camera, so a long line that starts behind
    // it (a grid line, close up) still shows its visible part.
    let clip = |a: V3, b: V3| -> Option<(V3, V3)> {
        let (za, zb) = (depth(a), depth(b));
        if za < near && zb < near {
            return None;
        }
        let cut = |p: V3, q: V3, zp: f32, zq: f32| {
            let t = ((near * 1.001 - zp) / (zq - zp)).clamp(0.0, 1.0);
            [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t]
        };
        let a2 = if za < near { cut(a, b, za, zb) } else { a };
        let b2 = if zb < near { cut(b, a, zb, za) } else { b };
        Some((a2, b2))
    };
    let segment = |a: V3, b: V3| -> Option<[Pos2; 2]> {
        let (a, b) = clip(a, b)?;
        Some([project(a)?, project(b)?])
    };
    // A polyline as on-screen runs, each segment cut at the camera as `segment` does: a run
    // ends where the line passes behind the camera and the next starts where it comes back.
    let polyline = |pts: &mut dyn Iterator<Item = V3>| -> Vec<Vec<Pos2>> {
        let mut runs = Vec::new();
        let mut run: Vec<Pos2> = Vec::new();
        let mut prev: Option<V3> = None;
        for p in pts {
            if let Some(q) = prev {
                match segment(q, p) {
                    Some([a, b]) => {
                        if depth(q) < near || run.is_empty() {
                            if run.len() > 1 {
                                runs.push(std::mem::take(&mut run));
                            }
                            run.clear();
                            run.push(a);
                        }
                        run.push(b);
                        if depth(p) < near {
                            runs.push(std::mem::take(&mut run));
                        }
                    }
                    None => {
                        if run.len() > 1 {
                            runs.push(std::mem::take(&mut run));
                        }
                        run.clear();
                    }
                }
            }
            prev = Some(p);
        }
        if run.len() > 1 {
            runs.push(run);
        }
        runs
    };

    // Terrain: choose and load tiles for this view.
    let ppp = ui.ctx().pixels_per_point();
    let cam = Camera {
        eye: eye.map(|v| v as f64),
        fwd: fwd.map(|v| v as f64),
        right: right.map(|v| v as f64),
        up: up.map(|v| v as f64),
        tan_half_fov: TAN_HALF_FOV as f64,
        size: [(rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32],
        near,
    };
    let terrain = if tset.show {
        let engine = vs.engine.get_or_insert_with(|| Engine::new(ui.ctx()));
        let above = engine.above_ground(&frame, cam.eye, vs.z_scale as f64);
        let view = cam.view(above, tset.imagery.max_zoom(), vs.z_scale as f64);
        // Without the GPU nothing draws imagery: elevation alone.
        let imagery = if gpu { tset.imagery } else { Imagery::None };
        let recipe = Recipe { frame, elevation: tset.elevation, imagery };
        Some((engine.update(recipe, &view), view.radius))
    } else {
        None
    };
    let engine = vs.engine.as_ref().filter(|_| tset.show);
    // The ground under a point, in the scene, if terrain is loaded there.
    let ground_under = |i: usize| -> Option<V3> {
        let (la, lo) = ll[i];
        let h = engine?.height_at(la, lo)? as f64;
        Some(scaled(&frame, la, lo, h, vs.z_scale))
    };
    let floor = |i: usize| ground_under(i).unwrap_or([pts[i][0], pts[i][1], flat]);
    let height = |la: f64, lo: f64| engine.and_then(|e| e.height_at(la, lo));
    // The terrain under a point, where the vehicle's rule asks about it (subs never do).
    let ground = |la: f64, lo: f64| if rule == GroundRule::AsLogged { None } else { height(la, lo) };
    // The track as drawn: shifted, then meeting the terrain as the vehicle's rule says. Worked
    // out again only when the scene, the shift or the loaded terrain changes.
    let pkey: PlacedKey = (key, dz.to_bits(), engine.map(|e| e.revision));
    if vs.placed.as_ref().is_none_or(|(k, _)| *k != pkey) {
        let track = (0..pts.len())
            .map(|k| {
                let (la, lo) = ll[k];
                rule.place(&frame, la, lo, shift(pts[k]), ground(la, lo), vs.z_scale)
            })
            .collect();
        vs.placed = Some((pkey, track));
    }
    let track = &vs.placed.as_ref().expect("placed above").1;
    let cstep = (pts.len() / 300).max(1);

    // The vehicle at the cursor: placed, posed, with its shadow on the ground.
    let vehicle = st.shared.time().map(|t| t - l.offset()).and_then(|t| {
        let (la, lo_, al) = tr.at(t)?;
        // The terrain under the vehicle, looked up once for its place, its line to the
        // ground, its shadow and the readout.
        let h = height(la, lo_);
        let g = h.filter(|_| rule != GroundRule::AsLogged);
        let p = rule.place(&frame, la, lo_, shift(scaled(&frame, la, lo_, al, vs.z_scale)), g, vs.z_scale);
        let attitude = attitude_at(&l.log, t).unwrap_or((0.0, 0.0, 0.0));
        let below = h.map_or([p[0], p[1], flat], |h| scaled(&frame, la, lo_, h as f64, vs.z_scale));
        // `n` pixels at the vehicle's distance, in the scene. The model is its real size
        // (heights exaggerated by the vertical scale aside), but never smaller than a few
        // dozen pixels across.
        let px = |n: f32| n * depth(p).max(near) / focal;
        let s = model.meters.max(px(16.0));
        let (r, pi, ya) = attitude;
        let (rr, pr, yr) = ((r as f32).to_radians(), (pi as f32).to_radians(), (ya as f32).to_radians());
        // Model x (right), y (forward), z (up) are body y, x and -z (body frame: x fwd, y
        // right, z down), then NED into the scene's east, north, up.
        let axis = |q: V3| {
            let ned = rot_zyx(rr, pr, yr, [q[1] * s, q[0] * s, -q[2] * s]);
            [ned[1], ned[0], -ned[2]]
        };
        let xf = Xf { origin: p, axes: [axis([1.0, 0.0, 0.0]), axis([0.0, 1.0, 0.0]), axis([0.0, 0.0, 1.0])] };
        let output = |spin: &Spin| match *spin {
            Spin::Output { ch, min, max } => crate::motor_diagram::output_at(&l.log, ch, t)
                .map(|pwm| (crate::motor_diagram::pwm_to_pct(pwm, min, max) / 100.0) as f32),
            Spin::Unknown => None,
        };
        let posed = vehicle_model::pose(&model, &xf, &output, right, up, (0.05 * s).max(px(4.0)), vis.dark_mode);
        // The shadow: straight down, on the terrain's slope there; fainter and wider higher up.
        let normal = h
            .and_then(|_| {
                let d = (s as f64).max(2.0);
                let (dla, dlo) = (d / 111_320.0, d / (111_320.0 * la.to_radians().cos().max(0.01)));
                let at = |a: f64, o: f64| Some(scaled(&frame, a, o, height(a, o)? as f64, vs.z_scale));
                let (e, w) = (at(la, lo_ + dlo)?, at(la, lo_ - dlo)?);
                let (n, so) = (at(la + dla, lo_)?, at(la - dla, lo_)?);
                let c = cross(sub(e, w), sub(n, so));
                let l = dot(c, c).sqrt();
                (l > 1e-9).then(|| [c[0] / l, c[1] / l, c[2] / l])
            })
            .unwrap_or([0.0, 0.0, 1.0]);
        let agl = p[2] - below[2];
        let shadow = if agl > -s {
            let k = agl.max(0.0) / (s * 4.0);
            let grow = 1.0 + 0.3 * k.min(2.0);
            let half = [model.half[0] * s * grow, model.half[1] * s * grow];
            let lift = 0.03 * s;
            let at = [below[0] + normal[0] * lift, below[1] + normal[1] * lift, below[2] + normal[2] * lift];
            vehicle_model::shadow(at, normal, xf.axes[1], half, 0.5 / (1.0 + k))
        } else {
            Vec::new()
        };
        Some(Vehicle { t, al, h, attitude, p, below, posed, shadow })
    });
    // The line down to the ground, in the vehicle's color (darker on a light background).
    let ground_line = {
        let [r, g, b] = vehicle_color;
        if vis.dark_mode {
            Color32::from_rgba_unmultiplied(r, g, b, 130)
        } else {
            let d = |v: u8| (v as u16 * 2 / 3) as u8;
            Color32::from_rgba_unmultiplied(d(r), d(g), d(b), 180)
        }
    };
    let mesh_vertex =
        |v: &vehicle_model::Vert| MeshVertex { pos: sub(v.p, eye), normal: v.n, outline: v.o, color: v.c };
    let outline_px = 1.25 * ppp;

    match (&terrain, st.wgpu.is_some()) {
        (Some((tf, view_radius)), true) => {
            // On the GPU: terrain, then the track and its curtain, with depth.
            let mut lines = Vec::new();
            let mut seg = |a: V3, b: V3, w: f32, c: Color32| {
                if let Some((a, b)) = clip(a, b) {
                    let (r, g, bb, al) = c.to_tuple();
                    // Color32 is premultiplied; the line shader blends straight alpha.
                    let un = |v: u8| if al == 0 { 0 } else { ((v as u32 * 255) / al as u32).min(255) as u8 };
                    LineVertex::segment(&mut lines, sub(a, eye), sub(b, eye), w, [un(r), un(g), un(bb), al]);
                }
            };
            if vs.curtain {
                for (k, p) in track.iter().enumerate().step_by(cstep) {
                    seg(*p, floor(k), 1.0, colors[k].gamma_multiply(0.35));
                }
            }
            for k in 1..track.len() {
                seg(track[k - 1], track[k], 2.0, colors[k - 1]);
            }
            if let Some(v) = &vehicle {
                seg(v.p, v.below, 1.0, ground_line);
            }
            let sky = if dark { [0.22, 0.28, 0.36] } else { [0.68, 0.78, 0.9] };
            let mut scene = crate::terrain::scene(tf, &cam, frame.h0, *view_radius, vs.z_scale, &tset, sky, lines);
            if let Some(v) = &vehicle {
                scene.solid = v.posed.solid.iter().flatten().map(mesh_vertex).collect();
                scene.glow = v.shadow.iter().chain(&v.posed.glow).flatten().map(mesh_vertex).collect();
                scene.globals.viewport[2] = outline_px;
            }
            let cb = Callback { instance: Instance::View3d, scene: std::sync::Arc::new(scene), size: cam.size };
            painter.add(egui_wgpu::Callback::new_paint_callback(rect, cb));
        }
        _ => {
            if let Some((tf, view_radius)) = &terrain {
                // No GPU surfaces: terrain as a wireframe, every few grid lines, fading out.
                crate::terrain::draw_wireframe(&painter, rect, tf, &cam, *view_radius, vs.z_scale);
            } else {
                ground_grid(&painter, rect, vis, (lo, hi, flat), &segment, &project, units);
            }
            // Curtain and track, colored by mode.
            if vs.curtain {
                for (k, p) in track.iter().enumerate().step_by(cstep) {
                    if let Some(ab) = segment(*p, floor(k)) {
                        painter.line_segment(ab, Stroke::new(1.0, colors[k].gamma_multiply(0.18)));
                    }
                }
                let shadow: Vec<V3> =
                    (0..pts.len()).step_by(if engine.is_some() { cstep } else { 1 }).map(floor).collect();
                for run in polyline(&mut shadow.into_iter()) {
                    painter.add(Shape::line(run, Stroke::new(1.0, shadow_color)));
                }
            }
            // The track in runs of one color, each joined to the next run's first point.
            let mut start = 0;
            for i in 1..=pts.len() {
                if i == pts.len() || colors[i] != colors[start] {
                    let end = (i + 1).min(pts.len());
                    for run in polyline(&mut track[start..end].iter().copied()) {
                        painter.add(Shape::line(run, Stroke::new(2.0, colors[start])));
                    }
                    start = i;
                }
            }
            if let Some(v) = &vehicle {
                if let Some(ab) = segment(v.p, v.below) {
                    painter.line_segment(ab, Stroke::new(1.0, ground_line));
                }
                if gpu {
                    // Over egui's grid and track, through the GPU for its depth and edges.
                    let solid = v.posed.solid.iter().flatten().map(mesh_vertex).collect();
                    let glow = v.shadow.iter().chain(&v.posed.glow).flatten().map(mesh_vertex).collect();
                    let scene = crate::terrain::overlay_scene(&cam, solid, glow, outline_px);
                    let cb = Callback {
                        instance: Instance::View3dOverlay,
                        scene: std::sync::Arc::new(scene),
                        size: cam.size,
                    };
                    painter.add(egui_wgpu::Callback::new_paint_callback(rect, cb));
                } else {
                    let place = |q: V3| Some((project(q)?, depth(q)));
                    vehicle_model::paint(&painter, &v.shadow, &v.posed, place, eye, crate::terrain::SUN);
                }
            }
        }
    }
    if tset.show {
        compass(&painter, rect, right, up);
        let imagery = match tset.imagery {
            Imagery::Satellite if gpu => "Imagery © Esri, Maxar, Earthstar Geographics\n",
            _ => "",
        };
        let elev = match tset.elevation {
            Elevation::Terrarium => "Elevation: AWS Terrain Tiles",
            Elevation::Srtm => "Elevation: SRTM (ArduPilot), AWS Terrain Tiles",
        };
        backed_text(
            &painter,
            rect.right_bottom() + egui::vec2(-4.0, -4.0),
            egui::Align2::RIGHT_BOTTOM,
            format!("{imagery}{elev}"),
            egui::FontId::proportional(10.0),
        );
    }

    // The readout for the vehicle at the cursor.
    if let Some(Vehicle { t, al, h, attitude: (r, pi, ya), .. }) = vehicle {
        {
            // As logged, even where that is under the terrain (altitude and elevation data
            // disagree by meters): the track is drawn shifted (Start on ground) and kept out of
            // the ground, the numbers aren't.
            let agl = h.map(|h| format!("  agl={}", units.fmt_alt(al - h as f64, 1)));
            let text = format!(
                "t={t:.2}s  alt={}{}  roll={r:.1}°  pitch={pi:.1}°  yaw={ya:.1}°",
                units.fmt_alt(al, 1),
                agl.unwrap_or_default()
            );
            if tset.show
                || painter.layout_no_wrap(text.clone(), egui::FontId::monospace(12.0), Color32::WHITE).size().x
                    > rect.width() - 16.0
            {
                backed_text(
                    &painter,
                    rect.right_top() + egui::vec2(-4.0, 4.0),
                    egui::Align2::RIGHT_TOP,
                    text,
                    egui::FontId::monospace(12.0),
                );
            } else {
                painter.text(
                    rect.right_top() + egui::vec2(-8.0, 8.0),
                    egui::Align2::RIGHT_TOP,
                    text,
                    egui::FontId::monospace(12.0),
                    vis.strong_text_color(),
                );
            }
        }
    }
    if want_dem {
        st.plot_terrain(log_id, false);
    }
}

/// The flat ground grid (without terrain) at height `z`, with a north arrow and its spacing.
fn ground_grid(
    painter: &egui::Painter,
    rect: egui::Rect,
    vis: &egui::Visuals,
    (lo, hi, z): (V3, V3, f32),
    segment: &dyn Fn(V3, V3) -> Option<[Pos2; 2]>,
    project: &dyn Fn(V3) -> Option<Pos2>,
    units: crate::units::Units,
) {
    // A round spacing in the display unit (`k` of them per meter), laid out in meters.
    let k = units.alt(1.0) as f32;
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(20.0);
    let raw = span * k / 8.0;
    let mag = 10f32.powf(raw.log10().floor());
    let step_u = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(raw);
    let gstep = step_u / k;
    let gx0 = ((lo[0] - span * 0.1) / gstep).floor() * gstep;
    let gx1 = ((hi[0] + span * 0.1) / gstep).ceil() * gstep;
    let gy0 = ((lo[1] - span * 0.1) / gstep).floor() * gstep;
    let gy1 = ((hi[1] + span * 0.1) / gstep).ceil() * gstep;
    let grid = Stroke::new(1.0, vis.widgets.noninteractive.bg_stroke.color);
    let mut x = gx0;
    while x <= gx1 + 0.1 {
        if let Some(ab) = segment([x, gy0, z], [x, gy1, z]) {
            painter.line_segment(ab, grid);
        }
        x += gstep;
    }
    let mut y = gy0;
    while y <= gy1 + 0.1 {
        if let Some(ab) = segment([gx0, y, z], [gx1, y, z]) {
            painter.line_segment(ab, grid);
        }
        y += gstep;
    }
    // North arrow
    if let (Some(a), Some(b)) = (project([gx0, gy0, z]), project([gx0, gy0 + gstep, z])) {
        painter.arrow(a, b - a, Stroke::new(2.0, Color32::from_rgb(220, 80, 80)));
        painter.text(
            b,
            egui::Align2::CENTER_BOTTOM,
            "N",
            egui::FontId::proportional(12.0),
            Color32::from_rgb(220, 80, 80),
        );
    }
    painter.text(
        rect.left_bottom() + egui::vec2(6.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        format!("grid {step_u} {}", units.alt_unit()),
        egui::FontId::proportional(11.0),
        Color32::GRAY,
    );
}

/// Light text on a dark backing, readable over imagery. It wraps to the pane's width.
fn backed_text(painter: &egui::Painter, pos: Pos2, align: egui::Align2, text: String, font: egui::FontId) {
    let width = painter.clip_rect().width() - 14.0;
    let galley = painter.layout(text, font, Color32::from_gray(230), width.max(40.0));
    let r = align.anchor_size(pos, galley.size());
    painter.rect_filled(r.expand(3.0), 3.0, Color32::from_black_alpha(150));
    painter.galley(r.min, galley, Color32::from_gray(230));
}

/// A north arrow in the corner, turned as the camera is.
fn compass(painter: &egui::Painter, rect: egui::Rect, right: V3, up: V3) {
    let red = Color32::from_rgb(220, 80, 80);
    let c = rect.left_bottom() + egui::vec2(28.0, -52.0);
    let d = egui::vec2(right[1], -up[1]);
    let d = if d.length() < 1e-3 { egui::vec2(0.0, -1.0) } else { d.normalized() };
    painter.circle_filled(c, 18.0, Color32::from_black_alpha(90));
    painter.arrow(c - d * 12.0, d * 24.0, Stroke::new(2.0, red));
    painter.text(c + d * 14.0, egui::Align2::CENTER_CENTER, "N", egui::FontId::proportional(11.0), Color32::WHITE);
}

/// The scene for `tr`: local coordinates (meters) decimated to a manageable number of
/// points, their bounds, and each point's flight-mode color. `prev` is the local frame the
/// same log had ([`Enu::for_track`]).
fn geometry(
    log: &logcore::Log,
    tr: &crate::util::Track,
    z_scale: f32,
    dark: bool,
    key: (crate::state::LogKey, u32, bool),
    prev: Option<Enu>,
) -> Geom {
    let n = tr.t.len();
    let step = (n / 6000).max(1);
    let alt_min = tr.alt.iter().copied().fold(f64::INFINITY, f64::min);
    let frame = Enu::for_track(prev, tr.lat[0], tr.lon[0], alt_min);
    let idx: Vec<usize> = (0..n).step_by(step).chain(std::iter::once(n - 1)).collect();
    let pts: Vec<V3> = idx.iter().map(|&i| scaled(&frame, tr.lat[i], tr.lon[i], tr.alt[i], z_scale)).collect();
    let ll = idx.iter().map(|&i| (tr.lat[i], tr.lon[i])).collect();
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in &pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let other = if dark { Color32::LIGHT_GRAY } else { Color32::from_gray(110) };
    let colors = idx.iter().map(|&i| log.mode_at(tr.t[i]).map_or(other, |m| mode_color(&m.name, true))).collect();
    let floor = ((alt_min - frame.h0) * z_scale as f64) as f32;
    Geom { key, frame, pts, ll, lo, hi, floor, colors }
}

/// The 3D view's options kept between sessions (the camera starts afresh for each log).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub z_scale: f32,
    pub curtain: bool,
    pub start_on_ground: bool,
    pub chase: bool,
    pub show_profile: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        View3dState::default().prefs()
    }
}

impl View3dState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs {
            z_scale: self.z_scale,
            curtain: self.curtain,
            start_on_ground: self.start_on_ground,
            chase: self.chase,
            show_profile: self.show_profile,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        // NaN passes through clamp: a hand-edited file could hold one.
        self.z_scale = if p.z_scale.is_finite() { p.z_scale.clamp(1.0, 20.0) } else { 1.0 };
        self.curtain = p.curtain;
        self.start_on_ground = p.start_on_ground;
        self.chase = p.chase;
        self.show_profile = p.show_profile;
    }
}

#[cfg(test)]
mod tests {
    use super::{rot_zyx, scaled, GroundRule, LIFT_M};
    use crate::terrain::tile::Enu;
    use logcore::{Log, LogFormat, Param, VehicleType};
    use std::f32::consts::FRAC_PI_2;

    fn log_of(v: VehicleType, frame_class: Option<f64>) -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.vehicle = v;
        if let Some(c) = frame_class {
            let p = Param { name: "FRAME_CLASS".into(), value: c, default: None, history: vec![] };
            log.params.insert("FRAME_CLASS".into(), p);
        }
        log
    }

    /// The scene of a live log keeps its frame as the vehicle goes a little lower, and the
    /// flat ground is at the lowest point all the same.
    #[test]
    fn the_flat_ground_is_at_the_lowest_point() {
        let track = |alts: &[f64]| crate::util::Track {
            t: (0..alts.len()).map(|i| i as f64).collect(),
            lat: vec![30.0; alts.len()],
            lon: vec![-97.0; alts.len()],
            alt: alts.to_vec(),
            ..Default::default()
        };
        let log = log_of(VehicleType::Copter, None);
        let geom = |alts: &[f64], prev| super::geometry(&log, &track(alts), 2.0, true, ((1, 0), 0, true), prev);
        let g = geom(&[100.0, 120.0], None);
        assert_eq!((g.frame.h0, g.floor), (100.0, 0.0));
        let g = geom(&[100.0, 120.0, 99.0], Some(g.frame));
        let next = geom(&[100.0, 120.0, 99.0, 95.0], Some(g.frame));
        assert_eq!(next.frame, g.frame, "terrain stays loaded");
        assert!((next.floor - next.lo[2]).abs() < 1e-3, "{} {:?}", next.floor, next.lo);
    }

    #[test]
    fn ground_rule_by_vehicle() {
        assert_eq!(GroundRule::of(&log_of(VehicleType::Rover, None)), GroundRule::Follow);
        assert_eq!(GroundRule::of(&log_of(VehicleType::Rover, Some(1.0))), GroundRule::Follow);
        assert_eq!(GroundRule::of(&log_of(VehicleType::Rover, Some(2.0))), GroundRule::Above, "boat");
        assert_eq!(GroundRule::of(&log_of(VehicleType::Sub, None)), GroundRule::AsLogged);
        // A boat's telemetry log without FRAME_CLASS: its heartbeat says surface boat (11)
        // among the ground station's (6). With FRAME_CLASS, the parameter decides.
        let mut tlog = log_of(VehicleType::Rover, None);
        tlog.messages.insert(
            "HEARTBEAT".into(),
            logcore::MsgTable {
                name: "HEARTBEAT".into(),
                base: "HEARTBEAT".into(),
                instance: None,
                fields: vec![logcore::FieldMeta { name: "type".into(), ..Default::default() }],
                columns: vec![logcore::Column::Num(vec![6.0, 11.0, 6.0])],
                time: vec![1.0, 1.1, 2.0],
            },
        );
        assert_eq!(GroundRule::of(&tlog), GroundRule::Above, "boat by MAV_TYPE");
        let p = Param { name: "FRAME_CLASS".into(), value: 1.0, default: None, history: vec![] };
        tlog.params.insert("FRAME_CLASS".into(), p);
        assert_eq!(GroundRule::of(&tlog), GroundRule::Follow, "FRAME_CLASS says rover");
        assert_eq!(GroundRule::of(&log_of(VehicleType::Copter, None)), GroundRule::Above);
        assert_eq!(GroundRule::of(&log_of(VehicleType::Plane, None)), GroundRule::Above);
    }

    /// A point 20 m above or below ground at 100 m, with and without terrain loaded, for
    /// each rule, at vertical scale 1 and 3.
    #[test]
    fn ground_rule_places_points() {
        let frame = Enu::new(-35.0, 149.0, 90.0);
        let (la, lo) = (-35.0001, 149.0001);
        for z in [1.0f32, 3.0] {
            let at = |alt: f64| scaled(&frame, la, lo, alt, z);
            // Points move only up or down: on the ground is where they are, at its height.
            let ground_z = at(100.0 + LIFT_M)[2];
            let on_ground = |p: [f32; 3]| [p[0], p[1], ground_z];
            let (high, low) = (at(120.0), at(80.0));
            let place = |r: GroundRule, p| r.place(&frame, la, lo, p, Some(100.0), z);
            // Rovers: on the terrain, from above or below.
            assert_eq!(place(GroundRule::Follow, high), on_ground(high));
            assert_eq!(place(GroundRule::Follow, low), on_ground(low));
            // Aircraft and boats: lifted out of the ground, left alone above it.
            assert_eq!(place(GroundRule::Above, high), high);
            assert_eq!(place(GroundRule::Above, low), on_ground(low));
            // Subs: exactly as logged, under the terrain too.
            assert_eq!(place(GroundRule::AsLogged, high), high);
            assert_eq!(place(GroundRule::AsLogged, low), low);
            // No terrain loaded there: as logged, whatever the rule.
            for r in [GroundRule::Follow, GroundRule::Above, GroundRule::AsLogged] {
                assert_eq!(r.place(&frame, la, lo, low, None, z), low);
            }
        }
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    /// Body axes (x forward, y right, z down) into north-east-down, as ArduPilot's
    /// roll, pitch and yaw describe them.
    #[test]
    fn attitude_rotates_body_into_ned() {
        let fwd = [1.0, 0.0, 0.0];
        let right = [0.0, 1.0, 0.0];
        assert!(close(rot_zyx(0.0, 0.0, 0.0, fwd), fwd));
        assert!(close(rot_zyx(0.0, 0.0, FRAC_PI_2, fwd), [0.0, 1.0, 0.0]), "yaw 90°: nose east");
        assert!(close(rot_zyx(0.0, FRAC_PI_2, 0.0, fwd), [0.0, 0.0, -1.0]), "pitch up: nose up");
        assert!(close(rot_zyx(FRAC_PI_2, 0.0, 0.0, right), [0.0, 0.0, 1.0]), "roll right: right wing down");
        // Yaw is applied last: pitched up and turned east, the nose still points up.
        assert!(close(rot_zyx(0.0, FRAC_PI_2, FRAC_PI_2, fwd), [0.0, 0.0, -1.0]));
        assert!(close(rot_zyx(0.0, 0.0, FRAC_PI_2, right), [-1.0, 0.0, 0.0]), "yaw 90°: right wing south");
    }

    #[test]
    fn chase_camera_supports_tail_profile_and_head_on_views() {
        let (eye_n, t_n) = super::chase_eye_and_target([10.0, 20.0, 5.0], 0.0, 0.0, 0.35, 100.0);
        assert_eq!(t_n, [10.0, 20.0, 5.0]);
        assert!((eye_n[0] - 10.0).abs() < 1e-4 && eye_n[1] < 20.0 && eye_n[2] > 5.0, "{eye_n:?}");
        let (eye_e, _) = super::chase_eye_and_target([10.0, 20.0, 5.0], 90.0, 0.0, 0.35, 100.0);
        assert!(eye_e[0] < 10.0 && (eye_e[1] - 20.0).abs() < 1e-4 && eye_e[2] > 5.0, "{eye_e:?}");
        // Side profile (orbit_yaw = +90°) when heading north: camera sits east of the vehicle,
        // as the orbit camera at yaw +90° sits east of the scene center.
        let (eye_side, _) = super::chase_eye_and_target([10.0, 20.0, 5.0], 0.0, FRAC_PI_2, 0.0, 100.0);
        assert!(eye_side[0] > 10.0 && (eye_side[1] - 20.0).abs() < 1e-4, "{eye_side:?}");
        // Head-on (orbit_yaw = 180°) when heading north: camera sits north of vehicle.
        let (eye_front, _) = super::chase_eye_and_target([10.0, 20.0, 5.0], 0.0, std::f32::consts::PI, 0.0, 100.0);
        assert!((eye_front[0] - 10.0).abs() < 1e-4 && eye_front[1] > 20.0, "{eye_front:?}");
    }
}
