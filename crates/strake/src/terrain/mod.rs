//! Streaming terrain for the 3D view: elevation and imagery tiles chosen by a quadtree as
//! the camera moves, loaded in the background, and drawn on the GPU (or, with the glow
//! renderer or when asked, as a wireframe).

pub mod gpu;
pub mod loader;
pub mod mesh;
pub mod quadtree;
pub mod source;
pub mod tile;

use loader::{Loader, Outcome, Recipe};
use mesh::Mesh;
use quadtree::{Quadtree, State, View};
use source::{Elevation, Imagery};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tile::TileId;

/// The terrain choices in the 3D view's and HUD's toolbars, kept between runs.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub show: bool,
    pub elevation: Elevation,
    pub imagery: Imagery,
    pub wireframe: bool,
    /// Terrain behind the HUD.
    pub hud: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            show: true,
            elevation: Elevation::Terrarium,
            imagery: Imagery::Satellite,
            wireframe: false,
            hud: false,
        }
    }
}

/// Tiles kept in memory (on the GPU, about 300 kB each with imagery).
const MAX_TILES: usize = 1200;

pub struct Tile {
    pub mesh: Arc<Mesh>,
    /// Until the GPU has it.
    pub image: Option<Arc<image::RgbaImage>>,
    pub on_gpu: bool,
}

/// What to draw this frame, and what the GPU should take or drop first.
pub struct Frame {
    /// Bumped when everything loaded before is void (another place or source).
    pub generation: u64,
    pub draw: Vec<(TileId, Arc<Mesh>)>,
    pub uploads: Vec<(TileId, Arc<Mesh>, Option<Arc<image::RgbaImage>>)>,
    pub evict: Vec<TileId>,
    /// The GPU reports here the tiles it took.
    pub confirmed: Arc<Mutex<Vec<TileId>>>,
}

pub struct Engine {
    tree: Quadtree,
    loader: Loader,
    recipe: Option<Recipe>,
    pub tiles: HashMap<TileId, Tile>,
    /// Counts changes to `tiles` (loads, evictions, a new recipe): what `height_at` answers
    /// stays the same while this does, so its users can cache.
    pub revision: u64,
    evict: Vec<TileId>,
    generation: u64,
    confirmed: Arc<Mutex<Vec<TileId>>>,
    start: std::time::Instant,
    /// The last failure, for the toolbar.
    pub error: Option<String>,
}

impl Engine {
    pub fn new(ctx: &egui::Context) -> Engine {
        Engine {
            tree: Quadtree::default(),
            loader: Loader::new(ctx.clone()),
            recipe: None,
            tiles: HashMap::new(),
            revision: 0,
            evict: Vec::new(),
            generation: 0,
            confirmed: Arc::default(),
            start: std::time::Instant::now(),
            error: None,
        }
    }

    pub fn busy(&self) -> bool {
        self.loader.busy()
    }

    /// Terrain height (meters above sea level) at a point, from the finest tile loaded there.
    pub fn height_at(&self, lat: f64, lon: f64) -> Option<f32> {
        let frame = self.recipe?.frame;
        for z in (quadtree::ROOT_ZOOM..=22).rev() {
            let (x, y) = tile::lat_lon_to_xy(lat, lon, z);
            let id = TileId::new(z, x as u32, y as u32);
            if let Some(t) = self.tiles.get(&id) {
                let n = t.mesh.n as f64;
                let cols = t.mesh.n as usize + 1;
                let (fx, fy) = ((x - id.x as f64) * n, (y - id.y as f64) * n);
                let (i, j) = ((fx as usize).min(cols - 2), (fy as usize).min(cols - 2));
                let (u, v) = ((fx - i as f64) as f32, (fy - j as f64) as f32);
                let h = |i: usize, j: usize| t.mesh.vertices[j * cols + i].h;
                let a = h(i, j) * (1.0 - u) + h(i + 1, j) * u;
                let b = h(i, j + 1) * (1.0 - u) + h(i + 1, j + 1) * u;
                return Some(a * (1.0 - v) + b * v + frame.h0 as f32);
            }
        }
        None
    }

