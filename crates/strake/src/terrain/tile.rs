//! Web Mercator tiles (the XYZ scheme of the imagery and Terrarium elevation servers) and
//! the local frame the 3D scene is drawn in.

/// A tile: `z` the zoom, `x` east from the antimeridian, `y` south from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

/// Tiles across the world at zoom `z`.
pub fn count(z: u8) -> u32 {
    1 << z
}

impl TileId {
    pub fn new(z: u8, x: u32, y: u32) -> TileId {
        TileId { z, x, y }
    }
    pub fn child(self, k: u32) -> TileId {
        TileId { z: self.z + 1, x: self.x * 2 + (k & 1), y: self.y * 2 + (k >> 1) }
    }
    #[cfg(test)]
    pub fn parent(self) -> Option<TileId> {
        (self.z > 0).then(|| TileId { z: self.z - 1, x: self.x / 2, y: self.y / 2 })
    }
    /// The ancestor at zoom `z` (itself if it is no finer).
    pub fn ancestor(self, z: u8) -> TileId {
        if z >= self.z {
            return self;
        }
        let s = self.z - z;
        TileId { z, x: self.x >> s, y: self.y >> s }
    }
    /// North, south, west and east edges in degrees.
    pub fn bounds(self) -> (f64, f64, f64, f64) {
        (
            y_to_lat(self.y as f64, self.z),
            y_to_lat(self.y as f64 + 1.0, self.z),
            x_to_lon(self.x as f64, self.z),
            x_to_lon(self.x as f64 + 1.0, self.z),
        )
    }
    pub fn center(self) -> (f64, f64) {
        (y_to_lat(self.y as f64 + 0.5, self.z), x_to_lon(self.x as f64 + 0.5, self.z))
    }
    /// The tile's width on the ground, in meters, at its center.
    pub fn size_m(self) -> f64 {
        const EQUATOR: f64 = 40_075_016.686;
        EQUATOR * self.center().0.to_radians().cos() / count(self.z) as f64
    }
}

/// Fractional tile coordinates of a point at zoom `z`.
pub fn lat_lon_to_xy(lat: f64, lon: f64, z: u8) -> (f64, f64) {
    let n = count(z) as f64;
    let lat = lat.clamp(-85.051_128, 85.051_128).to_radians();
    let x = (lon + 180.0) / 360.0 * n;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

pub fn x_to_lon(x: f64, z: u8) -> f64 {
    x / count(z) as f64 * 360.0 - 180.0
}

pub fn y_to_lat(y: f64, z: u8) -> f64 {
    let n = std::f64::consts::PI * (1.0 - 2.0 * y / count(z) as f64);
    n.sinh().atan().to_degrees()
}

/// WGS-84 point (degrees, meters) to Earth-centered, Earth-fixed meters.
fn ecef(lat: f64, lon: f64, h: f64) -> [f64; 3] {
    const A: f64 = 6_378_137.0;
    const E2: f64 = 6.694_379_990_14e-3;
    let (sl, cl) = lat.to_radians().sin_cos();
    let (so, co) = lon.to_radians().sin_cos();
    let n = A / (1.0 - E2 * sl * sl).sqrt();
    [(n + h) * cl * co, (n + h) * cl * so, (n * (1.0 - E2) + h) * sl]
}

/// East-north-up meters around an origin on the ellipsoid: the Earth curves away below
/// the origin's horizon, as distant terrain should.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Enu {
    pub lat0: f64,
    pub lon0: f64,
    /// Heights are drawn relative to this altitude (meters above sea level).
    pub h0: f64,
    o: [f64; 3],
    r: [[f64; 3]; 3],
}

