//! Which tiles to draw and which to load, after TitanPlanner's terrain (itself Google
//! Earth's approach):
//! - from coarse roots, a tile is split while one of its imagery pixels would cover more
//!   than about a pixel on screen, so detail follows what the camera sees;
//! - a tile is replaced by its children only once all four are ready, so there are never
//!   holes; the parent stands in while they load;
//! - loads are ranked by distance relative to tile size and by angle from the view's
//!   center: coarse coverage first, then refining from the middle of the screen out.
//!   Tiles outside the view are fetched coarser, so turning never shows holes.

use super::tile::{self, Enu, TileId};
use std::collections::HashMap;

pub const ROOT_ZOOM: u8 = 9;
/// Out of view, tiles are wanted this many times coarser.
const PREFETCH: f64 = 4.0;
/// Priority penalty for tiles out of view.
const OUT_OF_VIEW: f64 = 8.0;
const MAX_REQUESTS: usize = 256;
/// A failed tile is asked for again after this long.
const RETRY_S: f64 = 30.0;

/// The camera, in the scene's local frame (meters).
#[derive(Clone, Debug)]
pub struct View {
    pub eye: [f64; 3],
    /// Unit vectors.
    pub fwd: [f64; 3],
    pub right: [f64; 3],
    pub up: [f64; 3],
    /// Vertical field of view (radians) and width / height.
    pub fov_y: f64,
    pub aspect: f64,
    pub viewport_h: f64,
    /// Terrain beyond this is not drawn (it is fogged out before it).
    pub radius: f64,
    pub max_zoom: u8,
    /// Split until one imagery pixel covers at most this many screen pixels.
    pub max_texel_px: f64,
    /// Heights in the scene are exaggerated by this over the frame's base, as drawn: tiles
    /// are measured where they appear.
    pub z_scale: f64,
}

impl View {
    /// How far terrain should reach for a camera this high above the ground: past the
    /// horizon, 30 to 150 km.
    pub fn radius_for(height: f64) -> f64 {
        let horizon = (2.0 * 6_371_000.0 * height.max(1.0)).sqrt();
        (horizon * 1.2).clamp(30_000.0, 150_000.0)
    }
    /// The finest imagery zoom for a camera this high above the ground.
    pub fn max_zoom_for(height: f64) -> u8 {
        if height < 100.0 {
            19
        } else if height < 500.0 {
            18
        } else {
            17
        }
    }
    fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    /// Whether any of `pts` can be in view: false only when all are beyond one edge.
    fn sees<const N: usize>(&self, pts: &[[f64; 3]; N]) -> bool {
        let th = (self.fov_y / 2.0).tan();
        let tw = th * self.aspect;
        let rel = |p: &[f64; 3]| {
            let d = [p[0] - self.eye[0], p[1] - self.eye[1], p[2] - self.eye[2]];
            (Self::dot(d, self.right), Self::dot(d, self.up), Self::dot(d, self.fwd))
        };
        // On the stack: this runs for every node visited, every frame.
        let r: [(f64, f64, f64); N] = pts.map(|p| rel(&p));
        let all = |f: &dyn Fn(&(f64, f64, f64)) -> bool| r.iter().all(f);
        !(all(&|p| p.2 <= 0.0)
            || all(&|p| p.0 > p.2 * tw)
            || all(&|p| p.0 < -p.2 * tw)
            || all(&|p| p.1 > p.2 * th)
            || all(&|p| p.1 < -p.2 * th))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Never asked for, or dropped.
    Unloaded,
    /// Built and drawable.
    Ready,
    /// The source has nothing here; its parent stands in for good.
    NoData,
    /// Failed (network); asked for again after `RETRY_S`.
    Failed(f64),
}

#[derive(Clone, Debug)]
pub struct Node {
    pub state: State,
    /// Height range of its terrain, once known.
    pub heights: Option<(f32, f32)>,
    pub last_used: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub id: TileId,
    /// Lower first.
    pub priority: f64,
}

#[derive(Default)]
pub struct Quadtree {
    pub nodes: HashMap<TileId, Node>,
    pub draw: Vec<TileId>,
    pub requests: Vec<Request>,
    pub frame: u64,
}

impl Quadtree {
    fn node(&mut self, id: TileId) -> &mut Node {
        self.nodes.entry(id).or_insert(Node { state: State::Unloaded, heights: None, last_used: 0 })
    }