    /// Take finished loads, choose this frame's tiles for `view`, and ask for the next.
    pub fn update(&mut self, recipe: Recipe, view: &View) -> Frame {
        let now = self.start.elapsed().as_secs_f64();
        if self.recipe != Some(recipe) {
            self.recipe = Some(recipe);
            self.tree = Quadtree::default();
            self.tiles.clear();
            self.revision += 1;
            self.evict.clear();
            self.generation += 1;
            self.error = None;
        }
        for id in std::mem::take(&mut *self.confirmed.lock().unwrap()) {
            if let Some(t) = self.tiles.get_mut(&id) {
                t.on_gpu = true;
                t.image = None;
            }
        }
        // Finished loads, a bounded number a frame.
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_millis() < 4 {
            let Some(l) = self.loader.try_recv() else { break };
            if l.recipe != recipe {
                continue;
            }
            match l.outcome {
                Outcome::Loaded(m, img) => {
                    self.tree.set_state(l.id, State::Ready, Some((m.min_h, m.max_h)));
                    let tile = Tile { mesh: Arc::from(m), image: img.map(Arc::new), on_gpu: false };
                    self.tiles.insert(l.id, tile);
                    self.revision += 1;
                }
                Outcome::NoData => self.tree.set_state(l.id, State::NoData, None),
                Outcome::Failed(e) => {
                    self.tree.set_state(l.id, State::Failed(now), None);
                    // The first error stays until the terrain settings change: one that
                    // changed with every failed tile changed the tooltip under the pointer.
                    self.error.get_or_insert(e);
                }
            }
        }
        let frame = recipe.frame;
        let (lat, lon) = frame.to_lat_lon(view.eye[0], view.eye[1]);
        let ground = self.height_at(lat, lon).map_or(frame.h0, |h| h as f64);
        self.tree.select(&frame, view, ground, now);
        self.loader.want(recipe, &self.tree.requests);

        let mut draw = Vec::with_capacity(self.tree.draw.len());
        let mut uploads = Vec::new();
        let f = self.tree.frame;
        for id in &self.tree.draw {
            if let Some(t) = self.tiles.get_mut(id) {
                draw.push((*id, t.mesh.clone()));
                if !t.on_gpu {
                    uploads.push((*id, t.mesh.clone(), t.image.clone()));
                }
            }
        }
        // Over the budget: drop the tiles the quadtree used longest ago (they load again if
        // wanted). Used, not drawn: a tile fetched ahead out of view, or a parent standing
        // behind its children, is still wanted though never drawn; evicting it would only
        // have it asked for again next frame. Tiles used this frame stay, over budget or not.
        if self.tiles.len() > MAX_TILES {
            let used = |id: &TileId| self.tree.nodes.get(id).map_or(0, |n| n.last_used);
            let mut old: Vec<(u64, TileId)> =
                self.tiles.keys().map(|id| (used(id), *id)).filter(|(u, _)| *u < f).collect();
            old.sort();
            for (_, id) in old.into_iter().take(self.tiles.len() - MAX_TILES) {
                self.tiles.remove(&id);
                self.revision += 1;
                self.tree.set_state(id, State::Unloaded, None);
                self.evict.push(id);
            }
        }
        if f.is_multiple_of(120) {
            for id in self.tree.prune(2000) {
                if self.tiles.remove(&id).is_some() {
                    self.revision += 1;
                    self.evict.push(id);
                }
            }
        }
        Frame {
            generation: self.generation,
            draw,
            uploads,
            evict: std::mem::take(&mut self.evict),
            confirmed: self.confirmed.clone(),
        }
    }
}

/// A camera in the terrain's local frame (meters, z up).
pub struct Camera {
    pub eye: [f64; 3],
    /// Unit vectors.
    pub fwd: [f64; 3],
    pub right: [f64; 3],
    pub up: [f64; 3],
    /// tan of half the vertical field of view.
    pub tan_half_fov: f64,
    /// The view's size in physical pixels.
    pub size: [u32; 2],
    /// The near plane, meters.
    pub near: f32,
}

impl Camera {
    fn aspect(&self) -> f64 {
        self.size[0] as f64 / self.size[1].max(1) as f64
    }

    /// The quadtree's view for a camera `above` meters over the ground, in a scene with
    /// heights exaggerated by `z_scale`.
    pub fn view(&self, above: f64, max_zoom: u8, z_scale: f64) -> View {
        View {
            eye: self.eye,
            fwd: self.fwd,
            right: self.right,
            up: self.up,
            fov_y: 2.0 * self.tan_half_fov.atan(),
            aspect: self.aspect(),
            viewport_h: self.size[1] as f64,
            radius: View::radius_for(above),
            max_zoom: View::max_zoom_for(above).min(max_zoom),
            max_texel_px: 1.25,
            z_scale,
        }
    }

