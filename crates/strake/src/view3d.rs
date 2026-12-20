//! 3D flight path with an orbit camera and an attitude glyph at the time cursor, over
//! streamed terrain (on the GPU with wgpu; as a wireframe on egui's painter otherwise) or
//! a flat grid.

use crate::state::AppState;
use crate::terrain::gpu::{Callback, Globals, LineVertex, Scene};
use crate::terrain::loader::Recipe;
use crate::terrain::quadtree::View;
use crate::terrain::source::{Elevation, Imagery};
use crate::terrain::tile::{Enu, TileId};
use crate::terrain::Engine;
use crate::util::{attitude_at, mode_color};
use eframe::egui_wgpu;
use egui::{Color32, Pos2, Shape, Stroke};

pub struct View3dState {
    yaw: f32,
    pitch: f32,
    /// Distance as a multiple of the scene radius.
    dist: f32,
    pub z_scale: f32,
    pub curtain: bool,
    pan: [f32; 3],
    /// The scene's points, made once per log, scale and theme rather than every frame.
    geom: Option<Geom>,
    /// Terrain tiles, once terrain has been shown.
    engine: Option<Engine>,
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
    /// The local frame: centered on the track's start, heights from its lowest point.
    frame: Enu,
    pts: Vec<V3>,
    /// Each point's latitude and longitude.
    ll: Vec<(f64, f64)>,
    lo: [f32; 3],
    hi: [f32; 3],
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
            pan: [0.0; 3],
            geom: None,
            engine: None,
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

/// A point's height in the scene, `z_scale` exaggerating heights above the base.
fn scaled(frame: &Enu, lat: f64, lon: f64, alt: f64, z_scale: f32) -> V3 {
    let p = frame.to_local(lat, lon, alt);
    [p[0] as f32, p[1] as f32, p[2] as f32 + (z_scale - 1.0) * (alt - frame.h0) as f32]
}

/// Column-major view-projection with the eye at the origin, reversed depth (1 at `near`,
/// 0 at infinity).
fn view_proj(right: V3, up: V3, fwd: V3, aspect: f32, near: f32) -> [[f32; 4]; 4] {
    let fy = 1.0 / TAN_HALF_FOV;
    let fx = fy / aspect;
    let rows = [
        [fx * right[0], fx * right[1], fx * right[2], 0.0],
        [fy * up[0], fy * up[1], fy * up[2], 0.0],
        [0.0, 0.0, 0.0, near],
        [fwd[0], fwd[1], fwd[2], 0.0],
    ];
    let mut m = [[0.0; 4]; 4];
    for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            m[c][r] = *v;
        }
    }
    m
}