impl Enu {
    pub fn new(lat0: f64, lon0: f64, h0: f64) -> Enu {
        let (sl, cl) = lat0.to_radians().sin_cos();
        let (so, co) = lon0.to_radians().sin_cos();
        Enu {
            lat0,
            lon0,
            h0,
            o: ecef(lat0, lon0, 0.0),
            r: [[-so, co, 0.0], [-sl * co, -sl * so, cl], [cl * co, cl * so, sl]],
        }
    }
    /// The frame for a track that starts at (`lat`, `lon`) and whose lowest point is `low`:
    /// `prev`, the one it had, while that still serves. A live track's lowest point and start
    /// (the oldest points go) change as it comes in, and every new frame loads the terrain
    /// again; so a new low is given room below it.
    pub fn for_track(prev: Option<Enu>, lat: f64, lon: f64, low: f64) -> Enu {
        /// Meters of room under a new low.
        const ROOM: f64 = 20.0;
        /// Degrees the start may move before the frame moves with it.
        const NEAR: f64 = 0.1;
        match prev {
            // (one made of what isn't a number is none to keep: every comparison with it fails)
            Some(p) if p.h0.is_finite() && (p.lat0 - lat).abs() <= NEAR && (p.lon0 - lon).abs() <= NEAR => {
                if low < p.h0 {
                    Enu::new(p.lat0, p.lon0, low - ROOM)
                } else {
                    p
                }
            }
            _ => Enu::new(lat, lon, low),
        }
    }
    /// (east, north, up) of a point, up relative to `h0`.
    pub fn to_local(self, lat: f64, lon: f64, h: f64) -> [f64; 3] {
        let p = ecef(lat, lon, h);
        let d = [p[0] - self.o[0], p[1] - self.o[1], p[2] - self.o[2]];
        let dot = |r: [f64; 3]| r[0] * d[0] + r[1] * d[1] + r[2] * d[2];
        [dot(self.r[0]), dot(self.r[1]), dot(self.r[2]) - self.h0]
    }
    /// Latitude and longitude of a local point (east, north), near enough for choosing tiles.
    pub fn to_lat_lon(self, e: f64, n: f64) -> (f64, f64) {
        let lat = self.lat0 + n / 111_132.0;
        let lon = self.lon0 + e / (111_320.0 * self.lat0.to_radians().cos().max(0.01));
        (lat.clamp(-85.0, 85.0), crate::util::wrap_lon(lon))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A live track that descends and loses its oldest points keeps its frame (or the terrain
    /// would load again with each snapshot), and one that goes far away gets another.
    #[test]
    fn a_live_track_keeps_its_frame() {
        let first = Enu::for_track(None, 30.0, -97.0, 100.0);
        assert_eq!(first, Enu::new(30.0, -97.0, 100.0));
        let (mut f, mut frames) = (first, 0);
        for k in 1..=100 {
            let next = Enu::for_track(Some(f), 30.0 + k as f64 * 1e-5, -97.0, 100.0 - k as f64 * 0.3);
            frames += usize::from(next != f);
            assert!(next.h0 <= 100.0 - k as f64 * 0.3, "nothing of the track under it");
            f = next;
        }
        assert_eq!(frames, 2, "30 m down");
        assert_eq!(Enu::for_track(Some(f), 31.0, -97.0, 50.0), Enu::new(31.0, -97.0, 50.0));
        for bad in [Enu::new(30.0, -97.0, f64::INFINITY), Enu::new(f64::NAN, -97.0, 100.0)] {
            assert_eq!(Enu::for_track(Some(bad), 30.0, -97.0, 50.0), Enu::new(30.0, -97.0, 50.0));
        }
    }

    #[test]
    fn tiles_round_trip() {
        let (x, y) = lat_lon_to_xy(30.0, -97.0, 12);
        let t = TileId::new(12, x as u32, y as u32);
        let (n, s, w, e) = t.bounds();
        assert!(n > 30.0 && s < 30.0 && w < -97.0 && e > -97.0);
        assert_eq!(t.child(3).parent(), Some(t));
        assert_eq!(t.child(2).child(1).ancestor(12), t);
        assert!((TileId::new(0, 0, 0).size_m() - 40_075_016.686).abs() < 1.0);
    }

    #[test]
    fn local_frame() {
        let f = Enu::new(30.0, -97.0, 100.0);
        let p = f.to_local(30.0, -97.0, 100.0);
        assert!(p.iter().all(|v| v.abs() < 1e-6), "{p:?}");
        let north = f.to_local(30.01, -97.0, 100.0);
        assert!((north[1] - 1108.6).abs() < 1.0 && north[0].abs() < 0.01, "{north:?}");
        // 50 km away, sea-level ground is ~196 m below the origin's horizon.
        let far = f.to_local(30.0, -97.0 + 50_000.0 / 96_486.0, 100.0);
        assert!((far[2] + 196.0).abs() < 3.0, "{far:?}");
        let (la, lo) = f.to_lat_lon(north[0], north[1]);
        assert!((la - 30.01).abs() < 1e-4 && (lo + 97.0).abs() < 1e-6);
    }
}