    pub fn set_state(&mut self, id: TileId, state: State, heights: Option<(f32, f32)>) {
        let n = self.node(id);
        n.state = state;
        if heights.is_some() {
            n.heights = heights;
        }
    }

    /// Choose this frame's tiles. `ground` is the terrain height near the camera, used for
    /// tiles not loaded yet; `now` is in seconds.
    pub fn select(&mut self, f: &Enu, v: &View, ground: f64, now: f64) {
        self.frame += 1;
        self.draw.clear();
        self.requests.clear();
        let (lat, lon) = f.to_lat_lon(v.eye[0], v.eye[1]);
        let d_lat = v.radius / 111_320.0;
        let d_lon = v.radius / (111_320.0 * lat.to_radians().cos().max(0.05));
        let (x0, y0) = tile::lat_lon_to_xy((lat + d_lat).min(85.0), lon - d_lon, ROOT_ZOOM);
        let (x1, y1) = tile::lat_lon_to_xy((lat - d_lat).max(-85.0), lon + d_lon, ROOT_ZOOM);
        let n = tile::count(ROOT_ZOOM) as i64;
        for x in x0.floor() as i64..=x1.floor() as i64 {
            for y in (y0.floor() as i64).max(0)..=(y1.floor() as i64).min(n - 1) {
                self.visit(TileId::new(ROOT_ZOOM, x.rem_euclid(n) as u32, y as u32), f, v, ground, now);
            }
        }
        self.requests.sort_by(|a, b| a.priority.total_cmp(&b.priority));
        self.requests.truncate(MAX_REQUESTS);
    }