fn terrain_toolbar(ui: &mut egui::Ui, t: &mut crate::terrain::Settings, engine: Option<&Engine>, gpu: bool) {
    ui.checkbox(&mut t.show, "Terrain").on_hover_text("Elevation and imagery under the flight, out to the horizon");
    if !t.show {
        return;
    }
    egui::ComboBox::from_id_salt("terrain-elev")
        .selected_text(t.elevation.label())
        .show_ui(ui, |ui| {
            for e in Elevation::ALL {
                ui.selectable_value(&mut t.elevation, e, e.label());
            }
        })
        .response
        .on_hover_text(
            "Elevation data. Terrarium: AWS terrain tiles (10–30 m). SRTM: ArduPilot's terrain server, the data the \
         vehicle itself uses, near the camera (distant terrain is Terrarium either way)",
        );
    if gpu {
        egui::ComboBox::from_id_salt("terrain-img").selected_text(t.imagery.label()).show_ui(ui, |ui| {
            for i in Imagery::ALL {
                ui.selectable_value(&mut t.imagery, i, i.label());
            }
        });
        ui.checkbox(&mut t.wireframe, "Wireframe");
    } else {
        ui.label(egui::RichText::new("wireframe (this graphics renderer can't draw surfaces)").weak().small());
    }
    if let Some(e) = engine {
        if e.busy() {
            ui.spinner().on_hover_text("Loading terrain");
        }
        if let Some(err) = &e.error {
            ui.label(egui::RichText::new("⚠").color(ui.visuals().warn_fg_color))
                .on_hover_text(format!("Some terrain could not be loaded (tried again shortly): {err}"));
        }
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        ui.label("No log loaded");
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
    let vs = &mut st.view3d;
    let tset = &mut st.settings.terrain;
    ui.horizontal_wrapped(|ui| {
        ui.label("Vertical scale");
        ui.add(egui::Slider::new(&mut vs.z_scale, 1.0..=20.0).logarithmic(true));
        ui.checkbox(&mut vs.curtain, "Curtain");
        if ui.button("Reset view").clicked() {
            let engine = vs.engine.take();
            *vs = View3dState { z_scale: vs.z_scale, curtain: vs.curtain, engine, ..Default::default() };
        }
        ui.separator();
        terrain_toolbar(ui, tset, vs.engine.as_ref(), gpu);
        ui.label(egui::RichText::new("drag: orbit · shift/right-drag: pan · wheel: zoom").weak().small());
    });
    let tset = *tset;

    let dark = ui.visuals().dark_mode;
    let key = (l.key(), vs.z_scale.to_bits(), dark);
    if vs.geom.as_ref().is_none_or(|g| g.key != key) {
        // Another log: start centered on it.
        if vs.geom.as_ref().is_some_and(|g| g.key.0 .0 != key.0 .0) {
            vs.pan = [0.0; 3];
        }
        vs.geom = Some(geometry(&l.log, tr, vs.z_scale, dark, key));
    }
    let Geom { frame, pts, ll, lo, hi, colors, .. } = vs.geom.as_ref().expect("made above");
    let (lo, hi, frame) = (*lo, *hi, *frame);
    let center =
        [(lo[0] + hi[0]) / 2.0 + vs.pan[0], (lo[1] + hi[1]) / 2.0 + vs.pan[1], (lo[2] + hi[2]) / 2.0 + vs.pan[2]];
    let radius = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt().max(10.0) / 2.0;

    let (resp, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
    let rect = resp.rect;
    let vis = ui.visuals().clone();
    let shadow_color = if vis.dark_mode { Color32::from_gray(70) } else { Color32::from_gray(185) };
    painter.rect_filled(rect, 0.0, vis.extreme_bg_color);

    // Camera interaction
    let pan_mode = ui.input(|i| i.modifiers.shift) || resp.dragged_by(egui::PointerButton::Secondary);
    if resp.dragged() {
        let d = resp.drag_delta();
        if pan_mode {
            let s = radius * vs.dist / rect.height().max(1.0) * 1.2;
            let (sy, cy) = vs.yaw.sin_cos();
            // Grab and drag: the ground follows the pointer. On the ground plane the camera's
            // right is (cos yaw, sin yaw) and its forward is (-sin yaw, cos yaw); screen y grows down.
            vs.pan[0] -= (cy * d.x + sy * d.y) * s;
            vs.pan[1] -= (sy * d.x - cy * d.y) * s;
        } else {
            vs.yaw -= d.x * 0.01;
            vs.pitch = (vs.pitch + d.y * 0.01).clamp(-0.1, 1.55);
        }
    }
    let max_dist = if tset.show { 60.0 } else { 20.0 };
    if resp.hovered() {
        let s = ui.input(|i| i.smooth_scroll_delta.y);
        if s != 0.0 {
            vs.dist = (vs.dist * (-s * 0.002).exp()).clamp(0.2, max_dist);
        }
    }

    // Camera basis: orbit around `center`.
    let (sy, cy) = vs.yaw.sin_cos();
    let (sp, cp) = vs.pitch.sin_cos();
    let d = radius * vs.dist;
    let eye = [center[0] + d * cp * sy, center[1] - d * cp * cy, center[2] + d * sp];
    let fwd = {
        let v = sub(center, eye);
        let l = dot(v, v).sqrt();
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
    let near = (radius * 0.01).min(1.0);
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
    let terrain = if tset.show {
        let engine = vs.engine.get_or_insert_with(|| Engine::new(ui.ctx()));
        let (elat, elon) = frame.to_lat_lon(eye[0] as f64, eye[1] as f64);
        let ground = engine.height_at(elat, elon).map_or(frame.h0, |h| h as f64);
        let above = eye[2] as f64 - (ground - frame.h0) * vs.z_scale as f64;
        let ppp = ui.ctx().pixels_per_point();
        let view = View {
            eye: eye.map(|v| v as f64),
            fwd: fwd.map(|v| v as f64),
            right: right.map(|v| v as f64),
            up: up.map(|v| v as f64),
            fov_y: 2.0 * (TAN_HALF_FOV as f64).atan(),
            aspect: (rect.width() / rect.height().max(1.0)) as f64,
            viewport_h: (rect.height() * ppp) as f64,
            radius: View::radius_for(above),
            max_zoom: View::max_zoom_for(above).min(tset.imagery.max_zoom()),
            max_texel_px: 1.25,
        };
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
    let floor = |i: usize| ground_under(i).unwrap_or([pts[i][0], pts[i][1], 0.0]);
    let cstep = (pts.len() / 300).max(1);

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
                for (k, p) in pts.iter().enumerate().step_by(cstep) {
                    seg(*p, floor(k), 1.0, colors[k].gamma_multiply(0.35));
                }
            }
            for k in 1..pts.len() {
                seg(pts[k - 1], pts[k], 2.0, colors[k - 1]);
            }
            let sky = if dark { [0.22, 0.28, 0.36] } else { [0.68, 0.78, 0.9] };
            let mut tiles: Vec<(TileId, u32, [f32; 3])> = tf
                .draw
                .iter()
                .map(|(id, m)| (*id, m.n, [0, 1, 2].map(|k| (m.anchor[k] - eye[k] as f64) as f32)))
                .collect();
            // Near first: the depth test then skips what is hidden.
            tiles.sort_by(|a, b| dot(a.2, a.2).total_cmp(&dot(b.2, b.2)));
            let ppp = ui.ctx().pixels_per_point();
            let size = [(rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32];
            let r = *view_radius as f32;
            let scene = Scene {
                generation: tf.generation,
                globals: Globals {
                    view_proj: view_proj(right, up, fwd, rect.width() / rect.height().max(1.0), near),
                    sky: [sky[0], sky[1], sky[2], 1.0],
                    light: [-0.45, 0.55, 0.7, frame.h0 as f32],
                    fog: [r * 0.5, r * 0.95, vs.z_scale, if tset.imagery == Imagery::None { 1.0 } else { 0.0 }],
                    viewport: [size[0] as f32 / 2.0, size[1] as f32 / 2.0, 0.0, 0.0],
                },
                tiles,
                uploads: tf.uploads.clone(),
                evict: tf.evict.clone(),
                confirmed: tf.confirmed.clone(),
                wireframe: tset.wireframe,
                lines,
                clear: [sky[0] as f64, sky[1] as f64, sky[2] as f64, 1.0],
            };
            painter.add(egui_wgpu::Callback::new_paint_callback(
                rect,
                Callback { scene: std::sync::Arc::new(scene), size },
            ));
        }
        _ => {
            if let Some((tf, view_radius)) = &terrain {
                // No GPU surfaces: terrain as a wireframe, every few grid lines, fading out.
                let wire = |a: f32| Color32::from_rgba_unmultiplied(110, 170, 130, (a * 140.0) as u8);
                for (_, m) in &tf.draw {
                    let cols = m.n as usize + 1;
                    let step = (m.n / crate::terrain::mesh::WIRE_LINES).max(1) as usize;
                    let at = |i: usize, j: usize| {
                        let v = m.vertices[j * cols + i];
                        let z = v.pos[2] as f64 + m.anchor[2] + (vs.z_scale as f64 - 1.0) * v.h as f64;
                        [(v.pos[0] as f64 + m.anchor[0]) as f32, (v.pos[1] as f64 + m.anchor[1]) as f32, z as f32]
                    };
                    let fade = |p: V3| {
                        let d = dot(sub(p, eye), sub(p, eye)).sqrt() / *view_radius as f32;
                        (1.0 - d).clamp(0.0, 1.0)
                    };
                    for j in (0..cols).step_by(step) {
                        for i in (0..cols - 1).step_by(step) {
                            let i2 = (i + step).min(cols - 1);
                            let (a, b) = (at(i, j), at(i2, j));
                            if let Some(ab) = segment(a, b) {
                                painter.line_segment(ab, Stroke::new(1.0, wire(fade(a))));
                            }
                            let (a, b) = (at(j, i), at(j, i2));
                            if let Some(ab) = segment(a, b) {
                                painter.line_segment(ab, Stroke::new(1.0, wire(fade(a))));
                            }
                        }
                    }
                }
            } else {
                ground_grid(&painter, rect, &vis, lo, hi, &segment, &project);
            }
            // Curtain and track, colored by mode.
            if vs.curtain {
                for (k, p) in pts.iter().enumerate().step_by(cstep) {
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
                    for run in polyline(&mut pts[start..end].iter().copied()) {
                        painter.add(Shape::line(run, Stroke::new(2.0, colors[start])));
                    }
                    start = i;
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

    // Vehicle glyph at the cursor.
    if let Some(t) = st.shared.time().map(|t| t - l.offset()) {
        if let Some((la, lo_, al)) = tr.at(t) {
            let p = scaled(&frame, la, lo_, al, vs.z_scale);
            let (r, pi, ya) = attitude_at(&l.log, t).unwrap_or((0.0, 0.0, 0.0));
            let s = radius * 0.06;
            // Simple aircraft shape in body frame (x fwd, y right, z down).
            let body: [V3; 6] = [
                [1.0, 0.0, 0.0],
                [-0.6, -0.8, 0.0],
                [-0.3, 0.0, 0.0],
                [-0.6, 0.8, 0.0],
                [-0.6, 0.0, -0.35],
                [-0.3, 0.0, 0.0],
            ];
            let world: Vec<Option<Pos2>> = body
                .iter()
                .map(|b| {
                    let ned = rot_zyx(
                        (r as f32).to_radians(),
                        (pi as f32).to_radians(),
                        (ya as f32).to_radians(),
                        [b[0] * s, b[1] * s, b[2] * s],
                    );
                    project([p[0] + ned[1], p[1] + ned[0], p[2] - ned[2]])
                })
                .collect();
            if let [Some(a), Some(b), Some(cc), Some(dd), Some(e), Some(f)] = world[..] {
                painter.add(Shape::convex_polygon(
                    vec![a, b, cc],
                    Color32::from_rgb(255, 220, 0),
                    Stroke::new(1.0, Color32::BLACK),
                ));
                painter.add(Shape::convex_polygon(
                    vec![a, cc, dd],
                    Color32::from_rgb(230, 190, 0),
                    Stroke::new(1.0, Color32::BLACK),
                ));
                painter.line_segment([e, f], Stroke::new(2.0, Color32::from_rgb(255, 220, 0)));
            }
            let below = engine
                .and_then(|e| e.height_at(la, lo_))
                .map_or([p[0], p[1], 0.0], |h| scaled(&frame, la, lo_, h as f64, vs.z_scale));
            if let (Some(a), Some(b)) = (project(p), project(below)) {
                painter.line_segment(
                    [a, b],
                    Stroke::new(
                        1.0,
                        if vis.dark_mode {
                            Color32::from_rgba_unmultiplied(255, 220, 0, 120)
                        } else {
                            Color32::from_rgba_unmultiplied(170, 120, 0, 170)
                        },
                    ),
                );
            }
            let agl = engine.and_then(|e| e.height_at(la, lo_)).map(|h| format!("  agl={:.1} m", al - h as f64));
            let text = format!(
                "t={t:.2}s  alt={al:.1} m{}  roll={r:.1}°  pitch={pi:.1}°  yaw={ya:.1}°",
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
}

/// The flat ground grid (without terrain), with a north arrow and its spacing.
fn ground_grid(
    painter: &egui::Painter,
    rect: egui::Rect,
    vis: &egui::Visuals,
    lo: V3,
    hi: V3,
    segment: &dyn Fn(V3, V3) -> Option<[Pos2; 2]>,
    project: &dyn Fn(V3) -> Option<Pos2>,
) {
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(20.0);
    let raw = span / 8.0;
    let mag = 10f32.powf(raw.log10().floor());
    let gstep = [1.0, 2.0, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(raw);
    let gx0 = ((lo[0] - span * 0.1) / gstep).floor() * gstep;
    let gx1 = ((hi[0] + span * 0.1) / gstep).ceil() * gstep;
    let gy0 = ((lo[1] - span * 0.1) / gstep).floor() * gstep;
    let gy1 = ((hi[1] + span * 0.1) / gstep).ceil() * gstep;
    let grid = Stroke::new(1.0, vis.widgets.noninteractive.bg_stroke.color);
    let mut x = gx0;
    while x <= gx1 + 0.1 {
        if let Some(ab) = segment([x, gy0, 0.0], [x, gy1, 0.0]) {
            painter.line_segment(ab, grid);
        }
        x += gstep;
    }
    let mut y = gy0;
    while y <= gy1 + 0.1 {
        if let Some(ab) = segment([gx0, y, 0.0], [gx1, y, 0.0]) {
            painter.line_segment(ab, grid);
        }
        y += gstep;
    }
    // North arrow
    if let (Some(a), Some(b)) = (project([gx0, gy0, 0.0]), project([gx0, gy0 + gstep, 0.0])) {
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
        format!("grid {gstep} m"),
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
/// points, their bounds, and each point's flight-mode color.
fn geometry(
    log: &logcore::Log,
    tr: &crate::util::Track,
    z_scale: f32,
    dark: bool,
    key: (crate::state::LogKey, u32, bool),
) -> Geom {
    let n = tr.t.len();
    let step = (n / 6000).max(1);
    let alt_min = tr.alt.iter().copied().fold(f64::INFINITY, f64::min);
    let frame = Enu::new(tr.lat[0], tr.lon[0], alt_min);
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
    let colors = idx.iter().map(|&i| log.mode_at(tr.t[i]).map_or(other, |m| mode_color(&m.name))).collect();
    Geom { key, frame, pts, ll, lo, hi, colors }
}

#[cfg(test)]
mod tests {
    use super::rot_zyx;
    use std::f32::consts::FRAC_PI_2;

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
}
