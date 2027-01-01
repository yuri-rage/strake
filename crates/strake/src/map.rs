//! Map pane: vehicle track over map tiles, colored by flight mode or any value,
//! with mission overlay and a vehicle marker following the shared time cursor.

use crate::state::AppState;
use crate::util::{attitude_at, fmt_time, mode_color, turbo, Track};
use egui::{Color32, Pos2, RichText, Shape, Stroke};
use logcore::{MissionItem, PlanKind};
use walkers::sources::{Attribution, OpenStreetMap, OpenTopoMap, OpenTopoServer, TileUrls};
use walkers::{lat_lon, HttpOptions, HttpTiles, Map, MapMemory, TileId};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub enum Provider {
    OpenStreetMap,
    Satellite,
    Topo,
    None,
}

impl Provider {
    fn label(&self) -> &'static str {
        match self {
            Provider::OpenStreetMap => "OpenStreetMap",
            Provider::Satellite => "Satellite (Esri)",
            Provider::Topo => "OpenTopoMap",
            Provider::None => "No tiles",
        }
    }
}

struct EsriImagery;
impl TileUrls for EsriImagery {
    fn tile_url(&self, t: TileId) -> String {
        crate::terrain::source::esri_url(t.zoom, t.x, t.y)
    }
    fn attribution(&self) -> Attribution {
        Attribution {
            text: "Imagery © Esri, Maxar, Earthstar Geographics",
            url: "https://www.esri.com",
            logo_light: None,
            logo_dark: None,
        }
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ColorBy {
    Mode,
    Altitude,
    Speed,
    Expr(String),
    Solid,
}

/// One item of the legend: its parts on one line, never broken inside. In a narrow pane the
/// whole item moves to the next line rather than splitting ("vehicle (GLOBAL_POSITION_INT)")
/// or running off the edge (a mode's name).
fn legend_item<const N: usize>(ui: &mut egui::Ui, parts: [RichText; N]) -> egui::Response {
    let mut job = egui::text::LayoutJob::default();
    for p in parts {
        p.append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    }
    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend))
}

/// Point colors for one loaded log and color mode, with the value range for the legend.
type ColorCache = ((crate::state::LogKey, String), std::sync::Arc<Vec<Color32>>, Result<(f64, f64), String>);

pub struct MapState {
    memory: MapMemory,
    tiles: Vec<ProviderTiles>,
    pub color_by: ColorBy,
    expr_input: String,
    /// The color expression box is shown: chosen from the Color menu, or coloring by one.
    expr_open: bool,
    fitted_for: Option<crate::state::LogId>,
    /// A zoom level to take once the view is first fitted (screenshot runs).
    script_zoom: Option<f64>,
    pub follow: bool,
    /// Draw each GPS receiver's own positions too.
    show_gps: bool,
    /// The mission, fence and rally version shown, or `None` to follow the cursor; for the
    /// log in `pinned_for` only.
    plan_pin: [Option<usize>; 3],
    pinned_for: Option<crate::state::LogId>,
    /// Colors per track point, cached for (log id, color mode).
    colors: Option<ColorCache>,
    /// The track and GPS traces projected to the screen, for the view they were drawn in.
    drawn: Option<Drawn>,
    /// Draw camera events (CAM / TRIG / CAMERA_FEEDBACK).
    show_photos: bool,
    pub(crate) show_notes: bool,
    /// The vertical profile under the map.
    pub(crate) show_profile: bool,
    pub(crate) profile: crate::vertical_profile::Profile,
    /// The current log's camera events.
    shots: Option<(crate::state::LogKey, std::sync::Arc<Vec<crate::camera::Shot>>)>,
    /// The current log's vehicle icon (its frame looked up once, not every frame).
    icon: Option<(crate::state::LogKey, std::sync::Arc<Vec<crate::vehicle_icon::Piece>>)>,
}

/// What [`Drawn`] was built for: the log, its colors, the plots' range, the GPS toggle and
/// the map view (two projected reference points pin down its zoom and position).
#[derive(PartialEq)]
struct DrawnKey {
    log: crate::state::LogKey,
    colors: String,
    /// The time drawn at full strength (the plots' range, or a filter's stretches in it).
    range: Vec<(u64, u64)>,
    gps: bool,
    view: [u32; 4],
    /// Pixels per point: the lines are tessellated for it.
    ppp: u32,
}

/// The track, thinned in screen space, and its shapes: rebuilt only when the view, colors
/// or plotted range change, not as the cursor moves.
struct Drawn {
    key: DrawnKey,
    /// Kept points, with the track index each came from.
    pts: Vec<Pos2>,
    idx: Vec<usize>,
    /// The lines, tessellated once: shared with each frame's painter rather than copied
    /// and tessellated again.
    mesh: std::sync::Arc<egui::Mesh>,
}

impl Default for MapState {
    fn default() -> Self {
        MapState {
            memory: MapMemory::default(),
            tiles: Vec::new(),
            color_by: ColorBy::Mode,
            expr_input: String::new(),
            expr_open: false,
            fitted_for: None,
            script_zoom: None,
            follow: false,
            show_gps: true,
            plan_pin: [None; 3],
            pinned_for: None,
            colors: None,
            drawn: None,
            show_photos: true,
            show_notes: true,
            show_profile: false,
            profile: Default::default(),
            shots: None,
            icon: None,
        }
    }
}

fn http_options() -> HttpOptions {
    let cache = crate::dirs::cache_dir().map(|d| d.join("tiles"));
    HttpOptions {
        cache,
        user_agent: Some(walkers::HeaderValue::from_static(concat!(
            "strake/",
            env!("CARGO_PKG_VERSION"),
            " (ArduPilot log viewer)"
        ))),
        ..Default::default()
    }
}

/// A tile source for a provider (not `Provider::None`), with the finest zoom it serves.
fn make_tiles(p: Provider, ctx: &egui::Context) -> Option<(HttpTiles, u8)> {
    // Tests never download (see `net`): the map draws without imagery.
    if cfg!(test) {
        return None;
    }
    fn with<S: TileUrls + Send + Sync + 'static>(s: S, ctx: &egui::Context) -> (HttpTiles, u8) {
        let max_zoom = s.max_zoom();
        (HttpTiles::with_options(s, http_options(), ctx.clone()), max_zoom)
    }
    Some(match p {
        Provider::OpenStreetMap => with(OpenStreetMap, ctx),
        Provider::Satellite => with(EsriImagery, ctx),
        Provider::Topo => with(OpenTopoMap(OpenTopoServer::A), ctx),
        Provider::None => return None,
    })
}

/// The address of a provider's tile.
fn tile_url(p: Provider, id: TileId) -> Option<String> {
    Some(match p {
        Provider::OpenStreetMap => OpenStreetMap.tile_url(id),
        Provider::Satellite => EsriImagery.tile_url(id),
        Provider::Topo => OpenTopoMap(OpenTopoServer::A).tile_url(id),
        Provider::None => return None,
    })
}

/// What asking for missing tiles again found: those the source doesn't have, and whether
/// another is worth fetching again.
#[derive(Debug, PartialEq)]
struct Asked {
    gaps: Vec<TileId>,
    again: bool,
}

/// Ask for `missing` with `get` (None: the source has no such tile), up to the first that
/// isn't a gap: that one alone is reason to fetch again.
fn ask(missing: &[TileId], get: impl Fn(TileId) -> anyhow::Result<Option<Vec<u8>>>) -> Asked {
    let gaps: Vec<TileId> = missing.iter().copied().take_while(|&id| matches!(get(id), Ok(None))).collect();
    let again = gaps.len() < missing.len();
    Asked { gaps, again }
}

/// Waits before rebuilding a provider's tiles to fetch the missing ones again, one per try.
const TILE_RETRY_DELAYS: [std::time::Duration; 3] =
    [std::time::Duration::from_secs(3), std::time::Duration::from_secs(10), std::time::Duration::from_secs(30)];

/// One provider's tiles. walkers marks a tile whose download failed (a dropped connection,
/// the server throttling a burst) as missing for good and stretches a coarser tile over its
/// place; over fields that reads as a blur of one color. When a tile the source should have
/// is drawn that way and nothing is loading, the tiles are rebuilt to fetch it again (the
/// ones already fetched come back from the disk cache), a few times at growing intervals.
/// walkers doesn't say why a tile is missing, so the source is asked first: where it has
/// none (Esri's finest zooms, away from towns) the coarser tile stays, and nothing is rebuilt.
struct ProviderTiles {
    provider: Provider,
    tiles: HttpTiles,
    max_zoom: u8,
    /// The tiles at or below `max_zoom` this frame drew a coarser one in place of, other
    /// than `gaps`.
    missing: Vec<TileId>,
    /// Tiles the source said it doesn't have.
    gaps: std::collections::HashSet<TileId>,
    /// The missing tiles being asked for, on a thread of their own.
    asking: Option<std::sync::mpsc::Receiver<Asked>>,
    /// Since when stand-ins have been drawn with nothing loading.
    stuck_since: Option<std::time::Instant>,
    retries: usize,
}

