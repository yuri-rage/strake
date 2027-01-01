//! Application state shared by all panes.

use crate::dialects::{self, Source, Version};
use crate::util::{Track, PALETTE};
use egui::Color32;
use logcore::Log;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// An evaluated expression, ready to plot.
pub struct CachedSeries {
    pub time: Vec<f64>,
    pub values: Vec<f64>,
    pub min: f64,
    pub max: f64,
    pub unit: Option<String>,
    /// Block summaries for min/max/mean over any time range.
    pub stats: crate::util::RangeStats,
}

/// Stable identity of an opened log (indices shift when logs are closed).
pub type LogId = u64;

pub struct LoadedLog {
    pub id: LogId,
    pub log: Arc<Log>,
    pub name: String,
    pub track: Arc<Track>,
    /// Each GPS receiver's positions, for map traces.
    pub gps: Arc<Vec<Track>>,
    /// When it was asked for (`AppState::opened`): logs are listed in this order, however
    /// long each took to read.
    order: u64,
    /// Seconds added to this log's times on the plots' shared timeline, to line up logs
    /// overlaid on one plot. Panes that show one log (map, 3D view, parameters, messages)
    /// work in the log's own time; see `AppState::to_log_time`.
    offset: f64,
    /// Unique per load and per offset (never reused), so caches can tell a reloaded or
    /// shifted log from the old copy.
    revision: u64,
    /// Unique per load only: for what does not depend on the offset (see `data_key`).
    load_revision: u64,
    /// DEM elevation sampled along the track (`DEM.Alt`), cached once fetched.
    dem_alt: Option<(crate::terrain::source::Elevation, Vec<f64>, Vec<f64>)>,
    cache: HashMap<String, Result<Arc<CachedSeries>, String>>,
    /// The custom series definitions the cache was evaluated with (`custom::generation`).
    custom_gen: u64,
    /// The definitions at `custom_gen`, to tell which changed.
    custom_defs: Vec<crate::custom::CustomDef>,
    /// The connection, for a live log.
    pub live: Option<crate::live::Link>,
    /// The newest live update not yet taken (`AppState::poll` paces them), and when the
    /// last was taken.
    live_pending: Option<Box<crate::live::Update>>,
    live_taken: Option<std::time::Instant>,
}

/// Evaluated expressions kept per log before unused ones are dropped.
const CACHE_LIMIT: usize = 256;

/// Identifies one loaded copy of a log: the id survives a reload, the revision doesn't,
/// so caches keyed on this are refreshed when a .tlog is decoded again.
pub type LogKey = (LogId, u64);

/// How long the map's vertical profile waits before asking for terrain again.
const DEM_RETRY: std::time::Duration = std::time::Duration::from_secs(15);

static NEXT_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A `wss://` link refused for a certificate no authority signed.
pub struct TrustPrompt {
    pub source: crate::live::Source,
    /// The certificate's `host:port`, and fingerprint.
    pub host: String,
    pub fingerprint: crate::live::ws::Fingerprint,
}

/// Whether a live connection's end is worth an error notice (not a plain stop).
fn reason_is_error(why: &str) -> bool {
    why != "nothing was received" && why != "stopped"
}

impl LoadedLog {
    pub fn key(&self) -> LogKey {
        (self.id, self.revision)
    }

    /// Like [`key`](Self::key), but kept when the offset changes: for caches of what is
    /// worked out in the log's own time (diagnostics, the message list), which dragging
    /// the offset must not redo every frame.
    pub fn data_key(&self) -> LogKey {
        (self.id, self.load_revision)
    }

    pub fn new(log: Log, id: LogId) -> Self {
        let name = log
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "log".into());
        let track = Arc::new(Track::from_log(&log));
        let gps = Arc::new(Track::gps_tracks(&log, &track.source));
        let revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        LoadedLog {
            id,
            log: Arc::new(log),
            name,
            track,
            gps,
            order: 0,
            offset: 0.0,
            revision,
            load_revision: revision,
            dem_alt: None,
            cache: HashMap::new(),
            custom_gen: crate::custom::generation(),
            custom_defs: crate::custom::all(),
            live: None,
            live_pending: None,
            live_taken: None,
        }
    }

    /// Take a new copy of a live log: the same id and offset, and every cache of the old
    /// copy redone, as after a reload.
    pub fn replace(&mut self, u: crate::live::Update) {
        self.log = Arc::new(*u.log);
        self.track = u.track;
        self.gps = u.gps;
        self.cache.clear();
        self.revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.load_revision = self.revision;
        if let Some(l) = &mut self.live {
            l.stats = u.stats;
        }
    }

    /// Take `log` in place of this one's (a CSV file timed another way): every cache is
    /// redone, as after a reload.
    pub fn set_log(&mut self, log: Log) {
        self.log = Arc::new(log);
        self.cache.clear();
        // (terrain sampled along the old times)
        self.dem_alt = None;
        self.revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.load_revision = self.revision;
    }

    /// Whether this log is receiving live.
    pub fn is_live(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.running())
    }

    pub fn offset(&self) -> f64 {
        self.offset
    }

    /// Shift the log on the plots' timeline; evaluated series are redone.
    pub fn set_offset(&mut self, offset: f64) {
        if offset != self.offset {
            self.offset = offset;
            self.cache.clear();
            self.revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Terrain height sampled along the track: its source, times (the log's own) and meters
    /// above sea level.
    pub fn dem_alt(&self) -> Option<(crate::terrain::source::Elevation, &[f64], &[f64])> {
        self.dem_alt.as_ref().map(|(e, t, v)| (*e, &t[..], &v[..]))
    }

    /// Whether the terrain along the whole track has been sampled from `elev`.
    fn has_dem(&self, elev: crate::terrain::source::Elevation) -> bool {
        self.dem_alt().is_some_and(|(e, t, _)| e == elev && t.last() == self.track.t.last())
    }

    /// Store DEM elevation sampled along the track and invalidate the cached `DEM.Alt` series.
    pub fn set_dem_alt(&mut self, elev: crate::terrain::source::Elevation, time: Vec<f64>, values: Vec<f64>) {
        self.dem_alt = Some((elev, time, values));
        self.cache.remove("DEM.Alt");
        self.revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether [`series`](Self::series) can evaluate `expr` without decoding: a `.bin` log
    /// decodes a field the first time it is read, which takes tens of milliseconds for a
    /// raw IMU field, and more in a large log. If not, the fields it reads are decoded on a
    /// worker thread, and `ctx` repainted when they are done.
    pub fn ready(&self, expr: &str, ctx: &egui::Context) -> bool {
        // (a cached entry is stale once a custom series changes: `series` redoes it)
        let current = crate::custom::generation() == self.custom_gen;
        if (current && self.cache.contains_key(expr)) || expr == "DEM.Alt" {
            return true;
        }
        // An expression that doesn't parse fails at once, without decoding anything.
        let Ok(e) = crate::custom::parse(expr) else { return true };
        let fields = e.fields();
        columns_ready(fields.iter().filter_map(|(m, f)| Some(self.log.field_column(&format!("{m}.{f}"))?.1)), ctx)
    }

    /// Evaluate (and cache) an expression on this log. Its times are on the plots'
    /// timeline: the log's own times plus its offset.
    pub fn series(&mut self, expr: &str) -> Result<Arc<CachedSeries>, String> {
        // A custom series changed: what uses it (directly or through another, before or
        // after the change) is redone, and caches keyed on the log see a new copy.
        let generation = crate::custom::generation();
        if generation != self.custom_gen {
            self.custom_gen = generation;
            let defs = crate::custom::all();
            let changed = crate::custom::changed_names(&self.custom_defs, &defs);
            let before = self.cache.len();
            let old = std::mem::replace(&mut self.custom_defs, defs);
            let uses_changed = |e: &str, defs: &[crate::custom::CustomDef]| {
                crate::custom::names_used(e, defs).iter().any(|n| changed.contains(n))
            };
            self.cache.retain(|e, _| !uses_changed(e, &old) && !uses_changed(e, &self.custom_defs));
            if self.cache.len() != before {
                self.revision = NEXT_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if let Some(r) = self.cache.get(expr) {
            return r.clone();
        }
        if expr == "DEM.Alt" {
            let r = match &self.dem_alt {
                Some((_, t, v)) => {
                    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                    for &x in v {
                        if x.is_finite() {
                            min = min.min(x);
                            max = max.max(x);
                        }
                    }
                    let stats = crate::util::RangeStats::new(v);
                    let mut time = t.clone();
                    if self.offset != 0.0 {
                        time.iter_mut().for_each(|x| *x += self.offset);
                    }
                    Ok(Arc::new(CachedSeries { time, values: v.clone(), min, max, unit: Some("m".into()), stats }))
                }
                None => {
                    Err("Click \"Plot terrain\" in the 3D view's Layers to sample DEM height under the track".into())
                }
            };
            self.cache.insert(expr.to_string(), r.clone());
            return r;
        }
        // Expanded: custom series names replaced by what they stand for, all the way down.
        let r = crate::custom::parse(expr)
            .and_then(|e| expr::eval(&self.log, &e).map(|s| (e, s)))
            .map_err(|e| e.to_string())
            .map(|(e, s)| {
                let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
                for &v in &s.values {
                    if v.is_finite() {
                        min = min.min(v);
                        max = max.max(v);
                    }
                }
                // Unit only for a bare field reference, or one converted (`feet(GPS.Alt)`:
                // ft), seen through custom series (`AltFt = feet(GPS.Alt)`, `B = A`).
                let field_unit = |e: &expr::Expr| {
                    let expr::Expr::Field(m, f) = e else { return None };
                    let t = self.log.table(m)?;
                    t.fields.get(t.field_index(f)?)?.unit.clone()
                };
                let unit = field_unit(&e).or_else(|| match &e {
                    expr::Expr::Call(func, args) if args.len() == 1 => {
                        let u = crate::units::of_conversion(func)?;
                        field_unit(&args[0]).map(|_| u.to_string())
                    }
                    _ => None,
                });
                // A unit set on the custom series named, over what the fields give.
                let unit = crate::custom::unit_of(expr.trim()).or(unit);
                let stats = crate::util::RangeStats::new(&s.values);
                let mut time = s.time;
                if self.offset != 0.0 {
                    time.iter_mut().for_each(|t| *t += self.offset);
                }
                Arc::new(CachedSeries { time, values: s.values, min, max, unit, stats })
            });
        if self.cache.len() >= CACHE_LIMIT {
            // Typing an expression evaluates every prefix of it. Keep what a pane still holds
            // (plots keep the series they drew); the rest is evaluated again if asked for.
            self.cache.retain(|_, r| r.as_ref().is_ok_and(|s| Arc::strong_count(s) > 1));
        }
        self.cache.insert(expr.to_string(), r.clone());
        r
    }
}

/// Whether `columns` can be read without decoding. If not, they are decoded on a worker
/// thread, and `ctx` repainted when they are done.
pub(crate) fn columns_ready<'a>(columns: impl Iterator<Item = &'a logcore::Column>, ctx: &egui::Context) -> bool {
    let lazy = columns.filter_map(|c| match c {
        logcore::Column::Lazy(c) if !c.is_decoded() => Some(c.clone()),
        _ => None,
    });
    decode_in_background(lazy.collect(), ctx)
}

/// Columns being decoded on a worker (by address: the worker holds them), and those whose
/// decoding failed (held weakly, so a closed log's address is not mistaken for one of
/// them): each is sent to a worker once.
type Decoding = (Vec<usize>, Vec<std::sync::Weak<logcore::LazyColumn>>);
static DECODING: std::sync::Mutex<Decoding> = std::sync::Mutex::new((Vec::new(), Vec::new()));

/// Decode `columns` on a worker thread, those not already being decoded, repainting `ctx`
/// when done. True when there is nothing to wait for: none to decode, or only columns
/// whose decoding failed before (read where they are needed, the failure is reported
/// there).
fn decode_in_background(columns: Vec<Arc<logcore::LazyColumn>>, ctx: &egui::Context) -> bool {
    let key = |c: &Arc<logcore::LazyColumn>| Arc::as_ptr(c) as usize;
    let mut sent = Vec::new();
    {
        let mut guard = DECODING.lock().unwrap_or_else(|e| e.into_inner());
        let (busy, failed) = &mut *guard;
        failed.retain(|w| w.strong_count() > 0);
        let columns: Vec<_> =
            columns.into_iter().filter(|c| !failed.iter().any(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(c)))).collect();
        if columns.is_empty() {
            return true;
        }
        for c in columns {
            if !busy.contains(&key(&c)) {
                busy.push(key(&c));
                sent.push(c);
            }
        }
    }
    if !sent.is_empty() {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Each on its own: one that fails doesn't stop the rest.
            let bad: Vec<_> = sent
                .iter()
                .filter(|c| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.get())).is_err())
                .map(Arc::downgrade)
                .collect();
            let mut guard = DECODING.lock().unwrap_or_else(|e| e.into_inner());
            let (busy, failed) = &mut *guard;
            busy.retain(|k| !sent.iter().any(|c| key(c) == *k));
            failed.extend(bad);
            ctx.request_repaint();
        });
    }
    false
}

