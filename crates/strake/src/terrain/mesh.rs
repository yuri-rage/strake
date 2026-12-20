//! A tile's geometry: an (n+1) × (n+1) height grid, about one cell per 30 m of elevation
//! data (4 to 32 cells a side), with skirts hanging below its edges to hide cracks where it
//! meets a neighbor of another detail level. Tiles with the same n share their indices.

use super::tile::{Enu, TileId};

pub const MIN_GRID: u32 = 4;
pub const MAX_GRID: u32 = 32;

/// One vertex, as the GPU reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    /// Local meters from the tile's anchor.
    pub pos: [f32; 3],
    /// Height above the scene's base (meters): the vertical exaggeration scales this.
    pub h: f32,
    pub uv: [f32; 2],
    pub normal: [f32; 3],
}

impl Vertex {
    pub fn bytes(v: &[Vertex]) -> &[u8] {
        // SAFETY: Vertex is repr(C) of f32s only, with no padding.
        unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
    }
}

/// Grid cells a side for a tile: about one per 30 m sample, a power of two.
pub fn grid_for(id: TileId) -> u32 {
    let size = id.size_m();
    let mut n = MIN_GRID;
    while n < MAX_GRID && size / n as f64 > 30.0 {
        n *= 2;
    }
    n
}

/// Latitudes of the grid's rows (north to south) and longitudes of its columns.
pub fn grid_lat_lons(id: TileId, n: u32) -> (Vec<f64>, Vec<f64>) {
    let f = |k: u32| k as f64 / n as f64;
    let lats = (0..=n).map(|k| super::tile::y_to_lat(id.y as f64 + f(k), id.z)).collect();
    let lons = (0..=n).map(|k| super::tile::x_to_lon(id.x as f64 + f(k), id.z)).collect();
    (lats, lons)
}

pub struct Mesh {
    pub n: u32,
    /// The local position of the tile's center: vertices are offsets from it.
    pub anchor: [f64; 3],
    /// Grid vertices ((n+1)² from the north-west corner), then the skirts.
    pub vertices: Vec<Vertex>,
    pub min_h: f32,
    pub max_h: f32,
}

pub fn build(id: TileId, n: u32, heights: &[f32], frame: &Enu) -> Mesh {
    let (lats, lons) = grid_lat_lons(id, n);
    let cols = (n + 1) as usize;
    let (clat, clon) = id.center();
    let anchor = frame.to_local(clat, clon, frame.h0);
    let mut vertices = Vec::with_capacity(cols * cols + 4 * cols);
    for (j, &la) in lats.iter().enumerate() {
        for (i, &lo) in lons.iter().enumerate() {
            let h = heights[j * cols + i] as f64;
            let p = frame.to_local(la, lo, h);
            vertices.push(Vertex {
                pos: [(p[0] - anchor[0]) as f32, (p[1] - anchor[1]) as f32, (p[2] - anchor[2]) as f32],
                h: (h - frame.h0) as f32,
                uv: [i as f32 / n as f32, j as f32 / n as f32],
                normal: [0.0, 0.0, 1.0],
            });
        }
    }
    // Normals from the neighbors on either side.
    let at = |i: usize, j: usize| vertices[j * cols + i].pos;
    let mut normals = Vec::with_capacity(cols * cols);
    for j in 0..cols {
        for i in 0..cols {
            let (a, b) = (at(i.saturating_sub(1), j), at((i + 1).min(cols - 1), j));
            let (c, d) = (at(i, (j + 1).min(cols - 1)), at(i, j.saturating_sub(1)));
            let dx = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let dy = [d[0] - c[0], d[1] - c[1], d[2] - c[2]];
            let nrm = [dx[1] * dy[2] - dx[2] * dy[1], dx[2] * dy[0] - dx[0] * dy[2], dx[0] * dy[1] - dx[1] * dy[0]];
            let l = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt().max(1e-9);
            normals.push([nrm[0] / l, nrm[1] / l, nrm[2] / l]);
        }
    }
    for (v, nrm) in vertices.iter_mut().zip(normals) {
        v.normal = nrm;
    }
    // Skirts: each edge again, lowered.
    let drop = (id.size_m() as f32 * 0.05).max(20.0);
    let edges = [
        (0..cols).collect::<Vec<_>>(),
        (0..cols).map(|i| (cols - 1) * cols + i).collect(),
        (0..cols).map(|j| j * cols).collect(),
        (0..cols).map(|j| j * cols + cols - 1).collect(),
    ];
    for e in edges {
        for k in e {
            let mut v = vertices[k];
            v.pos[2] -= drop;
            v.h -= drop;
            vertices.push(v);
        }
    }
    let (min_h, max_h) = heights.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), &h| (a.min(h), b.max(h)));
    Mesh { n, anchor, vertices, min_h, max_h }
}