impl ProviderTiles {
    fn new(provider: Provider, ctx: &egui::Context) -> Option<Self> {
        let (tiles, max_zoom) = make_tiles(provider, ctx)?;
        Some(ProviderTiles {
            provider,
            tiles,
            max_zoom,
            missing: Vec::new(),
            gaps: Default::default(),
            asking: None,
            stuck_since: None,
            retries: 0,
        })
    }

    /// After a frame is drawn: rebuild if tiles stayed missing, and wait on until then.
    fn retry_missing(&mut self, ctx: &egui::Context) {
        let missing = std::mem::take(&mut self.missing);
        if let Some(rx) = &self.asking {
            let asked = match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                r => r.ok(),
            };
            self.asking = None;
            self.stuck_since = None;
            let Some(asked) = asked else { return };
            self.gaps.extend(asked.gaps);
            if asked.again {
                if let Some((tiles, _)) = make_tiles(self.provider, ctx) {
                    self.tiles = tiles;
                    self.retries += 1;
                }
            }
            ctx.request_repaint();
            return;
        }
        if missing.is_empty() {
            self.stuck_since = None;
            self.retries = 0; // all there: a later failure gets fresh tries
            return;
        }
        if walkers::Tiles::stats(&self.tiles).in_progress > 0 {
            self.stuck_since = None;
            return;
        }
        let Some(&delay) = TILE_RETRY_DELAYS.get(self.retries) else { return };
        let waited = self.stuck_since.get_or_insert_with(std::time::Instant::now).elapsed();
        if waited < delay {
            ctx.request_repaint_after(delay - waited);
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (provider, ctx) = (self.provider, ctx.clone());
        let spawned = std::thread::Builder::new().name("map-missing".into()).spawn(move || {
            let get = |id| tile_url(provider, id).map_or(Ok(None), |url| crate::net::get_bytes(&url, 4 << 20));
            let _ = tx.send(ask(&missing, get));
            ctx.request_repaint();
        });
        self.asking = spawned.is_ok().then_some(rx);
    }
}

impl walkers::Tiles for ProviderTiles {
    fn at(&mut self, tile_id: TileId) -> Option<walkers::TilePiece> {
        let piece = self.tiles.at(tile_id);
        let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        if tile_id.zoom <= self.max_zoom
            && piece.as_ref().is_none_or(|p| p.uv != whole)
            && !self.gaps.contains(&tile_id)
        {
            self.missing.push(tile_id);
        }
        piece
    }

    fn attribution(&self) -> Attribution {
        self.tiles.attribution()
    }

    fn tile_size(&self) -> u32 {
        self.tiles.tile_size()
    }

    fn stats(&self) -> walkers::Stats {
        self.tiles.stats()
    }
}

impl MapState {
    /// Settings for screenshot runs (`STRAKE_MAP`), comma-separated: `follow`, `zoom=Z`
    /// (a tile zoom level, taken after the first fit), `profile` (the vertical profile).
    pub fn script(&mut self, v: &str) {
        for w in v.split(',').map(str::trim) {
            match w.split_once('=') {
                None if w == "follow" => self.follow = true,
                None if w == "profile" => self.show_profile = true,
                Some(("zoom", z)) => self.script_zoom = z.trim().parse().ok(),
                _ => {}
            }
        }
    }

    /// A custom series renamed: the color expression uses the new name.
    pub fn rename_custom(&mut self, old: &str, new: &str) {
        if let Some(r) = expr::rename_name(&self.expr_input, old, new) {
            self.expr_input = r;
        }
        if let ColorBy::Expr(e) = &mut self.color_by {
            if let Some(r) = expr::rename_name(e, old, new) {
                *e = r;
            }
        }
    }

    /// Color the track by an expression, as if typed into the box.
    pub fn set_color_expr(&mut self, e: &str) {
        self.expr_input = e.to_string();
        self.color_by = ColorBy::Expr(e.to_string());
    }

    #[cfg(test)]
    pub(crate) fn look_at(&mut self, lat: f64, lon: f64) {
        self.memory.center_at(lat_lon(lat, lon));
    }

    #[cfg(test)]
    pub(crate) fn zoom_level(&self) -> f64 {
        self.memory.zoom()
    }

    /// Where the map is centered, unless it is where it started.
    #[cfg(test)]
    pub(crate) fn looking_at(&self) -> Option<(f64, f64)> {
        self.memory.detached().map(|p| (p.y(), p.x()))
    }

    /// Frame the track: what matters at any moment. Missions, fences and rally points can
    /// reach far beyond it (a rally point miles away, a default fence circle), and would
    /// shrink the flight to a dot.
    fn fit(&mut self, track: &Track, size: egui::Vec2) {
        let (mut la0, mut la1, mut lo0, mut lo1) = (90.0f64, -90.0f64, 180.0f64, -180.0f64);
        let pts = track.lat.iter().copied().zip(track.lon.iter().copied());
        for (la, lo) in pts.filter(|(la, lo)| la.is_finite() && lo.is_finite()) {
            la0 = la0.min(la);
            la1 = la1.max(la);
            lo0 = lo0.min(lo);
            lo1 = lo1.max(lo);
        }
        if la0 > la1 {
            return; // no positions
        }
        // A track across the antimeridian spans less with longitudes taken 0..360.
        if let Some((a, b)) = antimeridian_span(track.lon.iter().copied()).filter(|(a, b)| b - a < lo1 - lo0) {
            (lo0, lo1) = (a, b);
        }
        let center_lon = ((lo0 + lo1) / 2.0 + 180.0).rem_euclid(360.0) - 180.0;
        self.memory.center_at(lat_lon((la0 + la1) / 2.0, center_lon));
        // Mercator: pixels per degree of longitude at zoom z = 256 * 2^z / 360.
        // Clamped to the Web Mercator limit: a stray ±90° point would otherwise give ±inf.
        let merc = |lat: f64| {
            (std::f64::consts::FRAC_PI_4 + lat.clamp(-85.05, 85.05).to_radians() / 2.0).tan().ln().to_degrees()
        };
        let dx = (lo1 - lo0).max(1e-5);
        let dy = (merc(la1) - merc(la0)).max(1e-5);
        let zx = ((size.x as f64 * 0.85) * 360.0 / (256.0 * dx)).log2();
        let zy = ((size.y as f64 * 0.85) * 360.0 / (256.0 * dy)).log2();
        let _ = self.memory.set_zoom(zx.min(zy).clamp(2.0, 19.0));
    }
}

/// The longitude range of `lons` taken 0..360 (west longitudes plus 360), which is the
/// tighter one for a track across ±180°.
fn antimeridian_span(lons: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for x in lons.filter(|x| x.is_finite()) {
        let x = if x < 0.0 { x + 360.0 } else { x };
        lo = lo.min(x);
        hi = hi.max(x);
    }
    (lo <= hi).then_some((lo, hi))
}

