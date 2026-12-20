//! Small shared helpers: colors, decimation, vehicle track extraction.

use egui::Color32;
use logcore::Log;

/// Series colors on dark backgrounds: Catppuccin Mocha accents (bright, matching the
/// dark theme). New series are given these; `series_color` swaps in the light-theme
/// counterpart.
pub const PALETTE: [Color32; 10] = [
    Color32::from_rgb(137, 180, 250), // blue
    Color32::from_rgb(250, 179, 135), // peach
    Color32::from_rgb(166, 227, 161), // green
    Color32::from_rgb(243, 139, 168), // red
    Color32::from_rgb(203, 166, 247), // mauve
    Color32::from_rgb(249, 226, 175), // yellow
    Color32::from_rgb(148, 226, 213), // teal
    Color32::from_rgb(245, 194, 231), // pink
    Color32::from_rgb(137, 220, 235), // sky
    Color32::from_rgb(180, 190, 254), // lavender
];

/// The same colors for light backgrounds: Catppuccin Latte accents (deeper).
const PALETTE_LIGHT: [Color32; 10] = [
    Color32::from_rgb(30, 102, 245),
    Color32::from_rgb(254, 100, 11),
    Color32::from_rgb(64, 160, 43),
    Color32::from_rgb(210, 15, 57),
    Color32::from_rgb(136, 57, 239),
    Color32::from_rgb(223, 142, 29),
    Color32::from_rgb(23, 146, 153),
    Color32::from_rgb(234, 118, 203),
    Color32::from_rgb(4, 165, 229),
    Color32::from_rgb(114, 135, 253),
];

/// A warning sign (a triangle with "!"), drawn: the fonts have no ⚠. `size` is its height
/// in points; hover text goes on the returned response.
pub fn warn_icon(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size * 1.1, size), egui::Sense::hover());
    let col = ui.visuals().warn_fg_color;
    let r = rect.shrink(size * 0.06);
    let tri = vec![egui::pos2(r.center().x, r.top()), r.right_bottom(), r.left_bottom()];
    ui.painter().add(egui::Shape::convex_polygon(tri, egui::Color32::TRANSPARENT, egui::Stroke::new(1.4, col)));
    let x = r.center().x;
    let h = r.height();
    ui.painter().line_segment(
        [egui::pos2(x, r.top() + h * 0.36), egui::pos2(x, r.top() + h * 0.66)],
        egui::Stroke::new(1.5, col),
    );
    ui.painter().circle_filled(egui::pos2(x, r.top() + h * 0.81), 0.9, col);
    resp
}

/// A series' color for the current theme: palette colors follow the theme, a color the
/// user picked is kept as is.
pub fn series_color(c: Color32, dark: bool) -> Color32 {
    let k = [&PALETTE, &PALETTE_LIGHT].iter().find_map(|p| p.iter().position(|&x| x == c));
    match k {
        Some(k) if dark => PALETTE[k],
        Some(k) => PALETTE_LIGHT[k],
        None => c,
    }
}

const MODE_COLORS: [Color32; 12] = [
    Color32::from_rgb(31, 119, 180),
    Color32::from_rgb(255, 127, 14),
    Color32::from_rgb(44, 160, 44),
    Color32::from_rgb(214, 39, 40),
    Color32::from_rgb(148, 103, 189),
    Color32::from_rgb(140, 86, 75),
    Color32::from_rgb(227, 119, 194),
    Color32::from_rgb(188, 189, 34),
    Color32::from_rgb(23, 190, 207),
    Color32::from_rgb(255, 187, 120),
    Color32::from_rgb(152, 223, 138),
    Color32::from_rgb(197, 176, 213),
];

pub fn mode_color(name: &str) -> Color32 {
    // A few well-known modes get fixed, meaningful colors.
    match name {
        "AUTO" => Color32::from_rgb(44, 160, 44),
        "RTL" | "SMART_RTL" | "QRTL" | "AUTO_RTL" => Color32::from_rgb(214, 39, 40),
        "LAND" | "QLAND" => Color32::from_rgb(255, 127, 14),
        "GUIDED" => Color32::from_rgb(148, 103, 189),
        "LOITER" | "QLOITER" | "HOLD" | "POSHOLD" => Color32::from_rgb(23, 190, 207),
        "MANUAL" | "STABILIZE" | "ACRO" => Color32::from_rgb(127, 127, 127),
        _ => MODE_COLORS[logcore::vehicle::mode_color_index(name) % MODE_COLORS.len()],
    }
}