    /// Column-major view-projection with the eye at the origin, reversed depth (1 at the
    /// near plane, 0 at infinity).
    pub fn view_proj(&self) -> [[f32; 4]; 4] {
        let fy = (1.0 / self.tan_half_fov) as f32;
        let fx = fy / self.aspect() as f32;
        let v = |a: [f64; 3], k: f32| [a[0] as f32 * k, a[1] as f32 * k, a[2] as f32 * k];
        let rows = [v(self.right, fx), v(self.up, fy), [0.0; 3], v(self.fwd, 1.0)];
        let w = [0.0, 0.0, self.near, 0.0];
        let mut m = [[0.0; 4]; 4];
        for (r, row) in rows.iter().enumerate() {
            for c in 0..3 {
                m[c][r] = row[c];
            }
            m[3][r] = w[r];
        }
        m
    }
}

impl Engine {
    /// How high the eye (in the scene, heights exaggerated by `z_scale`) is over the
    /// ground loaded under it.
    pub fn above_ground(&self, frame: &tile::Enu, eye: [f64; 3], z_scale: f64) -> f64 {
        let (lat, lon) = frame.to_lat_lon(eye[0], eye[1]);
        let ground = self.height_at(lat, lon).map_or(frame.h0, |h| h as f64);
        eye[2] - (ground - frame.h0) * z_scale
    }
}

/// The GPU scene for a frame's tiles seen by `cam`: fog to `radius`, heights exaggerated
/// by `z_scale` over the frame's base `h0`; `lines` relative to the eye.
#[allow(clippy::too_many_arguments)]
pub fn scene(
    f: &Frame,
    cam: &Camera,
    h0: f64,
    radius: f64,
    z_scale: f32,
    s: &Settings,
    sky: [f32; 3],
    lines: Vec<gpu::LineVertex>,
) -> gpu::Scene {
    let mut tiles: Vec<(TileId, u32, [f32; 3])> =
        f.draw.iter().map(|(id, m)| (*id, m.n, [0, 1, 2].map(|k| (m.anchor[k] - cam.eye[k]) as f32))).collect();
    // Near first: the depth test then skips what is hidden.
    let d2 = |o: &[f32; 3]| o[0] * o[0] + o[1] * o[1] + o[2] * o[2];
    tiles.sort_by(|a, b| d2(&a.2).total_cmp(&d2(&b.2)));
    let r = radius as f32;
    gpu::Scene {
        generation: f.generation,
        globals: gpu::Globals {
            view_proj: cam.view_proj(),
            sky: [sky[0], sky[1], sky[2], 1.0],
            light: [SUN[0], SUN[1], SUN[2], h0 as f32],
            fog: [r * 0.5, r * 0.95, z_scale, if s.imagery == Imagery::None { 1.0 } else { 0.0 }],
            viewport: [cam.size[0] as f32 / 2.0, cam.size[1] as f32 / 2.0, 0.0, 0.0],
        },
        tiles,
        uploads: f.uploads.clone(),
        evict: f.evict.clone(),
        confirmed: f.confirmed.clone(),
        wireframe: s.wireframe,
        lines,
        solid: Vec::new(),
        glow: Vec::new(),
        overlay: false,
        clear: [sky[0] as f64, sky[1] as f64, sky[2] as f64, 1.0],
    }
}

/// Toward the sun (ENU, not a unit vector): terrain and the vehicle are lit from it.
pub const SUN: [f32; 3] = [-0.45, 0.55, 0.7];

/// A scene of the vehicle alone, to be copied over what egui drew (no terrain).
pub fn overlay_scene(
    cam: &Camera,
    solid: Vec<gpu::MeshVertex>,
    glow: Vec<gpu::MeshVertex>,
    outline_px: f32,
) -> gpu::Scene {
    gpu::Scene {
        generation: 0,
        globals: gpu::Globals {
            view_proj: cam.view_proj(),
            sky: [0.0; 4],
            light: [SUN[0], SUN[1], SUN[2], 0.0],
            // No fog.
            fog: [f32::MAX / 4.0, f32::MAX / 2.0, 1.0, 0.0],
            viewport: [cam.size[0] as f32 / 2.0, cam.size[1] as f32 / 2.0, outline_px, 0.0],
        },
        tiles: Vec::new(),
        uploads: Vec::new(),
        evict: Vec::new(),
        confirmed: Default::default(),
        wireframe: false,
        lines: Vec::new(),
        solid,
        glow,
        overlay: true,
        clear: [0.0; 4],
    }
}