#[derive(Clone, Debug)]
pub struct SeriesSpec {
    /// Tells it from every other series, also one of the same expression (`AppState::spec`).
    pub id: u64,
    pub log: LogId,
    pub expr: String,
    /// Y-axis group index (0 = primary left, 1 = right, 2 = second left, …).
    pub axis: usize,
    pub color: Color32,
    pub visible: bool,
    /// Earlier expressions, newest last, for Undo after a transform or edit.
    pub history: Vec<String>,
    /// Its Y axis is to be chosen by its values once they have been read from the log
    /// (on a worker: see [`LoadedLog::ready`]); until then it is on axis 0.
    pub axis_pending: bool,
}

/// Payload when dragging a field from the browser onto a plot.
#[derive(Clone)]
pub struct FieldDrag {
    pub log: LogId,
    pub expr: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub recent: Vec<PathBuf>,
    pub custom_dialect_dir: Option<PathBuf>,
    pub check_dialect_updates: bool,
    pub dismissed_dialect: Option<String>,
    pub check_app_updates: bool,
    pub dismissed_app_release: Option<String>,
    /// How-to hints already learned (their gesture used once): `util::hint`.
    pub learned_hints: std::collections::BTreeSet<String>,
    pub map_provider: crate::map::Provider,
    pub show_modes: bool,
    pub show_events: bool,
    pub show_text_markers: bool,
    pub show_param_markers: bool,
    /// The analysis panes' plots over time share the log plots' range (`time_link`).
    pub link_tool_time: bool,
    /// What each message holds, beside its name in Fields (always in the strip below, on hover).
    pub field_descriptions: bool,
    pub theme: crate::theme::ThemeChoice,
    /// Which dark/light pair "theme" picks from.
    pub theme_family: crate::theme::ThemeFamily,
    /// How the time axis and readouts show time.
    pub clock: crate::clock::ClockMode,
    /// Terrain in the 3D view.
    pub terrain: crate::terrain::Settings,
    /// HUD symbology color and brightness.
    pub hud: crate::hud::Settings,
    /// The RC sticks under the HUD.
    pub hud_sticks: crate::sticks::HudSticks,
    /// Last folder scanned in Log Finder.
    pub log_finder_dir: Option<PathBuf>,
    /// The last live source connected to (`udp:14550`, `tcp:127.0.0.1:5760`).
    pub live_source: String,
    /// A live log keeps only its last this many minutes (0: everything). The recording
    /// keeps everything either way.
    pub live_window_min: u32,
    /// Certificates trusted for `wss://` links beyond the usual authorities (a bridge's
    /// self-signed one): its `host:port`, and its SHA-256 fingerprint (`AB:CD:…`).
    pub trusted_certs: Vec<(String, String)>,
    /// Where logs downloaded from a vehicle go (None: `downloads` in the data folder).
    pub download_dir: Option<PathBuf>,
    /// Open each downloaded log when it is complete.
    pub open_downloads: bool,
    /// Download the vehicle's logs that the download folder doesn't have, when a vehicle
    /// connects (off by default: it uses the link and the disk without being asked each time).
    pub auto_download: bool,
    /// With `auto_download`, only logs newer than the newest in the folder.
    pub auto_download_newer: bool,
    /// Each log's video, and where it starts in the log (newest first).
    pub video_links: Vec<crate::video::VideoLink>,
    /// What is drawn over the video.
    pub video_overlay: crate::video::overlay::Settings,
    /// The overlay's scripts the user allowed to run.
    pub overlay_scripts: crate::video::script::Allowed,
    /// The video export's choices.
    pub video_export: crate::video::export::Settings,
    /// The video's sound.
    pub video_sound: crate::video::sound::Settings,
    /// Folders the Open and Save dialogs last used (see `dialogs`).
    pub open_dir: Option<PathBuf>,
    pub save_dir: Option<PathBuf>,
    /// The vehicle on the map and in the 3D view.
    pub vehicle_color: [u8; 3],
    /// Units for the HUD, Info and labels (log fields stay as logged).
    pub units: crate::units::Units,
    /// The panes' own options (filters, view modes, toggles), as last left.
    pub panes: crate::pane_prefs::PanePrefs,
    /// Written on new notes as their author (may be empty).
    pub note_author: String,
    /// Playback stops at the start of each note on the log shown.
    pub pause_at_notes: bool,
    /// The cache folder (map and terrain tiles, parameter descriptions) is kept under this.
    pub cache_limit_mb: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            recent: Vec::new(),
            custom_dialect_dir: None,
            check_dialect_updates: true,
            dismissed_dialect: None,
            check_app_updates: true,
            dismissed_app_release: None,
            learned_hints: Default::default(),
            map_provider: crate::map::Provider::Satellite,
            show_modes: true,
            show_events: true,
            show_text_markers: false,
            show_param_markers: true,
            link_tool_time: true,
            field_descriptions: false,
            theme: crate::theme::ThemeChoice::System,
            theme_family: Default::default(),
            clock: crate::clock::ClockMode::Boot,
            terrain: Default::default(),
            hud: Default::default(),
            hud_sticks: Default::default(),
            log_finder_dir: None,
            live_source: "udp:14550".into(),
            live_window_min: 0,
            trusted_certs: Vec::new(),
            download_dir: None,
            open_downloads: true,
            auto_download: false,
            auto_download_newer: false,
            video_links: Vec::new(),
            video_overlay: Default::default(),
            overlay_scripts: Default::default(),
            video_export: Default::default(),
            video_sound: Default::default(),
            open_dir: None,
            save_dir: None,
            vehicle_color: crate::vehicle_icon::DEFAULT_COLOR,
            units: Default::default(),
            panes: Default::default(),
            note_author: String::new(),
            pause_at_notes: false,
            cache_limit_mb: crate::cache::DEFAULT_LIMIT_MB,
        }
    }
}