    /// Distance from the camera to the tile's box, whether it can be in view, and its size;
    /// `None` when it is wholly beyond the view radius.
    fn measure(&self, id: TileId, f: &Enu, v: &View, ground: f64) -> Option<(f64, bool, f64)> {
        let (h0, h1) =
            self.nodes.get(&id).and_then(|n| n.heights).map_or((ground, ground), |(a, b)| (a as f64, b as f64));
        let (n, s, w, e) = id.bounds();
        let (clat, clon) = id.center();
        let mut pts = [[0.0; 3]; 18];
        for (k, p) in pts.iter_mut().enumerate() {
            let (la, lo, h) = ([n, clat, s][k / 6], [w, clon, e][k / 2 % 3], [h0, h1][k % 2]);
            *p = f.to_local(la, lo, h);
            p[2] += (v.z_scale - 1.0) * (h - f.h0);
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in &pts {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let d: f64 = (0..3).map(|k| (lo[k] - v.eye[k]).max(v.eye[k] - hi[k]).max(0.0).powi(2)).sum::<f64>().sqrt();
        (d <= v.radius).then(|| (d, v.sees(&pts), id.size_m()))
    }

    fn visit(&mut self, id: TileId, f: &Enu, v: &View, ground: f64, now: f64) {
        self.retry(id, now);
        let frame = self.frame;
        self.node(id).last_used = frame;
        let Some((dist, in_view, size)) = self.measure(id, f, v, ground) else { return };
        let texel_px = size / 256.0 * v.viewport_h / (2.0 * dist.max(1.0) * (v.fov_y / 2.0).tan());
        let limit = if in_view { v.max_texel_px } else { v.max_texel_px * PREFETCH };
        let no_children = (0..4).all(|k| self.nodes.get(&id.child(k)).is_some_and(|c| c.state == State::NoData));
        if id.z < v.max_zoom && texel_px > limit && !no_children {
            // Children beyond the radius are never drawn, so they needn't be ready; nor
            // those with no data, when this tile can't stand in itself.
            let ready = self.state(id) == State::Ready;
            let mut all_ready = true;
            for k in 0..4 {
                let c = id.child(k);
                self.retry(c, now);
                self.node(c).last_used = frame;
                match self.state(c) {
                    State::Ready => {}
                    State::NoData if !ready => {}
                    _ => {
                        if self.measure(c, f, v, ground).is_some() {
                            all_ready = false;
                        }
                    }
                }
            }
            if all_ready {
                for k in 0..4 {
                    self.visit(id.child(k), f, v, ground, now);
                }
                return;
            }
            // This tile stands in while its children load; they are asked for once it is
            // drawable, so coverage comes coarse first.
            self.use_tile(id, in_view, dist, size, v);
            if !ready {
                return;
            }
            for k in 0..4 {
                let c = id.child(k);
                if self.state(c) == State::Unloaded {
                    if let Some((d, iv, s)) = self.measure(c, f, v, ground) {
                        self.request(c, iv, d, s, v);
                    }
                }
            }
            return;
        }
        self.use_tile(id, in_view, dist, size, v);
    }

    fn state(&self, id: TileId) -> State {
        self.nodes.get(&id).map_or(State::Unloaded, |n| n.state)
    }

    fn retry(&mut self, id: TileId, now: f64) {
        if let Some(n) = self.nodes.get_mut(&id) {
            if matches!(n.state, State::Failed(at) if now >= at + RETRY_S) {
                n.state = State::Unloaded;
            }
        }
    }

    fn use_tile(&mut self, id: TileId, in_view: bool, dist: f64, size: f64, v: &View) {
        match self.state(id) {
            State::Ready => {
                if in_view {
                    self.draw.push(id);
                }
            }
            State::Unloaded => self.request(id, in_view, dist, size, v),
            _ => {}
        }
    }

    fn request(&mut self, id: TileId, in_view: bool, dist: f64, size: f64, _v: &View) {
        // Distance in tile sizes (coarse and near first), plus a little per level.
        let mut p = dist / size + 0.1 * (id.z - ROOT_ZOOM) as f64;
        if !in_view {
            p += OUT_OF_VIEW;
        }
        self.requests.push(Request { id, priority: p });
    }

    /// Forget tiles not used for `frames` frames, except those `keep` says to; returns them.
    pub fn prune(&mut self, frames: u64) -> Vec<TileId> {
        let old: Vec<TileId> = self
            .nodes
            .iter()
            .filter(|(_, n)| self.frame.saturating_sub(n.last_used) > frames)
            .map(|(k, _)| *k)
            .collect();
        for k in &old {
            self.nodes.remove(k);
        }
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(f: &Enu, height: f64) -> View {
        let _ = f;
        // Looking north and 30° down.
        let (s, c) = (30f64).to_radians().sin_cos();
        View {
            eye: [0.0, 0.0, height],
            fwd: [0.0, c, -s],
            right: [1.0, 0.0, 0.0],
            up: [0.0, s, c],
            fov_y: 1.0,
            aspect: 1.5,
            viewport_h: 600.0,
            radius: View::radius_for(height),
            max_zoom: View::max_zoom_for(height),
            max_texel_px: 1.25,
            z_scale: 1.0,
        }
    }

    /// With heights exaggerated, a tile is measured where it is drawn: a mountain tile under
    /// a camera at 20 km reads nearer with its 3 km peak shown 5× as tall.
    #[test]
    fn tiles_measured_at_exaggerated_heights() {
        let f = Enu::new(30.0, -97.0, 0.0);
        let mut q = Quadtree::default();
        let id = TileId::new(12, 941, 1693);
        q.set_state(id, State::Ready, Some((0.0, 3000.0)));
        let (lat, lon) = id.center();
        let p = f.to_local(lat, lon, 0.0);
        let mut v = view(&f, 20_000.0);
        v.eye = [p[0], p[1], 20_000.0];
        let flat = q.measure(id, &f, &v, 0.0).unwrap().0;
        v.z_scale = 5.0;
        let tall = q.measure(id, &f, &v, 0.0).unwrap().0;
        assert!((flat - 17_000.0).abs() < 500.0 && (tall - 5_000.0).abs() < 500.0, "{flat} {tall}");
    }

    #[test]
    fn coarse_first_then_refined_without_holes() {
        let f = Enu::new(30.0, -97.0, 0.0);
        let v = view(&f, 300.0);
        let mut q = Quadtree::default();
        q.select(&f, &v, 0.0, 0.0);
        // Nothing loaded: only roots are asked for, nothing drawn.
        assert!(q.draw.is_empty());
        assert!(!q.requests.is_empty() && q.requests.iter().all(|r| r.id.z == ROOT_ZOOM));
        // Roots ready: drawn, and their children asked for, nearest first.
        let roots: Vec<TileId> = q.requests.iter().map(|r| r.id).collect();
        for r in &roots {
            q.set_state(*r, State::Ready, Some((0.0, 10.0)));
        }
        q.select(&f, &v, 0.0, 1.0);
        assert!(!q.draw.is_empty() && q.draw.iter().all(|t| t.z == ROOT_ZOOM));
        assert!(q.requests.iter().any(|r| r.id.z == ROOT_ZOOM + 1));
        // Load everything asked for, repeatedly: detail grows near the camera, and every
        // frame draws a set of tiles that never overlap.
        for round in 0..12 {
            let ids: Vec<TileId> = q.requests.iter().map(|r| r.id).collect();
            for id in ids {
                q.set_state(id, State::Ready, Some((0.0, 10.0)));
            }
            q.select(&f, &v, 0.0, 2.0 + round as f64);
            for a in &q.draw {
                for b in &q.draw {
                    assert!(a == b || (a.ancestor(b.z) != *b && b.ancestor(a.z) != *a), "{a:?} overlaps {b:?}");
                }
            }
        }
        let finest = q.draw.iter().map(|t| t.z).max().unwrap();
        assert!(finest >= 15, "finest zoom drawn {finest}");
        // The ground at the view's center (300 m up, 30° down: 520 m ahead) is among the
        // finest drawn.
        let (la, lo) = f.to_lat_lon(0.0, 300.0 / 30f64.to_radians().tan());
        let (x, y) = tile::lat_lon_to_xy(la, lo, finest);
        let under = TileId::new(finest, x as u32, y as u32);
        assert!(q.draw.iter().any(|t| under.ancestor(t.z) == *t && t.z + 2 >= finest));
    }

    #[test]
    fn a_failed_tile_waits_then_is_asked_again() {
        let f = Enu::new(30.0, -97.0, 0.0);
        let v = view(&f, 300.0);
        let mut q = Quadtree::default();
        q.select(&f, &v, 0.0, 0.0);
        let first = q.requests[0].id;
        q.set_state(first, State::Failed(0.0), None);
        q.select(&f, &v, 0.0, 1.0);
        assert!(!q.requests.iter().any(|r| r.id == first));
        q.select(&f, &v, 0.0, 31.0);
        assert!(q.requests.iter().any(|r| r.id == first));
    }

    #[test]
    fn view_radius_and_frustum() {
        assert_eq!(View::radius_for(10.0), 30_000.0);
        assert_eq!(View::radius_for(5_000.0), 150_000.0);
        let f = Enu::new(30.0, -97.0, 0.0);
        let v = view(&f, 300.0);
        assert!(v.sees(&[[0.0, 1000.0, 0.0]]));
        assert!(!v.sees(&[[0.0, -1000.0, 0.0]]), "behind");
        assert!(!v.sees(&[[5000.0, 1000.0, 0.0]]), "far to the right");
    }
}