/// Vehicle attitude (roll, pitch, yaw in degrees; ArduPilot ZYX order) to `(fwd, right, up)`
/// unit vectors in ENU (`[East, North, Up]`).
pub fn attitude_basis(roll_deg: f64, pitch_deg: f64, yaw_deg: f64) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let (sr, cr) = roll_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let ned_to_enu = |v: [f64; 3]| [v[1], v[0], -v[2]];
    let fwd = ned_to_enu([cy * cp, sy * cp, -sp]);
    let right = ned_to_enu([cy * sp * sr - sy * cr, sy * sp * sr + cy * cr, cp * sr]);
    let up = ned_to_enu([-(cy * sp * cr + sy * sr), -(sy * sp * cr - cy * sr), -cp * cr]);
    (fwd, right, up)
}

/// Terrain choices laid out for a menu, for the 3D view or (`is_hud`) the HUD: on/off, then
/// elevation and imagery as radio lists (a dropdown would close the menu), and wireframe.
/// The loading and error marks stay in the toolbar ([`status`]).
pub fn menu_items(ui: &mut egui::Ui, t: &mut Settings, is_hud: bool, gpu: bool) {
    let (show, tip) = if is_hud {
        (&mut t.hud, "Terrain seen from the vehicle's position and attitude behind the HUD")
    } else {
        (&mut t.show, "Elevation and imagery under the flight, out to the horizon")
    };
    ui.checkbox(show, "Terrain").on_hover_text(tip);
    let on = *show;
    ui.add_enabled_ui(on, |ui| {
        elevation_choice(
            ui,
            t,
            "Terrarium: AWS terrain tiles (10–30 m). SRTM: ArduPilot's terrain server, the data the vehicle \
             itself uses, near the camera (distant terrain is Terrarium either way)",
        );
        if gpu {
            ui.label(egui::RichText::new("Imagery").weak());
            for i in Imagery::ALL {
                ui.radio_value(&mut t.imagery, i, i.label());
            }
            ui.checkbox(&mut t.wireframe, "Wireframe");
        } else {
            ui.label(egui::RichText::new("wireframe (this graphics renderer can't draw surfaces)").weak().small());
        }
    });
}

/// The elevation source, as a radio list for a menu: one setting, shared by the 3D view, the
/// HUD and the map's vertical profile.
pub fn elevation_choice(ui: &mut egui::Ui, t: &mut Settings, tip: &str) {
    ui.label(egui::RichText::new("Elevation").weak()).on_hover_text(tip);
    for e in Elevation::ALL {
        ui.radio_value(&mut t.elevation, e, e.label());
    }
}

/// Terrain loading (a spinner) and load errors (a warning mark), for a toolbar.
pub fn status(ui: &mut egui::Ui, engine: Option<&Engine>) {
    if let Some(e) = engine {
        // The spinner's place is kept while idle, so the warning beside it doesn't move from
        // under the pointer as loads come and go (every frame, during playback).
        let size = ui.spacing().interact_size.y;
        if e.busy() {
            ui.add_sized([size, size], egui::Spinner::new()).on_hover_text("Loading terrain");
        } else {
            ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        }
        if let Some(err) = &e.error {
            let h = ui.text_style_height(&egui::TextStyle::Body);
            crate::util::warn_icon(ui, h)
                .on_hover_text(format!("Some terrain could not be loaded; it will be retried shortly: {err}"));
        }
    }
}