/// Time cursor and view shared across plots, map and 3D view.
#[derive(Default)]
pub struct Shared {
    /// Time under the mouse in any plot or on the map (as of the previous frame,
    /// so every pane sees it regardless of drawing order).
    pub hover_t: Option<f64>,
    hover_next: Option<f64>,
    /// The plot under the mouse (as of the previous frame, as `hover_t`).
    pub hover_plot: Option<u64>,
    pub(crate) hover_plot_next: Option<u64>,
    /// Shift+M was asked for: the plot under the mouse (else the active plot) puts the ruler
    /// at the nearest peak or trough. `Some(true)` once a frame has ended unanswered.
    pub peak_asked: Option<bool>,
    /// Time locked by clicking a plot, the map or a message row.
    pub cursor_t: Option<f64>,
    /// Visible time range of the plots (last frame).
    pub view_x: Option<(f64, f64)>,
    /// Request for all plots to show this time range. Kept until a plot has drawn it (no
    /// plot may be visible when it is made), then cleared at the end of that frame.
    pub zoom_to: Option<(f64, f64)>,
    /// An analysis plot that shares the log plots' time was double-clicked, or its Fit pressed:
    /// they are fitted too, once the panes are drawn.
    pub fit_asked: bool,
    /// A plot applied `zoom_to` this frame.
    pub zoom_used: bool,
    /// `zoom_to` was set while the panes were being drawn: plots drawn earlier haven't
    /// seen it, so it is kept for the next frame instead of being cleared.
    pub zoom_new: bool,
    /// Counts "Fit all plots" requests: each plot fits its value axes when this differs from
    /// the count it last saw (time comes from `zoom_to`), including plots drawn later.
    pub fit_gen: u64,
    /// The plots' time range was chosen (zoomed, panned, or moved to show something) since
    /// the last Fit: a plot's first series then keeps it, rather than fitting time.
    pub view_set: bool,
    /// The time range (plots' timeline) of each plot's visible series of each log, as last
    /// drawn, by plot id and the log's [`LogKey`]: what Fit shows. A closed plot's are
    /// dropped by the app; those of a log since closed, shifted or read again (a new key)
    /// are passed over, even in a plot not drawn since.
    pub plot_spans: Vec<(u64, LogKey, (f64, f64))>,
    /// Id of the plot that receives fields clicked in the browser.
    pub active_plot: Option<u64>,
    /// The A/B ruler on every plot (Shift+click).
    pub ruler: crate::plot::Ruler,
    /// What the plots are limited to: flight modes and a condition.
    pub filter: crate::time_filter::Filter,
    /// The Filter menu's condition as typed, with its completions; set with Enter.
    pub condition_draft: crate::time_filter::ConditionBox,
    /// The plots' time range before the filter was set, shown again when it is
    /// cleared.
    pub view_before_filter: Option<(f64, f64)>,
    /// The plots follow the newest data of a live log. A pan or a box zoom stops it; ▶
    /// (Space) starts it again.
    pub following: bool,
}

impl Shared {
    /// Report the time under the mouse; visible to all panes next frame.
    pub fn set_hover(&mut self, t: Option<f64>) {
        if t.is_some() {
            self.hover_next = t;
        }
    }
    /// Swap hover buffers. Call once per frame after all panes are drawn. Returns true when the
    /// hover time changed, so the caller can repaint once more: panes drawn before the one that
    /// set it then catch up without waiting for the next input event.
    pub fn end_frame(&mut self) -> bool {
        self.hover_plot = self.hover_plot_next.take();
        let next = self.hover_next.take();
        let changed = next != self.hover_t;
        self.hover_t = next;
        changed
    }
    /// Hover time if the mouse is over a plot, otherwise the locked cursor.
    pub fn time(&self) -> Option<f64> {
        self.hover_t.or(self.cursor_t)
    }
    /// Ask every plot to show `span`.
    pub fn zoom(&mut self, span: Option<(f64, f64)>) {
        self.zoom_to = span;
        self.zoom_new = true;
        self.view_set = true;
    }
    /// Center the plots on `t`, keeping the current zoom width.
    pub fn center_on(&mut self, t: f64) {
        let w = self.view_x.map(|(a, b)| b - a).unwrap_or(30.0);
        self.zoom(Some((t - w / 2.0, t + w / 2.0)));
        self.cursor_t = Some(t);
    }
}

pub enum Bg {
    /// A log read, with the MAVLink definitions it was read with. Boxed: a log is large, and
    /// the other messages are small.
    Loaded(PathBuf, Arc<tlog::Dialect>, Result<Box<Log>, String>),
    DialectLatest(Result<Version, String>),
    DialectInstalled(Result<(tlog::Dialect, Version), String>),
    /// A background job (an export) finished: a message for the notice bar.
    Job(Result<String, String>),
    /// Refreshed names for discrete log fields.
    LogEnums(Result<crate::discrete::LogEnums, String>),
    /// Check for a newer Strake release on GitHub.
    AppUpdate(Result<Option<crate::updates::ReleaseInfo>, String>),
    /// DEM elevation sampled along a log's track (`DEM.Alt`).
    /// `plot`: asked for with Plot terrain, which plots it; the map's profile only reads it.
    DemProfile {
        id: LogId,
        elev: crate::terrain::source::Elevation,
        plot: bool,
        res: Result<(Vec<f64>, Vec<f64>), String>,
    },
    /// A new copy of a live log.
    Live(LogId, Box<crate::live::Update>),
    /// A live connection ended, and why.
    LiveEnded(LogId, String),
}

/// The "Export missions, fences & rally points" dialog: every version of the log, each
/// with a checkbox.
pub struct PlanExport {
    pub log: LogId,
    /// (list, version, description, chosen)
    pub pick: Vec<(logcore::PlanKind, usize, String, bool)>,
}

impl PlanExport {
    /// All versions of `l`, with `chosen` ticked.
    pub fn new(log: LogId, l: &Log, chosen: &[(logcore::PlanKind, usize)]) -> Self {
        let mut pick = Vec::new();
        for kind in logcore::PlanKind::ALL {
            let versions = l.plans.get(kind);
            for (k, m) in versions.iter().enumerate() {
                let which =
                    if versions.len() > 1 { format!(" {} of {}", k + 1, versions.len()) } else { String::new() };
                let desc = format!(
                    "{}{which} · from {} · {} items",
                    kind.label(),
                    crate::util::fmt_time(m.time),
                    m.items.len()
                );
                pick.push((kind, k, desc, chosen.contains(&(kind, k))));
            }
        }
        PlanExport { log, pick }
    }
}

pub enum DialectStatus {
    Idle,
    Checking,
    UpToDate,
    Available(Version),
    Installing,
    Error(String),
}

pub struct AppState {
    pub logs: Vec<LoadedLog>,
    /// Log shown in the browser / params / messages panes.
    pub current: usize,
    pub shared: Shared,
    pub settings: Settings,
    pub dialect: Arc<tlog::Dialect>,
    pub dialect_source: Source,
    pub dialect_status: DialectStatus,
    /// An install is running. Kept apart from `dialect_status`, which a switch to a custom
    /// folder resets: two installs at once would share one download folder.
    dialect_installing: bool,
    /// Names for discrete DataFlash values (GPS fix type, EKF flags, …).
    pub log_enums: Arc<crate::discrete::LogEnums>,
    /// A refresh of `log_enums` is downloading.
    pub log_enums_busy: bool,
    pub app_update: crate::updates::UpdateStatus,
    /// New notices (text, is_error), shown as toasts and then kept in `notice_log`.
    pub notices: Vec<(String, bool)>,
    /// Faults caught in mapped log files when last looked (`dataflash::mapped_faults_caught`),
    /// and the files already reported unreadable.
    mapped_faults: u64,
    unreadable_told: Vec<u64>,
    /// A help page a pane asked to open (by the start of its title).
    pub help_request: Option<&'static str>,
    /// Every notice this session, for the Info tab.
    pub notice_log: Vec<crate::toasts::Notice>,
    pub loading: Vec<PathBuf>,
    /// How far each log in `loading` has come, and when it was asked for (for the status
    /// bar's progress).
    pub load_progress: Vec<(PathBuf, Arc<dataflash::Progress>, std::time::Instant)>,
    /// Background jobs (exports) still running.
    pub jobs: usize,
    /// A DEM track profile sample is running.
    pub dem_busy: bool,
    /// Plot terrain was asked for while a sample was running: plot this log's next.
    dem_plot_next: Option<LogId>,
    /// The map's vertical profile last asked for terrain: for what, and when.
    dem_asked: Option<(LogId, crate::terrain::source::Elevation, std::time::Instant)>,
    /// Why it got none from that source, until it does.
    pub dem_error: Option<(LogId, crate::terrain::source::Elevation, String)>,
    /// The plan export dialog, while open.
    pub export_plans: Option<PlanExport>,
    /// The minimal parameters export dialog, while open.
    pub export_minimal: Option<crate::minimal_params::Dialog>,
    /// CSV files whose time column the user chose (in Info), by path: used when they are
    /// read again.
    pub csv_options: HashMap<PathBuf, logcore::CsvOptions>,
    /// The Request rates dialog of a live log, while open.
    pub rates_dialog: Option<crate::live::RatesDialog>,
    pub download_dialog: Option<crate::live::DownloadDialog>,
    /// A `wss://` server's certificate was refused: offer to trust it and connect again.
    pub trust_prompt: Option<TrustPrompt>,
    /// Series to add to the active plot (handled by the app after the dock is drawn).
    pub add_requests: Vec<SeriesSpec>,
    /// Custom series renamed (old, new): the app rewrites the plots that use them.
    pub renamed_custom: Vec<(String, String)>,
    /// Plot expressions just saved as custom series (expression, name): the plots showing
    /// them take the name.
    pub named_custom: Vec<(String, String)>,
    /// A field to add to the active plot, or to remove from it if it is there.
    pub toggle_request: Option<SeriesSpec>,
    /// A tool whose sources to plot (its Plot sources button).
    pub plot_sources_request: Option<crate::tool_sources::Tool>,
    /// A note's view to save from the active plot, or to show in it.
    pub view_request: Option<crate::notes::ViewRequest>,
    pub map: crate::map::MapState,
    pub view3d: crate::view3d::View3dState,
    pub hud: crate::hud::HudState,
    /// Firmware commits looked up among ArduPilot's releases (Info).
    pub releases: crate::releases::Releases,
    /// The GPU, when eframe runs on wgpu (the 3D view draws terrain with it).
    pub wgpu: Option<eframe::egui_wgpu::RenderState>,
    pub params: crate::params::ParamsState,
    pub messages: crate::messages::MessagesState,
    pub mission: crate::mission_pane::MissionState,
    /// Notes on logs: yours, and those log files carry.
    pub notes: crate::notes::NotesState,
    pub rows: crate::rows::RowsState,
    pub xy: crate::xy::XyState,
    pub playback: crate::playback::Playback,
    /// The time shown while following live data.
    pub live_clock: crate::live::LiveClock,
    pub spectrum: crate::spectrum::SpectrumState,
    pub pid_review: crate::pid_review::PidReviewState,
    pub magfit: crate::magfit::MagFitState,
    pub airspeed_fit: crate::airspeed_fit::AirspeedFitState,
    pub sysid: crate::sysid::SysIdState,
    pub analytic_tune: crate::analytic_tune::AnalyticTuneState,
    pub log_finder: crate::log_finder::LogFinderState,
    /// Cached hardware report, health checks and stream stats for the current log.
    pub diagnostics: Option<(LogKey, std::sync::Arc<crate::diagnostics::Report>)>,
    /// Each plot's visible series as of when it was last drawn, by plot id.
    pub plot_sources: HashMap<u64, Vec<crate::spectrum::Source>>,
    pub presets: Vec<crate::presets::Preset>,
    /// The presets that apply to a loaded log, for the Presets menu.
    pub presets_for: Option<(LogKey, std::sync::Arc<crate::presets::Applicable>)>,
    /// The common graphs a loaded log has the fields for, for an empty plot.
    pub common_for: Option<(LogKey, std::sync::Arc<Vec<crate::presets::Common>>)>,
    /// A pane to bring to the front (opened if it isn't), by title; the app does it next.
    pub show_pane: Option<&'static str>,
    /// A choice made on the start screen, for the app window to carry out.
    pub start_request: Option<crate::plot::StartAction>,
    /// A part of the Info pane to unfold and scroll to, by its id (`info-hw-thrust-curve`),
    /// asked for from the command palette; Info takes it when it draws that part.
    pub info_reveal: Option<&'static str>,
    /// The Video pane: the current log's video, decoded alongside.
    pub video: crate::video::VideoPane,
    pub tx: Sender<Bg>,
    pub rx: Receiver<Bg>,
    pub ctx: egui::Context,
    next_log_id: LogId,
    /// How many logs have been asked for, and when each one being read was (its place in
    /// `logs`, which a log quicker to read doesn't take).
    opened: u64,
    open_order: HashMap<PathBuf, u64>,
    /// Logs being reloaded, by path: the id (so plots stay attached) and timeline offset
    /// each copy keeps (the same file can be open more than once).
    reload_ids: HashMap<PathBuf, Vec<(LogId, f64)>>,
    /// CSV files being read another way (Skip lines, Delimiter) while still shown.
    rereading: std::collections::HashSet<PathBuf>,
    /// The CSV options each read in flight was started with: changed meanwhile, the newer
    /// ones are applied when it lands.
    read_with: HashMap<PathBuf, Option<logcore::CsvOptions>>,
    /// Logs gone without the user closing them (a reload that failed): the app clears
    /// what still refers to them, as for a closed log.
    pub dropped_logs: Vec<LogId>,
    /// What a frame that took a live update cost (smoothed), and whether this one did.
    live_ui_cost: std::time::Duration,
    live_taken_this_frame: bool,
}

