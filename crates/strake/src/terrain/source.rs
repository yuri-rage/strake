//! Where terrain comes from: elevation (AWS Terrarium tiles, or ArduPilot's SRTM cells)
//! and imagery (Esri World Imagery), downloaded once and kept in the user's cache folder.
//! Every function here blocks: they run on the loader's worker threads.

use super::tile::TileId;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Elevation {
    /// AWS Terrarium: global, 10–30 m, in the same tiles as the imagery.
    Terrarium,
    /// ArduPilot's SRTM1 (the vehicle's own terrain data) near the camera; Terrarium for the
    /// distant, coarse tiles, where the 1° cells would be hundreds of megabytes.
    Srtm,
}

impl Elevation {
    pub const ALL: [Elevation; 2] = [Elevation::Terrarium, Elevation::Srtm];
    pub fn label(self) -> &'static str {
        match self {
            Elevation::Terrarium => "Terrarium (AWS)",
            Elevation::Srtm => "SRTM (ArduPilot)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Imagery {
    Satellite,
    /// Shaded by height only.
    None,
}

impl Imagery {
    pub const ALL: [Imagery; 2] = [Imagery::Satellite, Imagery::None];
    pub fn label(self) -> &'static str {
        match self {
            Imagery::Satellite => "Satellite (Esri)",
            Imagery::None => "None (shaded)",
        }
    }
    /// Finest zoom the source has imagery for (in most places).
    pub fn max_zoom(self) -> u8 {
        19
    }
}

fn cache_dir() -> Option<PathBuf> {
    crate::dirs::cache_dir().map(|d| d.join("terrain"))
}

/// `url` through the cache at `rel`: `Ok(None)` when the server has no such file (kept as
/// an empty file, so it isn't asked again).
fn cached(rel: &str, url: &str, limit: u64) -> anyhow::Result<Option<Vec<u8>>> {
    let path = cache_dir().map(|d| d.join(rel));
    if let Some(p) = &path {
        if let Ok(b) = std::fs::read(p) {
            crate::cache::touch(p);
            return Ok((!b.is_empty()).then_some(b));
        }
    }
    let body = crate::net::get_bytes(url, limit)?;
    if let Some(p) = &path {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let bytes = body.as_deref().unwrap_or_default();
        if crate::util::write_atomic(p, bytes).is_ok() {
            crate::cache::wrote(bytes.len() as u64);
        }
    }
    Ok(body)
}

/// Remove `rel` from the disk cache.
fn forget(rel: &str) {
    if let Some(p) = cache_dir().map(|d| d.join(rel)) {
        let _ = std::fs::remove_file(p);
    }
}

/// Where imagery for `id` is kept in the cache.
fn imagery_path(id: TileId) -> String {
    format!("esri-v2/{}/{}/{}.jpg", id.z, id.x, id.y)
}

/// Esri World Imagery's tile. Where it has none it answers 404 (`blankTile=false`), so a
/// coarser tile stands in, rather than a gray picture that says "Map data not yet available".
pub fn esri_url(z: u8, x: u32, y: u32) -> String {
    format!(
        "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}?blankTile=false"
    )
}

/// Imagery for `id`, as RGBA pixels (256 × 256); `None` where the source has none.
pub fn imagery(kind: Imagery, id: TileId) -> anyhow::Result<Option<image::RgbaImage>> {
    let (rel, url) = match kind {
        Imagery::None => return Ok(None),
        Imagery::Satellite => (imagery_path(id), esri_url(id.z, id.x, id.y)),
    };
    let Some(bytes) = cached(&rel, &url, 4 << 20)? else { return Ok(None) };
    match image::load_from_memory(&bytes) {
        Ok(img) => Ok(Some(img.to_rgba8())),
        // Not a picture: forget the file so the retry downloads it again.
        Err(e) => {
            forget(&rel);
            anyhow::bail!("bad imagery tile {rel}: {e}")
        }
    }
}

/// Finest Terrarium zoom.
const TERRARIUM_MAX: u8 = 15;

/// A small in-memory cache of decoded sources, shared by the workers.
struct Lru<K, V> {
    map: HashMap<K, (u64, Arc<V>)>,
    tick: u64,
    cap: usize,
}

impl<K: std::hash::Hash + Eq + Clone, V> Lru<K, V> {
    fn new(cap: usize) -> Self {
        Lru { map: HashMap::new(), tick: 0, cap }
    }
    fn get(&mut self, k: &K) -> Option<Arc<V>> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(k).map(|e| {
            e.0 = t;
            e.1.clone()
        })
    }
    fn put(&mut self, k: K, v: Arc<V>) {
        if self.map.len() >= self.cap {
            if let Some(old) = self.map.iter().min_by_key(|e| e.1 .0).map(|e| e.0.clone()) {
                self.map.remove(&old);
            }
        }
        self.tick += 1;
        self.map.insert(k, (self.tick, v));
    }
}