/// Turbo colormap, `x` in 0..=1.
pub fn turbo(x: f64) -> Color32 {
    let x = x.clamp(0.0, 1.0);
    let r =
        0.13572138 + x * (4.61539260 + x * (-42.66032258 + x * (132.13108234 + x * (-152.94239396 + x * 59.28637943))));
    let g = 0.09140261 + x * (2.19418839 + x * (4.84296658 + x * (-14.18503333 + x * (4.27729857 + x * 2.82956604))));
    let b =
        0.10667330 + x * (12.64194608 + x * (-60.58204836 + x * (110.36276771 + x * (-89.90310912 + x * 27.34824973))));
    let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0) as u8;
    Color32::from_rgb(c(r), c(g), c(b))
}

/// Marker and label color for an event; darker variants keep contrast on light backgrounds.
pub fn event_color(kind: logcore::EventKind, dark: bool) -> Color32 {
    use logcore::EventKind::*;
    let (d, l) = match kind {
        Arm => ((60, 200, 60), (25, 135, 25)),
        Disarm => ((160, 160, 160), (105, 105, 105)),
        Error => ((235, 60, 60), (195, 35, 35)),
        ErrorCleared => ((120, 170, 120), (65, 125, 65)),
        Event => ((240, 170, 40), (170, 100, 0)),
    };
    let (r, g, b) = if dark { d } else { l };
    Color32::from_rgb(r, g, b)
}

/// Parameter changes (Catppuccin Teal, Mocha in dark mode and Latte in light).
pub fn param_color(dark: bool) -> Color32 {
    if dark {
        crate::theme::mocha::TEAL
    } else {
        Color32::from_rgb(23, 146, 153)
    }
}

/// Automatic parameter updates (the firmware's own bookkeeping): muted, so user changes
/// stand out.
pub fn auto_param_color(dark: bool) -> Color32 {
    if dark {
        crate::theme::mocha::OVERLAY1
    } else {
        Color32::from_rgb(140, 143, 161) // Latte Overlay1
    }
}

pub fn param_change_color(c: &logcore::ParamChange, dark: bool) -> Color32 {
    if c.automatic {
        auto_param_color(dark)
    } else {
        param_color(dark)
    }
}

/// Min/max decimation of the visible part of a series to about two points per pixel.
/// Keeps one sample outside each edge so lines run to the plot border.
pub fn decimate(t: &[f64], v: &[f64], x0: f64, x1: f64, pixels: usize) -> Vec<[f64; 2]> {
    let n = t.len();
    if n == 0 || x0.is_nan() || x1.is_nan() {
        return Vec::new();
    }
    // In the order times are sorted in (`total_cmp`), so NaN times can't break the search.
    let i0 = t.partition_point(|&x| !logcore::at_or_before(x0, x)).saturating_sub(1);
    let i1 = (t.partition_point(|&x| logcore::at_or_before(x, x1)) + 1).min(n);
    if i1 <= i0 {
        return Vec::new();
    }
    let count = i1 - i0;
    let pixels = pixels.max(16);
    let mut out = Vec::with_capacity(pixels * 2 + 2);
    if count <= pixels * 3 {
        out.extend((i0..i1).filter(|&i| v[i].is_finite() && t[i].is_finite()).map(|i| [t[i], v[i]]));
        return out;
    }
    let bucket = count as f64 / pixels as f64;
    let mut b = 0usize;
    while b < pixels {
        let s = i0 + (b as f64 * bucket) as usize;
        // The last bucket ends at the last sample, whatever the rounding.
        let e = if b + 1 == pixels { i1 } else { (i0 + ((b + 1) as f64 * bucket) as usize).min(i1) };
        b += 1;
        if s >= e {
            continue;
        }
        let (mut lo, mut hi) = (usize::MAX, usize::MAX);
        for i in s..e {
            let y = v[i];
            if !y.is_finite() || !t[i].is_finite() {
                continue;
            }
            if lo == usize::MAX || y < v[lo] {
                lo = i;
            }
            if hi == usize::MAX || y > v[hi] {
                hi = i;
            }
        }
        if lo == usize::MAX {
            continue;
        }
        let (a, c) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        out.push([t[a], v[a]]);
        if c != a {
            out.push([t[c], v[c]]);
        }
    }
    out
}