/// Each track point's color, and the value range the colors span (or why there are no
/// values to color by: an expression that doesn't evaluate).
fn point_colors(st: &mut AppState, li: usize, color_by: &ColorBy) -> (Vec<Color32>, Result<(f64, f64), String>) {
    let l = &st.logs[li];
    let tr = &l.track;
    let values: Result<Vec<f64>, String> = match color_by {
        ColorBy::Mode => {
            return (
                tr.t.iter()
                    .map(|&t| l.log.mode_at(t).map(|m| mode_color(&m.name, true)).unwrap_or(Color32::GRAY))
                    .collect(),
                Ok((0.0, 0.0)),
            );
        }
        ColorBy::Solid => return (vec![Color32::from_rgb(255, 90, 60); tr.t.len()], Ok((0.0, 0.0))),
        ColorBy::Altitude => Ok(tr.alt.clone()),
        ColorBy::Speed => {
            let mut v = vec![0.0; tr.t.len()];
            for (i, s) in v.iter_mut().enumerate().skip(1) {
                let dn = (tr.lat[i] - tr.lat[i - 1]) * 111_320.0;
                let de = crate::util::dlon(tr.lon[i - 1], tr.lon[i]) * 111_320.0 * tr.lat[i].to_radians().cos();
                let dt = (tr.t[i] - tr.t[i - 1]).max(1e-3);
                *s = (dn * dn + de * de).sqrt() / dt;
            }
            if v.len() > 1 {
                v[0] = v[1];
            }
            Ok(v)
        }
        ColorBy::Expr(e) => {
            // Series times are on the plots' timeline.
            let t: Vec<f64> = tr.t.iter().map(|t| t + l.offset()).collect();
            st.logs[li].series(e).map(|s| expr::resample(&s.time, &s.values, &t))
        }
    };
    let v = match values {
        Ok(v) => v,
        Err(e) => return (vec![Color32::GRAY; st.logs[li].track.t.len()], Err(e)),
    };
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    s.sort_by(f64::total_cmp);
    // 2–98 percentile range, robust to outliers
    let (lo, hi) = if s.is_empty() { (0.0, 1.0) } else { (s[s.len() / 50], s[s.len() * 49 / 50]) };
    let span = (hi - lo).max(1e-9);
    // 64 steps, finer than the eye tells apart on a track, so neighboring points share a
    // color: the track thins and draws as long runs instead of a segment per point.
    let step = |x: f64| (((x - lo) / span).clamp(0.0, 1.0) * 63.0).round() / 63.0;
    (v.iter().map(|x| if x.is_finite() { turbo(step(*x)) } else { Color32::GRAY }).collect(), Ok((lo, hi)))
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    let li = st.current;
    if st.logs[li].track.is_empty() {
        ui.label("This log has no position data (POS / GPS / GLOBAL_POSITION_INT).");
        return;
    }

    let mut ms = std::mem::take(&mut st.map);
    let mut fit = false;
    let data_key = st.logs[li].data_key();
    if ms.shots.as_ref().is_none_or(|(k, _)| *k != data_key) {
        ms.shots = Some((data_key, std::sync::Arc::new(crate::camera::shots(&st.logs[li].log))));
    }
    let shots = ms.shots.as_ref().unwrap().1.clone();
    // Which mission / fence / rally version to draw: the one in effect at the cursor, or a
    // pinned one. A pin belongs to one log: another log starts by following the cursor.
    if ms.pinned_for != Some(st.logs[li].id) {
        ms.plan_pin = [None; 3];
        ms.pinned_for = Some(st.logs[li].id);
    }
    let plan_t = st.shared.time().map(|t| st.to_log_time(t));
    let views = plan_views(&st.logs[li].log, &mut ms.plan_pin, plan_t);
    let pins_before = ms.plan_pin;
    ui.horizontal_wrapped(|ui| {
        let label = match &ms.color_by {
            ColorBy::Mode => "Color: mode".to_string(),
            ColorBy::Altitude => "Color: altitude".into(),
            ColorBy::Speed => "Color: speed".into(),
            ColorBy::Solid => "Color: solid".into(),
            // The box beside it shows the expression.
            ColorBy::Expr(_) => "Color: expression".into(),
        };
        let mut open_expr = false;
        let picked = egui::ComboBox::from_id_salt("map-color").selected_text(label).show_ui(ui, |ui| {
            let picked = [
                (ColorBy::Mode, "Flight mode"),
                (ColorBy::Altitude, "Altitude"),
                (ColorBy::Speed, "Ground speed"),
                (ColorBy::Solid, "Solid"),
            ]
            .into_iter()
            .fold(false, |any, (c, name)| ui.selectable_value(&mut ms.color_by, c, name).changed() || any);
            let is_expr = matches!(ms.color_by, ColorBy::Expr(_));
            open_expr = ui
                .selectable_label(is_expr, "Expression…")
                .on_hover_text("Any field or expression, e.g. BAT.Volt or VIBE.VibeZ")
                .clicked();
            picked
        });
        let picked = egui::InnerResponse {
            response: picked.response.on_hover_text("Track color: what the flight path is colored by"),
            ..picked
        };
        // A choice here replaces the expression (which would otherwise come back on its
        // box's next blur).
        if picked.inner == Some(true) {
            ms.expr_input.clear();
            ms.expr_open = false;
        }
        if open_expr {
            ms.expr_open = true;
        }
        if ms.expr_open || matches!(ms.color_by, ColorBy::Expr(_)) {
            let r = ui
                .add(
                    egui::TextEdit::singleline(&mut ms.expr_input)
                        .hint_text("color by expression")
                        .desired_width(140.0),
                )
                .on_hover_text(
                    "Color the track by any field or expression, e.g. BAT.Volt or VIBE.VibeZ. Applied on Enter \
                     or when you click elsewhere; empty goes back to flight mode.",
                );
            if open_expr {
                r.request_focus();
            }
            // Applied however the box is left: Enter, Tab or a click elsewhere.
            if r.lost_focus() {
                let e = ms.expr_input.trim();
                if !e.is_empty() {
                    ms.color_by = ColorBy::Expr(e.to_string());
                } else {
                    ms.expr_open = false;
                    if matches!(ms.color_by, ColorBy::Expr(_)) {
                        ms.color_by = ColorBy::Mode;
                    }
                }
            }
        }
        crate::plot::toolbar_menu(ui, true, "Layers", |ui| {
            ui.label(RichText::new("Base map").weak());
            for p in [Provider::OpenStreetMap, Provider::Satellite, Provider::Topo, Provider::None] {
                ui.radio_value(&mut st.settings.map_provider, p, p.label());
            }
            ui.separator();
            ui.checkbox(&mut ms.show_gps, "GPS traces")
                .on_hover_text("Each GPS receiver's own positions, for the time range shown in the plots");
            ui.add_enabled_ui(!shots.is_empty(), |ui| {
                ui.checkbox(&mut ms.show_photos, format!("Photos ({})", shots.len())).on_hover_text(
                    "Camera events (CAM: the camera's feedback; TRIG: the autopilot's trigger), bold for the \
                     time range shown in the plots. Hover one for its details, click it to move the cursor there",
                );
            })
            .response
            .on_disabled_hover_text("This log has no camera events");
            ui.checkbox(&mut ms.show_notes, "Notes").on_hover_text(
                "Notes on this log, as pins where the vehicle was at each one's start. Hover one to \
                 read it, click it to go to it",
            );
            ui.separator();
            ui.checkbox(&mut ms.show_profile, "Vertical profile")
                .on_hover_text("Under the map: the track's altitude over the terrain, against the distance flown");
            if ms.show_profile {
                crate::terrain::elevation_choice(
                    ui,
                    &mut st.settings.terrain,
                    "Where the ground's height comes from, here and in the 3D view. Terrarium: AWS terrain tiles \
                     (10–30 m). SRTM: ArduPilot's terrain server, the data the vehicle itself uses",
                );
            }
        })
        .on_hover_text("The base map, and what is drawn over it besides the track");
        fit = ui.button("Fit").on_hover_text("Frame the flight track").clicked();
        ui.checkbox(&mut ms.follow, "Follow").on_hover_text("Keep the vehicle in view as the cursor moves");
        // Only for logs with several versions of a mission, fence or rally points to choose
        // from. The label over the map says which is drawn.
        if views.iter().any(|v| v.n > 1) {
            let log = &st.logs[li].log;
            crate::plot::toolbar_menu(ui, true, "Plans", |ui| {
                for v in views.iter().filter(|v| v.n > 1) {
                    let kind = v.kind;
                    let pin = &mut ms.plan_pin[kind as usize];
                    ui.label(RichText::new(kind.label()).weak());
                    v.version_choices(ui, log, pin);
                    ui.separator();
                }
                if ui.button("Export…").on_hover_text("Save mission, fence or rally versions as files").clicked() {
                    let shown: Vec<(PlanKind, usize)> = views.iter().filter_map(|v| Some((v.kind, v.shown?))).collect();
                    st.export_plans = Some(crate::state::PlanExport::new(st.logs[li].id, log, &shown));
                    ui.close();
                }
            })
            .on_hover_text("Which version of the mission, fence and rally points to draw, and export them");
        }
    });
    // Again when a choice changed, so it is drawn this frame.
    let plan_views =
        if ms.plan_pin == pins_before { views } else { plan_views(&st.logs[li].log, &mut ms.plan_pin, plan_t) };
    let shots = if ms.show_photos { shots } else { Default::default() };
    let notes = if ms.show_notes { st.notes.shown(st.logs[li].id) } else { Vec::new() };
    let note_selected = st.notes.selected;
    let mut note_clicked: Option<crate::notes::Note> = None;
    let clock = st.clock();
    let units = st.settings.units;
    let plot_offset = st.logs[li].offset();

    // Colors (cached per loaded log and color mode)
    let lid = st.logs[li].id;
    let key = (st.logs[li].key(), color_key(&ms.color_by));
    // An expression's fields not read from the log yet are read on a worker: gray until
    // then, and not cached.
    let ctx = ui.ctx().clone();
    let reading = matches!(&ms.color_by, ColorBy::Expr(e) if !st.logs[li].ready(e, &ctx));
    if !reading && ms.colors.as_ref().map(|c| &c.0) != Some(&key) {
        let (c, r) = point_colors(st, li, &ms.color_by);
        ms.colors = Some((key, std::sync::Arc::new(c), r));
    }
    let (colors, vrange) = match &ms.colors {
        Some(c) if !reading => (c.1.clone(), c.2.clone()),
        _ => (std::sync::Arc::new(vec![Color32::GRAY; st.logs[li].track.t.len()]), Err(String::new())),
    };

    let l = &st.logs[li];
    let track = l.track.clone();
    let gps = if ms.show_gps { l.gps.clone() } else { Default::default() };
    // The plots' visible time range: the track is drawn at full strength there and faint
    // elsewhere; GPS traces only there.
    let (v0, v1) = st
        .shared
        .view_x
        .map(|(a, b)| (st.to_log_time(a), st.to_log_time(b)))
        .unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let log = l.log.clone();
    // With a filter, only its stretches in that range.
    let bold = crate::time_filter::within(crate::time_filter::of_log(&st.shared.filter, &log).as_deref(), (v0, v1));
    // Legend, above the map (the map takes all the room left below it), on one line, or on
    // more in a narrow pane: the GPS traces, then what the track's color means.
    let mut seen: Vec<&str> = Vec::new();
    for m in &log.modes {
        if !seen.contains(&m.name.as_str()) {
            seen.push(&m.name);
        }
    }
    let t_now = st.shared.time().map(|t| st.to_log_time(t));
    let fence_params = FenceParams::at(&log, t_now.unwrap_or(log.t_max));
    // A mode clicked in the legend: the plots zoom to its next stretch, as a click on a plot's
    // mode band does (each click steps on, after the last back to the first).
    let segments = crate::plot::mode_segments(&log);
    let off = l.offset();
    let view_start = st.shared.view_x.map(|v| v.0);
    let mut zoom_to = None;
    ui.horizontal_wrapped(|ui| {
        // The fence from parameters (nothing to say about one that is off and uses no parts),
        // in words on hover.
        if let Some(f) = fence_params.as_ref().filter(|f| f.enabled || f.kind != 0) {
            let (text, color) =
                if f.enabled { ("◯ fence on", FENCE_IN) } else { ("◌ fence off", ui.visuals().weak_text_color()) };
            legend_item(ui, [RichText::new(text).color(color)]).on_hover_text(f.describe(&units));
            if !gps.is_empty() || !matches!(ms.color_by, ColorBy::Solid) {
                ui.separator();
            }
        }
        if !gps.is_empty() {
            legend_item(ui, [RichText::new(format!("━ vehicle ({})", track.source)).weak()])
                .on_hover_text("Bold for the time range shown in the plots, faint elsewhere");
            for (n, g) in gps.iter().enumerate() {
                legend_item(ui, [RichText::new(format!("━ {}", g.source)).color(gps_color(n))]);
            }
            ui.separator();
        }
        if matches!(ms.color_by, ColorBy::Mode) {
            // The track's colors (bright, as over any map), the names in the text color.
            for n in &seen {
                let segs: Vec<(f64, f64)> =
                    segments.iter().filter(|g| g.name == *n).map(|g| (g.start + off, g.end + off)).collect();
                let r = legend_item(ui, [RichText::new("■ ").color(mode_color(n, true)), RichText::new(*n)])
                    .interact(egui::Sense::click());
                if segs.is_empty() {
                    continue;
                }
                let total: f64 = segs.iter().map(|s| s.1 - s.0).sum();
                let r = r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(match segs.len() {
                    1 => format!("{n}: {}. Click to zoom the plots to it", crate::plot::fmt_duration(total)),
                    k => format!(
                        "{n}: {k} times, {} in all. Click to zoom the plots to the next",
                        crate::plot::fmt_duration(total)
                    ),
                });
                if r.clicked() {
                    let next = view_start.and_then(|v| segs.iter().find(|s| s.0 > v + 1e-6));
                    zoom_to = Some(*next.unwrap_or(&segs[0]));
                }
            }
        } else if reading {
            ui.label(RichText::new(crate::plot::READING).weak());
        } else if let Err(e) = &vrange {
            ui.colored_label(ui.visuals().error_fg_color, format!("Can't color by this expression: {e}"));
        } else if let (false, Ok(vrange)) = (matches!(ms.color_by, ColorBy::Solid), &vrange) {
            ui.label(RichText::new(format!("{:.2}", vrange.0)).monospace());
            let (r, p) = ui.allocate_painter(egui::vec2(160.0, 12.0), egui::Sense::hover());
            for k in 0..32 {
                let x0 = r.rect.left() + r.rect.width() * k as f32 / 32.0;
                let x1 = r.rect.left() + r.rect.width() * (k + 1) as f32 / 32.0;
                p.rect_filled(egui::Rect::from_x_y_ranges(x0..=x1, r.rect.y_range()), 0.0, turbo(k as f64 / 31.0));
            }
            ui.label(RichText::new(format!("{:.2}", vrange.1)).monospace());
        }
    });
    if let Some(span) = zoom_to {
        st.shared.zoom(Some(span));
    }
    let pointed = if ms.show_profile {
        let by_mode = matches!(ms.color_by, ColorBy::Mode);
        let colors = (!by_mode).then(|| (&colors[..], (color_key(&ms.color_by), reading)));
        let under = crate::vertical_profile::Under { pane: "map", colors, fit, follow: ms.follow };
        crate::vertical_profile::ui(ui, st, &mut ms.profile, li, under)
    } else {
        Default::default()
    };
    let size = ui.available_size();
    // A pane not laid out yet (no size) would fit to the widest zoom: wait for a size.
    if (fit || ms.fitted_for != Some(lid)) && size.x > 1.0 && size.y > 1.0 {
        ms.fit(&track, size);
        ms.fitted_for = Some(lid);
        if let Some(z) = ms.script_zoom.take() {
            let _ = ms.memory.set_zoom(z);
        }
    }
    let marker = t_now.and_then(|t| track.at(t));
    if ms.follow {
        if let Some((la, lo, _)) = marker {
            ms.memory.center_at(lat_lon(la, lo));
        }
    }
    let home = lat_lon(track.lat[0], track.lon[0]);
    // The green dot: home in effect at the cursor (the fence circle's center too), or where
    // the track starts in a log that records no home.
    let home_mark = fence_params
        .as_ref()
        .and_then(|f| f.home)
        .or_else(|| log.home_at(t_now.unwrap_or(log.t_max)))
        .map(|(la, lo)| lat_lon(la, lo));
    let provider = st.settings.map_provider;
    let ctx = ui.ctx().clone();
    let statuses: Vec<(String, bool)> = plan_views.iter().filter_map(|v| v.status(&log)).collect();
    let heading = t_now.and_then(|t| attitude_at(&log, t)).map(|a| a.2);
    if ms.icon.as_ref().is_none_or(|(k, _)| *k != data_key) {
        ms.icon = Some((data_key, std::sync::Arc::new(crate::vehicle_icon::pieces(&log))));
    }
    let icon = ms.icon.as_ref().unwrap().1.clone();
    let vehicle_color = st.settings.vehicle_color;
    let mut clicked_t = pointed.clicked;
    let mut hover_t = pointed.hovered;
    // The command selected in the Mission pane. A new one out of view is brought into it,
    // unless the map is following the vehicle.
    let selected = st.mission.selected_place(lid).filter(|m| shows_item(&log, &plan_views, m));
    let reveal = std::mem::take(&mut st.mission.reveal) && !ms.follow;
    let mut pan_to = None;

    let (log_key, color_key, show_gps) = (st.logs[li].key(), color_key(&ms.color_by), ms.show_gps);
    let (memory, tiles, drawn) = {
        let MapState { memory, tiles, drawn, .. } = &mut ms;
        (memory, tiles, drawn)
    };
    // Tile sources are created on first use and kept per provider.
    if !tiles.iter().any(|t| t.provider == provider) {
        tiles.extend(ProviderTiles::new(provider, &ctx));
    }
    let mut tiles_ref: Option<&mut ProviderTiles> = tiles.iter_mut().find(|t| t.provider == provider);
    let attribution = tiles_ref.as_ref().map(|t| walkers::Tiles::attribution(&**t).text);
    // Mouse wheel zooms (walkers' default needs Ctrl held and pans on a plain wheel).
    let map =
        Map::new(tiles_ref.as_deref_mut().map(|t| t as &mut dyn walkers::Tiles), memory, home).zoom_with_ctrl(false);
    // In a Ui of its own: walkers takes the wheel anywhere over the Ui it is in, which would
    // otherwise be the whole pane, with the toolbar and the vertical profile.
    let area = egui::UiBuilder::new().id_salt("map-area").max_rect(ui.available_rect_before_wrap());
    let mut map_ui = ui.new_child(area);
    map.show(&mut map_ui, |ui, response, projector, _mem| {
        let painter = ui.painter_at(response.rect);
        let view = {
            let a = projector.project(home).to_pos2();
            let b = projector.project(lat_lon(track.lat[0] + 0.01, track.lon[0] + 0.01)).to_pos2();
            [a.x.to_bits(), a.y.to_bits(), b.x.to_bits(), b.y.to_bits()]
        };
        let key = DrawnKey {
            log: log_key,
            colors: color_key.clone(),
            range: bold.iter().map(|(a, b)| (a.to_bits(), b.to_bits())).collect(),
            gps: show_gps,
            view,
            ppp: ui.ctx().pixels_per_point().to_bits(),
        };
        if drawn.as_ref().is_none_or(|d| d.key != key) {
            *drawn = Some(project_track(ui.ctx(), projector, &track, &gps, &colors, &bold, key));
        }
        let Drawn { pts, idx, mesh, .. } = drawn.as_ref().unwrap();
        painter.add(Shape::Mesh(mesh.clone()));
        // The fence set by parameters: a circle around home (dashed when the fence is off).
        if let Some(f) = &fence_params {
            f.draw(&painter, projector);
        }
        // Mission, fence and rally points: faded when not the version in effect at the cursor.
        for v in &plan_views {
            let Some(k) = v.shown else { continue };
            let items = &log.plans.get(v.kind)[k].items;
            let fade = if v.is_active() { 1.0 } else { 0.4 };
            match v.kind {
                PlanKind::Mission => {
                    draw_mission(&painter, projector, items, fade, v.is_active().then_some(v.seq).flatten())
                }
                PlanKind::Fence => draw_fence(&painter, projector, items, fade),
                PlanKind::Rally => draw_rally(&painter, projector, items, fade),
            }
        }
        if let Some(m) = &selected {
            draw_selected(&painter, projector, m);
            let in_view = response.rect.intersect(ui.clip_rect()).shrink(20.0);
            if reveal && !in_view.contains(item_pos(projector, m)) {
                pan_to = Some(lat_lon(m.lat, m.lon));
            }
        }
        let mut y = response.rect.top() + 6.0;
        for (text, warn) in &statuses {
            let r = text_on_backdrop_wrapped(
                &painter,
                egui::pos2(response.rect.left() + 6.0, y),
                egui::Align2::LEFT_TOP,
                text.clone(),
                egui::FontId::proportional(12.0),
                if *warn { Color32::from_rgb(255, 205, 90) } else { Color32::WHITE },
                Color32::from_black_alpha(170),
                // The visible part: the map can extend under the pane's edge.
                (response.rect.intersect(ui.clip_rect()).width() - 18.0).max(40.0),
            );
            y = r.bottom() + 4.0;
        }
        // Camera events: squares, faint outside the plots' time range.
        let mut shot_hover: Option<(usize, Pos2)> = None;
        let hp = response.hover_pos();
        let visible = response.rect.expand(8.0);
        for (k, s) in shots.iter().enumerate() {
            let p = projector.project(lat_lon(s.lat, s.lon)).to_pos2();
            if !visible.contains(p) {
                continue;
            }
            let base = if s.source.starts_with("TRIG") {
                Color32::from_rgb(120, 200, 255)
            } else {
                Color32::from_rgb(255, 255, 255)
            };
            let fade = if crate::time_filter::shows(Some(&bold), s.t) { 1.0 } else { 0.35 };
            let r = egui::Rect::from_center_size(p, egui::vec2(7.0, 7.0));
            painter.rect_filled(r, 1.0, base.gamma_multiply(fade));
            painter.rect_stroke(
                r,
                1.0,
                Stroke::new(1.0, Color32::BLACK.gamma_multiply(fade)),
                egui::StrokeKind::Outside,
            );
            if let Some(h) = hp {
                let d = p.distance_sq(h);
                if d < 8.0 * 8.0 && shot_hover.is_none_or(|(_, q)| d < q.distance_sq(h)) {
                    shot_hover = Some((k, p));
                }
            }
        }
        if let Some((k, p)) = shot_hover {
            let s = &shots[k];
            painter.rect_stroke(
                egui::Rect::from_center_size(p, egui::vec2(12.0, 12.0)),
                2.0,
                Stroke::new(2.0, Color32::WHITE),
                egui::StrokeKind::Outside,
            );
            hover_t = Some(s.t);
            if response.clicked() {
                clicked_t = Some(s.t);
            }
            let text = format!("{}\n{}  (click: cursor here)", s.describe_in(&units), clock.fmt(s.t + plot_offset));
            response.clone().on_hover_text_at_pointer(text);
        }
        // Notes: a pin where the vehicle was at each one's start (the selected one larger).
        let dark = ui.visuals().dark_mode;
        let mut note_hover: Option<(usize, Pos2, f32)> = None;
        for (k, s) in notes.iter().enumerate() {
            let Some((la, lo, _)) = track.at(s.note.t0) else { continue };
            let p = projector.project(lat_lon(la, lo)).to_pos2();
            if !visible.contains(p) {
                continue;
            }
            let c = crate::notes_pane::note_color(dark, s.mine);
            let sel = note_selected == Some(s.note.id);
            let head = p - egui::vec2(0.0, if sel { 16.0 } else { 13.0 });
            painter.line_segment([p, head], Stroke::new(2.0, Color32::BLACK));
            painter.circle(head, if sel { 6.0 } else { 4.5 }, c, Stroke::new(1.0, Color32::BLACK));
            if let Some(h) = hp {
                let d = head.distance_sq(h).min(p.distance_sq(h));
                if d < 9.0 * 9.0 && note_hover.is_none_or(|(_, _, best)| d < best) {
                    note_hover = Some((k, head, d));
                }
            }
        }
        let note_hover = note_hover.filter(|_| shot_hover.is_none());
        if let Some((k, head, _)) = note_hover {
            let s = &notes[k];
            painter.circle_stroke(head, 8.0, Stroke::new(2.0, Color32::WHITE));
            hover_t = Some(s.note.t0);
            if response.clicked() {
                note_clicked = Some(s.note.clone());
            }
            response.clone().on_hover_ui_at_pointer(|ui| crate::notes_pane::tooltip(ui, &clock, s, plot_offset));
        }
        let home_px = home_mark.map_or(pts[0], |h| projector.project(h).to_pos2());
        painter.circle(home_px, 5.0, Color32::from_rgb(60, 200, 60), Stroke::new(1.0, Color32::BLACK));
        // Vehicle marker
        if let Some((la, lo, alt)) = marker {
            let p = projector.project(lat_lon(la, lo)).to_pos2();
            let yaw = heading.unwrap_or(0.0).to_radians() as f32;
            let [r, g, b] = vehicle_color;
            crate::vehicle_icon::draw(&painter, &icon, p, yaw, 17.0, Color32::from_rgb(r, g, b), Color32::BLACK);
            text_on_backdrop(
                &painter,
                p + egui::vec2(14.0, 10.0),
                egui::Align2::LEFT_TOP,
                units.fmt_alt(alt, 1),
                egui::FontId::monospace(11.0),
                Color32::WHITE,
                Color32::from_black_alpha(170),
            );
        }
        // Hover / click on track → time (a camera event or note pin under the pointer comes first)
        if let Some(hp) = response.hover_pos().filter(|_| shot_hover.is_none() && note_hover.is_none()) {
            let best = pts.iter().enumerate().map(|(i, p)| (i, p.distance_sq(hp))).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((k, d2)) = best {
                if d2 < 12.0 * 12.0 {
                    painter.circle_stroke(pts[k], 6.0, Stroke::new(2.0, Color32::WHITE));
                    hover_t = Some(track.t[idx[k]]);
                    if response.clicked() {
                        clicked_t = Some(track.t[idx[k]]);
                    }
                }
            }
        }
        if let Some(a) = attribution {
            let r = response.rect;
            text_on_backdrop(
                &painter,
                r.right_bottom() - egui::vec2(4.0, 4.0),
                egui::Align2::RIGHT_BOTTOM,
                a.to_string(),
                egui::FontId::proportional(10.0),
                Color32::from_gray(30),
                Color32::from_white_alpha(190),
            );
        }
    });
    if let Some(t) = tiles_ref {
        t.retry_missing(&ctx);
    }
    if let Some(p) = pan_to {
        ms.memory.center_at(p);
        ctx.request_repaint();
    }

    if let Some(n) = note_clicked {
        st.notes.select(Some(n.id));
        st.show_pane = Some("Notes");
        crate::notes_pane::go_to(st, &n, plot_offset);
    } else if let Some(t) = clicked_t {
        st.shared.center_on(st.to_timeline(t));
    }
    st.shared.set_hover(hover_t.map(|t| st.to_timeline(t)));
    st.map = ms;
}