/// Heights (meters) of a Terrarium tile, 256 × 256 row-major from the north-west corner.
fn terrarium(id: TileId) -> anyhow::Result<Arc<Vec<f32>>> {
    static CACHE: Mutex<Option<Lru<TileId, Vec<f32>>>> = Mutex::new(None);
    // Tiles being fetched: zoomed-in tiles share their zoom-15 ancestor, and the workers
    // asking for one at once wait for a single download rather than each making one.
    static FETCHING: (Mutex<Option<std::collections::HashSet<TileId>>>, std::sync::Condvar) =
        (Mutex::new(None), std::sync::Condvar::new());
    let get = || CACHE.lock().unwrap().get_or_insert_with(|| Lru::new(64)).get(&id);
    if let Some(h) = get() {
        return Ok(h);
    }
    {
        let mut f = FETCHING.0.lock().unwrap();
        while f.get_or_insert_with(Default::default).contains(&id) {
            f = FETCHING.1.wait(f).unwrap();
        }
        // Fetched while waiting (a failed fetch leaves nothing: then this one tries).
        if let Some(h) = get() {
            return Ok(h);
        }
        f.get_or_insert_with(Default::default).insert(id);
    }
    /// Takes the tile off the fetching list however the fetch ends.
    struct Done(TileId);
    impl Drop for Done {
        fn drop(&mut self) {
            if let Some(f) = FETCHING.0.lock().unwrap().as_mut() {
                f.remove(&self.0);
            }
            FETCHING.1.notify_all();
        }
    }
    let _done = Done(id);
    let rel = format!("terrarium/{}/{}/{}.png", id.z, id.x, id.y);
    let url = format!("https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{}/{}/{}.png", id.z, id.x, id.y);
    let h = match cached(&rel, &url, 2 << 20)? {
        Some(bytes) => {
            let img = image::load_from_memory(&bytes).map(|i| i.to_rgb8());
            match img {
                Ok(img) if img.dimensions() == (256, 256) => decode_terrarium(&img),
                // Not a tile: forget the file so the retry downloads it again.
                bad => {
                    forget(&rel);
                    anyhow::bail!(
                        "bad elevation tile {rel}: {}",
                        match bad {
                            Ok(img) => format!("{}×{} pixels, not 256×256", img.width(), img.height()),
                            Err(e) => e.to_string(),
                        }
                    )
                }
            }
        }
        // Nothing there: sea level.
        None => vec![0.0; 256 * 256],
    };
    let h = Arc::new(h);
    CACHE.lock().unwrap().get_or_insert_with(|| Lru::new(64)).put(id, h.clone());
    Ok(h)
}

/// Terrarium encodes a height as red × 256 + green + blue / 256 − 32768 meters. Below sea
/// level is ocean floor nearly everywhere: drawn as sea level.
fn decode_terrarium(img: &image::RgbImage) -> Vec<f32> {
    img.pixels().map(|p| (p[0] as f32 * 256.0 + p[1] as f32 + p[2] as f32 / 256.0 - 32768.0).max(0.0)).collect()
}

/// Bilinear sample of a `w` × `w` grid at fractional pixel (x, y), clamped to its edges.
fn bilinear(g: &[f32], w: usize, x: f64, y: f64) -> f32 {
    let x = x.clamp(0.0, (w - 1) as f64);
    let y = y.clamp(0.0, (w - 1) as f64);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(w - 1));
    let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
    let a = g[y0 * w + x0] * (1.0 - fx) + g[y0 * w + x1] * fx;
    let b = g[y1 * w + x0] * (1.0 - fx) + g[y1 * w + x1] * fx;
    a * (1.0 - fy) + b * fy
}

/// One SRTM cell: `n` × `n` heights from the north-west corner, voids filled.
struct Cell {
    n: usize,
    h: Vec<f32>,
}