/// Insert `[NaN, NaN]` separators across abnormally large time gaps, marking where a plot
/// line should break instead of bridging missing/disarmed periods. egui_plot does not break
/// lines at NaN (it feeds them to the tessellator), so draw each of [`gap_runs`] as its own
/// `Line` with the same name: the legend merges items that share a name.
pub fn break_gaps(pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if pts.len() < 3 {
        return pts;
    }
    let step = (pts.len() / 256).max(1);
    let mut dts: Vec<f64> = Vec::with_capacity(256);
    for i in (step..pts.len()).step_by(step) {
        let dt = pts[i][0] - pts[i - step][0];
        if dt.is_finite() && dt > 0.0 {
            dts.push(dt / step as f64);
        }
    }
    if dts.is_empty() {
        return pts;
    }
    dts.sort_by(f64::total_cmp);
    let med_dt = dts[dts.len() / 2];
    let thresh = (20.0 * med_dt).max(2.0);
    let mut out = Vec::with_capacity(pts.len() + 4);
    for i in 0..pts.len() {
        if i > 0 {
            let dt = pts[i][0] - pts[i - 1][0];
            if dt.is_finite() && dt > thresh && pts[i - 1][0].is_finite() && pts[i][0].is_finite() {
                out.push([f64::NAN, f64::NAN]);
            }
        }
        out.push(pts[i]);
    }
    out
}

/// The unbroken runs of points between [`break_gaps`] separators.
pub fn gap_runs(pts: &[[f64; 2]]) -> impl Iterator<Item = &[[f64; 2]]> {
    pts.split(|p| p[0].is_nan()).filter(|r| !r.is_empty())
}

/// Average rate of samples at times `t`, Hz; `None` with fewer than two or no time between
/// the first and last.
pub fn rate_hz(t: &[f64]) -> Option<f64> {
    let (first, last) = (*t.first()?, *t.last()?);
    let span = last - first;
    (t.len() > 1 && span.is_finite() && span > 0.0).then(|| (t.len() - 1) as f64 / span)
}

/// Degrees east from longitude `from` to `to`, the short way round (across ±180° when that
/// is shorter).
pub fn dlon(from: f64, to: f64) -> f64 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// A longitude in −180°..180°.
pub fn wrap_lon(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

/// Value of a series at time `t` (last sample at or before `t`).
pub fn value_at(t: &[f64], v: &[f64], at: f64) -> Option<f64> {
    // Also None for a NaN `at`.
    if t.is_empty() || at.is_nan() || at < t[0] {
        return None;
    }
    let i = t.partition_point(|&x| logcore::at_or_before(x, at)).saturating_sub(1);
    Some(v[i])
}

/// Min, max and mean of the finite samples in a range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub n: usize,
}

/// Per-block summaries of a series, so min/max/mean over any time range take
/// O(blocks + 2·BLOCK) work instead of a scan of every sample. Costs about 1/40 of
/// the series' memory.
pub struct RangeStats {
    sum: Vec<f64>,
    count: Vec<u32>,
    min: Vec<f64>,
    max: Vec<f64>,
}

const BLOCK: usize = 1024;

impl RangeStats {
    pub fn new(v: &[f64]) -> Self {
        let nb = v.len().div_ceil(BLOCK);
        let mut rs = RangeStats {
            sum: vec![0.0; nb],
            count: vec![0; nb],
            min: vec![f64::INFINITY; nb],
            max: vec![f64::NEG_INFINITY; nb],
        };
        for (b, chunk) in v.chunks(BLOCK).enumerate() {
            for &x in chunk.iter().filter(|x| x.is_finite()) {
                rs.sum[b] += x;
                rs.count[b] += 1;
                rs.min[b] = rs.min[b].min(x);
                rs.max[b] = rs.max[b].max(x);
            }
        }
        rs
    }

    /// Statistics of `v[i0..i1]` (`v` is the series these blocks were built from).
    pub fn query(&self, v: &[f64], i0: usize, i1: usize) -> Option<Stats> {
        let i1 = i1.min(v.len());
        if i0 >= i1 {
            return None;
        }
        let (mut sum, mut n, mut lo, mut hi) = (0.0, 0usize, f64::INFINITY, f64::NEG_INFINITY);
        let mut scan = |a: usize, b: usize| {
            for &x in v[a..b].iter().filter(|x| x.is_finite()) {
                sum += x;
                n += 1;
                lo = lo.min(x);
                hi = hi.max(x);
            }
        };
        let (b0, b1) = (i0.div_ceil(BLOCK), i1 / BLOCK);
        if b0 >= b1 {
            scan(i0, i1);
        } else {
            scan(i0, b0 * BLOCK);
            scan(b1 * BLOCK, i1);
            for b in b0..b1 {
                sum += self.sum[b];
                n += self.count[b] as usize;
                lo = lo.min(self.min[b]);
                hi = hi.max(self.max[b]);
            }
        }
        (n > 0).then(|| Stats { min: lo, max: hi, mean: sum / n as f64, n })
    }

