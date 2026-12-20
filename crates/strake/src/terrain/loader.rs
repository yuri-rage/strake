//! Loads tiles on worker threads, best request first: elevation, then imagery, then the
//! mesh. The wanted list is replaced every frame, so a tile no longer wanted before a worker
//! reaches it is never fetched.

use super::mesh::{self, Mesh};
use super::quadtree::Request;
use super::source::{self, Elevation, Imagery};
use super::tile::{Enu, TileId};
use std::collections::HashSet;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};

const WORKERS: usize = 6;

/// What makes tiles: change any of it and everything is loaded again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    pub frame: Enu,
    pub elevation: Elevation,
    pub imagery: Imagery,
}

pub enum Outcome {
    Loaded(Box<Mesh>, Option<image::RgbaImage>),
    /// The source has nothing here.
    NoData,
    Failed(String),
}

pub struct Loaded {
    pub id: TileId,
    pub recipe: Recipe,
    pub outcome: Outcome,
}

struct Shared {
    wanted: Vec<Request>,
    in_flight: HashSet<TileId>,
    recipe: Option<Recipe>,
    stop: bool,
}

pub struct Loader {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    rx: mpsc::Receiver<Loaded>,
}

impl Loader {
    pub fn new(ctx: egui::Context) -> Loader {
        let shared = Arc::new((
            Mutex::new(Shared { wanted: Vec::new(), in_flight: HashSet::new(), recipe: None, stop: false }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel();
        for _ in 0..WORKERS {
            let (shared, tx, ctx) = (shared.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || work(&shared, &tx, &ctx));
        }
        Loader { shared, rx }
    }

    /// The tiles wanted now, best first, and how to make them.
    pub fn want(&self, recipe: Recipe, wanted: &[Request]) {
        let (m, cv) = &*self.shared;
        let mut s = m.lock().unwrap();
        if s.recipe != Some(recipe) {
            s.recipe = Some(recipe);
            s.in_flight.clear();
        }
        let s = &mut *s;
        s.wanted.clear();
        s.wanted.extend(wanted.iter().filter(|r| !s.in_flight.contains(&r.id)).copied());
        // Called every frame: wake the workers only when there is something to load.
        if !s.wanted.is_empty() {
            cv.notify_all();
        }
    }

    pub fn try_recv(&self) -> Option<Loaded> {
        let l = self.rx.try_recv().ok()?;
        // A load for an older recipe: `in_flight` was cleared for the new one and may hold
        // this id again, now loading for the new recipe.
        let mut s = self.shared.0.lock().unwrap();
        if s.recipe == Some(l.recipe) {
            s.in_flight.remove(&l.id);
        }
        drop(s);
        Some(l)
    }

    pub fn busy(&self) -> bool {
        let s = self.shared.0.lock().unwrap();
        !s.wanted.is_empty() || !s.in_flight.is_empty()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        let (m, cv) = &*self.shared;
        m.lock().unwrap().stop = true;
        cv.notify_all();
    }
}

fn work(shared: &(Mutex<Shared>, Condvar), tx: &mpsc::Sender<Loaded>, ctx: &egui::Context) {
    let (m, cv) = shared;
    loop {
        let (id, recipe) = {
            let mut s = m.lock().unwrap();
            loop {
                if s.stop {
                    return;
                }
                if let (false, Some(r)) = (s.wanted.is_empty(), s.recipe) {
                    let id = s.wanted.remove(0).id;
                    s.in_flight.insert(id);
                    break (id, r);
                }
                s = cv.wait(s).unwrap();
            }
        };
        let outcome = load(id, &recipe);
        if tx.send(Loaded { id, recipe, outcome }).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn load(id: TileId, r: &Recipe) -> Outcome {
    let n = mesh::grid_for(id);
    let (lats, lons) = mesh::grid_lat_lons(id, n);
    let heights = match source::heights(r.elevation, id, &lats, &lons) {
        Ok(h) => h,
        Err(e) => return Outcome::Failed(format!("elevation: {e}")),
    };
    let image = if id.z > r.imagery.max_zoom() {
        return Outcome::NoData;
    } else {
        match source::imagery(r.imagery, id) {
            Ok(Some(img)) => Some(img),
            Ok(None) if r.imagery != Imagery::None => return Outcome::NoData,
            Ok(None) => None,
            Err(e) => return Outcome::Failed(format!("imagery: {e}")),
        }
    };
    Outcome::Loaded(Box::new(mesh::build(id, n, &heights, &r.frame)), image)
}