/// The 1° SRTM cell whose south-west corner is (`lat`, `lon`).
fn srtm_cell(lat: i32, lon: i32) -> anyhow::Result<Arc<Cell>> {
    static CACHE: Mutex<Option<Lru<(i32, i32), Cell>>> = Mutex::new(None);
    // One download at a time: workers needing the same cell wait for it, not fetch it twice.
    static FETCH: Mutex<()> = Mutex::new(());
    let get = || CACHE.lock().unwrap().get_or_insert_with(|| Lru::new(6)).get(&(lat, lon));
    if let Some(c) = get() {
        return Ok(c);
    }
    let _one = FETCH.lock().unwrap();
    if let Some(c) = get() {
        return Ok(c);
    }
    let rel = srtm_path(lat, lon);
    let url = format!("https://terrain.ardupilot.org/SRTM1/{}.hgt.zip", srtm_name(lat, lon));
    let cell = match cached(&rel, &url, 64 << 20)? {
        // Not a cell: forget the file so the retry downloads it again.
        Some(zip) => unzip_hgt(zip).map_err(|e| {
            forget(&rel);
            anyhow::anyhow!("bad elevation file {rel}: {e}")
        })?,
        // No file: all ocean.
        None => Cell { n: 2, h: vec![0.0; 4] },
    };
    let cell = Arc::new(cell);
    CACHE.lock().unwrap().get_or_insert_with(|| Lru::new(6)).put((lat, lon), cell.clone());
    Ok(cell)
}

/// Where the SRTM cell is kept in the cache.
fn srtm_path(lat: i32, lon: i32) -> String {
    format!("srtm1/{}.hgt.zip", srtm_name(lat, lon))
}

pub(crate) fn srtm_name(lat: i32, lon: i32) -> String {
    format!(
        "{}{:02}{}{:03}",
        if lat < 0 { 'S' } else { 'N' },
        lat.unsigned_abs(),
        if lon < 0 { 'W' } else { 'E' },
        lon.unsigned_abs()
    )
}

/// The cell in a `.hgt.zip` file.
fn unzip_hgt(zip: Vec<u8>) -> anyhow::Result<Cell> {
    let mut ar = zip::ZipArchive::new(std::io::Cursor::new(zip))?;
    let mut f = ar.by_index(0)?;
    let mut raw = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut raw)?;
    decode_hgt(&raw)
}

/// A `.hgt` file: big-endian 16-bit heights, square (3601 for SRTM1, 1201 for SRTM3);
/// −32768 is a void, filled with the mean of the rest.
fn decode_hgt(raw: &[u8]) -> anyhow::Result<Cell> {
    let n = ((raw.len() / 2) as f64).sqrt() as usize;
    anyhow::ensure!(n >= 2 && n * n * 2 == raw.len(), "not an SRTM height file ({} bytes)", raw.len());
    let mut h: Vec<f32> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_be_bytes(*b) as f32).collect();
    // Voids filled with the mean of the rest, summed in f64 (13 million heights in f32
    // would lose meters), without copying the valid ones out.
    let (sum, count) = h.iter().filter(|v| **v > -32768.0).fold((0.0f64, 0usize), |(s, n), &v| (s + v as f64, n + 1));
    if count < h.len() {
        let fill = if count == 0 { 0.0 } else { (sum / count as f64) as f32 };
        h.iter_mut().filter(|v| **v <= -32768.0).for_each(|v| *v = fill);
    }
    Ok(Cell { n, h })
}

/// Heights at a grid of (lat, lon) points: `lats` rows (north to south) by `lons` columns.
pub fn heights(kind: Elevation, id: TileId, lats: &[f64], lons: &[f64]) -> anyhow::Result<Vec<f32>> {
    let mut out = Vec::with_capacity(lats.len() * lons.len());
    if kind == Elevation::Srtm && id.z >= 12 {
        // Sample a hair inside the tile, so an edge on a degree line takes its cell's values.
        let mid_lat = (lats[0] + lats[lats.len() - 1]) / 2.0;
        let mid_lon = (lons[0] + lons[lons.len() - 1]) / 2.0;
        let inward = |v: f64, m: f64| v + (m - v).signum() * 1e-9;
        // The cell last used, kept here: a tile rarely spans two, and the shared cache's
        // lock would otherwise be taken for every vertex (over a thousand a tile).
        let mut last: Option<((i32, i32), Arc<Cell>)> = None;
        for &la in lats {
            let la = inward(la, mid_lat);
            for &lo in lons {
                let lo = inward(lo, mid_lon);
                let (cla, clo) = (la.floor() as i32, lo.floor() as i32);
                let c = match &last {
                    Some((k, c)) if *k == (cla, clo) => c.clone(),
                    _ => {
                        let c = srtm_cell(cla, clo)?;
                        last = Some(((cla, clo), c.clone()));
                        c
                    }
                };
                let m = (c.n - 1) as f64;
                out.push(bilinear(&c.h, c.n, (lo - clo as f64) * m, (cla as f64 + 1.0 - la) * m));
            }
        }
        return Ok(out);
    }
    let src = id.ancestor(TERRARIUM_MAX);
    let h = terrarium(src)?;
    for &la in lats {
        for &lo in lons {
            let (x, y) = super::tile::lat_lon_to_xy(la, lo, src.z);
            let px = (x - src.x as f64) * 256.0 - 0.5;
            let py = (y - src.y as f64) * 256.0 - 0.5;
            out.push(bilinear(&h, 256, px, py));
        }
    }
    Ok(out)
}