/// Project the track and GPS traces and build their shapes.
///
/// The track is thinned in screen space: points closer than ~1 px to the last kept one are
/// dropped (changes of color, or into or out of the plots' time range, are always kept), so
/// long logs stay cheap to draw. Runs of one color (and in or out of the range) become
/// polylines, faint outside the range. GPS receivers are drawn over the plots' range only.
fn project_track(
    ctx: &egui::Context,
    projector: &walkers::Projector,
    track: &Track,
    gps: &[Track],
    colors: &[Color32],
    bold: &[(f64, f64)],
    key: DrawnKey,
) -> Drawn {
    let in_view = |i: usize| crate::time_filter::shows(Some(bold), track.t[i]);
    let mut pts: Vec<Pos2> = Vec::with_capacity(track.t.len().min(20_000));
    let mut idx: Vec<usize> = Vec::with_capacity(pts.capacity());
    for i in 0..track.t.len() {
        let p = projector.project(lat_lon(track.lat[i], track.lon[i])).to_pos2();
        let keep = match (pts.last(), idx.last()) {
            (Some(q), Some(&j)) => {
                q.distance_sq(p) >= 1.0 || colors[j] != colors[i] || in_view(j) != in_view(i) || i + 1 == track.t.len()
            }
            _ => true,
        };
        if keep {
            pts.push(p);
            idx.push(i);
        }
    }
    let mut shapes = Vec::new();
    let inside = |k: usize| in_view(idx[k]);
    let mut start = 0;
    for k in 1..=pts.len() {
        if k == pts.len() || colors[idx[k]] != colors[idx[start]] || inside(k) != inside(start) {
            let end = k.min(pts.len() - 1);
            if end > start {
                let stroke = if inside(start) {
                    Stroke::new(2.5, colors[idx[start]])
                } else {
                    Stroke::new(1.5, colors[idx[start]].gamma_multiply(0.3))
                };
                shapes.push(Shape::line(pts[start..=end].to_vec(), stroke));
            }
            start = k;
        }
    }
    for (n, g) in gps.iter().enumerate() {
        for &(v0, v1) in bold {
            let i0 = g.t.partition_point(|&t| t < v0);
            let i1 = g.t.partition_point(|&t| t <= v1);
            let mut line: Vec<Pos2> = Vec::with_capacity(i1.saturating_sub(i0).min(20_000));
            for i in i0..i1 {
                let p = projector.project(lat_lon(g.lat[i], g.lon[i])).to_pos2();
                if line.last().is_none_or(|q| q.distance_sq(p) >= 1.0) {
                    line.push(p);
                }
            }
            if line.len() > 1 {
                shapes.push(Shape::line(line, Stroke::new(1.5, gps_color(n))));
            }
        }
    }
    let opts = ctx.tessellation_options(|o| *o);
    let mut tess = egui::epaint::Tessellator::new(ctx.pixels_per_point(), opts, [1, 1], Vec::new());
    let mut mesh = egui::Mesh::default();
    for s in shapes {
        tess.tessellate_shape(s, &mut mesh);
    }
    Drawn { key, pts, idx, mesh: std::sync::Arc::new(mesh) }
}