    /// Statistics of the samples with `t0 <= time <= t1`.
    pub fn query_time(&self, time: &[f64], v: &[f64], t0: f64, t1: f64) -> Option<Stats> {
        if t0.is_nan() || t1.is_nan() {
            return None;
        }
        let i0 = time.partition_point(|&t| !logcore::at_or_before(t0, t));
        let i1 = time.partition_point(|&t| logcore::at_or_before(t, t1));
        self.query(v, i0, i1)
    }
}

/// Field names of a position table: latitude, longitude, altitude and, for a GPS, its fix
/// status (3 or more is a 3D fix).
type Fields = (&'static str, &'static str, &'static str, Option<&'static str>);

/// The vehicle's position over time, with attitude for 3D display.
#[derive(Default, Clone)]
pub struct Track {
    pub t: Vec<f64>,
    pub lat: Vec<f64>,
    pub lon: Vec<f64>,
    pub alt: Vec<f64>,
    pub source: String,
}

impl Track {
    pub fn from_log(log: &Log) -> Track {
        // (message, (lat, lon, alt, fix status), scale for lat/lon, scale for alt)
        let candidates: [(&str, Fields, f64, f64); 4] = [
            ("POS", ("Lat", "Lng", "Alt", None), 1.0, 1.0),
            ("GPS", ("Lat", "Lng", "Alt", Some("Status")), 1.0, 1.0),
            ("GLOBAL_POSITION_INT", ("lat", "lon", "alt", None), 1e-7, 1e-3),
            ("GPS_RAW_INT", ("lat", "lon", "alt", Some("fix_type")), 1e-7, 1e-3),
        ];
        for (msg, fields, s, sa) in candidates {
            let Some(tb) = log.table(msg) else { continue };
            if let Some(tr) = Track::from_table(tb, fields, s, sa) {
                return tr;
            }
        }
        Track::default()
    }

    /// Positions from one table (field names for lat, lon, alt and a GPS fix status;
    /// scales for lat/lon and alt), skipping no-fix (0, 0) and invalid rows, and rows
    /// without a 3D fix: a receiver can log a stale position before it has one. `None`
    /// with fewer than 2 points.
    fn from_table(tb: &logcore::MsgTable, (la, lo, al, fix): Fields, s: f64, sa: f64) -> Option<Track> {
        let (lat, lon, alt) = (tb.num(la)?, tb.num(lo)?, tb.num(al)?);
        let fix = fix.and_then(|f| tb.num(f));
        let mut tr = Track { source: tb.name.clone(), ..Default::default() };
        for i in 0..tb.len() {
            let (a, b) = (lat[i] * s, lon[i] * s);
            let h = alt[i] * sa;
            // A NaN fix status (not logged in this row) is no fix either.
            if fix.is_some_and(|f| f[i].is_nan() || f[i] < 3.0)
                || !tb.time[i].is_finite()
                || a == 0.0 && b == 0.0
                || !a.is_finite()
                || !b.is_finite()
                || !h.is_finite()
                || a.abs() > 90.0
                || b.abs() > 180.0
            {
                continue;
            }
            tr.t.push(tb.time[i]);
            tr.lat.push(a);
            tr.lon.push(b);
            tr.alt.push(h);
        }
        (tr.t.len() >= 2).then_some(tr)
    }

    /// Each GPS receiver's own positions (DataFlash GPS instances, or MAVLink GPS_RAW_INT
    /// and GPS2_RAW from the vehicle), named GPS1, GPS2, … `exclude` is the vehicle
    /// track's table, when that already is a GPS.
    pub fn gps_tracks(log: &Log, exclude: &str) -> Vec<Track> {
        let mut out = Vec::new();
        for tb in log.messages.values() {
            if tb.name == exclude {
                continue;
            }
            let (fields, s, sa, n) = match tb.base.as_str() {
                // Senders other than the vehicle are tables named like "GPS_RAW_INT[255:190]".
                "GPS" => (("Lat", "Lng", "Alt", Some("Status")), 1.0, 1.0, tb.instance.unwrap_or(0) + 1),
                "GPS_RAW_INT" if tb.name == tb.base => (("lat", "lon", "alt", Some("fix_type")), 1e-7, 1e-3, 1),
                "GPS2_RAW" if tb.name == tb.base => (("lat", "lon", "alt", Some("fix_type")), 1e-7, 1e-3, 2),
                _ => continue,
            };
            if let Some(mut tr) = Track::from_table(tb, fields, s, sa) {
                tr.source = format!("GPS{n}");
                out.push(tr);
            }
        }
        out.sort_by(|a, b| a.source.cmp(&b.source));
        out
    }