/// Triangle indices for a grid of `n` cells a side, with its skirts.
pub fn triangles(n: u32) -> Vec<u32> {
    let cols = n + 1;
    let g = |i: u32, j: u32| j * cols + i;
    let mut out = Vec::with_capacity((n * n * 6 + 4 * n * 6) as usize);
    for j in 0..n {
        for i in 0..n {
            let (a, b, c, d) = (g(i, j), g(i + 1, j), g(i, j + 1), g(i + 1, j + 1));
            out.extend([a, c, b, b, c, d]);
        }
    }
    // Each skirt: the edge's grid vertices with their lowered copies.
    let base = cols * cols;
    let edges: [Vec<u32>; 4] = [
        (0..cols).map(|i| g(i, 0)).collect(),
        (0..cols).map(|i| g(i, n)).collect(),
        (0..cols).map(|j| g(0, j)).collect(),
        (0..cols).map(|j| g(n, j)).collect(),
    ];
    for (e, edge) in edges.iter().enumerate() {
        let s = base + e as u32 * cols;
        for k in 0..n as usize {
            let (a, b) = (edge[k], edge[k + 1]);
            let (la, lb) = (s + k as u32, s + k as u32 + 1);
            // Both windings: skirts are seen from either side.
            out.extend([a, la, b, b, la, lb, a, b, la, b, lb, la]);
        }
    }
    out
}

/// Line indices for the wireframe: every few grid lines (about 8 a side, so distant tiles
/// don't merge into a sheet), following the terrain between them.
pub fn lines(n: u32) -> Vec<u32> {
    let cols = n + 1;
    let g = |i: u32, j: u32| j * cols + i;
    let step = (n / WIRE_LINES).max(1);
    let mut out = Vec::new();
    for j in (0..=n).step_by(step as usize) {
        for i in 0..n {
            out.extend([g(i, j), g(i + 1, j)]);
            out.extend([g(j, i), g(j, i + 1)]);
        }
    }
    out
}

/// Wireframe lines a tile side.
pub const WIRE_LINES: u32 = 8;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_and_indices() {
        let f = Enu::new(30.0, -97.0, 100.0);
        let (x, y) = super::super::tile::lat_lon_to_xy(30.0, -97.0, 14);
        let id = TileId::new(14, x as u32, y as u32);
        let n = grid_for(id);
        assert_eq!(n, 32, "a 2.1 km tile: 32 cells of 66 m");
        assert_eq!(grid_for(TileId::new(18, 0, 1 << 17)), 8, "a 153 m tile at the equator");
        let cols = (n + 1) as usize;
        let heights = vec![150.0; cols * cols];
        let m = build(id, n, &heights, &f);
        assert_eq!(m.vertices.len(), cols * cols + 4 * cols);
        assert_eq!((m.min_h, m.max_h), (150.0, 150.0));
        // Flat ground: normals point up, heights relative to the base.
        assert!(m.vertices[cols + 1].normal[2] > 0.999);
        assert_eq!(m.vertices[0].h, 50.0);
        let t = triangles(n);
        assert!(t.iter().all(|&i| (i as usize) < m.vertices.len()));
        assert_eq!(t.len() % 3, 0);
        assert!(lines(n).iter().all(|&i| (i as usize) < cols * cols));
        assert_eq!(std::mem::size_of::<Vertex>(), 36);
    }
}