/// Which version of a mission, fence or rally list the map shows, and how it relates to
/// the cursor.
pub(crate) struct PlanView {
    kind: PlanKind,
    pub(crate) n: usize,
    pub(crate) shown: Option<usize>,
    pinned: bool,
    /// The version in effect at the cursor.
    active: Option<usize>,
    has_cursor: bool,
    /// The mission item being flown at the cursor.
    pub(crate) seq: Option<u32>,
}

impl PlanView {
    /// A menu's choices of version: the one in effect at the cursor, or a fixed one.
    pub(crate) fn version_choices(&self, ui: &mut egui::Ui, log: &logcore::Log, pin: &mut Option<usize>) {
        ui.radio_value(pin, None, "Follow cursor").on_hover_text("Show the version in effect at the cursor");
        for (k, m) in log.plans.get(self.kind).iter().enumerate() {
            let here = if self.active == Some(k) { " · active at cursor" } else { "" };
            let text = format!("{} of {} · from {} · {} items{here}", k + 1, self.n, fmt_time(m.time), m.items.len());
            ui.radio_value(pin, Some(k), text);
        }
    }

    /// Drawn at full strength: the shown version is the one in effect at the cursor (or
    /// there is only one version and no cursor to compare against).
    pub(crate) fn is_active(&self) -> bool {
        self.shown.is_some() && (self.shown == self.active || (!self.has_cursor && self.n == 1))
    }