    pub fn is_empty(&self) -> bool {
        self.t.is_empty()
    }

    /// Interpolated (lat, lon, alt) at time `t`, clamped to the track.
    pub fn at(&self, t: f64) -> Option<(f64, f64, f64)> {
        if self.t.is_empty() || !t.is_finite() {
            return None;
        }
        let i = self.t.partition_point(|&x| logcore::at_or_before(x, t));
        if i == 0 {
            return Some((self.lat[0], self.lon[0], self.alt[0]));
        }
        if i >= self.t.len() {
            let j = self.t.len() - 1;
            return Some((self.lat[j], self.lon[j], self.alt[j]));
        }
        let f = (t - self.t[i - 1]) / (self.t[i] - self.t[i - 1]).max(1e-9);
        let l = |v: &[f64]| v[i - 1] + (v[i] - v[i - 1]) * f;
        // Longitude the short way, so a flight across ±180° doesn't sweep round the globe.
        let lon = wrap_lon(self.lon[i - 1] + dlon(self.lon[i - 1], self.lon[i]) * f);
        Some((l(&self.lat), lon, l(&self.alt)))
    }
}

/// Roll, pitch, yaw in degrees at time `t`.
pub fn attitude_at(log: &Log, t: f64) -> Option<(f64, f64, f64)> {
    let att = if let Some(tb) = log.table("ATT") {
        let i = tb.index_at(t)?;
        (*tb.num("Roll")?.get(i)?, *tb.num("Pitch")?.get(i)?, *tb.num("Yaw")?.get(i)?)
    } else {
        let tb = log.table("ATTITUDE")?;
        let i = tb.index_at(t)?;
        let (r, p, y) = (*tb.num("roll")?.get(i)?, *tb.num("pitch")?.get(i)?, *tb.num("yaw")?.get(i)?);
        (r.to_degrees(), p.to_degrees(), y.to_degrees())
    };
    // A gap (NaN) is no attitude, not one to draw with.
    (att.0.is_finite() && att.1.is_finite() && att.2.is_finite()).then_some(att)
}

/// Holds a background job back until its key has stopped changing for a moment, so panning
/// or zooming (which changes the key every frame) starts one job when it ends, not one per
/// frame.
pub struct Settle<K> {
    wanted: Option<(K, std::time::Instant)>,
}

impl<K> Default for Settle<K> {
    fn default() -> Self {
        Settle { wanted: None }
    }
}

impl<K: PartialEq + Clone> Settle<K> {
    pub const DELAY: std::time::Duration = std::time::Duration::from_millis(150);

    /// Whether a job for `key` may start now. `immediate` (nothing shown or running) skips the wait;
    /// otherwise a repaint is asked for when the wait ends.
    pub fn ready(&mut self, key: &K, immediate: bool, ctx: &egui::Context) -> bool {
        let now = std::time::Instant::now();
        let since = match &self.wanted {
            Some((k, t)) if k == key => *t,
            _ => {
                self.wanted = Some((key.clone(), now));
                now
            }
        };
        let waited = now.duration_since(since);
        if immediate || waited >= Self::DELAY {
            self.wanted = None;
            true
        } else {
            ctx.request_repaint_after(Self::DELAY - waited);
            false
        }
    }
}

/// Run a worker thread's job, turning a panic into an error: the thread always reports
/// back, so whatever waits on it (a spinner, a "Checking" status) ends.
pub fn guarded<R>(what: &str, f: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|p| {
        let msg = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
        Err(format!("{what} failed unexpectedly{}", msg.map(|m| format!(": {m}")).unwrap_or_default()))
    })
}