impl AppState {
    pub fn new(ctx: egui::Context, settings: Settings) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let (dialect, source, note) = dialects::load_active(settings.custom_dialect_dir.as_deref());
        let mut notices = Vec::new();
        if let Some(n) = note {
            notices.push((n, true));
        }
        let mut st = AppState {
            logs: Vec::new(),
            current: 0,
            shared: Shared::default(),
            dialect: Arc::new(dialect),
            dialect_source: source,
            dialect_status: DialectStatus::Idle,
            dialect_installing: false,
            log_enums: Arc::new(crate::discrete::LogEnums::load()),
            log_enums_busy: false,
            app_update: crate::updates::UpdateStatus::Idle,
            notices,
            mapped_faults: 0,
            unreadable_told: Vec::new(),
            help_request: None,
            start_request: None,
            notice_log: Vec::new(),
            loading: Vec::new(),
            load_progress: Vec::new(),
            jobs: 0,
            dem_busy: false,
            dem_plot_next: None,
            dem_asked: None,
            dem_error: None,
            add_requests: Vec::new(),
            renamed_custom: Vec::new(),
            named_custom: Vec::new(),
            toggle_request: None,
            plot_sources_request: None,
            view_request: None,
            export_plans: None,
            export_minimal: None,
            csv_options: HashMap::new(),
            rates_dialog: None,
            download_dialog: None,
            trust_prompt: None,
            map: crate::map::MapState::default(),
            view3d: crate::view3d::View3dState::default(),
            hud: crate::hud::HudState::default(),
            releases: Default::default(),
            wgpu: None,
            params: Default::default(),
            messages: Default::default(),
            mission: Default::default(),
            notes: Default::default(),
            rows: Default::default(),
            xy: Default::default(),
            playback: Default::default(),
            live_clock: Default::default(),
            spectrum: Default::default(),
            pid_review: Default::default(),
            magfit: Default::default(),
            airspeed_fit: Default::default(),
            sysid: Default::default(),
            analytic_tune: Default::default(),
            log_finder: Default::default(),
            diagnostics: None,
            plot_sources: HashMap::new(),
            presets: crate::presets::load_all(),
            presets_for: None,
            common_for: None,
            show_pane: None,
            info_reveal: None,
            video: Default::default(),
            tx,
            rx,
            ctx,
            next_log_id: 1,
            opened: 0,
            open_order: HashMap::new(),
            reload_ids: HashMap::new(),
            rereading: Default::default(),
            read_with: HashMap::new(),
            dropped_logs: Vec::new(),
            live_ui_cost: std::time::Duration::ZERO,
            live_taken_this_frame: false,
            settings,
        };
        if st.settings.check_dialect_updates {
            st.check_dialect_updates();
        }
        if st.settings.check_app_updates {
            st.check_app_updates(false);
        }
        st
    }

    pub fn log_index(&self, id: LogId) -> Option<usize> {
        self.logs.iter().position(|l| l.id == id)
    }

    pub fn log(&self, id: LogId) -> Option<&LoadedLog> {
        self.logs.iter().find(|l| l.id == id)
    }

    pub fn log_mut(&mut self, id: LogId) -> Option<&mut LoadedLog> {
        self.logs.iter_mut().find(|l| l.id == id)
    }

    /// Id of the log selected in the browser / params / messages panes.
    pub fn current_id(&self) -> Option<LogId> {
        self.logs.get(self.current).map(|l| l.id)
    }

    pub fn spec(&mut self, log: LogId, expr: &str, right: bool) -> SeriesSpec {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        SeriesSpec {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            log,
            expr: expr.to_string(),
            axis: usize::from(right),
            // Given when it joins a plot: the first color that plot isn't using.
            color: PALETTE[0],
            visible: true,
            history: Vec::new(),
            axis_pending: false,
        }
    }

    /// Whether a mapped log has faulted since [`poll`](Self::poll) last reported it.
    pub fn mapped_faults_pending(&self) -> bool {
        dataflash::mapped_faults_caught() != self.mapped_faults
    }

    /// Say so once for each open log whose file went away while open (its drive removed,
    /// the file cut short or overwritten): what was not yet read from it now reads as zeros.
    fn report_unreadable(&mut self) {
        let caught = dataflash::mapped_faults_caught();
        if caught == self.mapped_faults {
            return;
        }
        self.mapped_faults = caught;
        let now = dataflash::unreadable_files();
        // Only those still open can come up again.
        self.unreadable_told.retain(|id| now.iter().any(|(i, _)| i == id));
        for (id, path) in now {
            if self.unreadable_told.contains(&id) {
                continue;
            }
            let name = path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into());
            self.notices.push((
                format!(
                    "{name} became unreadable while open (its drive was removed, or the file changed). \
                     Values not yet read from it show as zeros: open it again to read it whole."
                ),
                true,
            ));
            self.unreadable_told.push(id);
        }
    }

    /// Start receiving live from `source`: a new log, shown and followed.
    pub fn connect(&mut self, source: crate::live::Source) {
        if let Some(i) =
            self.logs.iter().position(|l| l.live.as_ref().is_some_and(|k| k.running() && k.source == source))
        {
            self.current = i;
            self.notices.push((format!("Already receiving from {}", source.name()), false));
            return;
        }
        self.next_log_id += 1;
        let id = self.next_log_id;
        let trusted = source.trust_key().map_or_else(Vec::new, |key| {
            self.settings
                .trusted_certs
                .iter()
                .filter(|(h, _)| *h == key)
                .filter_map(|(_, f)| crate::live::ws::parse_fingerprint(f))
                .collect()
        });
        match crate::live::start(source.clone(), trusted, id, self.dialect.clone(), self.tx.clone(), self.ctx.clone()) {
            Ok(link) => {
                link.control.window_s.store(self.settings.live_window_min * 60, std::sync::atomic::Ordering::Relaxed);
                let mut log = Log::new(logcore::LogFormat::Tlog);
                log.path = Some(link.recording.clone());
                let mut l = LoadedLog::new(log, id);
                l.name = source.name();
                l.live = Some(link);
                self.opened += 1;
                l.order = self.opened;
                self.logs.push(l);
                self.current = self.logs.len() - 1;
                self.settings.live_source = source.spec();
                self.playback.playing = false;
                self.shared.following = true;
                // Following keeps the width in view: start with half a minute.
                self.shared.zoom(Some(crate::live::follow_view(0.0, 30.0)));
            }
            Err(e) => self.notices.push((format!("Couldn't connect to {}: {e}", source.name()), true)),
        }
    }

    /// The time on the plots to follow: the newest of the log shown, while it is receiving
    /// live and has data. (Another vehicle's log, or a recorded one shown while one is
    /// receiving, isn't moved by it.)
    pub fn live_newest(&self) -> Option<f64> {
        let l = self.current_log().filter(|l| l.is_live() && !l.log.messages.is_empty())?;
        Some(l.log.t_max + l.offset)
    }

    /// The plots are following the log shown.
    pub fn following_live(&self) -> bool {
        self.shared.following && !self.playback.playing && self.live_newest().is_some()
    }

    /// Whether any log is receiving live.
    pub fn any_live(&self) -> bool {
        self.logs.iter().any(LoadedLog::is_live)
    }

    pub fn open(&mut self, path: PathBuf) {
        if self.loading.contains(&path) {
            return;
        }
        // Already open: show that copy rather than load a second one (twice the memory, and
        // two logs of one name in every list).
        if let Some(i) = self.open_index(&path) {
            self.current = i;
            let name = self.logs[i].name.clone();
            self.notices.push((format!("{name} is already open"), false));
            return;
        }
        self.load(path);
    }

    /// Read `path` on a worker thread; it arrives in [`poll`](Self::poll).
    fn load(&mut self, path: PathBuf) {
        crate::timing::start(&path);
        // A read started again (definitions changed meanwhile) keeps its place.
        if !self.open_order.contains_key(&path) {
            self.opened += 1;
            self.open_order.insert(path.clone(), self.opened);
        }
        self.loading.push(path.clone());
        let progress = Arc::new(dataflash::Progress::default());
        self.load_progress.push((path.clone(), progress.clone(), std::time::Instant::now()));
        let tx = self.tx.clone();
        let dialect = self.dialect.clone();
        let ctx = self.ctx.clone();
        let csv = self.csv_options.get(&path).cloned();
        self.read_with.insert(path.clone(), csv.clone());
        // Folder scans wait meanwhile.
        let opening = crate::log_finder::Opening::new();
        std::thread::spawn(move || {
            let r = crate::util::guarded("Loading", || {
                crate::load::load_progress(&path, &dialect, csv.as_ref(), &progress).map_err(|e| format!("{e:#}"))
            });
            crate::timing::mark("read");
            drop(opening);
            let _ = tx.send(Bg::Loaded(path, dialect, r.map(Box::new)));
            ctx.request_repaint();
        });
    }

    /// The open log read from `path` (the same file by another path too), if any.
    fn open_index(&self, path: &std::path::Path) -> Option<usize> {
        let canon = std::fs::canonicalize(path).ok();
        self.logs.iter().position(|l| {
            l.log
                .path
                .as_deref()
                .is_some_and(|p| p == path || canon.is_some() && std::fs::canonicalize(p).ok() == canon)
        })
    }

    /// Open a closed log again under its old id and timeline offset, so series that still
    /// name it come back to life. False (and nothing done but showing it) if it is open.
    pub fn reopen(&mut self, path: PathBuf, id: LogId, offset: f64) -> bool {
        if self.loading.contains(&path) || self.open_index(&path).is_some() {
            self.open(path);
            return false;
        }
        self.reload_ids.entry(path.clone()).or_default().push((id, offset));
        self.open(path);
        true
    }

    /// Whether a .tlog that isn't still being received is open.
    pub fn can_reload_tlogs(&self) -> bool {
        self.logs.iter().any(|l| l.log.format == logcore::LogFormat::Tlog && !l.is_live())
    }

    /// The time span of the open logs, on the timeline.
    pub fn time_span(&self) -> Option<(f64, f64)> {
        self.logs
            .iter()
            .map(|l| (l.log.t_min + l.offset, l.log.t_max + l.offset))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Fit: every plot shows the time of all the series plotted (any plot's), values
    /// fitted; the whole span of the open logs when nothing is plotted. A log's span can
    /// reach well past its data (sparse rows such as parameters logged after the flight),
    /// and spans every open log, not just those plotted.
    pub fn fit_plots_to_data(&mut self) {
        match self.plotted_span(None) {
            Some(span) => {
                self.shared.zoom(Some(span));
                self.shared.fit_gen += 1;
                self.shared.view_set = false;
            }
            None => self.fit_all_plots(),
        }
    }

    /// The time of every series plotted, as the plots last drew them, but for plot
    /// `except`'s; only spans of logs still open as they were drawn.
    pub fn plotted_span(&self, except: Option<u64>) -> Option<(f64, f64)> {
        self.shared
            .plot_spans
            .iter()
            .filter(|(id, key, _)| Some(*id) != except && self.logs.iter().any(|l| l.key() == *key))
            .map(|(.., s)| *s)
            .filter(|(a, b)| a.is_finite() && b.is_finite() && b > a)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Every plot shows the whole time span of the open logs, values fitted to the data.
    /// Plots in background tabs catch up when they are next shown.
    pub fn fit_all_plots(&mut self) {
        let span = self.time_span();
        self.shared.zoom(span.filter(|s| s.1 > s.0));
        self.shared.view_set = false;
        self.shared.fit_gen += 1;
    }

    /// Run `job` on a worker thread so the window stays responsive; its message (or error)
    /// lands in the notice bar when it finishes.
    pub fn spawn_job(&mut self, job: impl FnOnce() -> anyhow::Result<String> + Send + 'static) {
        self.jobs += 1;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("the export crashed")))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Bg::Job(r));
            ctx.request_repaint();
        });
    }

    pub fn check_dialect_updates(&mut self) {
        if self.dialect_source.version().is_none() {
            return; // custom folder: managed by the user
        }
        if self.dialect_installing || matches!(self.dialect_status, DialectStatus::Checking) {
            return; // one at a time: a check finishing mid-install would offer the update again
        }
        self.dialect_status = DialectStatus::Checking;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = crate::util::guarded("The update check", || dialects::check_latest().map_err(|e| format!("{e:#}")));
            let _ = tx.send(Bg::DialectLatest(r));
            ctx.request_repaint();
        });
    }

    pub fn install_dialect(&mut self, v: Version) {
        if self.dialect_installing {
            return; // two installs would share one download folder
        }
        self.dialect_installing = true;
        self.dialect_status = DialectStatus::Installing;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = crate::util::guarded("Installing definitions", || {
                dialects::install_version(&v).map(|d| (d, v)).map_err(|e| format!("{e:#}"))
            });
            let _ = tx.send(Bg::DialectInstalled(r));
            ctx.request_repaint();
        });
    }

    pub fn set_custom_dialect_dir(&mut self, dir: Option<PathBuf>) {
        self.settings.custom_dialect_dir = dir;
        // An update offer for the downloaded definitions doesn't apply to a custom folder
        // (and is checked again when the folder is dropped).
        if self.settings.custom_dialect_dir.is_some() {
            self.dialect_status = DialectStatus::Idle;
        }
        let (d, s, note) = dialects::load_active(self.settings.custom_dialect_dir.as_deref());
        self.dialect = Arc::new(d);
        self.dialect_source = s;
        if let Some(n) = note {
            self.notices.push((n, true));
        }
        self.reload_tlogs_notice();
    }

    fn reload_tlogs_notice(&mut self) {
        if self.logs.iter().any(|l| l.log.format == logcore::LogFormat::Tlog) {
            self.notices.push((
                "MAVLink definitions changed: reopen .tlog files to use them (File → Reload tlogs).".into(),
                false,
            ));
        }
    }

    /// Read a CSV file again as `opts` says, keeping its place (id and offset), so its series
    /// follow. Only its timing changed: from what the first
    /// read kept, without the file. Otherwise the file is read again.
    pub fn set_csv_options(&mut self, path: PathBuf, opts: logcore::CsvOptions) {
        self.csv_options.insert(path.clone(), opts.clone());
        let same = |l: &LoadedLog| l.log.path.as_deref() == Some(path.as_path());
        let only_time = |l: &LoadedLog| {
            l.log.csv.as_ref().is_some_and(|now| {
                opts.skip.is_none_or(|k| now.skip == Some(k))
                    && opts.delimiter.is_none_or(|d| now.delimiter == Some(d))
                    && opts.commas == now.commas
            })
        };
        if let Some(time) = &opts.time {
            let mut done = false;
            for l in self.logs.iter_mut().filter(|l| same(l) && only_time(l)) {
                match csvlog::retime(&l.log, time) {
                    Some(Ok(log)) => {
                        l.set_log(log);
                        done = true;
                    }
                    Some(Err(e)) => {
                        // Kept as it was read: the choice that failed isn't remembered, and
                        // reading the file again wouldn't do better.
                        self.notices.push((format!("{e:#}"), true));
                        match l.log.csv.clone() {
                            Some(o) => self.csv_options.insert(path.clone(), o),
                            None => self.csv_options.remove(&path),
                        };
                        return;
                    }
                    None => {}
                }
            }
            if done {
                // a new time axis: the plots' old range means nothing on it
                self.fit_all_plots();
                return;
            }
        }
        let copies: Vec<(LogId, f64)> = self.logs.iter().filter(|l| same(l)).map(|l| (l.id, l.offset)).collect();
        if copies.is_empty() || self.loading.contains(&path) {
            return;
        }
        // Read again; the copies stay shown until it succeeds, and a failed read leaves them.
        self.rereading.insert(path.clone());
        self.reload_ids.entry(path.clone()).or_default().extend(copies);
        self.load(path);
    }

    /// Take out the logs `which` picks. The log shown stays shown; if it goes too, the one
    /// that takes its place in the list is.
    fn remove_logs(&mut self, which: impl Fn(&LoadedLog) -> bool) {
        let before = self.logs.iter().take(self.current).filter(|l| which(l)).count();
        self.logs.retain(|l| !which(l));
        self.current = (self.current - before).min(self.logs.len().saturating_sub(1));
    }

    pub fn reload_tlogs(&mut self) {
        let reload: Vec<(PathBuf, LogId, f64)> = self
            .logs
            .iter()
            .filter(|l| l.log.format == logcore::LogFormat::Tlog && !l.is_live())
            .filter_map(|l| l.log.path.clone().map(|p| (p, l.id, l.offset)))
            .collect();
        // A log still receiving keeps the definitions it started with.
        self.remove_logs(|l| l.log.format == logcore::LogFormat::Tlog && !l.is_live());
        for (p, id, offset) in reload {
            self.reload_ids.entry(p.clone()).or_default().push((id, offset));
            self.open(p); // once per path: a second copy waits for the same load
        }
    }

    /// Swap in log `i`'s waiting live update.
    fn take_live(&mut self, i: usize) {
        let l = &mut self.logs[i];
        if let Some(u) = l.live_pending.take() {
            l.replace(*u);
            l.live_taken = Some(std::time::Instant::now());
            self.live_taken_this_frame = true;
        }
    }

    /// Take waiting live updates no faster than the UI can afford: re-evaluating every
    /// pane after one may cost at most a fifth of the time (the receiver's rule for
    /// building them, `live::next_delay`), so a heavy layout gets fewer, not a stalled UI.
    fn take_live_paced(&mut self) {
        let gap = crate::live::next_delay(self.live_ui_cost);
        for i in 0..self.logs.len() {
            if self.logs[i].live_pending.is_none() {
                continue;
            }
            match self.logs[i].live_taken.map(|t| t.elapsed()) {
                Some(e) if e < gap => self.ctx.request_repaint_after(gap - e),
                _ => self.take_live(i),
            }
        }
    }

    /// The frame just drawn took `took`: if it took a live update, that is its cost.
    pub fn live_frame_done(&mut self, took: std::time::Duration) {
        if std::mem::take(&mut self.live_taken_this_frame) {
            // Smoothed, so one slow frame (a pane opened) doesn't hold updates back long.
            self.live_ui_cost = (self.live_ui_cost + took) / 2;
        }
    }

    /// Process background results. Returns logs newly loaded (index) so the app can set up views.
    pub fn poll(&mut self) -> Vec<usize> {
        let mut loaded = Vec::new();
        self.take_live_paced();
        self.report_unreadable();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Bg::Loaded(path, used, r) => {
                    self.loading.retain(|p| p != &path);
                    self.load_progress.retain(|(p, ..)| p != &path);
                    let read_with = self.read_with.remove(&path).flatten();
                    // A .tlog read with definitions since replaced (they changed mid-load):
                    // read it again, its copies still waiting in `reload_ids`.
                    let stale = matches!(&r, Ok(l) if l.format == logcore::LogFormat::Tlog)
                        && !Arc::ptr_eq(&used, &self.dialect);
                    if stale {
                        self.open(path);
                        continue;
                    }
                    let order = self.open_order.remove(&path).unwrap_or(u64::MAX);
                    match r {
                        Ok(log) => {
                            // The file's name is enough here: its full path is in Info.
                            let short =
                                path.file_name().map_or(path.display().to_string(), |n| n.to_string_lossy().into());
                            for w in &log.warnings {
                                self.notices.push((format!("{short}: {w}"), false));
                            }
                            let copies = self.reload_ids.remove(&path).unwrap_or_else(|| {
                                self.next_log_id += 1;
                                vec![(self.next_log_id, 0.0)]
                            });
                            let n = copies.len();
                            let mut log = Some(*log);
                            let reread = self.rereading.remove(&path);
                            for (k, (id, offset)) in copies.into_iter().enumerate() {
                                let log = if k + 1 == n { log.take() } else { log.clone() }.expect("one per copy");
                                // A CSV file read another way: in place of the copy still shown.
                                if let Some(l) = self.logs.iter_mut().find(|l| reread && l.id == id) {
                                    l.set_log(log);
                                    continue;
                                }
                                let mut l = LoadedLog::new(log, id);
                                l.set_offset(offset);
                                l.order = order;
                                // In the order asked for: before any log asked for later. The
                                // current log is the one asked for last, as when read in turn.
                                let i = self.logs.iter().position(|o| o.order > order).unwrap_or(self.logs.len());
                                self.logs.insert(i, l);
                                if i + 1 == self.logs.len() {
                                    self.current = i;
                                } else if self.current >= i {
                                    self.current += 1;
                                }
                                // Logs loaded earlier in this call at or after it moved up one.
                                for j in loaded.iter_mut().filter(|j| **j >= i) {
                                    *j += 1;
                                }
                                loaded.push(i);
                            }
                            crate::timing::mark("ready");
                            self.settings.recent.retain(|p| p != &path);
                            self.settings.recent.insert(0, path.clone());
                            self.settings.recent.truncate(12);
                            if reread {
                                self.fit_all_plots();
                            }
                            // Options chosen while it was being read: apply them now (they
                            // were stored, but nothing could be redone with a read running).
                            if let Some(now) = self.csv_options.get(&path).filter(|&o| Some(o) != read_with.as_ref()) {
                                self.set_csv_options(path.clone(), now.clone());
                            }
                        }
                        Err(e) if self.rereading.remove(&path) => {
                            // The copies are still shown, read the old way: keep that way.
                            self.reload_ids.remove(&path);
                            let old = self.logs.iter().find(|l| l.log.path.as_ref() == Some(&path));
                            match old.and_then(|l| l.log.csv.clone()) {
                                Some(o) => self.csv_options.insert(path.clone(), o),
                                None => self.csv_options.remove(&path),
                            };
                            self.notices.push((format!("Couldn't read {} that way: {e}", path.display()), true))
                        }
                        Err(e) => {
                            // Not offered again under File → Open recent.
                            self.settings.recent.retain(|p| p != &path);
                            if let Some(copies) = self.reload_ids.remove(&path) {
                                self.dropped_logs.extend(copies.into_iter().map(|(id, _)| id));
                            }
                            self.notices.push((format!("Failed to open {}: {e}", path.display()), true))
                        }
                    }
                }
                // A check answers only while it is still the question: an install started
                // meanwhile, or a switch to a custom folder, has moved on.
                Bg::DialectLatest(r) if matches!(self.dialect_status, DialectStatus::Checking) => {
                    self.dialect_status = match r {
                        Ok(v) if dialects::is_update(&self.dialect_source, &v) => DialectStatus::Available(v),
                        Ok(_) => DialectStatus::UpToDate,
                        Err(e) => DialectStatus::Error(e),
                    }
                }
                Bg::Job(r) => {
                    self.jobs = self.jobs.saturating_sub(1);
                    match r {
                        Ok(msg) => self.notices.push((msg, false)),
                        Err(e) => self.notices.push((format!("Export failed: {e}"), true)),
                    }
                }
                Bg::LogEnums(r) => {
                    self.log_enums_busy = false;
                    match r {
                        Ok(e) => {
                            self.notices.push((format!("Log field names updated ({} fields)", e.field_count()), false));
                            self.log_enums = Arc::new(e);
                        }
                        Err(e) => self.notices.push((format!("Updating log field names failed: {e}"), true)),
                    }
                }
                Bg::AppUpdate(r) => {
                    self.app_update = match r {
                        Ok(Some(info)) => crate::updates::UpdateStatus::Available(info),
                        Ok(None) => crate::updates::UpdateStatus::UpToDate,
                        Err(e) => crate::updates::UpdateStatus::Error(e),
                    };
                }
                Bg::DemProfile { id, elev, plot, res } => {
                    self.dem_busy = false;
                    if res.is_ok() && self.dem_error.as_ref().is_some_and(|e| (e.0, e.1) == (id, elev)) {
                        self.dem_error = None;
                    }
                    match res {
                        Ok((t, v)) if !plot => {
                            if let Some(li) = self.log_index(id) {
                                self.logs[li].set_dem_alt(elev, t, v);
                            }
                        }
                        Err(e) if !plot => self.dem_error = Some((id, elev, e)),
                        Ok((t, v)) => {
                            if let Some(li) = self.log_index(id) {
                                self.logs[li].set_dem_alt(elev, t, v);
                                self.plot_dem(id, elev);
                            }
                        }
                        Err(e) => {
                            self.notices.push((format!("Terrain along the track could not be loaded: {e}"), true))
                        }
                    }
                    if let Some(next) = self.dem_plot_next.take() {
                        self.plot_terrain(next, false);
                    }
                }
                Bg::Live(id, u) => {
                    if let Some(i) = self.logs.iter().position(|l| l.id == id && l.live.is_some()) {
                        if let Some(k) = &self.logs[i].live {
                            k.control.unread.store(false, std::sync::atomic::Ordering::Relaxed);
                        }
                        let first = self.logs[i].log.messages.is_empty();
                        // The newest replaces any still waiting: only the latest matters. It
                        // is taken at the start of a frame (`take_live_paced`).
                        self.logs[i].live_pending = Some(u);
                        self.ctx.request_repaint();
                        // The first data: set up as a log just opened (screenshot runs).
                        if first {
                            self.take_live(i);
                            loaded.push(i);
                        }
                    }
                }
                Bg::LiveEnded(id, reason) => {
                    let Some(i) = self.logs.iter().position(|l| l.id == id) else { continue };
                    // The last update, if still waiting: the session ends complete.
                    self.take_live(i);
                    let l = &mut self.logs[i];
                    let name = l.name.clone();
                    if let Some(k) = &mut l.live {
                        k.ended = Some(reason.clone());
                    }
                    // Whether anything came, not whether the log holds it: after Clear it can be
                    // empty while its recording still has the session.
                    // A certificate refused: the dialog offers to trust it.
                    let refused = l.live.as_ref().and_then(|k| {
                        let host = k.source.trust_key()?;
                        let fingerprint = k.control.cert.refused()?;
                        Some(TrustPrompt { source: k.source.clone(), host, fingerprint })
                    });
                    if l.live.as_ref().is_some_and(|k| k.stats.frames == 0) {
                        // Nothing came: no log to keep (the link removed its empty recording).
                        self.remove_logs(|l| l.id == id);
                        self.dropped_logs.push(id);
                        if refused.is_some() {
                            // The dialog says why, and offers to trust the certificate.
                            self.trust_prompt = refused;
                            continue;
                        }
                        let why = if reason == "stopped" { "nothing was received".to_string() } else { reason };
                        self.notices.push((format!("{name}: {why}"), reason_is_error(&why)));
                    } else {
                        let why = if reason == "stopped" { "stopped".to_string() } else { format!("ended: {reason}") };
                        self.notices.push((format!("{name} {why}; the session is kept as a .tlog (see Info)"), false));
                        // Reconnecting, it met another certificate than the one trusted.
                        if refused.is_some() {
                            self.trust_prompt = refused;
                        }
                    }
                }
                Bg::DialectLatest(_) => {}
                Bg::DialectInstalled(r) => {
                    self.dialect_installing = false;
                    // A custom folder chosen meanwhile, and in use, stays in use (one that
                    // failed to load fell back to these definitions: take the new ones).
                    let custom = matches!(self.dialect_source, Source::Custom(_));
                    match r {
                        _ if custom => self.dialect_status = DialectStatus::Idle,
                        Ok((d, v)) => {
                            self.dialect = Arc::new(d);
                            self.dialect_source = Source::Installed(v);
                            self.dialect_status = DialectStatus::UpToDate;
                            self.reload_tlogs_notice();
                        }
                        Err(e) => self.dialect_status = DialectStatus::Error(e),
                    }
                }
            }
        }
        loaded
    }

    /// Plot the terrain along `log_id`'s track from the elevation source chosen, as `DEM.Alt`
    /// (alongside `TERR.TerrH` if present), sampling it on a worker thread unless it has been;
    /// with `altitude`, plot the track's altitude too.
    pub fn plot_terrain(&mut self, log_id: LogId, altitude: bool) {
        let elev = self.settings.terrain.elevation;
        let Some(l) = self.log_index(log_id).map(|li| &self.logs[li]).filter(|l| !l.track.is_empty()) else { return };
        let (expr, loaded) = (l.track.alt_expr(), l.has_dem(elev));
        if altitude {
            self.plot_once(log_id, &expr);
        }
        if loaded {
            self.plot_dem(log_id, elev);
        } else if self.dem_busy {
            self.dem_plot_next = Some(log_id);
        } else {
            self.sample_dem(log_id, elev, true);
        }
    }

    /// Add `expr` to the active plot unless it is there.
    fn plot_once(&mut self, id: LogId, expr: &str) {
        let sources = self.shared.active_plot.and_then(|pid| self.plot_sources.get(&pid));
        if !sources.is_some_and(|ss| ss.iter().any(|s| s.log == id && s.expr == expr)) {
            let spec = self.spec(id, expr, false);
            self.add_requests.push(spec);
        }
    }

    fn plot_dem(&mut self, id: LogId, elev: crate::terrain::source::Elevation) {
        self.plot_once(id, "DEM.Alt");
        let has_terr = self.log_index(id).is_some_and(|li| self.logs[li].log.has_field("TERR.TerrH"));
        if has_terr {
            self.plot_once(id, "TERR.TerrH");
        }
        let with = if has_terr { " with TERR.TerrH" } else { "" };
        self.notices.push((format!("Plotted DEM.Alt ({}){with}", elev.label()), false));
    }

    /// Have terrain along `log_id`'s track for the map's profile, from the elevation source
    /// chosen: sampled when there is none yet, and again when the source changes, a live log
    /// grows or the last try failed (the last two at most every [`DEM_RETRY`]).
    pub fn want_dem(&mut self, log_id: LogId) {
        let elev = self.settings.terrain.elevation;
        let Some(l) = self.log_index(log_id).map(|li| &self.logs[li]) else { return };
        if l.has_dem(elev) || self.dem_busy {
            return;
        }
        if let Some((_, _, at)) = self.dem_asked.filter(|a| (a.0, a.1) == (log_id, elev)) {
            let waited = at.elapsed();
            if waited < DEM_RETRY {
                self.ctx.request_repaint_after(DEM_RETRY - waited);
                return;
            }
        }
        self.dem_asked = Some((log_id, elev, std::time::Instant::now()));
        self.sample_dem(log_id, elev, false);
    }

    fn sample_dem(&mut self, log_id: LogId, elev: crate::terrain::source::Elevation, plot: bool) {
        if self.dem_busy {
            return;
        }
        let Some(li) = self.log_index(log_id) else { return };
        if self.logs[li].track.is_empty() {
            return;
        }
        self.dem_busy = true;
        let track = self.logs[li].track.clone();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = crate::util::guarded("Loading terrain", move || {
                crate::terrain::source::sample_track(elev, &track).map_err(|e| e.to_string())
            });
            let _ = tx.send(Bg::DemProfile { id: log_id, elev, plot, res });
            ctx.request_repaint();
        });
    }

    /// Download the latest names for discrete log fields in the background.
    pub fn update_log_enums(&mut self) {
        if self.log_enums_busy {
            return;
        }
        self.log_enums_busy = true;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r = crate::util::guarded("The download", || crate::discrete::download().map_err(|e| format!("{e:#}")));
            let _ = tx.send(Bg::LogEnums(r));
            ctx.request_repaint();
        });
    }

    /// Check GitHub for a newer Strake release in the background.
    pub fn check_app_updates(&mut self, force: bool) {
        if matches!(self.app_update, crate::updates::UpdateStatus::Checking) {
            return;
        }
        self.app_update = crate::updates::UpdateStatus::Checking;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let r =
                crate::util::guarded("The update check", || crate::updates::check(force).map_err(|e| format!("{e:#}")));
            let _ = tx.send(Bg::AppUpdate(r));
            ctx.request_repaint();
        });
    }

    pub fn current_log(&self) -> Option<&LoadedLog> {
        self.logs.get(self.current)
    }

    /// The current log's offset on the plots' timeline (0 without a log).
    fn current_offset(&self) -> f64 {
        self.current_log().map_or(0.0, |l| l.offset)
    }

    /// How to show timeline times: the chosen clock, for the current log.
    pub fn clock(&self) -> crate::clock::Clock {
        self.clock_for(self.settings.clock)
    }

    /// The clock `mode`, for the current log.
    pub fn clock_for(&self, mode: crate::clock::ClockMode) -> crate::clock::Clock {
        match self.current_log() {
            Some(l) => crate::clock::Clock::new(mode, l.log.utc_offset, l.log.t_min, l.offset),
            None => crate::clock::Clock::boot(),
        }
    }

    /// A time on the plots' timeline (cursor, hover, view) in the current log's own time.
    pub fn to_log_time(&self, t: f64) -> f64 {
        t - self.current_offset()
    }

    /// A time of the current log on the plots' timeline.
    pub fn to_timeline(&self, t: f64) -> f64 {
        t + self.current_offset()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat, MsgTable};

    /// CSV options chosen while the file is still being read (the first read, or a reread)
    /// are applied when that read lands, not dropped.
    #[test]
    fn csv_options_chosen_mid_read_are_applied() {
        let dir = std::env::temp_dir().join(format!("strake-csvopts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "time,a\n0,1\n1,2\n2,3\n").unwrap();
        let mut st = AppState::new(egui::Context::default(), Settings::default());
        st.open(path.clone());
        // Before the read can have landed: stored, but nothing can be redone yet.
        let opts = logcore::CsvOptions { commas: Some(logcore::CsvCommas::Thousands), ..Default::default() };
        st.set_csv_options(path.clone(), opts);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while (st.logs.is_empty() || !st.loading.is_empty()) && std::time::Instant::now() < until {
            st.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(st.logs.len(), 1, "one copy, read again in place");
        let csv = st.logs[0].log.csv.clone().expect("a CSV log");
        assert_eq!(csv.commas, Some(logcore::CsvCommas::Thousands), "read with the options chosen meanwhile");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Logs opened together are listed in the order they were asked for, whichever is read
    /// first; the one asked for last is current.
    #[test]
    fn logs_keep_the_order_opened() {
        let mut st = AppState::new(egui::Context::default(), Settings::default());
        // Asked for a, b, c; the reads land c, a, b.
        let paths: Vec<PathBuf> = ["a.csv", "b.csv", "c.csv"].iter().map(PathBuf::from).collect();
        for p in &paths {
            st.opened += 1;
            st.open_order.insert(p.clone(), st.opened);
            st.loading.push(p.clone());
        }
        let send = |st: &AppState, i: usize| {
            let mut log = Log::new(LogFormat::Csv);
            log.path = Some(paths[i].clone());
            st.tx.send(Bg::Loaded(paths[i].clone(), st.dialect.clone(), Ok(Box::new(log)))).unwrap();
        };
        // c alone, then b and a landing in the same call, a going in before b: what poll
        // returns is where each log is once the call is done.
        send(&st, 2);
        assert_eq!(st.poll(), [0]);
        send(&st, 1);
        send(&st, 0);
        let loaded = st.poll();
        let names: Vec<&str> = st.logs.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["a.csv", "b.csv", "c.csv"]);
        assert_eq!(loaded.iter().map(|&i| st.logs[i].name.as_str()).collect::<Vec<_>>(), ["b.csv", "a.csv"]);
        assert_eq!(st.logs[st.current].name, "c.csv");
    }

    /// Taking a log out of the list leaves the one shown, wherever it was.
    #[test]
    fn removing_a_log_keeps_the_one_shown() {
        let open = || {
            let mut st = AppState::new(egui::Context::default(), Settings::default());
            for name in ["a.csv", "b.csv", "c.csv"] {
                let mut log = Log::new(LogFormat::Csv);
                log.path = Some(name.into());
                st.tx.send(Bg::Loaded(name.into(), st.dialect.clone(), Ok(Box::new(log)))).unwrap();
            }
            st.poll();
            st
        };
        for (shown, removed, then) in [
            ("b.csv", "a.csv", "b.csv"),
            ("b.csv", "c.csv", "b.csv"),
            ("c.csv", "a.csv", "c.csv"),
            ("b.csv", "b.csv", "c.csv"),
            ("c.csv", "c.csv", "b.csv"),
        ] {
            let mut st = open();
            assert_eq!(st.logs.len(), 3);
            st.current = st.logs.iter().position(|l| l.name == shown).unwrap();
            st.remove_logs(|l| l.name == removed);
            assert_eq!(st.current_log().unwrap().name, then, "{shown} shown, {removed} removed");
        }
        let mut st = open();
        st.remove_logs(|_| true);
        assert!(st.current_log().is_none() && st.current == 0);
    }

    /// A column whose decoding waits until the test lets it go.
    struct Gated(std::sync::Arc<std::sync::Barrier>);

    impl logcore::ColumnSource for Gated {
        fn decode(&self, _: usize) -> Column {
            self.0.wait();
            Column::Num(vec![1.0, 2.0])
        }
        fn take(&self, _: &[usize]) -> Arc<dyn logcore::ColumnSource> {
            unreachable!("sorted already")
        }
    }

    /// A plotted field not yet read from the log is read on a worker: `ready` says so at
    /// once rather than waiting, sends it once, and is true when it is done.
    #[test]
    fn fields_are_read_on_a_worker() {
        let gate = Arc::new(std::sync::Barrier::new(2));
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "ATT".into(),
            MsgTable {
                name: "ATT".into(),
                base: "ATT".into(),
                fields: vec![FieldMeta { name: "Roll".into(), ..Default::default() }],
                columns: vec![Column::lazy(Arc::new(Gated(gate.clone())), 0, 2, true)],
                time: vec![10.0, 11.0],
                ..Default::default()
            },
        );
        let mut l = LoadedLog::new(log, 1);
        let ctx = egui::Context::default();
        // The worker is held at the gate: not ready, however often asked.
        assert!(!l.ready("ATT.Roll * 2", &ctx));
        assert!(!l.ready("ATT.Roll", &ctx));
        // Neither of these reads a field still to be decoded.
        assert!(l.ready("ATT.Nope", &ctx), "an unknown field fails at once");
        assert!(l.ready("ATT.Roll +", &ctx), "so does one that doesn't parse");
        gate.wait();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !l.ready("ATT.Roll", &ctx) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(l.ready("ATT.Roll", &ctx));
        assert_eq!(l.series("ATT.Roll * 2").unwrap().values, [2.0, 4.0]);
    }

    /// Fit shows every plot's data, not the log's whole span (which sparse rows after the
    /// flight can stretch far past it); with nothing plotted, the whole log.
    #[test]
    fn fit_shows_the_data_plotted() {
        let mut st = AppState::new(egui::Context::default(), Settings::default());
        let mut log = Log::new(LogFormat::DataFlashBin);
        (log.t_min, log.t_max) = (5.0, 9000.0);
        st.logs.push(LoadedLog::new(log, 1));
        st.fit_plots_to_data();
        assert_eq!(st.shared.zoom_to, Some((5.0, 9000.0)), "nothing plotted");
        let gen = st.shared.fit_gen;
        let key = st.logs[0].key();
        st.shared.plot_spans = vec![(1, key, (10.0, 4500.0)), (2, key, (6.0, 300.0)), (3, key, (f64::NAN, f64::NAN))];
        st.fit_plots_to_data();
        assert_eq!(st.shared.zoom_to, Some((6.0, 4500.0)), "every plot's data");
        assert_eq!(st.shared.fit_gen, gen + 1, "values fitted too");
        // A first series in another plot fits time to it and the rest; once the time range
        // is chosen by hand, it is kept.
        assert!(!st.shared.view_set, "Fit's view");
        assert_eq!(st.plotted_span(Some(2)), Some((10.0, 4500.0)), "but plot 2's");
        st.shared.center_on(50.0);
        assert!(st.shared.view_set, "chosen");
        // A shifted log has a new key: what was drawn before (in a plot not shown since) is
        // passed over, and with nothing else, Fit shows the whole log on its new timeline.
        st.logs[0].set_offset(100.0);
        st.fit_plots_to_data();
        assert_eq!(st.shared.zoom_to, Some((105.0, 9100.0)), "old spans passed over");
    }

    #[test]
    fn an_offset_shifts_series_onto_the_timeline() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "ATT".into(),
            MsgTable {
                name: "ATT".into(),
                base: "ATT".into(),
                instance: None,
                fields: vec![FieldMeta { name: "Roll".into(), ..Default::default() }],
                columns: vec![Column::Num(vec![1.0, 2.0])],
                time: vec![10.0, 11.0],
            },
        );
        let mut l = LoadedLog::new(log, 1);
        assert_eq!(l.series("ATT.Roll").unwrap().time, [10.0, 11.0]);
        let key = l.key();
        l.set_offset(-9.5);
        // Cached series are redone, and caches keyed on the log see a new copy.
        assert_eq!(l.series("ATT.Roll").unwrap().time, [0.5, 1.5]);
        assert_ne!(l.key(), key);
        assert_eq!(l.series("ATT.Roll").unwrap().values, [1.0, 2.0]);
    }

    #[test]
    fn custom_series_evaluate_and_follow_their_definition() {
        use crate::custom::{set_all, CustomDef};
        // Cleared again at the end: a GUI test's Fields pane would list them.
        let _hold = crate::custom::test_hold();
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "GPS".into(),
            MsgTable {
                name: "GPS".into(),
                base: "GPS".into(),
                instance: None,
                fields: vec![FieldMeta { name: "Alt".into(), unit: Some("m".into()), ..Default::default() }],
                columns: vec![Column::Num(vec![100.0, 200.0])],
                time: vec![1.0, 2.0],
            },
        );
        let mut l = LoadedLog::new(log, 1);
        // Names only this test uses: the definitions are app-wide.
        let def = |e: &str| {
            set_all(vec![
                CustomDef::new("TestStateAlt", e),
                CustomDef::new("TestStateTwice", "TestStateAlt * 2"),
                CustomDef::new("TestStateChain", "TestStateAlt"),
                CustomDef::new("TestStateFeet", "feet(GPS.Alt)"),
                CustomDef { unit: Some("ft/s".into()), ..CustomDef::new("TestStateUnit", "delta(feet(GPS.Alt))") },
            ])
        };
        def("GPS.Alt");
        let s = l.series("TestStateTwice").unwrap();
        assert_eq!(s.values, [200.0, 400.0]);
        assert_eq!(l.series("TestStateAlt").unwrap().unit.as_deref(), Some("m"), "a field's alias keeps its unit");
        let unit = |l: &mut LoadedLog, e: &str| l.series(e).unwrap().unit.clone();
        assert_eq!(unit(&mut l, "TestStateChain").as_deref(), Some("m"), "through two aliases");
        let ft = unit(&mut l, "feet(GPS.Alt)");
        assert!(ft.is_some());
        assert_eq!(unit(&mut l, "TestStateFeet"), ft, "a converted field's alias");
        assert_eq!(unit(&mut l, "feet(TestStateAlt)"), ft, "a conversion of an alias");
        assert_eq!(unit(&mut l, "TestStateTwice"), None, "arithmetic has no unit");
        let key = l.key();
        def("GPS.Alt + 1");
        assert_eq!(l.series("TestStateTwice").unwrap().values, [202.0, 402.0]);
        assert_ne!(l.key(), key, "caches keyed on the log are redone");
        assert!(l.series("TestStateNope").err().unwrap().contains("unknown name"));
        assert_eq!(unit(&mut l, "TestStateUnit").as_deref(), Some("ft/s"), "a unit set on the definition");
        // A change to one definition redoes only what uses it.
        let feet = l.series("TestStateFeet").unwrap();
        let twice = l.series("TestStateTwice").unwrap();
        def("GPS.Alt + 2");
        assert!(Arc::ptr_eq(&feet, &l.series("TestStateFeet").unwrap()), "doesn't use TestStateAlt: kept");
        assert!(!Arc::ptr_eq(&twice, &l.series("TestStateTwice").unwrap()), "uses it: redone");
        assert_eq!(l.series("TestStateTwice").unwrap().values, [204.0, 404.0]);
    }

    #[test]
    fn a_converted_field_takes_the_conversions_unit() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.messages.insert(
            "GPS".into(),
            MsgTable {
                name: "GPS".into(),
                base: "GPS".into(),
                instance: None,
                fields: vec![FieldMeta { name: "Alt".into(), unit: Some("m".into()), ..Default::default() }],
                columns: vec![Column::Num(vec![100.0, 200.0])],
                time: vec![1.0, 2.0],
            },
        );
        let mut l = LoadedLog::new(log, 1);
        assert_eq!(l.series("GPS.Alt").unwrap().unit.as_deref(), Some("m"));
        let ft = l.series("feet(GPS.Alt)").unwrap();
        assert_eq!(ft.unit.as_deref(), Some("ft"));
        assert!((ft.values[0] - 328.083_989_5).abs() < 1e-6);
        // Anything more than one field converted has no unit, as before.
        assert_eq!(l.series("feet(GPS.Alt) + 1").unwrap().unit, None);
        assert_eq!(l.series("feet(GPS.Alt + 1)").unwrap().unit, None);
    }

    #[test]
    fn dem_alt_series_caches_offsets_and_invalidates() {
        let log = Log::new(LogFormat::DataFlashBin);
        let mut l = LoadedLog::new(log, 1);
        assert!(l.series("DEM.Alt").is_err());

        l.set_dem_alt(crate::terrain::source::Elevation::Terrarium, vec![1.0, 2.0, 3.0], vec![100.0, 110.0, 105.0]);
        let s = l.series("DEM.Alt").unwrap();
        assert_eq!(s.unit.as_deref(), Some("m"));
        assert_eq!(s.min, 100.0);
        assert_eq!(s.max, 110.0);
        assert_eq!(s.time, [1.0, 2.0, 3.0]);
        assert_eq!(s.values, [100.0, 110.0, 105.0]);
        assert_eq!(s.stats.query(&s.values, 0, 3).unwrap().mean, 105.0);

        let key_before_offset = l.key();
        l.set_offset(5.0);
        assert_ne!(l.key(), key_before_offset);
        assert_eq!(l.series("DEM.Alt").unwrap().time, [6.0, 7.0, 8.0]);

        let key_before_update = l.key();
        l.set_dem_alt(crate::terrain::source::Elevation::Srtm, vec![1.0, 2.0], vec![200.0, 220.0]);
        assert_ne!(l.key(), key_before_update);
        let s2 = l.series("DEM.Alt").unwrap();
        assert_eq!(s2.time, [6.0, 7.0]);
        assert_eq!(s2.values, [200.0, 220.0]);
        assert_eq!((s2.min, s2.max), (200.0, 220.0));
    }
}