    /// The map's label for this list and whether it is a warning. A single version in
    /// effect at the cursor needs no label.
    pub(crate) fn status(&self, log: &logcore::Log) -> Option<(String, bool)> {
        let k = self.shown?;
        let name = if self.n > 1 {
            format!("{} {} of {}", self.kind.label(), k + 1, self.n)
        } else {
            self.kind.label().into()
        };
        let pinned = if self.pinned { " (chosen)" } else { "" };
        let loaded = fmt_time(log.plans.get(self.kind)[k].time);
        Some(match (self.has_cursor, self.active) {
            (false, _) if self.n > 1 => {
                (format!("{name}{pinned} · place the cursor to see which was in effect"), false)
            }
            (false, _) => return None,
            (true, Some(a)) if a == k => {
                if self.n == 1 && self.seq.is_none() {
                    return None;
                }
                let flying = self.seq.map(|s| format!(" · flying item {s}")).unwrap_or_default();
                (format!("{name}{pinned} · active at cursor{flying}"), false)
            }
            (true, Some(a)) => (format!("{name}{pinned} · NOT in effect at cursor (version {} is)", a + 1), true),
            (true, None) => (format!("{name}{pinned} · not loaded yet at cursor (from {loaded})"), true),
        })
    }
}

/// What to show for each of mission, fence and rally, given the pins and the cursor.
pub(crate) fn plan_views(log: &logcore::Log, pins: &mut [Option<usize>; 3], t_now: Option<f64>) -> Vec<PlanView> {
    PlanKind::ALL
        .into_iter()
        .map(|kind| {
            let n = log.plans.get(kind).len();
            let pin = &mut pins[kind as usize];
            if pin.is_some_and(|k| k >= n) {
                *pin = None;
            }
            let active = t_now.and_then(|t| log.plans.at(kind, t));
            PlanView {
                kind,
                n,
                shown: pin.or(active).or(if n > 0 { Some(0) } else { None }),
                pinned: pin.is_some(),
                active,
                has_cursor: t_now.is_some(),
                // Item 0 is home, which is never flown: MISSION_CURRENT gives 0 when no mission
                // is running.
                seq: if kind == PlanKind::Mission {
                    t_now.and_then(|t| log.mission_seq_at(t)).filter(|&s| s != 0)
                } else {
                    None
                },
            }
        })
        .collect()
}

/// Whether the mission version shown has exactly this item.
fn shows_item(log: &logcore::Log, views: &[PlanView], m: &MissionItem) -> bool {
    let shown = views[PlanKind::Mission as usize].shown;
    shown.is_some_and(|k| log.plans.get(PlanKind::Mission)[k].items.contains(m))
}

/// Screen position of an item.
fn item_pos(projector: &walkers::Projector, m: &MissionItem) -> Pos2 {
    projector.project(lat_lon(m.lat, m.lon)).to_pos2()
}

/// Waypoints joined in order, numbered; `current` is ringed (the item being flown).
fn draw_mission(
    painter: &egui::Painter,
    projector: &walkers::Projector,
    items: &[MissionItem],
    fade: f32,
    current: Option<u32>,
) {
    // The path joins navigation items only; DO_ items with a position (an ROI target, a new
    // home) are marked but not joined, as the vehicle doesn't fly to them.
    let all: Vec<(Pos2, u32, bool)> =
        items.iter().filter(|m| m.has_position()).map(|m| (item_pos(projector, m), m.seq, m.is_nav())).collect();
    let nav: Vec<(Pos2, u32)> = all.iter().filter(|a| a.2).map(|a| (a.0, a.1)).collect();
    for (p, seq, _) in all.iter().filter(|a| !a.2) {
        painter.rect(
            egui::Rect::from_center_size(*p, egui::vec2(14.0, 14.0)),
            2.0,
            Color32::from_rgba_unmultiplied(20, 20, 20, 160).gamma_multiply(fade),
            Stroke::new(1.0, Color32::from_white_alpha(200).gamma_multiply(fade)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            *p,
            egui::Align2::CENTER_CENTER,
            seq.to_string(),
            egui::FontId::proportional(9.0),
            Color32::from_white_alpha(220).gamma_multiply(fade),
        );
    }
    for w in nav.windows(2) {
        painter.line_segment(
            [w[0].0, w[1].0],
            Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 140).gamma_multiply(fade)),
        );
    }
    for (p, seq) in &nav {
        painter.circle(
            *p,
            8.0,
            Color32::from_rgba_unmultiplied(20, 20, 20, 200).gamma_multiply(fade),
            Stroke::new(1.5, Color32::WHITE.gamma_multiply(fade)),
        );
        painter.text(
            *p,
            egui::Align2::CENTER_CENTER,
            seq.to_string(),
            egui::FontId::proportional(10.0),
            Color32::WHITE.gamma_multiply(fade),
        );
    }
    if let Some((p, _)) = current.and_then(|s| nav.iter().find(|(_, q)| *q == s)) {
        painter.circle_stroke(*p, 12.0, Stroke::new(2.5, Color32::from_rgb(255, 220, 0)));
    }
}