/// Write a file through a temporary one, so a crash or a full disk never leaves half a
/// file where a whole one is expected.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    // Beside the target, named for this process and this write: two running copies, or
    // two threads writing the same file (terrain workers fetching one tile), don't share a
    // temporary file, and a target named `x.tmp` isn't its own.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path.file_name().map_or_else(Default::default, |n| n.to_string_lossy().into_owned());
    let tmp = path.with_file_name(format!(".{name}.{}.{seq}.part", std::process::id()));
    // A write that fails part way (a full disk) leaves no partial file behind either.
    std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A time as `mm:ss.sss` (minutes beyond 99 keep counting), with a sign before negative
/// times (`-00:00.500`) and `--:--` for a time that isn't a number.
pub fn fmt_time(t: f64) -> String {
    if !t.is_finite() {
        return "--:--".into();
    }
    // Round once, to whole milliseconds, so 59.9999 s reads 01:00.000, not 00:60.000.
    let ms = (t.abs() * 1000.0).round() as u64;
    let sign = if t < 0.0 && ms > 0 { "-" } else { "" };
    format!("{sign}{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// Format a Unix timestamp (seconds) as `YYYY-MM-DD HH:MM UTC`.
pub fn fmt_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs = unix_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", secs / 3600, secs / 60 % 60)
}

/// Convert days since 1970-01-01 to `(year, month, day)` (Howard Hinnant's algorithm).
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y + i64::from(m <= 2), m, d)
}

/// Shorten an ArduPilot firmware string for the window title:
/// `"ArduRover V4.7.3 (a1b2c3d4)"` → `"Rover 4.7.3 (a1b2c3d4)"`.
pub fn format_firmware_title(fw: &str) -> String {
    let s = fw.trim();
    let s = s.strip_prefix("Ardu").unwrap_or(s);
    // Drop a leading 'V' before a version digit (" V4.7.3" → " 4.7.3").
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        let drop_v = c == 'V'
            && (i == 0 || chars[i - 1].is_ascii_whitespace())
            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if !drop_v {
            out.push(c);
        }
    }
    out
}

/// Window title for the active log, e.g. `"Rover 4.7.3 (a1b2c3d4) - 2026-12-19 14:32 UTC"`.
pub fn window_title(log: Option<&crate::state::LoadedLog>) -> String {
    let Some(l) = log else {
        return "Strake — ArduPilot log viewer".into();
    };
    let base = l
        .log
        .firmware
        .as_deref()
        .map(format_firmware_title)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| l.name.clone());
    match l.log.utc_start {
        Some(ts) => format!("{base} - {}", fmt_utc(ts)),
        None => base,
    }
}

/// Match `pattern` against `text` (case-insensitive) and return a relevance score.
///
/// - Empty/whitespace pattern matches everything with score 0.
/// - Space-separated tokens must all match (AND); scores are summed.
/// - Tokens containing `*` or `?` are matched as globs (`*` = 0+ chars, `?` = 1 char).
/// - Other tokens prefer substring matches (boosting exact/prefix/boundary hits) and fall
///   back to ordered subsequence fuzzy matching.
///
/// To match one pattern against many texts, build a [`Fuzzy`] once instead.
pub fn fuzzy_match(pattern: &str, text: &str) -> Option<i32> {
    Fuzzy::new(pattern).score(text)
}

/// A [`fuzzy_match`] pattern, lowercased and split once, for matching many texts.
pub struct Fuzzy {
    /// Lowercased tokens, and whether each is a glob.
    tokens: Vec<(Vec<char>, bool)>,
}

impl Fuzzy {
    pub fn new(pattern: &str) -> Self {
        let tokens = pattern
            .split_ascii_whitespace()
            .map(|tok| {
                let needle: Vec<char> = tok.chars().map(|c| c.to_ascii_lowercase()).collect();
                let glob = needle.contains(&'*') || needle.contains(&'?');
                (needle, glob)
            })
            .collect();
        Fuzzy { tokens }
    }

    /// No tokens: matches everything.
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    pub fn matches(&self, text: &str) -> bool {
        self.score(text).is_some()
    }