/// Draw terrain mesh grid lines on egui's painter (used without wgpu), fading out toward `view_radius`.
pub fn draw_wireframe(
    painter: &egui::Painter,
    rect: egui::Rect,
    tf: &Frame,
    cam: &Camera,
    view_radius: f64,
    z_scale: f32,
) {
    let c = rect.center();
    let focal = rect.height() as f64 / (2.0 * cam.tan_half_fov);
    let near = cam.near as f64;
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let depth = |p: [f64; 3]| dot(sub(p, cam.eye), cam.fwd);
    let project = |p: [f64; 3]| -> Option<egui::Pos2> {
        let v = sub(p, cam.eye);
        let z = dot(v, cam.fwd);
        if z < near {
            return None;
        }
        Some(egui::pos2(c.x + (focal * dot(v, cam.right) / z) as f32, c.y - (focal * dot(v, cam.up) / z) as f32))
    };
    let segment = |a: [f64; 3], b: [f64; 3]| -> Option<[egui::Pos2; 2]> {
        let (za, zb) = (depth(a), depth(b));
        if za < near && zb < near {
            return None;
        }
        let cut = |p: [f64; 3], q: [f64; 3], zp: f64, zq: f64| {
            let t = ((near * 1.001 - zp) / (zq - zp)).clamp(0.0, 1.0);
            [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t]
        };
        let a2 = if za < near { cut(a, b, za, zb) } else { a };
        let b2 = if zb < near { cut(b, a, zb, za) } else { b };
        Some([project(a2)?, project(b2)?])
    };
    let wire = |a: f32| egui::Color32::from_rgba_unmultiplied(110, 170, 130, (a * 140.0) as u8);
    let r = view_radius.max(1.0);
    for (_, m) in &tf.draw {
        let cols = m.n as usize + 1;
        let step = (m.n / mesh::WIRE_LINES).max(1) as usize;
        let at = |i: usize, j: usize| {
            let v = m.vertices[j * cols + i];
            let z = v.pos[2] as f64 + m.anchor[2] + (z_scale as f64 - 1.0) * v.h as f64;
            [v.pos[0] as f64 + m.anchor[0], v.pos[1] as f64 + m.anchor[1], z]
        };
        let fade = |p: [f64; 3]| {
            let v = sub(p, cam.eye);
            let d = dot(v, v).sqrt() / r;
            (1.0 - d).clamp(0.0, 1.0) as f32
        };
        for j in (0..cols).step_by(step) {
            for i in (0..cols - 1).step_by(step) {
                let i2 = (i + step).min(cols - 1);
                let (a, b) = (at(i, j), at(i2, j));
                if let Some(ab) = segment(a, b) {
                    painter.line_segment(ab, egui::Stroke::new(1.0, wire(fade(a))));
                }
                let (a, b) = (at(j, i), at(j, i2));
                if let Some(ab) = segment(a, b) {
                    painter.line_segment(ab, egui::Stroke::new(1.0, wire(fade(a))));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::attitude_basis;

    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    }
    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    #[test]
    fn attitude_basis_orientation_and_orthonormality() {
        // Level, facing north: fwd = +N, right = +E, up = +U.
        let (f, r, u) = attitude_basis(0.0, 0.0, 0.0);
        assert!(close(f, [0.0, 1.0, 0.0]), "{f:?}");
        assert!(close(r, [1.0, 0.0, 0.0]), "{r:?}");
        assert!(close(u, [0.0, 0.0, 1.0]), "{u:?}");

        // Yaw 90° east: fwd = +E, right = -N, up = +U.
        let (f, r, u) = attitude_basis(0.0, 0.0, 90.0);
        assert!(close(f, [1.0, 0.0, 0.0]), "{f:?}");
        assert!(close(r, [0.0, -1.0, 0.0]), "{r:?}");
        assert!(close(u, [0.0, 0.0, 1.0]), "{u:?}");

        // Pitch +10° up, facing north: nose tilts up (+Z).
        let (f, r, u) = attitude_basis(0.0, 10.0, 0.0);
        assert!((f[2] - 10f64.to_radians().sin()).abs() < 1e-6, "{f:?}");
        assert!(close(r, [1.0, 0.0, 0.0]), "{r:?}");
        assert!(u[1] < 0.0 && u[2] > 0.0, "{u:?}");

        // Roll +10° right wing down, facing north: right points down (-Z).
        let (f, r, u) = attitude_basis(10.0, 0.0, 0.0);
        assert!(close(f, [0.0, 1.0, 0.0]), "{f:?}");
        assert!((r[2] + 10f64.to_radians().sin()).abs() < 1e-6, "{r:?}");
        assert!(u[0] > 0.0 && u[2] > 0.0, "{u:?}");

        // Orthonormality and right-handedness (right × fwd == up) for an arbitrary attitude.
        let (f, r, u) = attitude_basis(23.0, -12.0, 137.0);
        assert!((dot(f, f) - 1.0).abs() < 1e-9);
        assert!((dot(r, r) - 1.0).abs() < 1e-9);
        assert!((dot(u, u) - 1.0).abs() < 1e-9);
        assert!(dot(f, r).abs() < 1e-9);
        assert!(dot(f, u).abs() < 1e-9);
        assert!(dot(r, u).abs() < 1e-9);
        assert!(close(cross(r, f), u), "right × fwd should equal up");
    }
}