/// The mark on the command selected in the Mission pane. Filled, and larger than the yellow
/// ring on the one being flown, so the two differ by more than color and can be seen together.
pub(crate) const SELECTED: Color32 = Color32::from_rgb(40, 120, 255);

fn draw_selected(painter: &egui::Painter, projector: &walkers::Projector, m: &MissionItem) {
    let p = item_pos(projector, m);
    painter.circle_stroke(p, 18.0, Stroke::new(6.0, Color32::WHITE));
    painter.circle_stroke(p, 18.0, Stroke::new(3.0, SELECTED));
    // Navigation commands are circles on the map and the others squares, as in `draw_mission`.
    let side = if m.is_nav() { 20.0 } else { 17.0 };
    let radius = if m.is_nav() { 10 } else { 2 };
    let r = egui::Rect::from_center_size(p, egui::Vec2::splat(side));
    painter.rect(r, radius, SELECTED, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Inside);
    painter.text(p, egui::Align2::CENTER_CENTER, m.seq.to_string(), egui::FontId::proportional(11.0), Color32::WHITE);
}

const FENCE_IN: Color32 = Color32::from_rgb(235, 70, 70);

/// GPS receiver traces: colors unlike the flight-mode and fence colors.
fn gps_color(n: usize) -> Color32 {
    use crate::theme::mocha::*;
    [SAPPHIRE, PINK, LAVENDER, TEAL][n % 4]
}

/// The fence as its parameters set it (in effect at a time): on or off, which parts are
/// used, the circle around home and the altitude limits. Uploaded polygons and circles
/// are drawn from the fence lists.
struct FenceParams {
    enabled: bool,
    /// FENCE_TYPE bits: 1 max altitude, 2 circle, 4 polygons, 8 min altitude.
    kind: u32,
    radius: f64,
    alt_max: f64,
    alt_min: f64,
    home: Option<(f64, f64)>,
}

impl FenceParams {
    /// `None` when the log has no fence parameters.
    fn at(log: &logcore::Log, t: f64) -> Option<Self> {
        let p = |n: &str| log.param_at(n, t);
        let kind = p("FENCE_TYPE")? as u32;
        Some(FenceParams {
            enabled: p("FENCE_ENABLE").unwrap_or(0.0) != 0.0 || p("FENCE_AUTOENABLE").unwrap_or(0.0) != 0.0,
            kind,
            radius: p("FENCE_RADIUS").unwrap_or(0.0),
            alt_max: p("FENCE_ALT_MAX").unwrap_or(f64::NAN),
            alt_min: p("FENCE_ALT_MIN").unwrap_or(f64::NAN),
            home: log.home_at(t),
        })
    }

    fn circle(&self) -> Option<((f64, f64), f64)> {
        (self.kind & 2 != 0 && self.radius > 0.0).then_some((self.home?, self.radius))
    }

    /// The fence parameters in words, distances in the chosen units (in meters, the
    /// parameters' own values as set).
    fn describe(&self, units: &crate::units::Units) -> String {
        let alt = |m: f64| {
            if units.length.is_feet() {
                units.fmt_alt(m, 0)
            } else {
                format!("{} m", logcore::fmt_num(m))
            }
        };
        let mut parts = vec![if self.enabled { "on".to_string() } else { "off (FENCE_ENABLE = 0)".to_string() }];
        if let Some((_, r)) = self.circle() {
            parts.push(format!("circle {} around home", units.fmt_dist(r)));
        }
        if self.kind & 1 != 0 && self.alt_max.is_finite() {
            parts.push(format!("max alt {}", alt(self.alt_max)));
        }
        if self.kind & 8 != 0 && self.alt_min.is_finite() {
            parts.push(format!("min alt {}", alt(self.alt_min)));
        }
        if self.kind & 4 != 0 {
            parts.push("polygons".into());
        }
        format!("Fence parameters: {}", parts.join(" · "))
    }

    fn draw(&self, painter: &egui::Painter, projector: &walkers::Projector) {
        let Some(((la, lo), r)) = self.circle() else { return };
        let center = projector.project(lat_lon(la, lo)).to_pos2();
        let north = projector.project(lat_lon(la + r / 111_320.0, lo)).to_pos2();
        let rp = center.distance(north);
        if self.enabled {
            painter.circle_stroke(center, rp, Stroke::new(2.0, FENCE_IN));
        } else {
            let pts: Vec<Pos2> = (0..=96)
                .map(|k| {
                    let a = k as f32 / 96.0 * std::f32::consts::TAU;
                    center + egui::vec2(a.cos(), a.sin()) * rp
                })
                .collect();
            painter.add(Shape::dashed_line(&pts, Stroke::new(1.5, FENCE_IN.gamma_multiply(0.6)), 8.0, 6.0));
        }
    }
}
const FENCE_OUT: Color32 = Color32::from_rgb(255, 150, 60);

/// Inclusion areas outlined, exclusion areas outlined and shaded; the return point as a
/// cross. Polygons are runs of vertex items whose first parameter is the vertex count.
fn draw_fence(painter: &egui::Painter, projector: &walkers::Projector, items: &[MissionItem], fade: f32) {
    use logcore::mission::cmd;
    let mut i = 0;
    while i < items.len() {
        let m = &items[i];
        match m.cmd {
            cmd::FENCE_POLYGON_INCLUSION | cmd::FENCE_POLYGON_EXCLUSION => {
                let count = (m.params[0] as usize).max(1);
                let poly: Vec<Pos2> = items[i..]
                    .iter()
                    .take(count)
                    .take_while(|v| v.cmd == m.cmd)
                    .map(|v| item_pos(projector, v))
                    .collect();
                i += poly.len().max(1);
                let inclusion = m.cmd == cmd::FENCE_POLYGON_INCLUSION;
                let c = if inclusion { FENCE_IN } else { FENCE_OUT }.gamma_multiply(fade);
                if poly.len() > 2 {
                    let mut ring = poly.clone();
                    ring.push(poly[0]);
                    if !inclusion {
                        // A concave polygon can't be filled as a convex shape: shade by fan
                        // from its centroid, which is fine for the usual simple shapes.
                        let n = poly.len() as f32;
                        let ctr = poly.iter().fold(egui::Vec2::ZERO, |a, p| a + p.to_vec2()) / n;
                        let mut mesh = egui::Mesh::default();
                        let fill = c.gamma_multiply(0.18);
                        mesh.colored_vertex(ctr.to_pos2(), fill);
                        for p in &poly {
                            mesh.colored_vertex(*p, fill);
                        }
                        for k in 0..poly.len() as u32 {
                            mesh.add_triangle(0, 1 + k, 1 + (k + 1) % poly.len() as u32);
                        }
                        painter.add(Shape::mesh(mesh));
                    }
                    painter.add(Shape::line(ring, Stroke::new(2.0, c)));
                }
            }
            cmd::FENCE_CIRCLE_INCLUSION | cmd::FENCE_CIRCLE_EXCLUSION => {
                i += 1;
                if !(m.params[0].is_finite() && m.params[0] > 0.0) {
                    continue; // no circle to draw
                }
                let center = item_pos(projector, m);
                // Radius in pixels: project a point `radius` meters north.
                let north = lat_lon(m.lat + m.params[0] / 111_320.0, m.lon);
                let r = center.distance(projector.project(north).to_pos2());
                let inclusion = m.cmd == cmd::FENCE_CIRCLE_INCLUSION;
                let c = if inclusion { FENCE_IN } else { FENCE_OUT }.gamma_multiply(fade);
                let fill = if inclusion { Color32::TRANSPARENT } else { c.gamma_multiply(0.18) };
                painter.circle(center, r, fill, Stroke::new(2.0, c));
            }
            cmd::FENCE_RETURN_POINT => {
                i += 1;
                let p = item_pos(projector, m);
                let c = FENCE_IN.gamma_multiply(fade);
                painter.line_segment([p - egui::vec2(6.0, 6.0), p + egui::vec2(6.0, 6.0)], Stroke::new(2.0, c));
                painter.line_segment([p + egui::vec2(-6.0, 6.0), p + egui::vec2(6.0, -6.0)], Stroke::new(2.0, c));
            }
            _ => i += 1,
        }
    }
}