/// Elevation (meters above sea level) at a single `(lat, lon)` point.
pub fn sample(kind: Elevation, lat: f64, lon: f64) -> anyhow::Result<f32> {
    if kind == Elevation::Srtm {
        let (cla, clo) = (lat.floor() as i32, lon.floor() as i32);
        let c = srtm_cell(cla, clo)?;
        let m = (c.n - 1) as f64;
        return Ok(bilinear(&c.h, c.n, (lon - clo as f64) * m, (cla as f64 + 1.0 - lat) * m));
    }
    let (x, y) = super::tile::lat_lon_to_xy(lat, lon, TERRARIUM_MAX);
    let id = TileId::new(TERRARIUM_MAX, x as u32, y as u32);
    let h = terrarium(id)?;
    let px = (x - id.x as f64) * 256.0 - 0.5;
    let py = (y - id.y as f64) * 256.0 - 0.5;
    Ok(bilinear(&h, 256, px, py))
}

/// Sample DEM elevation (meters above sea level) along `track`, decimated to ~2000 points.
pub fn sample_track(kind: Elevation, track: &crate::util::Track) -> anyhow::Result<(Vec<f64>, Vec<f64>)> {
    let n = track.t.len();
    if n == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let step = (n / 2000).max(1);
    let mut times = Vec::with_capacity(n / step + 2);
    let mut heights = Vec::with_capacity(n / step + 2);
    let mut i = 0;
    while i < n {
        times.push(track.t[i]);
        heights.push(sample(kind, track.lat[i], track.lon[i])? as f64);
        i += step;
    }
    if times.last().copied() != Some(track.t[n - 1]) {
        times.push(track.t[n - 1]);
        heights.push(sample(kind, track.lat[n - 1], track.lon[n - 1])? as f64);
    }
    Ok((times, heights))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrarium_heights() {
        // 32768 + 100.5 m: red 128, green 100, blue 128.
        let img = image::RgbImage::from_pixel(256, 256, image::Rgb([128, 100, 128]));
        assert_eq!(decode_terrarium(&img)[0], 100.5);
        let sea = image::RgbImage::from_pixel(256, 256, image::Rgb([120, 0, 0]));
        assert_eq!(decode_terrarium(&sea)[0], 0.0);
    }

    /// A cached file that isn't what it should be (a login page served in its place, a
    /// damaged disk) fails once and is forgotten, so the retry downloads it again.
    #[test]
    fn a_bad_cached_file_is_forgotten() {
        let id = TileId::new(19, 7, 7);
        let files = [imagery_path(id), srtm_path(-89, -179)].map(|rel| cache_dir().unwrap().join(rel));
        for f in &files {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "<html>Log in to the network</html>").unwrap();
        }
        assert!(imagery(Imagery::Satellite, id).is_err());
        assert!(srtm_cell(-89, -179).is_err());
        assert_eq!(files.map(|f| f.exists()), [false, false], "still there");
    }

    #[test]
    fn hgt_cells() {
        // 3 × 3, one void.
        let vals: [i16; 9] = [10, 20, 30, 40, -32768, 60, 70, 80, 90];
        let raw: Vec<u8> = vals.iter().flat_map(|v| v.to_be_bytes()).collect();
        let c = decode_hgt(&raw).unwrap();
        assert_eq!(c.n, 3);
        assert_eq!(c.h[4], 50.0);
        assert_eq!(bilinear(&c.h, 3, 0.5, 0.0), 15.0);
        assert_eq!(bilinear(&c.h, 3, 2.0, 2.0), 90.0);
        assert!(decode_hgt(&[0; 5]).is_err());
        // A full SRTM1 cell, high ground with one void: filled with the mean, which a sum
        // of 13 million heights in f32 got wrong by hundreds of meters.
        let n = 3601;
        let mut raw: Vec<u8> = (0..n * n).flat_map(|_| 2999i16.to_be_bytes()).collect();
        raw[..2].copy_from_slice(&i16::MIN.to_be_bytes());
        let c = decode_hgt(&raw).unwrap();
        assert!((c.h[0] - 2999.0).abs() < 0.01, "{}", c.h[0]);
        assert_eq!(srtm_name(30, -97), "N30W097");
        assert_eq!(srtm_name(-1, 5), "S01E005");
    }
}
