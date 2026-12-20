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

/// The terrain choices in the 3D view's toolbar, kept between runs.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub show: bool,
    pub elevation: Elevation,
    pub imagery: Imagery,
    pub wireframe: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { show: true, elevation: Elevation::Terrarium, imagery: Imagery::Satellite, wireframe: false }
    }
}

/// Tiles kept in memory (on the GPU, about 300 kB each with imagery).
const MAX_TILES: usize = 1200;

pub struct Tile {
    pub mesh: Arc<Mesh>,
    /// Until the GPU has it.
    pub image: Option<Arc<image::RgbaImage>>,
    pub on_gpu: bool,
    pub last_drawn: u64,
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
                    let tile = Tile { mesh: Arc::from(m), image: img.map(Arc::new), on_gpu: false, last_drawn: 0 };
                    self.tiles.insert(l.id, tile);
                }
                Outcome::NoData => self.tree.set_state(l.id, State::NoData, None),
                Outcome::Failed(e) => {
                    self.tree.set_state(l.id, State::Failed(now), None);
                    self.error = Some(e);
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
                t.last_drawn = f;
                draw.push((*id, t.mesh.clone()));
                if !t.on_gpu {
                    uploads.push((*id, t.mesh.clone(), t.image.clone()));
                }
            }
        }
        // Over the budget: drop the tiles drawn longest ago (they load again if wanted).
        if self.tiles.len() > MAX_TILES {
            let mut old: Vec<(u64, TileId)> =
                self.tiles.iter().filter(|(_, t)| t.last_drawn < f).map(|(id, t)| (t.last_drawn, *id)).collect();
            old.sort();
            for (_, id) in old.into_iter().take(self.tiles.len() - MAX_TILES) {
                self.tiles.remove(&id);
                self.tree.set_state(id, State::Unloaded, None);
                self.evict.push(id);
            }
        }
        if f.is_multiple_of(120) {
            for id in self.tree.prune(2000) {
                if self.tiles.remove(&id).is_some() {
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