const RALLY: Color32 = crate::theme::mocha::PEACH;

/// Rally points as labeled diamonds.
fn draw_rally(painter: &egui::Painter, projector: &walkers::Projector, items: &[MissionItem], fade: f32) {
    for (n, m) in items.iter().filter(|m| m.has_position()).enumerate() {
        let p = item_pos(projector, m);
        let d = 8.0;
        let pts =
            vec![p + egui::vec2(0.0, -d), p + egui::vec2(d, 0.0), p + egui::vec2(0.0, d), p + egui::vec2(-d, 0.0)];
        painter.add(Shape::convex_polygon(
            pts,
            Color32::from_rgba_unmultiplied(20, 20, 20, 200).gamma_multiply(fade),
            Stroke::new(1.5, RALLY.gamma_multiply(fade)),
        ));
        painter.text(
            p,
            egui::Align2::CENTER_CENTER,
            format!("R{}", n + 1),
            egui::FontId::proportional(9.0),
            RALLY.gamma_multiply(fade),
        );
    }
}

fn color_key(c: &ColorBy) -> String {
    match c {
        ColorBy::Mode => "mode".into(),
        ColorBy::Altitude => "alt".into(),
        ColorBy::Speed => "speed".into(),
        ColorBy::Solid => "solid".into(),
        ColorBy::Expr(e) => format!("expr:{e}"),
    }
}

/// Text over map tiles on a small translucent backdrop, so it reads on any imagery.
fn text_on_backdrop(
    painter: &egui::Painter,
    pos: egui::Pos2,
    align: egui::Align2,
    text: String,
    font: egui::FontId,
    color: Color32,
    backdrop: Color32,
) -> egui::Rect {
    text_on_backdrop_wrapped(painter, pos, align, text, font, color, backdrop, f32::INFINITY)
}

/// `text_on_backdrop`, wrapped to `width`.
#[allow(clippy::too_many_arguments)]
fn text_on_backdrop_wrapped(
    painter: &egui::Painter,
    pos: egui::Pos2,
    align: egui::Align2,
    text: String,
    font: egui::FontId,
    color: Color32,
    backdrop: Color32,
    width: f32,
) -> egui::Rect {
    let galley = painter.layout(text, font, color, width);
    let rect = align.anchor_size(pos, galley.size());
    painter.rect_filled(rect.expand2(egui::vec2(3.0, 1.0)), 3.0, backdrop);
    painter.galley(rect.min, galley, color);
    rect
}

/// The Map pane's options kept between sessions (the track's place and zoom follow each log).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Color the track by: an expression is not kept (it belongs to the logs it was for).
    pub color_by: ColorBy,
    pub follow: bool,
    pub show_gps: bool,
    pub show_photos: bool,
    pub show_notes: bool,
    pub show_profile: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        MapState::default().prefs()
    }
}

impl MapState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs {
            color_by: if matches!(self.color_by, ColorBy::Expr(_)) { ColorBy::Mode } else { self.color_by.clone() },
            follow: self.follow,
            show_gps: self.show_gps,
            show_photos: self.show_photos,
            show_notes: self.show_notes,
            show_profile: self.show_profile,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        if !matches!(p.color_by, ColorBy::Expr(_)) {
            self.color_by = p.color_by.clone();
        }
        self.follow = p.follow;
        self.show_gps = p.show_gps;
        self.show_photos = p.show_photos;
        self.show_notes = p.show_notes;
        self.show_profile = p.show_profile;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiles the source doesn't have are gaps; one that failed for another reason, or is
    /// there now, is worth fetching again.
    #[test]
    fn missing_tiles_are_gaps_or_fetched_again() {
        let ids: Vec<TileId> = (0..3).map(|x| TileId { x, y: 0, zoom: 19 }).collect();
        assert_eq!(ask(&ids, |_| Ok(None)), Asked { gaps: ids.clone(), again: false });
        let there = ask(&ids, |id| Ok((id.x == 1).then(Vec::new)));
        assert_eq!(there, Asked { gaps: ids[..1].to_vec(), again: true });
        assert_eq!(ask(&ids, |_| anyhow::bail!("no network")), Asked { gaps: vec![], again: true });
    }

    #[test]
    fn a_track_across_the_antimeridian_spans_little() {
        // 179.9°E to 179.9°W: 0.2° wide across ±180°, not 359.8° across the world.
        let (a, b) = antimeridian_span([179.9, -179.9, 179.95].into_iter()).unwrap();
        assert!((b - a - 0.2).abs() < 1e-9, "{a} {b}");
        // An ordinary track keeps its plain span as the tighter one.
        let (a, b) = antimeridian_span([-0.1, 0.1].into_iter()).unwrap();
        assert!(b - a > 359.0);
        assert_eq!(antimeridian_span([f64::NAN].into_iter()), None);
    }

    #[test]
    fn the_plan_shown_follows_the_cursor_unless_pinned() {
        let mut log = logcore::Log::new(logcore::LogFormat::DataFlashBin);
        let m = |t: f64| logcore::Mission { time: t, items: Vec::new() };
        log.plans.set(PlanKind::Mission, vec![m(10.0), m(100.0)]);
        log.mission_seq = vec![(20.0, 3)];
        let mut pins = [None; 3];
        let mission = |pins: &mut [Option<usize>; 3], t| {
            let v = &plan_views(&log, pins, t)[PlanKind::Mission as usize];
            (v.shown, v.active, v.pinned, v.seq)
        };
        assert_eq!(mission(&mut pins, None), (Some(0), None, false, None), "no cursor: the first");
        assert_eq!(mission(&mut pins, Some(5.0)), (Some(0), None, false, None), "before any: the first");
        assert_eq!(mission(&mut pins, Some(50.0)), (Some(0), Some(0), false, Some(3)));
        assert_eq!(mission(&mut pins, Some(150.0)), (Some(1), Some(1), false, Some(3)));
        pins[PlanKind::Mission as usize] = Some(0);
        assert_eq!(mission(&mut pins, Some(150.0)), (Some(0), Some(1), true, Some(3)), "a pin wins");
        // A pin past the end (another log's) is dropped.
        pins[PlanKind::Mission as usize] = Some(7);
        assert_eq!(mission(&mut pins, Some(150.0)).0, Some(1));
        assert_eq!(pins[PlanKind::Mission as usize], None);
        let fence = &plan_views(&log, &mut pins, Some(50.0))[PlanKind::Fence as usize];
        assert_eq!((fence.n, fence.shown, fence.seq), (0, None, None));
    }

    /// The Mission pane's selection is marked only where the version drawn has that command.
    #[test]
    fn a_selection_is_marked_in_versions_that_have_it() {
        let item = |alt| MissionItem {
            seq: 1,
            cmd: 16,
            params: [0.0; 4],
            lat: -35.0,
            lon: 149.0,
            alt,
            frame: 3,
            scaled: true,
        };
        let mut log = logcore::Log::new(logcore::LogFormat::DataFlashBin);
        let m = |time, alt| logcore::Mission { time, items: vec![item(alt)] };
        log.plans.set(PlanKind::Mission, vec![m(10.0, 20.0), m(100.0, 30.0)]);
        let marked = |pin, t| {
            let mut pins = [None; 3];
            pins[PlanKind::Mission as usize] = pin;
            shows_item(&log, &plan_views(&log, &mut pins, Some(t)), &item(30.0))
        };
        assert!(marked(None, 150.0));
        assert!(!marked(None, 50.0), "the version before");
        assert!(!marked(Some(0), 150.0), "another one chosen on the map");
        assert!(marked(Some(1), 50.0));
    }

    /// Item 0 is home: a log that says it is current has no mission running.
    #[test]
    fn home_is_not_an_item_being_flown() {
        let mut log = logcore::Log::new(logcore::LogFormat::Tlog);
        log.plans.set(PlanKind::Mission, vec![logcore::Mission { time: 1.0, items: Vec::new() }]);
        log.mission_seq = vec![(5.0, 2), (9.0, 0)];
        let seq = |t| plan_views(&log, &mut [None; 3], Some(t))[PlanKind::Mission as usize].seq;
        assert_eq!((seq(6.0), seq(10.0)), (Some(2), None));
    }
}