    /// The relevance of `text`, or `None` when some token doesn't match it.
    pub fn score(&self, text: &str) -> Option<i32> {
        if self.tokens.is_empty() {
            return Some(0);
        }
        thread_local! {
            static HAY: std::cell::RefCell<Vec<char>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        HAY.with_borrow_mut(|hay| {
            hay.clear();
            hay.extend(text.chars().map(|c| c.to_ascii_lowercase()));
            let mut total = 0i32;
            for (needle, glob) in &self.tokens {
                total += if *glob {
                    glob_match(needle, hay).then_some(100)
                } else {
                    substring_score(needle, hay).or_else(|| subseq_score(needle, hay))
                }?;
            }
            Some(total)
        })
    }
}

fn is_boundary(c: char) -> bool {
    matches!(c, '.' | '_' | '-' | ' ' | '/')
}

fn glob_match(pat: &[char], text: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < text.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            let next_t = st + 1;
            star = Some((sp, next_t));
            pi = sp + 1;
            ti = next_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

fn substring_score(needle: &[char], hay: &[char]) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > hay.len() {
        return None;
    }
    let mut best: Option<i32> = None;
    for start in 0..=(hay.len() - needle.len()) {
        if &hay[start..start + needle.len()] == needle {
            let mut score = 200;
            if start == 0 && needle.len() == hay.len() {
                score += 100;
            } else if start == 0 {
                score += 60;
            } else if is_boundary(hay[start - 1]) {
                score += 40;
            }
            // Prefer shorter targets when otherwise tied.
            score -= (hay.len() - needle.len()).min(80) as i32 / 4;
            best = Some(best.map_or(score, |b| b.max(score)));
        }
    }
    best
}

fn subseq_score(needle: &[char], hay: &[char]) -> Option<i32> {
    let mut ni = 0usize;
    let mut prev: Option<usize> = None;
    let mut score = 50i32;
    for (hi, &ch) in hay.iter().enumerate() {
        if ni < needle.len() && ch == needle[ni] {
            if hi == 0 || is_boundary(hay[hi - 1]) {
                score += 15;
            }
            if let Some(p) = prev {
                if hi == p + 1 {
                    score += 12;
                } else {
                    score -= (hi - p - 1).min(10) as i32;
                }
            }
            prev = Some(hi);
            ni += 1;
        }
    }
    (ni == needle.len()).then_some(score - (hay.len() - needle.len()).min(60) as i32 / 4)
}

#[cfg(test)]
mod tests {
    #[test]
    fn longitude_crosses_the_antimeridian_the_short_way() {
        use super::{dlon, Track};
        assert!((dlon(179.9, -179.9) - 0.2).abs() < 1e-9);
        assert!((dlon(-179.9, 179.9) + 0.2).abs() < 1e-9);
        assert!((dlon(10.0, 20.0) - 10.0).abs() < 1e-9);
        let tr = Track {
            t: vec![0.0, 1.0],
            lat: vec![0.0; 2],
            lon: vec![179.9, -179.9],
            alt: vec![0.0; 2],
            ..Default::default()
        };
        let (_, lon, _) = tr.at(0.75).unwrap();
        assert!((lon - -179.95).abs() < 1e-9, "{lon}");
    }

    #[test]
    fn fuzzy_and_wildcard_matching() {
        use super::fuzzy_match;
        assert_eq!(fuzzy_match("", "ATT.Roll"), Some(0));
        assert_eq!(fuzzy_match("   ", "ATT.Roll"), Some(0));
        assert!(fuzzy_match("hntch", "INS_HNTCH_FREQ").is_some());
        assert!(fuzzy_match("arll", "ATT.Roll").is_some());
        assert!(fuzzy_match("INS_*_FREQ", "INS_HNTCH_FREQ").is_some());
        assert!(fuzzy_match("INS_*_FREQ", "INS_ACCEL_FILTER").is_none());
        assert!(fuzzy_match("ATT.???l", "ATT.Roll").is_some());
        assert!(fuzzy_match("ATT.???l", "ATT.Pitch").is_none());
        assert!(fuzzy_match("ekf pos", "EKF4.PosX").is_some());
        assert!(fuzzy_match("ekf pos", "ATT.Roll").is_none());
        assert!(fuzzy_match("zzz", "ATT.Roll").is_none());
        // Exact/prefix substring beats distant subsequence.
        let exact = fuzzy_match("roll", "Roll").unwrap();
        let sub = fuzzy_match("roll", "ATT.DesRoll").unwrap();
        let fuzzy = fuzzy_match("arll", "ATT.Roll").unwrap();
        assert!(exact > sub && sub > fuzzy, "{exact} {sub} {fuzzy}");
    }

    #[test]
    fn utc_and_title_formatting() {
        use super::{fmt_utc, format_firmware_title};
        assert_eq!(fmt_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(fmt_utc(1_766_154_720), "2025-12-19 14:32 UTC");
        assert_eq!(format_firmware_title("ArduRover V4.7.3 (a1b2c3d4)"), "Rover 4.7.3 (a1b2c3d4)");
        assert_eq!(format_firmware_title("ArduCopter V4.5.7 (deadbeef)"), "Copter 4.5.7 (deadbeef)");
        assert_eq!(format_firmware_title("PX4 v1.14"), "PX4 v1.14");
    }

    #[test]
    fn times_format_with_sign_and_carry() {
        use super::fmt_time;
        assert_eq!(fmt_time(0.0), "00:00.000");
        assert_eq!(fmt_time(83.25), "01:23.250");
        assert_eq!(fmt_time(59.9999), "01:00.000");
        assert_eq!(fmt_time(-0.5), "-00:00.500");
        assert_eq!(fmt_time(-61.0), "-01:01.000");
        assert_eq!(fmt_time(-0.0001), "00:00.000");
        assert_eq!(fmt_time(6000.0), "100:00.000");
        assert_eq!(fmt_time(f64::NAN), "--:--");
    }

    #[test]
    fn range_stats_match_a_plain_scan() {
        // Mixed values with NaNs, over many block boundaries and ranges.
        let v: Vec<f64> =
            (0..5000).map(|i| if i % 97 == 0 { f64::NAN } else { ((i * 37) % 211) as f64 - 100.0 }).collect();
        let rs = super::RangeStats::new(&v);
        for (a, b) in [(0, 5000), (0, 1), (3, 900), (1000, 1024), (1023, 2049), (17, 4999), (4096, 5000), (2500, 2500)]
        {
            let want = {
                let f: Vec<f64> = v[a..b].iter().copied().filter(|x| x.is_finite()).collect();
                (!f.is_empty()).then(|| super::Stats {
                    min: f.iter().copied().fold(f64::INFINITY, f64::min),
                    max: f.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    mean: f.iter().sum::<f64>() / f.len() as f64,
                    n: f.len(),
                })
            };
            let got = rs.query(&v, a, b);
            match (got, want) {
                (Some(g), Some(w)) => {
                    assert_eq!((g.min, g.max, g.n), (w.min, w.max, w.n), "{a}..{b}");
                    assert!((g.mean - w.mean).abs() < 1e-9, "{a}..{b}");
                }
                (g, w) => assert_eq!(g, w, "{a}..{b}"),
            }
        }
    }

    use super::*;

    /// Threads writing one file at once each write their own temporary file: every write
    /// succeeds and the file is always one of them whole.
    #[test]
    fn concurrent_atomic_writes_to_one_file() {
        let dir = std::env::temp_dir().join(format!("strake-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tile.png");
        let bodies: Vec<Vec<u8>> = (0..8u8).map(|k| vec![k; 200_000]).collect();
        std::thread::scope(|s| {
            for b in &bodies {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(path, b).unwrap();
                    }
                });
            }
        });
        let got = std::fs::read(&path).unwrap();
        assert!(bodies.contains(&got));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "no temporary files left: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn decimate_keeps_extremes() {
        let t: Vec<f64> = (0..100_000).map(|i| i as f64).collect();
        let mut v = vec![0.0; t.len()];
        v[50_000] = 10.0;
        v[70_000] = -5.0;
        let d = decimate(&t, &v, 0.0, 100_000.0, 500);
        assert!(d.len() <= 1002);
        assert!(d.iter().any(|p| p[1] == 10.0));
        assert!(d.iter().any(|p| p[1] == -5.0));
        let d = decimate(&t, &v, 10.0, 20.0, 500);
        assert_eq!(d.first().unwrap()[0], 9.0);
        assert_eq!(d.last().unwrap()[0], 21.0);
    }

    #[test]
    fn break_gaps_inserts_nan_across_long_pauses() {
        let mut pts: Vec<[f64; 2]> = (0..10).map(|i| [i as f64 * 0.1, i as f64]).collect();
        pts.extend((0..10).map(|i| [60.0 + i as f64 * 0.1, i as f64]));
        let broken = break_gaps(pts);
        assert_eq!(broken.len(), 21);
        assert!(broken[10][0].is_nan() && broken[10][1].is_nan());
        assert_eq!(broken[9][0], 0.9);
        assert_eq!(broken[11][0], 60.0);
        let runs: Vec<_> = gap_runs(&broken).collect();
        assert_eq!(runs.len(), 2);
        assert!(runs.iter().all(|r| r.len() == 10 && r.iter().all(|p| p[0].is_finite())));
    }
}
