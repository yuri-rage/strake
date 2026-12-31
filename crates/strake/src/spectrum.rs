//! Spectrum pane: the frequency content of the active plot's series over a time range the
//! user chooses by zooming the plots. A plain view: it draws the spectrum and reads out
//! values, and draws no conclusions.

use crate::filter_sim::{
    cascade_bode_opts, cascade_mag_sq, cascade_stages_response, pid_bode, switch_notch, ActiveNotch, Biquad,
    ControllerNotch, FilterBank, FilterConfig, NotchConfig, NotchMode, NotchTimeline, RatePidAxis, RatePidConfig,
    Tracking, ZTerms, NOTCH_PREFIXES,
};
use crate::plot_zoom::{decimals, hover_values, ShowZoomable};
use crate::state::{AppState, LogId, LogKey};
use crate::time_link::TimeLink;
use crate::util::{cluster, series_color};
use egui::{Color32, RichText};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotImage, PlotPoint, PlotPoints, VLine};
use logcore::FilterStage;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

mod campbell;

/// Line colors per notch, told apart with color-blind vision too (tested below): where the
/// simulation tracks them on the spectrogram, where the vehicle logged them, and the Bode view.
const NOTCH_LINES: [[u8; 3]; 4] = [[255, 255, 255], [150, 220, 255], [235, 140, 50], [200, 140, 255]];
const LOGGED_NOTCH_LINES: [[u8; 3]; 4] = [[255, 120, 200], [120, 255, 170], [175, 160, 70], [215, 90, 255]];
const BODE_LOW_PASS: [u8; 3] = [138, 173, 244];
const BODE_NOTCHES: [[u8; 3]; 4] = [[245, 169, 127], [30, 150, 140], [170, 105, 60], [150, 90, 255]];
const BODE_NEF: [u8; 3] = [139, 213, 202];

/// A series shown in a plot, as the spectrum pane needs it.
#[derive(Clone, PartialEq)]
pub struct Source {
    pub log: LogId,
    pub expr: String,
    pub name: String,
    pub color: Color32,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
enum SourceMode {
    #[default]
    ActivePlot,
    AutoGyro,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
enum GyroAxis {
    #[default]
    Roll,
    Pitch,
    Yaw,
    All,
}

impl GyroAxis {
    const ALL: [GyroAxis; 4] = [GyroAxis::Roll, GyroAxis::Pitch, GyroAxis::Yaw, GyroAxis::All];

    fn label(self) -> &'static str {
        match self {
            GyroAxis::Roll => "Roll",
            GyroAxis::Pitch => "Pitch",
            GyroAxis::Yaw => "Yaw",
            GyroAxis::All => "All axes",
        }
    }
}

/// The spectrogram drawn, and what it was drawn from.
struct SpecTexture {
    key: (u64, usize, bool, SpecDisplay, u64),
    /// Time span and top frequency of its grid.
    bounds: (f64, f64, f64),
    tex: egui::TextureHandle,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
enum SpecDisplay {
    #[default]
    Raw,
    Filtered,
    Attenuation,
}

/// How the FFT view treats content above the main loop's Nyquist frequency.
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum Alias {
    /// As logged.
    Off,
    /// Folded down to what the loop sees: in-band plus aliased content.
    Folded,
    /// Only what folds down from above the loop's Nyquist frequency.
    Only,
}

impl Alias {
    fn label(self) -> &'static str {
        match self {
            Alias::Off => "No aliasing",
            Alias::Folded => "As the loop sees it",
            Alias::Only => "Aliased only",
        }
    }
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum ViewMode {
    Fft,
    Spectrogram,
    /// The average spectrum at each motor speed.
    Campbell,
    Bode,
    RatePid,
}

#[derive(Clone, Copy, PartialEq)]
struct Options {
    mode: ViewMode,
    source_mode: SourceMode,
    gyro_axis: GyroAxis,
    spec_display: SpecDisplay,
    /// Samples per FFT segment (a power of two).
    segment: usize,
    db: bool,
    log_freq: bool,
    /// Bode view: magnitude in decibels (true) or linear gain (false).
    bode_db: bool,
    /// Bode view: unwrap phase continuously (true) or wrap to ±180° (false).
    bode_unwrap: bool,
    /// Bode view: show individual filter curves alongside the combined response.
    bode_components: bool,
    /// Rate-PID view: selected axis (Roll, Pitch, or Yaw).
    pid_axis: RatePidAxis,
    /// Rate-PID view: include gyro filters in the response (WebTools "Post" filtering).
    pid_post_filter: bool,
    /// Frequencies read in revolutions per minute (Hz × 60), to set peaks against motor
    /// or propeller speed. Only the labels change: the view keeps its zoom.
    rpm: bool,
    /// Overlay predicted post-filter response from `filter`.
    sim: bool,
    /// Draw the notch targets the vehicle logged (FTN / FTNS) on the spectrogram.
    logged_notches: bool,
    /// Draw the notch centers on the Campbell view.
    campbell_notches: bool,
    alias: Alias,
}

pub struct SpectrumState {
    /// A time range kept while the plots move on.
    held: Option<(f64, f64)>,
    /// Another open log whose gyro is overlaid in Auto gyro mode.
    compare: Option<LogId>,
    opts: Options,
    pub(crate) filter: FilterConfig,
    /// Log that last auto-seeded `filter` from `INS_*` parameters.
    filter_log: Option<LogId>,
    /// Gyro filter sample rate (Hz) used when evaluating Bode from parameters alone.
    manual_fs: f64,
    /// Test inputs for dynamic notches when evaluating Bode from parameters alone.
    manual_inputs: crate::filter_sim::ManualTracking,
    /// Last `.param` file loaded in parameter-only Bode mode, for `edited` / Reset.
    param_file_base: Option<FilterConfig>,
    /// Last `(bode_db, bode_unwrap, log_freq)` rendered in parameter-only Bode mode.
    bode_scale_key: Option<(bool, bool, bool)>,
    /// Rate-PID parameters (seeded from log or `.param` file, editable).
    rate_pid: RatePidConfig,
    /// Last `.param` file loaded in parameter-only Rate-PID mode, for `edited` / Reset.
    rate_pid_file_base: Option<RatePidConfig>,
    /// The `NEF` notches switched off per axis (Roll, Pitch, Yaw), as they were left.
    nef_off: [Option<ControllerNotch>; 3],
    /// Selected series index when in Spectrogram mode.
    spec_series: usize,
    /// The spectrogram picture last drawn.
    spec_tex: Option<SpecTexture>,
    campbell: campbell::State,
    /// Incremented whenever `shown` updates.
    spec_gen: u64,
    /// Spectra after the simulated filters, for the shown results.
    sim: Option<SimCache>,
    /// A filter simulation running on a worker thread.
    sim_job: Option<std::sync::mpsc::Receiver<SimDone>>,
    /// Slew-limited notch timelines by tracks key, with their log; newest last.
    timelines: Vec<(u64, LogKey, Arc<Timelines>)>,
    /// A notch being dragged in the FFT view: which (from 0), the line's center and the
    /// notch's FREQ when the drag started.
    notch_drag: Option<(usize, f64, f64)>,
    /// The pointer was over a draggable notch line last frame (and which notch): the plot
    /// then doesn't pan, so a drag there moves the notch.
    notch_hover: Option<usize>,
    /// Notch tracking, keyed on what it was built from: holds the edited setup and the log's
    /// own, for comparing them.
    tracks: Vec<(u64, Arc<Tracks>)>,
    /// The last result, shown until a newer one is ready.
    shown: Option<Computed>,
    /// A wanted result and when it was first wanted: computing starts once the range has
    /// held still briefly, not on every frame of a zoom or pan.
    wanted: Option<(CacheKey, std::time::Instant)>,
    /// A result being computed on a worker thread.
    job: Option<(CacheKey, std::sync::mpsc::Receiver<Computed>)>,
    /// When the last job was started.
    started: Option<std::time::Instant>,
    /// Fit the view to the whole spectrum next frame (the Fit button).
    fit: bool,
    /// What the view last showed: the result's key and the dB / log-frequency settings.
    shown_as: Option<(CacheKey, bool, bool)>,
    /// A PNG to save, and frames to wait first (for the file dialog to be gone from the
    /// screen).
    png: Option<(std::path::PathBuf, u8)>,
    /// A low-pass cutoff and notch 1 harmonics (`HMNCS` bits) to set once the filters are
    /// seeded from the log (screenshot runs).
    script_lpf: Option<f64>,
    script_harmonics: Option<u32>,
}

/// Spectra and what they were computed from.
struct Computed {
    key: CacheKey,
    sources: Vec<Source>,
    range: (f64, f64),
    results: Arc<Vec<Result<Spectrum, String>>>,
}

impl SpectrumState {
    /// The gyro Auto gyro reads (before and after filtering, the selected axis), and in
    /// Auto gyro the throttle on the right axis (the active plot isn't analyzed then).
    pub fn plot_sources(&self, log: &logcore::Log) -> Option<crate::tool_sources::Sources> {
        use crate::tool_sources::{field, Sources};
        let mut fields: Vec<String> =
            auto_gyro_sources(Default::default(), log, self.opts.gyro_axis).into_iter().map(|s| s.expr).collect();
        if !fields.is_empty() && self.opts.source_mode == SourceMode::AutoGyro {
            if let Some(t) = field(log, "CTUN", "ThO").or_else(|| field(log, "CTUN", "ThrOut")) {
                fields.push(format!("{t}:2"));
            }
        }
        Sources::new(format!("Spectrum: {} gyro", self.opts.gyro_axis.label()), fields)
    }

    /// Settings for screenshot runs (`STRAKE_SPECTRUM`), comma-separated: `db`, `rpm`,
    /// `log` (log frequency), `sim` (filter simulation), `hold=A:B` (seconds), a view (`campbell`,
    /// `bode`, `ratepid`), and edits to
    /// the log's filters: `lpf=Hz` (low-pass cutoff), `hmncs=bits` (notch 1 harmonics).
    pub fn script(&mut self, v: &str) {
        for w in v.split(',').map(str::trim) {
            match w.split_once('=') {
                None if w == "db" => self.opts.db = true,
                None if w == "rpm" => self.opts.rpm = true,
                None if w == "log" => self.opts.log_freq = true,
                None if w == "sim" => self.opts.sim = true,
                None if w == "campbell" => self.open_campbell(),
                None if w == "bode" => self.open_filter_tool(),
                None if w == "ratepid" => self.open_rate_pid_tool(),
                Some(("hold", r)) => {
                    let mut it = r.split(':').filter_map(|x| x.trim().parse::<f64>().ok());
                    if let (Some(a), Some(b)) = (it.next(), it.next()) {
                        self.held = Some((a, b));
                    }
                }
                Some(("lpf", hz)) => self.script_lpf = hz.trim().parse().ok(),
                Some(("hmncs", b)) => self.script_harmonics = b.trim().parse().ok(),
                _ => {}
            }
        }
    }

    /// Switch to Auto gyro FFT mode (used by Info health-check jump links).
    pub fn open_auto_gyro(&mut self) {
        self.opts.source_mode = SourceMode::AutoGyro;
        self.opts.mode = ViewMode::Fft;
    }

    /// Switch to the Campbell view.
    pub fn open_campbell(&mut self) {
        self.opts.mode = ViewMode::Campbell;
        self.fit = true;
    }

    /// Switch to Bode view (works with or without a log).
    pub fn open_filter_tool(&mut self) {
        self.opts.mode = ViewMode::Bode;
        self.fit = true;
    }

    /// Switch to Rate-PID view (works with or without a log).
    pub fn open_rate_pid_tool(&mut self) {
        self.opts.mode = ViewMode::RatePid;
        self.fit = true;
    }
}

impl Default for SpectrumState {
    fn default() -> Self {
        SpectrumState {
            held: None,
            compare: None,
            opts: Options {
                mode: ViewMode::Fft,
                source_mode: SourceMode::ActivePlot,
                gyro_axis: GyroAxis::Roll,
                spec_display: SpecDisplay::Raw,
                logged_notches: true,
                campbell_notches: true,
                alias: Alias::Off,
                segment: 1024,
                db: false,
                log_freq: false,
                bode_db: true,
                bode_unwrap: true,
                bode_components: true,
                pid_axis: RatePidAxis::Roll,
                pid_post_filter: false,
                rpm: false,
                sim: false,
            },
            filter: FilterConfig::default(),
            filter_log: None,
            manual_fs: 2000.0,
            manual_inputs: crate::filter_sim::ManualTracking::default(),
            param_file_base: None,
            bode_scale_key: None,
            rate_pid: RatePidConfig::default(),
            rate_pid_file_base: None,
            nef_off: [None; 3],
            spec_series: 0,
            spec_tex: None,
            campbell: Default::default(),
            spec_gen: 0,
            sim: None,
            sim_job: None,
            timelines: Vec::new(),
            tracks: Vec::new(),
            notch_drag: None,
            notch_hover: None,
            shown: None,
            wanted: None,
            job: None,
            started: None,
            fit: false,
            shown_as: None,
            png: None,
            script_lpf: None,
            script_harmonics: None,
        }
    }
}

/// Dragging a notch line in the FFT view: the line follows the pointer by scaling the
/// notch's FREQ (all its harmonics and its minimum move with it).
fn notch_drag(st: &mut AppState, resp: &egui_plot::PlotResponse<Vec<(usize, f64)>>, log_freq: bool) {
    let ss = &mut st.spectrum;
    let r = &resp.response;
    let hz = |x: f64| if log_freq { 10f64.powf(x) } else { x };
    let px = |f: f64| resp.transform.position_from_point_x(if log_freq { f.max(1e-9).log10() } else { f });
    let pointer = r.hover_pos().or(r.interact_pointer_pos());
    let frame = *resp.transform.frame();
    let near = pointer.and_then(|p| {
        resp.inner
            .iter()
            .map(|&(i, c)| (i, c, (px(c) - p.x).abs()))
            .filter(|h| h.2 <= 10.0)
            .min_by(|a, b| a.2.total_cmp(&b.2))
    });
    if ss.notch_drag.is_none() && r.drag_started_by(egui::PointerButton::Primary) {
        if let Some((i, c, _)) = near {
            if let Some(n) = ss.filter.notches.get(i) {
                ss.notch_drag = Some((i, c, n.freq_hz));
                crate::util::learn(&r.ctx, "notch-drag");
            }
        }
    }
    if let Some((i, c0, f0)) = ss.notch_drag {
        if r.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = r.interact_pointer_pos() {
                let c = hz(resp.transform.value_from_position(p).x);
                if let Some(n) = ss.filter.notches.get_mut(i).filter(|_| c.is_finite() && c > 0.0) {
                    // Whole tenths of a hertz, as a parameter would be set.
                    n.freq_hz = ((f0 * c / c0).clamp(1.0, 2000.0) * 10.0).round() / 10.0;
                }
            }
        } else {
            ss.notch_drag = None;
        }
    }
    ss.notch_hover = near.map(|(i, _, _)| i);
    // Visible grab handle pill at the top of each draggable notch line.
    let painter = r.ctx.layer_painter(r.layer_id).with_clip_rect(frame);
    for &(i, c) in &resp.inner {
        let x = px(c);
        if !frame.x_range().contains(x) {
            continue;
        }
        let active = ss.notch_drag.is_some_and(|d| d.0 == i) || ss.notch_hover == Some(i);
        let fill = if active {
            Color32::from_rgba_unmultiplied(245, 169, 127, 230)
        } else {
            Color32::from_rgba_unmultiplied(245, 169, 127, 150)
        };
        let stroke = if active {
            egui::Stroke::new(1.5, Color32::WHITE)
        } else {
            egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(245, 169, 127, 220))
        };
        let label = format!("N{}", i + 1);
        let galley = painter.layout_no_wrap(label, egui::FontId::monospace(10.0), Color32::BLACK);
        let pill = egui::Align2::CENTER_TOP
            .anchor_size(egui::pos2(x, frame.top() + 4.0), galley.size())
            .expand2(egui::vec2(4.0, 2.0));
        painter.rect_filled(pill, 4.0, fill);
        painter.rect_stroke(pill, 4.0, stroke, egui::StrokeKind::Inside);
        painter.galley(pill.min + egui::vec2(4.0, 2.0), galley, Color32::BLACK);
    }
    if ss.notch_drag.is_some() || near.is_some() {
        r.ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if let (None, Some((i, _, _))) = (ss.notch_drag, near) {
        let prefix = NOTCH_PREFIXES[i];
        r.clone().on_hover_text_at_pointer(format!("Drag to move Notch {} ({prefix}_FREQ)", i + 1));
    }
}

/// A spectrum as a loop running at twice `nyq` sees it: every bin folded into `0..=nyq`
/// (frequency `f` lands at `|f − 2·nyq·round(f / 2·nyq)|`, as the WebTools fold it) on the
/// same bin spacing, to the nearest bin so a tone keeps its amplitude. Folded amplitudes add
/// as power: uncorrelated noise does (the WebTools add amplitudes). With `only`, content
/// at or below `nyq` is left out.
fn fold_spectrum(freq: &[f64], amp: &[f64], nyq: f64, only: bool) -> (Vec<f64>, Vec<f64>) {
    let df = freq.get(1).copied().unwrap_or(1.0).max(1e-12);
    let bins = (nyq / df).floor() as usize + 1;
    let mut power = vec![0.0; bins];
    for (&f, &a) in freq.iter().zip(amp) {
        if only && f <= nyq {
            continue;
        }
        let folded = (f - 2.0 * nyq * (f / (2.0 * nyq)).round()).abs();
        let b = ((folded / df).round() as usize).min(bins - 1);
        power[b] += a * a;
    }
    ((0..bins).map(|b| b as f64 * df).collect(), power.into_iter().map(f64::sqrt).collect())
}

/// "Usable data" under which the readout is highlighted (the WebTools' warning level).
const USABLE_WARN: f64 = 0.9;

/// How long the range must hold still before a new spectrum is computed.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// How often a live log's spectrum is computed again at most: its data and range change
/// faster than [`SETTLE`], so waiting for them to hold still would wait forever.
const LIVE_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// Series, time range, segment length and the filter.
type CacheKey = (Vec<(LogKey, String)>, (u64, u64), usize, crate::time_filter::FilterKey);

/// One series' spectrum.
pub struct Spectrum {
    /// Frequencies, Hz.
    pub freq: Vec<f64>,
    /// Amplitude at each frequency, in the series' units (a sine of amplitude A reads A).
    pub amp: Vec<f64>,
    /// Sample rate used, Hz.
    pub rate: f64,
    /// Segments averaged.
    pub segments: usize,
    /// Samples in the range.
    pub samples: usize,
    /// Stretches of samples without a gap (IMU batch samples come in bursts).
    pub runs: usize,
    /// Segment powers pooled over time, in time order.
    pub blocks: Vec<Block>,
    /// Every segment on its own, in time order (about as many values as samples).
    pub segs: Vec<Segment>,
    /// FFT size.
    pub seg: usize,
    /// Sum of the window (amplitude scale).
    pub gain: f64,
    /// Equivalent noise bandwidth in bins: `seg · Σw² / (Σw)²`, 1.5 for a Hann window
    /// filling the FFT, more for one padded with zeros. Amplitudes are scaled for sines;
    /// noise power summed over bins is this much too large.
    pub enbw: f64,
    /// Fraction of the analyzed time the segments cover (WebTools' "usable data"): time is
    /// lost to gaps in the data and at the end of each stretch too short for another whole
    /// segment. `None` when the range holds no time.
    pub usable: Option<f64>,
}

/// One Welch segment.
pub struct Segment {
    /// Its center time.
    pub t: f64,
    /// Which run it came from.
    run: usize,
    /// Power per frequency bin.
    pub power: Vec<f32>,
}

/// Consecutive Welch segments of one run, pooled.
pub struct Block {
    /// Time span covered.
    pub t0: f64,
    pub t1: f64,
    /// Center time of each pooled segment.
    pub times: Vec<f64>,
    /// Which run (stretch without a gap) the segments came from.
    run: usize,
    /// Power per frequency bin, summed over the segments.
    pub power: Vec<f32>,
}

const SEGMENTS: [usize; 7] = [128, 256, 512, 1024, 2048, 4096, 8192];

const ALIAS_TIP: &str = "The gyro is sampled faster than the main loop (SCHED_LOOP_RATE) runs the controllers. \
     Whatever is left above half the loop rate after the filters does not vanish: the \
     controllers see it folded down to a lower frequency (aliasing), where no filter can \
     remove it. \"As the loop sees it\" folds the spectrum at the loop's Nyquist frequency; \
     \"Aliased only\" shows just the folded part. Read it on the after-filter series. Folded \
     content adds as power (RMS), as uncorrelated noise does.";

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let in_plot = st.shared.active_plot.and_then(|id| st.plot_sources.get(&id)).cloned().unwrap_or_default();
    // A live log has no DataFlash gyro: only the active plot's series (RAW_IMU…).
    let is_live = st.current_log().is_some_and(|l| l.is_live());
    let use_auto_gyro = !is_live
        && (st.spectrum.opts.source_mode == SourceMode::AutoGyro || (in_plot.is_empty() && !st.logs.is_empty()));
    let (sources, fallback_range) = if use_auto_gyro && !st.logs.is_empty() {
        let l = &st.logs[st.current];
        let off = l.offset();
        let mut srcs = auto_gyro_sources(l.id, &l.log, st.spectrum.opts.gyro_axis);
        // Another log's gyro over the same range of the timeline, in muted colors.
        if let Some(c) = st.spectrum.compare.and_then(|id| st.log(id)).filter(|c| c.id != l.id) {
            for s in &mut srcs {
                s.name = format!("{} · {}", s.name, l.name);
            }
            for mut s in auto_gyro_sources(c.id, &c.log, st.spectrum.opts.gyro_axis) {
                s.name = format!("{} · {}", s.name, c.name);
                s.color = muted(s.color);
                srcs.push(s);
            }
        }
        (srcs, Some((l.log.t_min + off, l.log.t_max + off)))
    } else {
        (in_plot.clone(), None)
    };
    // Auto-seed filter simulator from the active source's log (or current log) when it changes.
    let active_log_id = sources.first().map(|s| s.log).or_else(|| st.logs.get(st.current).map(|l| l.id));
    if let Some(lid) = active_log_id {
        if st.spectrum.filter_log != Some(lid) {
            if let Some((flt, pid)) =
                st.log(lid).map(|l| (FilterConfig::from_log(&l.log), RatePidConfig::from_log(&l.log)))
            {
                st.spectrum.filter = flt;
                st.spectrum.rate_pid = pid;
                st.spectrum.nef_off = [None; 3];
                st.spectrum.filter_log = Some(lid);
                if let Some(hz) = st.spectrum.script_lpf.take() {
                    st.spectrum.filter.gyro_lpf_hz = hz;
                }
                if let Some(h) = st.spectrum.script_harmonics.take() {
                    st.spectrum.filter.notches[0].harmonics = h;
                }
            }
        }
    }
    let clock = st.clock();
    let others = crate::tool_hints::other_logs(st);
    // Only low-rate IMU data (or none) for the gyro: say what to log.
    let gyro_hint = (use_auto_gyro
        && !st.logs.is_empty()
        && !sources.iter().any(|s| {
            let e = s.expr.trim_start();
            s.log == st.logs[st.current].id && (e.starts_with("ISBG") || e.starts_with("GYR"))
        }))
    .then(|| crate::tool_hints::gyro_logging(&st.logs[st.current].log));
    let ss = &mut st.spectrum;
    let live = st.shared.view_x;
    let help = &mut st.help_request;
    let sources_request = &mut st.plot_sources_request;
    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Tuning tools", help);
        let modes = [
            (ViewMode::Fft, "FFT", "Averaged amplitude spectrum (Welch)"),
            (ViewMode::Spectrogram, "Spectrogram", "Time × frequency heatmap, linked to the plot cursor"),
            (ViewMode::Campbell, "Campbell", "Average spectrum at each motor speed, with the notch centers"),
            (ViewMode::Bode, "Bode", "Filter magnitude (dB) and phase lag curves (low-pass and notches)"),
            (
                ViewMode::RatePid,
                "Rate PID",
                "Rate-PID controller gain and phase from parameters (with or without gyro filters)",
            ),
        ];
        cluster(ui, "View", |ui| {
            if crate::util::segmented_value(ui, &mut ss.opts.mode, &modes) {
                ss.fit = true;
            }
        });
        // Only what the view uses: Rate PID is drawn from parameters alone, and Bode from the
        // filters, with the notches where the data had them.
        let spectral = matches!(ss.opts.mode, ViewMode::Fft | ViewMode::Spectrogram | ViewMode::Campbell);
        if ss.opts.mode != ViewMode::RatePid {
            cluster(ui, "Data", |ui| {
                ui.add_enabled_ui(!is_live, |ui| {
                    // What is analyzed now: with nothing in the active plot, the gyro is.
                    let clicked = crate::util::segmented(
                        ui,
                        Some(usize::from(use_auto_gyro)),
                        &[
                            (
                                "Active plot",
                                "Analyze series plotted in the active plot tab (while it is empty, the gyro is \
                             analyzed)",
                            ),
                            (
                                "Auto gyro",
                                "Automatically load pre/post-filter gyro (GYR / ISBG / IMU) from the current log",
                            ),
                        ],
                    );
                    if let Some(i) = clicked {
                        ss.opts.source_mode = [SourceMode::ActivePlot, SourceMode::AutoGyro][i];
                    }
                })
                .response
                .on_disabled_hover_text(
                    "Auto gyro reads DataFlash logs, which a live link doesn't carry: plot a series \
                 (RAW_IMU.xgyro, …) and analyze the active plot",
                );
                if use_auto_gyro {
                    if spectral {
                        crate::tool_hints::compare_menu(ui, "spec-compare", &others, &mut ss.compare);
                    }
                    egui::ComboBox::from_id_salt("spec-gyro-axis")
                        .width(56.0)
                        .selected_text(ss.opts.gyro_axis.label())
                        .show_ui(ui, |ui| {
                            for ax in GyroAxis::ALL {
                                ui.selectable_value(&mut ss.opts.gyro_axis, ax, ax.label());
                            }
                        })
                        .response
                        .on_hover_text("Gyro axis analyzed");
                }
                let mut hold = ss.held.is_some();
                if ui
                    .checkbox(&mut hold, "Hold range")
                    .on_hover_text("Keep this time range while the plots are zoomed or panned elsewhere")
                    .changed()
                {
                    ss.held = if hold { live.or(fallback_range) } else { None };
                }
                crate::tool_sources::button(ui, sources_request, crate::tool_sources::Tool::Spectrum);
            });
        }
        if spectral {
            cluster(ui, "Analysis", |ui| {
                crate::tool_hints::segment_length(ui, "fft-seg", &mut ss.opts.segment, &SEGMENTS);
                if ss.opts.mode == ViewMode::Fft {
                    egui::ComboBox::from_id_salt("spectrum-alias")
                        .width(80.0)
                        .selected_text(ss.opts.alias.label())
                        .show_ui(ui, |ui| {
                            for a in [Alias::Off, Alias::Folded, Alias::Only] {
                                ui.selectable_value(&mut ss.opts.alias, a, a.label());
                            }
                        })
                        .response
                        .on_hover_text(ALIAS_TIP);
                }
                ui.checkbox(&mut ss.opts.sim, "Filter sim").on_hover_text(
                    "Simulate INS_GYRO_FILTER, INS_HNTCH_*, and per-axis NEF error notches on the spectrum",
                );
            });
        }
        cluster(ui, "Axes", |ui| {
            if matches!(ss.opts.mode, ViewMode::Bode | ViewMode::RatePid) {
                ui.checkbox(&mut ss.opts.bode_db, "dB")
                    .on_hover_text("Magnitude in decibels (20·log10); untick for linear gain");
                ui.checkbox(&mut ss.opts.bode_unwrap, "Unwrap phase")
                    .on_hover_text("Continuous phase instead of wrapping at ±180°");
                ui.checkbox(&mut ss.opts.bode_components, "Components")
                    .on_hover_text("Draw individual filter or P/I/D curves alongside the combined response");
            } else {
                ui.checkbox(&mut ss.opts.db, "dB").on_hover_text("Amplitude in decibels (20·log10)");
            }
            if !matches!(ss.opts.mode, ViewMode::Spectrogram | ViewMode::Campbell) {
                ui.checkbox(&mut ss.opts.log_freq, "Log frequency");
            }
            ui.checkbox(&mut ss.opts.rpm, "RPM")
                .on_hover_text("Frequencies in revolutions per minute (Hz × 60), to compare peaks with motor speed");
            if ui
                .button("Fit")
                .on_hover_text("Show the whole spectrum, undoing zoom and pan (or double-click it)")
                .clicked()
            {
                ss.fit = true;
                if ss.opts.mode == ViewMode::Spectrogram && ss.held.is_none() {
                    st.shared.fit_asked |= st.settings.link_tool_time;
                }
            }
            if ss.opts.mode == ViewMode::Spectrogram {
                // A held range is shown whole, wherever the plots are.
                ui.add_enabled_ui(ss.held.is_none(), |ui| {
                    crate::time_link::switch(ui, &mut st.settings.link_tool_time).on_disabled_hover_text(
                        "Turn off Hold range to link the Spectrogram's time with the log plots",
                    );
                });
            }
        });
        // No hover text: a tooltip would be in the picture. Nothing to save until a spectrum
        // is shown (or Bode / Rate PID is open, which work without a log).
        if ui
            .add_enabled(
                ss.shown.is_some() || matches!(ss.opts.mode, ViewMode::Bode | ViewMode::RatePid),
                egui::Button::new("PNG…"),
            )
            .clicked()
        {
            ss.png = crate::plot_export::save_dialog("spectrum", "PNG image", "png").map(|p| (p, 2));
        }
    });
    let range = ss.held.or(live).or(fallback_range);
    if ss.opts.mode == ViewMode::RatePid {
        show_rate_pid_view(ui, st, active_log_id);
        return;
    }
    let no_log_data = range.is_none() || sources.is_empty();
    if no_log_data {
        if ss.opts.mode == ViewMode::Bode {
            show_bode_param_mode(ui, st);
            return;
        }
        if let Some((_, _)) = range {
            let msg = if use_auto_gyro {
                "No GYR, ISBG, or IMU gyro data found in this log."
            } else {
                "Shows the series of the active plot (● in its tab) over the plots' time range."
            };
            ui.label(RichText::new(msg).weak());
            if let Some(h) = &gyro_hint {
                crate::tool_hints::hint(ui, h);
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Open a log and plot something.").weak());
                if ui.button("Open Bode (filter tool)").clicked() {
                    st.spectrum.open_filter_tool();
                }
            });
        }
        return;
    }
    let (t0, t1) = range.unwrap();
    let from = if st.spectrum.held.is_some() {
        crate::tool_hints::RangeFrom::Held
    } else if live.is_some() {
        crate::tool_hints::RangeFrom::PlotView
    } else {
        crate::tool_hints::RangeFrom::WholeLog
    };
    let filter_note = crate::tool_hints::filter_note(st);
    let pill = |ui: &mut egui::Ui, range| {
        let notes: Vec<&str> = filter_note.as_deref().into_iter().collect();
        crate::tool_hints::range_pill(ui, from, range, &clock, &notes);
    };
    // Bode draws the filters, not the gyro data.
    let gyro_hint = gyro_hint.filter(|_| st.spectrum.opts.mode != ViewMode::Bode);
    if let Some(h) = &gyro_hint {
        crate::tool_hints::advice(ui, "spectrum-gyro-logging", "No high-rate gyro data in this log: what to log", h);
    }

    let key: CacheKey = (
        sources.iter().filter_map(|s| Some((st.log(s.log)?.key(), s.expr.clone()))).collect(),
        (t0.to_bits(), t1.to_bits()),
        st.spectrum.opts.segment,
        st.shared.filter.key(),
    );
    update(ui.ctx(), st, key, &sources, (t0, t1));
    let live_data = any_live(st, &sources);
    // How the view follows: new axes (dB, log frequency) or Fit show everything; a new
    // result refits the amplitudes but keeps a frequency zoom, so a band stays in view
    // while the time range moves.
    let ss = &mut st.spectrum;
    let (db, log_freq) = (ss.opts.db, ss.opts.log_freq);
    let (fit_all, fit_y) = match (&ss.shown, &ss.shown_as) {
        (None, _) => (false, false),
        (Some(c), last) => {
            let scale_changed = last.as_ref().is_none_or(|l| (l.1, l.2) != (db, log_freq));
            let data_changed = last.as_ref().is_none_or(|l| l.0 != c.key);
            if scale_changed || data_changed {
                ss.shown_as = Some((c.key.clone(), db, log_freq));
            }
            (std::mem::take(&mut ss.fit) || scale_changed, data_changed)
        }
    };
    let ss = &st.spectrum;
    // (always so for live data, where a spinner would say nothing)
    let busy = !live_data && (ss.job.is_some() || ss.wanted.is_some());
    let Some(Computed { sources: computed, range: (t0, t1), results, .. }) = &ss.shown else {
        ui.horizontal(|ui| {
            pill(ui, (t0, t1));
            ui.spinner();
            ui.label("Computing…");
        });
        return;
    };
    let (t0, t1) = (*t0, *t1);
    let dark = ui.visuals().dark_mode;
    // Names and colors as the plot has them now: a series recolored or renamed there
    // changes here at once, without computing again.
    // Matched by position first: the same expression plotted twice is two series.
    let same = |l: &Source, c: &Source| l.log == c.log && l.expr == c.expr;
    let sources: Vec<Source> = computed
        .iter()
        .enumerate()
        .map(|(k, c)| {
            in_plot.get(k).filter(|l| same(l, c)).or_else(|| in_plot.iter().find(|l| same(l, c))).unwrap_or(c).clone()
        })
        .collect();
    // An exported image starts here: the range and sample rates, then the spectrum.
    let image_top = ui.cursor().top();

    // Which range and how it was sampled, per series.
    ui.horizontal_wrapped(|ui| {
        pill(ui, (t0, t1));
        if busy {
            ui.spinner();
        }
        // (Bode draws no spectrum)
        let listed = if ss.opts.mode == ViewMode::Bode { 0 } else { sources.len() };
        for (s, r) in sources.iter().zip(results.iter()).take(listed) {
            let text = match r {
                Ok(sp) => format!(
                    "{}: {} Hz rate, {} samples{}, {} segment{}",
                    s.name,
                    logcore::fmt_sig(sp.rate, 4),
                    sp.samples,
                    if sp.runs > 1 { format!(" in {} bursts", sp.runs) } else { String::new() },
                    sp.segments,
                    if sp.segments == 1 { "" } else { "s" }
                ),
                Err(e) => format!("{}: {e}", s.name),
            };
            let c = if r.is_ok() { series_color(s.color, dark) } else { ui.visuals().error_fg_color };
            ui.label(RichText::new(text).small().color(c));
            // Batch samples (ISBG) come in bursts by design: like the WebTools, usable data
            // is shown for continuously logged series only.
            let batch = s.expr.trim_start().starts_with("ISB");
            if let Some(u) = r.as_ref().ok().and_then(|sp| sp.usable).filter(|_| !batch) {
                let low = u < USABLE_WARN;
                let c = if low { ui.visuals().warn_fg_color } else { ui.visuals().weak_text_color() };
                ui.label(RichText::new(format!("· {:.0}% usable", u * 100.0)).small().color(c)).on_hover_text(
                    "How much of the time range the analysis covers. Time is lost to gaps in the data, and at \
                     the end of each stretch (such as an IMU batch burst) too short for another whole segment. \
                     A shorter segment length loses less, at the cost of coarser frequency steps. Under 90%, \
                     the spectrum may miss what happened in the lost time.",
                );
            }
        }
    });

    // Filter simulation: the vehicle's gyro filters at the rate they run on the vehicle,
    // with the dynamic notches where the log says they were over this range.
    let single_axis = if use_auto_gyro {
        match st.spectrum.opts.gyro_axis {
            GyroAxis::Roll => Some(RatePidAxis::Roll),
            GyroAxis::Pitch => Some(RatePidAxis::Pitch),
            GyroAxis::Yaw => Some(RatePidAxis::Yaw),
            GyroAxis::All => None,
        }
    } else {
        None
    };
    // Bode is the filters' own response, so it always has them.
    let sim_on = st.spectrum.opts.sim || st.spectrum.opts.mode == ViewMode::Bode;
    // The Campbell view marks the notches with the simulator off too.
    let wants_ctx = sim_on || st.spectrum.opts.mode == ViewMode::Campbell;
    let sim_ctx = if wants_ctx { sim_context(st, active_log_id, &sources, (t0, t1)) } else { None };
    if let Some(cx) = sim_ctx.as_ref().filter(|_| sim_on) {
        ensure_sim(ui.ctx(), st, cx);
    }
    // Simulated spectra for older spectra than those shown are not drawn.
    let spec_gen_now = st.spectrum.spec_gen;
    let results = &st.spectrum.shown.as_ref().unwrap().results;
    if let Some(cx) = sim_ctx.as_ref().filter(|_| sim_on) {
        let log_for_reset = active_log_id.and_then(|id| st.log(id)).map(|l| l.log.clone());
        let first_pre = results
            .iter()
            .zip(&cx.post)
            .enumerate()
            .find_map(|(k, (r, post))| r.as_ref().ok().filter(|_| !post).map(|sp| (k, sp)));
        let rms_readout = first_pre.and_then(|(k, sp)| {
            let sim = st.spectrum.sim.as_ref().filter(|c| c.spec_gen == spec_gen_now)?.amps.get(k)?.as_ref()?;
            let (rb, ra) = (sp.noise_rms(&sp.amp), sp.noise_rms(sim));
            (rb > 1e-12).then(|| (rb, ra, 20.0 * (ra.max(1e-12) / rb).log10()))
        });
        let bode_axis = single_axis.unwrap_or(st.spectrum.opts.pid_axis);
        let lag_biquads = bode_biquads(cx, st.shared.cursor_t);
        let orig_lag_biquads = orig_biquads(cx, st.shared.cursor_t);
        let nef_bq: Vec<Biquad> = cx.nefs[bode_axis.index()].and_then(|n| n.biquad(cx.rate_hz)).into_iter().collect();
        let orig_nef_bq: Vec<Biquad> =
            cx.orig_nefs[bode_axis.index()].and_then(|n| n.biquad(cx.rate_hz)).into_iter().collect();
        let any_edited = cx.orig.is_some() || cx.nef_edited;
        let ss = &mut st.spectrum;
        egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Gyro filters").strong()).on_hover_text(
                    "The vehicle's gyro filters as set by its parameters. Change them here to see the \
                     effect on the spectrum, then export a .param file to load on the vehicle.",
                );
                ui.label(RichText::new(format!("run at {} Hz ({})", logcore::fmt_sig(cx.fs, 4), cx.fs_from)).small().weak());
                ui.separator();
                ui.label("Low-pass").on_hover_text("INS_GYRO_FILTER: 2nd-order low-pass cutoff (0 = off)");
                ui.add(egui::DragValue::new(&mut ss.filter.gyro_lpf_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"))
                    .on_hover_text("INS_GYRO_FILTER");
                ui.separator();
                if any_edited {
                    crate::util::badge(ui, "edited").on_hover_text(
                        "These filters differ from the log's parameters. The Bode plot and phase lag \
                         also show the log's filters for comparison.",
                    );
                }
                if let Some(log) = &log_for_reset {
                    if ui
                        .add_enabled(any_edited, egui::Button::new("Reset to log"))
                        .on_hover_text("Back to this log's INS_* and NEF parameters")
                        .clicked()
                    {
                        ss.filter = FilterConfig::from_log(log);
                        let orig_pid = RatePidConfig::from_log(log);
                        for (a, o) in ss.rate_pid.axes.iter_mut().zip(&orig_pid.axes) {
                            a.nef = o.nef;
                        }
                        ss.nef_off = [None; 3];
                    }
                    if ui
                        .button("Load .param…")
                        .on_hover_text(
                            "Try a parameter file's gyro filters on this log: INS_GYRO_FILTER, INS_HNTCH_* / \
                             INS_HNTC2_* / …, and *_NEF / FILTn_NOTCH_*. Anything it leaves out stays as logged.",
                        )
                        .clicked()
                    {
                        if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
                            .add_filter("Parameters", &["param", "parm", "params", "txt"])
                            .pick_file()
                            .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p)) {
                            match std::fs::read_to_string(&p) {
                                Err(e) => st.notices.push((format!("Could not read {}: {e}", p.display()), true)),
                                Ok(text) => {
                                    let file = crate::params::parse_param_file(&text);
                                    let (total_used, _) =
                                        load_params_from_file(ss, &file, Some(log), Some(cx.fs), false);
                                    if total_used == 0 {
                                        st.notices.push((
                                            format!("{} sets no gyro filter or NEF parameters", p.display()),
                                            true,
                                        ));
                                    } else {
                                        st.notices.push((
                                            format!("Loaded {total_used} filter parameter(s) from {}", p.display()),
                                            false,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                if ui
                    .button("Export .param…")
                    .on_hover_text("Save INS_GYRO_FILTER, every harmonic notch parameter, and active/edited NEF parameters")
                    .clicked()
                {
                    if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
                        .add_filter("Parameters", &["param"])
                        .set_file_name("gyro_filters.param")
                        .save_file()
                        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
                    {
                        let mut text = ss.filter.to_param_text();
                        if ss.rate_pid.axes.iter().any(|a| a.nef.is_some()) || cx.nef_edited {
                            text.push_str(&ss.rate_pid.nef_param_text());
                        }
                        match crate::util::write_atomic(&p, text.as_bytes()) {
                            Err(e) => st.notices.push((format!("Could not write {}: {e}", p.display()), true)),
                            Ok(()) => st.notices.push((format!("Saved {}", p.display()), false)),
                        }
                    }
                }
                ui.separator();
                let lag = |bq: &[Biquad], nef: &[Biquad], f: f64| {
                    let h = cascade_stages_response(&[(bq, cx.fs), (nef, cx.rate_hz)], f);
                    -h.1.atan2(h.0).to_degrees()
                };
                let nef_tag = if !nef_bq.is_empty() {
                    format!(" (+ {} NEF)", bode_axis.label())
                } else {
                    String::new()
                };
                let mut text = format!(
                    "Phase lag{nef_tag}: {:.1}° at 10 Hz, {:.1}° at 20 Hz",
                    lag(&lag_biquads, &nef_bq, 10.0),
                    lag(&lag_biquads, &nef_bq, 20.0)
                );
                if cx.orig.is_some() || cx.nef_edited {
                    let ob = orig_lag_biquads.as_deref().unwrap_or(&lag_biquads);
                    text += &format!(
                        " (as logged: {:.1}°, {:.1}°)",
                        lag(ob, &orig_nef_bq, 10.0),
                        lag(ob, &orig_nef_bq, 20.0)
                    );
                }
                ui.label(RichText::new(text).small()).on_hover_text(
                    "Delay the filters add at typical control frequencies (dynamic notches at the plot \
                     cursor, else at their FREQ). More lag leaves less stability margin for the rate \
                     controllers.",
                );
                if let Some((rb, ra, d)) = rms_readout {
                    ui.label(RichText::new(format!("· Noise RMS {rb:.3} → {ra:.3} ({d:+.1} dB)")).small()).on_hover_text(
                        "RMS of the first pre-filter series' spectrum (DC excluded), before and after the simulated filters",
                    );
                }
            });
            notch_rows(ui, &mut ss.filter.notches, |i| &cx.tracks.notches[i]);
            if let Some(ax) = single_axis {
                ui.horizontal_wrapped(|ui| {
                    nef_axis_row(
                        ui,
                        ax,
                        &mut ss.rate_pid,
                        &mut ss.nef_off,
                        cx.orig_nefs[ax.index()],
                        &format!("NEF ({})", ax.label()),
                    );
                    ui.label(
                        RichText::new(format!("runs at {} Hz", logcore::fmt_sig(cx.rate_hz, 4))).small().weak(),
                    );
                });
            } else {
                let active: Vec<String> = RatePidAxis::ALL
                    .iter()
                    .filter_map(|&ax| {
                        ss.rate_pid.axis(ax).nef.map(|n| format!("{} {} Hz", ax.label(), logcore::fmt_sig(n.freq_hz, 3)))
                    })
                    .collect();
                let summary = if active.is_empty() { "off".into() } else { active.join(", ") };
                let header = format!("Error notches (NEF, {} Hz): {summary}", logcore::fmt_sig(cx.rate_hz, 4));
                egui::CollapsingHeader::new(RichText::new(header).small())
                    .id_salt("spectrum-nef-all-axes")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(RichText::new("GyrX→Roll, GyrY→Pitch, GyrZ→Yaw").small().weak());
                        for ax in RatePidAxis::ALL {
                            ui.horizontal_wrapped(|ui| {
                                nef_axis_row(
                                    ui,
                                    ax,
                                    &mut ss.rate_pid,
                                    &mut ss.nef_off,
                                    cx.orig_nefs[ax.index()],
                                    &format!("{} NEF", ax.label()),
                                );
                            });
                        }
                        if !use_auto_gyro
                            && ss.rate_pid.axes.iter().any(|a| a.nef.is_some())
                            && cx.axes.iter().zip(&cx.post).any(|(a, p)| !*p && a.is_none())
                        {
                            ui.label(
                                RichText::new("NEF applies only to Roll/Pitch/Yaw gyro series (GYR/ISBG/IMU .GyrX/Y/Z).")
                                    .small()
                                    .weak(),
                            );
                        }
                    });
            }
            let draggable_hint = ss.opts.mode == ViewMode::Fft
                && ss
                    .filter
                    .notches
                    .iter()
                    .any(|n| n.enabled && (!n.is_dynamic() || n.mode == NotchMode::Throttle));
            if draggable_hint {
                crate::util::hint(ui, "notch-drag", "Drag a notch's handle (N1, N2, …) on the FFT to tune FREQ.");
            }
            if ss.opts.mode == ViewMode::Bode {
                // Nothing to say about the data: only the filters are drawn.
            } else if !cx.post.is_empty() && cx.post.iter().all(|&p| p) {
                // Nothing to simulate: say so plainly, and which option logs the gyro before
                // its filters (unless the line above on what to log already does).
                let what = "Nothing to simulate: this data was logged after the vehicle's filters";
                if gyro_hint.is_some() {
                    crate::tool_hints::hint(ui, what);
                } else {
                    let how = all_post_note(&sources, &cx.pre_tables);
                    crate::tool_hints::advice(ui, "spectrum-all-post", what, &how);
                }
            } else if cx.post.iter().any(|&p| p) {
                ui.label(
                    RichText::new(
                        "Series logged after the vehicle's filters are shown as logged: the simulation applies \
                         only to pre-filter data.",
                    )
                    .small()
                    .weak(),
                );
            }
        });
    }
    let sim = st.spectrum.sim.as_ref().filter(|c| sim_ctx.is_some() && c.spec_gen == spec_gen_now);

    let to_y = move |a: f64| if db { 20.0 * a.max(1e-12).log10() } else { a };
    let to_x = move |f: f64| if log_freq { f.log10() } else { f };
    // The plot's x stays in Hz; RPM only relabels it.
    let (unit, per_hz) = if st.spectrum.opts.rpm { ("RPM", 60.0) } else { ("Hz", 1.0) };
    let from_x = move |x: f64| per_hz * if log_freq { 10f64.powf(x) } else { x };
    let mode = st.spectrum.opts.mode;
    let results = &st.spectrum.shown.as_ref().unwrap().results;
    // A block to leave early: a requested PNG below must still be saved.
    'views: {
        match mode {
            ViewMode::Fft => {
                let loop_hz = active_log_id.and_then(|id| st.log(id)).map(|l| crate::filter_sim::loop_rate_hz(&l.log));
                let loop_nyq = loop_hz.map(|r| 0.5 * r);
                let alias = st.spectrum.opts.alias;
                // A series folds only if it holds content above the loop's Nyquist frequency.
                let fold_at =
                    |sp: &Spectrum| loop_nyq.filter(|&n| alias != Alias::Off && 0.5 * sp.rate > n * (1.0 + 1e-9));
                if alias != Alias::Off && results.iter().flatten().all(|sp| fold_at(sp).is_none()) {
                    ui.label(
                        RichText::new(match loop_hz {
                            Some(r) => format!(
                                "Nothing to fold: these series are sampled at or below the {} Hz loop rate.",
                                logcore::fmt_sig(r, 4)
                            ),
                            None => "No loop rate for this log.".into(),
                        })
                        .small()
                        .weak(),
                    );
                }
                let grab = st.spectrum.notch_drag.is_some() || st.spectrum.notch_hover.is_some();
                let plot = Plot::new("spectrum")
                    .allow_drag(!grab)
                    .x_axis_label(if log_freq { format!("{unit} (log)") } else { unit.to_string() })
                    .y_axis_label(if db { "dB" } else { "amplitude" })
                    .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
                    .label_formatter(hover_values(
                        "",
                        move |x| format!("{} {unit}", logcore::fmt_sig(from_x(x), 4)),
                        level_text(db),
                    ));
                let resp = plot.show_wheel_zoomable(ui, |pu| {
                    if fit_all {
                        pu.set_auto_bounds(egui::Vec2b::TRUE);
                    } else if fit_y {
                        let x = pu.auto_bounds().x;
                        pu.set_auto_bounds(egui::Vec2b::new(x, true));
                    }
                    // Notch lines that a drag can move: (notch, center).
                    let mut handles: Vec<(usize, f64)> = Vec::new();
                    if let Some(cx) = &sim_ctx {
                        // Where the notches sat: at FREQ, or the median of where they tracked.
                        for (i, (hn, cfg)) in cx.bank.notches.iter().zip(&cx.filter.notches).enumerate() {
                            let Some(hn) = hn else { continue };
                            let label = format!("Notch {}", i + 1);
                            let (centers, how) = match &cx.tracks.medians[i] {
                                Some(m) => (m.clone(), "median"),
                                None => (vec![cfg.freq_hz], "fixed"),
                            };
                            // FREQ sets where a fixed notch sits and scales a throttle-tracked
                            // one; the other sources set the center themselves.
                            let draggable = !cfg.is_dynamic() || cfg.mode == NotchMode::Throttle;
                            let r = hn.width_ratio();
                            let active = hn.active(&centers);
                            let fundamental = active.iter().map(|n| n.harmonic).min();
                            let dragged = st.spectrum.notch_drag.is_some_and(|d| d.0 == i);
                            let hovered = st.spectrum.notch_hover == Some(i);
                            let alpha = if dragged {
                                230
                            } else if hovered {
                                195
                            } else {
                                110
                            };
                            let line_w = if dragged || hovered { 1.8 } else { 1.0 };
                            for n in &active {
                                // The notch's width (BW edges): the fundamental's, and every
                                // harmonic's while the notch is dragged.
                                if dragged || Some(n.harmonic) == fundamental {
                                    for (edge, f) in [("lower", n.center_hz / r), ("upper", n.center_hz * r)] {
                                        pu.add(
                                            VLine::new(
                                                format!(
                                                    "{label} {}× width, {edge} edge {} Hz",
                                                    n.harmonic,
                                                    logcore::fmt_sig(f, 3)
                                                ),
                                                to_x(f),
                                            )
                                            .color(Color32::from_rgba_unmultiplied(245, 169, 127, 45))
                                            .style(LineStyle::dotted_loose())
                                            .width(1.0),
                                        );
                                    }
                                }
                                pu.add(
                                    VLine::new(
                                        format!(
                                            "{label} ({how}) {}× {} Hz",
                                            n.harmonic,
                                            logcore::fmt_sig(n.center_hz, 3)
                                        ),
                                        to_x(n.center_hz),
                                    )
                                    .color(Color32::from_rgba_unmultiplied(245, 169, 127, alpha))
                                    .style(if dragged { LineStyle::Solid } else { LineStyle::dashed_dense() })
                                    .width(line_w),
                                );
                                if draggable && Some(n.harmonic) == fundamental {
                                    handles.push((i, n.center_hz));
                                }
                            }
                        }
                        let [nr, ng, nb] = BODE_NEF;
                        for ax in RatePidAxis::ALL {
                            let targeted = cx.axes.iter().zip(&cx.post).any(|(a, p)| !*p && *a == Some(ax));
                            if let Some(n) = cx.nefs[ax.index()].filter(|n| targeted && n.freq_hz < 0.5 * cx.rate_hz) {
                                pu.add(
                                    VLine::new(
                                        format!("{} NEF {} Hz", ax.label(), logcore::fmt_sig(n.freq_hz, 3)),
                                        to_x(n.freq_hz),
                                    )
                                    .color(Color32::from_rgba_unmultiplied(nr, ng, nb, 160))
                                    .style(LineStyle::dashed_dense())
                                    .width(1.2),
                                );
                            }
                        }
                    }
                    if let Some(n) = loop_nyq.filter(|&n| results.iter().flatten().any(|sp| 0.5 * sp.rate > n)) {
                        pu.add(
                            VLine::new(
                                format!("Loop Nyquist {} Hz (SCHED_LOOP_RATE / 2)", logcore::fmt_sig(n, 4)),
                                to_x(n),
                            )
                            .color(Color32::from_rgba_unmultiplied(200, 200, 200, 120))
                            .style(LineStyle::dotted_dense())
                            .width(1.0),
                        );
                    }
                    for (k, (s, r)) in sources.iter().zip(results.iter()).enumerate() {
                        let Ok(sp) = r else { continue };
                        let col = series_color(s.color, dark);
                        let post = sim_ctx.as_ref().is_some_and(|cx| cx.post.get(k).copied().unwrap_or(false));
                        let mut name = if post { format!("{} (logged after filters)", s.name) } else { s.name.clone() };
                        let nyq = fold_at(sp);
                        if nyq.is_some() {
                            name += if alias == Alias::Only { ", aliased only" } else { ", as the loop sees it" };
                        }
                        let shown = |amp: &[f64]| match nyq {
                            Some(n) => fold_spectrum(&sp.freq, amp, n, alias == Alias::Only),
                            None => (sp.freq.clone(), amp.to_vec()),
                        };
                        // The DC bin is skipped: the mean is removed, and log axes can't show 0 Hz.
                        let (fr, am) = shown(&sp.amp);
                        let pts: Vec<[f64; 2]> =
                            fr.iter().zip(&am).skip(1).map(|(&f, &a)| [to_x(f), to_y(a)]).collect();
                        pu.add(Line::new(name, PlotPoints::from(pts)).color(col).width(1.5));
                        if let Some(sim_c) = sim {
                            let sim_src = if nyq.is_some() {
                                sim_c.gyro_amps.get(k).and_then(|a| a.as_ref())
                            } else {
                                sim_c.amps.get(k).and_then(|a| a.as_ref())
                            };
                            if let Some(sim_a) = sim_src {
                                let (fr, mut am) = shown(sim_a);
                                if let (Some(_), Some(cx)) = (nyq, &sim_ctx) {
                                    let nef = cx.axes.get(k).copied().flatten().and_then(|ax| cx.nefs[ax.index()]);
                                    apply_nef_to_folded(&fr, &mut am, nef, cx.rate_hz);
                                }
                                let sim_pts: Vec<[f64; 2]> =
                                    fr.iter().zip(&am).skip(1).map(|(&f, &a)| [to_x(f), to_y(a)]).collect();
                                pu.add(
                                    Line::new(format!("{} after simulated filters", s.name), PlotPoints::from(sim_pts))
                                        .color(col.gamma_multiply(0.85))
                                        .style(LineStyle::dashed_dense())
                                        .width(1.5),
                                );
                            }
                        }
                    }
                    handles
                });
                notch_drag(st, &resp, log_freq);
            }
            ViewMode::Spectrogram => {
                let mut idx = st.spectrum.spec_series.min(sources.len().saturating_sub(1));
                ui.horizontal_wrapped(|ui| {
                    if sources.len() > 1 {
                        egui::ComboBox::from_id_salt("spec-series")
                            .selected_text(sources.get(idx).map(|s| s.name.as_str()).unwrap_or(""))
                            .show_ui(ui, |ui| {
                                for (k, s) in sources.iter().enumerate() {
                                    ui.selectable_value(&mut idx, k, &s.name);
                                }
                            });
                    }
                    if sim_ctx.is_some() {
                        display_picker(ui, &mut st.spectrum.opts.spec_display, "time");
                    }
                    if sim_ctx.as_ref().is_some_and(|cx| cx.tracks.logged.iter().any(|l| l.is_some())) {
                        ui.separator();
                        ui.checkbox(&mut st.spectrum.opts.logged_notches, "Vehicle's notches").on_hover_text(
                            "Dotted: the notch targets the vehicle logged (FTN / FTNS) at the log's harmonics. \
                         Solid: where the simulation tracks them. Where the two part, the simulation is not \
                         following the vehicle (check the notch MODE, REF and source).",
                        );
                    }
                });
                st.spectrum.spec_series = idx;
                let show_logged = st.spectrum.opts.logged_notches;
                let post = sim_ctx.as_ref().is_some_and(|cx| cx.post.get(idx).copied().unwrap_or(false));
                let gains = st
                    .spectrum
                    .sim
                    .as_ref()
                    .filter(|c| sim_ctx.is_some() && c.spec_gen == spec_gen_now)
                    .and_then(|c| c.gains.get(idx))
                    .and_then(|g| g.as_ref());
                let spec_display = match st.spectrum.opts.spec_display {
                    _ if gains.is_none() => SpecDisplay::Raw,
                    SpecDisplay::Filtered if post => SpecDisplay::Raw,
                    d => d,
                };
                let sim_hash =
                    if spec_display == SpecDisplay::Raw { 0 } else { st.spectrum.sim.as_ref().map_or(0, |c| c.key) };
                let spec_gen = st.spectrum.spec_gen;
                let Some(Ok(sp)) = st.spectrum.shown.as_ref().and_then(|c| c.results.get(idx)) else {
                    ui.label(RichText::new("No spectrum data for this series.").weak());
                    break 'views;
                };
                let tex_key = (spec_gen, idx, db, spec_display, sim_hash);
                // The grid is built only when the picture must be redrawn.
                if st.spectrum.spec_tex.as_ref().is_none_or(|t| t.key != tex_key) {
                    st.spectrum.spec_tex = None;
                    let Some(grid) = spectrogram_grid(sp, spec_display, gains.map(|g| g.as_slice())) else {
                        ui.label(
                            RichText::new(
                                "Too few segments for a spectrogram (zoom out or pick a shorter segment length).",
                            )
                            .weak(),
                        );
                        break 'views;
                    };
                    let raw = (spec_display != SpecDisplay::Raw)
                        .then(|| spectrogram_grid(sp, SpecDisplay::Raw, None))
                        .flatten();
                    let img = spectrogram_image(&grid, raw.as_ref().unwrap_or(&grid), db, spec_display);
                    let tex = ui.ctx().load_texture("spectrogram-tex", img, egui::TextureOptions::LINEAR);
                    st.spectrum.spec_tex =
                        Some(SpecTexture { key: tex_key, bounds: (grid.t0, grid.t1, grid.f_top), tex });
                }
                let Some(spec_tex) = st.spectrum.spec_tex.as_ref() else { return };
                let tex_id = spec_tex.tex.id();
                let (sg_t0, sg_t1, sg_ftop) = spec_tex.bounds;
                let cursor_t = st.shared.cursor_t;
                let hover_t = st.shared.hover_t;
                let mut new_hover = None;
                let link = match st.spectrum.held {
                    Some(_) => TimeLink::held(),
                    None => TimeLink::new(&st.shared, &st.settings, 0.0),
                };
                let plot = Plot::new("spectrogram")
                    .x_axis_label("time")
                    .y_axis_label(unit)
                    .x_axis_formatter(|m, _| crate::util::fmt_time(m.value))
                    .y_axis_formatter(move |m, _| logcore::fmt_sig(m.value * per_hz, 3))
                    .label_formatter(move |pos| match pos {
                        egui_plot::HoverPosition::Elsewhere { position }
                        | egui_plot::HoverPosition::NearDataPoint { position, .. } => {
                            let t = crate::util::fmt_time(position.x);
                            let f = logcore::fmt_sig(position.y * per_hz, 4);
                            Some(format!("{t}  {f} {unit}"))
                        }
                    });
                let resp = link.show(&mut st.shared, ui, plot, |pu| {
                    if fit_all {
                        pu.set_auto_bounds(egui::Vec2b::TRUE);
                    }
                    let center = PlotPoint::new(0.5 * (sg_t0 + sg_t1), 0.5 * sg_ftop);
                    let size = egui::vec2((sg_t1 - sg_t0).max(1e-3) as f32, sg_ftop.max(1e-3) as f32);
                    pu.add(PlotImage::new("spectrogram", tex_id, center, size));
                    if let Some(cx) = &sim_ctx {
                        let nyq = 0.5 * cx.fs;
                        for (i, (cfg, hn)) in cx.filter.notches.iter().zip(&cx.bank.notches).enumerate() {
                            let (track, label) = (&cx.tracks.notches[i], format!("N{}", i + 1));
                            let [r, g, b] = NOTCH_LINES[i];
                            let col = Color32::from_rgba_unmultiplied(r, g, b, 190);
                            let Some(hn) = hn else { continue };
                            match track {
                                Ok(Some(tr)) => {
                                    for bit in 0..crate::filter_sim::MAX_HARMONICS {
                                        if cfg.harmonics & (1 << bit) == 0 {
                                            continue;
                                        }
                                        let h = (bit + 1) as f64;
                                        for (si, src) in tr.sources.iter().enumerate() {
                                            // NaN (no tracking data) and points above Nyquist
                                            // become breaks, not bridged lines.
                                            let pts: Vec<[f64; 2]> = tr
                                                .t
                                                .iter()
                                                .zip(src)
                                                .map(|(&t, &f)| [t + cx.off, f * h])
                                                .filter(|p| p[0] >= sg_t0 && p[0] <= sg_t1)
                                                .map(|p| if p[1].is_finite() && p[1] < nyq { p } else { [f64::NAN; 2] })
                                                .collect();
                                            let name = if tr.sources.len() > 1 {
                                                format!("{label} {h:.0}× source {}", si + 1)
                                            } else {
                                                format!("{label} {h:.0}× ({})", tr.label)
                                            };
                                            for run in crate::util::gap_runs(&pts).filter(|r| r.len() >= 2) {
                                                pu.add(
                                                    Line::new(name.clone(), PlotPoints::from(run.to_vec()))
                                                        .color(col)
                                                        .width(1.25),
                                                );
                                            }
                                        }
                                    }
                                }
                                _ => {
                                    for n in hn.active(&[cfg.freq_hz]) {
                                        pu.add(
                                            HLine::new(
                                                format!("{label} {} Hz", logcore::fmt_sig(n.center_hz, 3)),
                                                n.center_hz,
                                            )
                                            .color(col)
                                            .style(LineStyle::dashed_dense())
                                            .width(1.0),
                                        );
                                    }
                                }
                            }
                        }
                        if let Some(ax) = cx.axes.get(idx).copied().flatten() {
                            if let Some(n) = cx.nefs[ax.index()].filter(|n| n.freq_hz < 0.5 * cx.rate_hz) {
                                let [nr, ng, nb] = BODE_NEF;
                                pu.add(
                                    HLine::new(
                                        format!("{} NEF {} Hz", ax.label(), logcore::fmt_sig(n.freq_hz, 3)),
                                        n.freq_hz,
                                    )
                                    .color(Color32::from_rgba_unmultiplied(nr, ng, nb, 190))
                                    .style(LineStyle::dashed_dense())
                                    .width(1.25),
                                );
                            }
                        }
                    }
                    if let Some(cx) = sim_ctx.as_ref().filter(|_| show_logged) {
                        let nyq = 0.5 * cx.fs;
                        // Translucent: where the vehicle and the simulation agree, the simulated
                        // line shows through.
                        for (i, &harmonics) in cx.log_harmonics.iter().enumerate() {
                            let Some(tr) = &cx.tracks.logged[i] else { continue };
                            let [r, g, b] = LOGGED_NOTCH_LINES[i];
                            let col = Color32::from_rgba_unmultiplied(r, g, b, 150);
                            for bit in 0..crate::filter_sim::MAX_HARMONICS {
                                if harmonics & (1 << bit) == 0 {
                                    continue;
                                }
                                let h = (bit + 1) as f64;
                                let name = format!("Vehicle N{} {h:.0}× ({})", i + 1, tr.label);
                                for src in &tr.sources {
                                    let pts: Vec<[f64; 2]> =
                                        tr.t.iter()
                                            .zip(src)
                                            .map(|(&t, &f)| [t + cx.off, f * h])
                                            .filter(|p| p[0] >= sg_t0 && p[0] <= sg_t1)
                                            .map(|p| if p[1].is_finite() && p[1] < nyq { p } else { [f64::NAN; 2] })
                                            .collect();
                                    for run in crate::util::gap_runs(&pts).filter(|r| r.len() >= 2) {
                                        pu.add(
                                            Line::new(name.clone(), PlotPoints::from(run.to_vec()))
                                                .color(col)
                                                .style(LineStyle::dotted_dense())
                                                .width(1.25),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if let Some(t) = cursor_t {
                        pu.add(
                            VLine::new("cursor", t)
                                .color(Color32::from_rgba_unmultiplied(255, 220, 120, 200))
                                .width(1.5),
                        );
                    }
                    if let Some(t) = hover_t {
                        pu.add(
                            VLine::new("hover", t)
                                .color(Color32::from_rgba_unmultiplied(255, 255, 255, 120))
                                .width(1.0),
                        );
                    }
                    if let Some(hp) = pu.pointer_coordinate() {
                        if hp.x >= sg_t0 && hp.x <= sg_t1 {
                            new_hover = Some(hp.x);
                        }
                    }
                });
                if resp.response.hovered() {
                    st.shared.set_hover(new_hover);
                }
                if resp.response.clicked() {
                    if let Some(t) = new_hover {
                        link.click(&mut st.shared, t);
                    }
                }
            }
            ViewMode::Campbell => {
                let view = campbell::View {
                    sources: &sources,
                    cx: sim_ctx.as_ref(),
                    cx_log: active_log_id,
                    unit,
                    per_hz,
                    fit: fit_all,
                };
                campbell::show(ui, st, &view);
            }
            ViewMode::Bode => {
                let Some(cx) = &sim_ctx else {
                    ui.label(RichText::new("No log to read the filters from.").weak());
                    break 'views;
                };
                if single_axis.is_none() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("NEF axis").small().strong())
                            .on_hover_text("Which axis's NEF error notch to include on the Bode plot");
                        crate::util::segmented_value(
                            ui,
                            &mut st.spectrum.opts.pid_axis,
                            &[
                                (RatePidAxis::Roll, "Roll", "Include Roll NEF"),
                                (RatePidAxis::Pitch, "Pitch", "Include Pitch NEF"),
                                (RatePidAxis::Yaw, "Yaw", "Include Yaw NEF"),
                            ],
                        );
                    });
                }
                let bode_axis = single_axis.unwrap_or(st.spectrum.opts.pid_axis);
                let cursor_t = st.shared.cursor_t;
                let at_cursor = cx.filter.notches.iter().any(NotchConfig::is_dynamic)
                    && cursor_t.is_some_and(|t| t >= t0 && t <= t1);
                let note = if at_cursor {
                    "Dynamic notches drawn where they were at the plot cursor (after the firmware's 5%-per-update slew limit)."
                } else {
                    "Notches drawn at their FREQ (place the plot cursor in this range to see dynamic notches there)."
                };
                let biquads = bode_biquads(cx, cursor_t);
                let nef_bq: Vec<Biquad> =
                    cx.nefs[bode_axis.index()].and_then(|n| n.biquad(cx.rate_hz)).into_iter().collect();
                let stages: &[(&[Biquad], f64)] = &[(&biquads, cx.fs), (&nef_bq, cx.rate_hz)];
                let any_edited = cx.orig.is_some() || cx.nef_edited;
                let orig_gyro = any_edited.then(|| orig_biquads(cx, cursor_t).unwrap_or_else(|| biquads.clone()));
                let orig_nef: Vec<Biquad> =
                    cx.orig_nefs[bode_axis.index()].and_then(|n| n.biquad(cx.rate_hz)).into_iter().collect();
                let orig_stages_buf = orig_gyro.as_deref().map(|g| [(g, cx.fs), (orig_nef.as_slice(), cx.rate_hz)]);
                let opts = &st.spectrum.opts;
                let bode_opts = BodePlotOpts {
                    rate: cx.fs,
                    db: opts.bode_db,
                    unwrap: opts.bode_unwrap,
                    components: opts.bode_components,
                    log_freq: opts.log_freq,
                    rpm: opts.rpm,
                    fit_all: fit_all
                        || st.spectrum.bode_scale_key != Some((opts.bode_db, opts.bode_unwrap, opts.log_freq)),
                    dark,
                    orig_label: "As logged",
                    note,
                };
                st.spectrum.bode_scale_key = Some((opts.bode_db, opts.bode_unwrap, opts.log_freq));
                let mut parts = bode_parts(&cx.bank, cx.fs, &bode_notches(cx, cursor_t));
                if !nef_bq.is_empty() {
                    let [r, g, b] = BODE_NEF;
                    parts.push((
                        format!("{} NEF", bode_axis.label()),
                        nef_bq.clone(),
                        cx.rate_hz,
                        Color32::from_rgb(r, g, b),
                    ));
                }
                show_bode_plots(ui, stages, orig_stages_buf.as_ref().map(|s| s.as_slice()), &parts, &bode_opts);
            }
            ViewMode::RatePid => unreachable!("handled above"),
        }
    }
    capture_png(ui, st, image_top);
}

/// Which picture a heatmap shows, while the filters are simulated.
fn display_picker(ui: &mut egui::Ui, d: &mut SpecDisplay, over: &str) {
    let cut = format!("How much the simulated filters cut each frequency over {over} (0 to −40 dB)");
    crate::util::segmented_value(
        ui,
        d,
        &[
            (SpecDisplay::Raw, "As logged", ""),
            (SpecDisplay::Filtered, "After simulated filters", ""),
            (SpecDisplay::Attenuation, "Filter attenuation", &cut),
        ],
    );
}

/// A gain or amplitude as text, in dB or plain.
fn level_text(db: bool) -> impl Fn(f64) -> String {
    move |y| if db { format!("{y:.1} dB") } else { logcore::fmt_sig(y, 4) }
}

struct BodePlotOpts<'a> {
    rate: f64,
    db: bool,
    unwrap: bool,
    components: bool,
    log_freq: bool,
    rpm: bool,
    fit_all: bool,
    dark: bool,
    orig_label: &'a str,
    note: &'a str,
}

fn bode_parts(bank: &FilterBank, rate: f64, active: &[Vec<ActiveNotch>]) -> Vec<(String, Vec<Biquad>, f64, Color32)> {
    let low_pass = Color32::from_rgb(BODE_LOW_PASS[0], BODE_LOW_PASS[1], BODE_LOW_PASS[2]);
    let mut parts: Vec<(String, Vec<Biquad>, f64, Color32)> =
        vec![("Low-pass".into(), bank.lpf.into_iter().collect(), rate, low_pass)];
    for (i, (n, on)) in bank.notches.iter().zip(active).enumerate() {
        let bq = n.as_ref().map(|n| n.biquads_of(on)).unwrap_or_default();
        let [r, g, b] = BODE_NOTCHES[i];
        parts.push((format!("Notch {}", i + 1), bq, rate, Color32::from_rgb(r, g, b)));
    }
    parts
}

fn show_bode_plots(
    ui: &mut egui::Ui,
    stages: &[(&[Biquad], f64)],
    orig_stages: Option<&[(&[Biquad], f64)]>,
    parts: &[(String, Vec<Biquad>, f64, Color32)],
    o: &BodePlotOpts<'_>,
) {
    let unit = if o.rpm { "RPM" } else { "Hz" };
    let (to_x, from_x) = bode_axis(o.log_freq, o.rpm);
    let f_hi = (0.49 * o.rate).max(2.0);
    let n_pts = 600usize;
    let freqs: Vec<f64> = (0..n_pts)
        .map(|i| {
            let frac = i as f64 / (n_pts - 1) as f64;
            if o.log_freq {
                (frac * f_hi.ln()).exp()
            } else {
                1.0 + frac * (f_hi - 1.0)
            }
        })
        .collect();
    ui.label(RichText::new(o.note).small().weak());
    let (total_mag, total_phase) = cascade_bode_opts(stages, &freqs, o.db, o.unwrap);
    let orig = orig_stages.map(|st| cascade_bode_opts(st, &freqs, o.db, o.unwrap));
    // Each stage's response once, for both plots: (name, color, gain, phase).
    let comps: Vec<_> = if o.components {
        parts
            .iter()
            .filter(|(_, bq, _, _)| !bq.is_empty())
            .map(|(name, bq, rate, col)| {
                let (m, p) = cascade_bode_opts(&[(bq.as_slice(), *rate)], &freqs, o.db, o.unwrap);
                (name.clone(), *col, m, p)
            })
            .collect()
    } else {
        Vec::new()
    };
    let orig_col = Color32::from_gray(if o.dark { 150 } else { 110 });
    let avail_h = ui.available_height().max(160.0);
    let mag_h = avail_h * 0.55;
    let phase_h = (avail_h - mag_h - 6.0).max(60.0);
    let link_id = egui::Id::unique("bode-link");
    let x_label = if o.log_freq { format!("{unit} (log)") } else { unit.to_string() };
    let y_mag_label = if o.db { "gain (dB)" } else { "gain" };
    let gain_text = level_text(o.db);

    Plot::new("bode-mag")
        .height(mag_h)
        .link_axis(link_id, [true, false])
        .link_cursor(link_id, [true, false])
        .y_axis_label(y_mag_label)
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values("Gain", move |x| format!("{} {unit}", logcore::fmt_sig(from_x(x), 4)), gain_text))
        .show_wheel_zoomable(ui, |pu| {
            if o.fit_all {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
            if o.db {
                pu.add(
                    HLine::new("−3 dB", -3.0)
                        .color(Color32::from_gray(120))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            } else {
                pu.add(
                    HLine::new("−3 dB (0.707)", std::f64::consts::FRAC_1_SQRT_2)
                        .color(Color32::from_gray(120))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            for (name, col, m, _) in &comps {
                let pts: Vec<[f64; 2]> = freqs.iter().zip(m).map(|(&f, &d)| [to_x(f), d]).collect();
                pu.add(
                    Line::new(name.clone(), PlotPoints::from(pts))
                        .color(col.gamma_multiply(0.75))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            if let Some((m, _)) = &orig {
                let pts: Vec<[f64; 2]> = freqs.iter().zip(m).map(|(&f, &d)| [to_x(f), d]).collect();
                pu.add(Line::new(o.orig_label, PlotPoints::from(pts)).color(orig_col).width(1.5));
            }
            let pts: Vec<[f64; 2]> = freqs.iter().zip(&total_mag).map(|(&f, &d)| [to_x(f), d]).collect();
            pu.add(
                Line::new(if orig.is_some() { "All filters (edited)" } else { "All filters" }, PlotPoints::from(pts))
                    .color(if o.dark { Color32::WHITE } else { Color32::BLACK })
                    .width(2.0),
            );
        });

    Plot::new("bode-phase")
        .height(phase_h)
        .link_axis(link_id, [true, false])
        .link_cursor(link_id, [true, false])
        .x_axis_label(x_label)
        .y_axis_label("phase (°)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values(
            "Phase",
            move |x| format!("{} {unit}", logcore::fmt_sig(from_x(x), 4)),
            decimals(1, "°"),
        ))
        .show_wheel_zoomable(ui, |pu| {
            if o.fit_all {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
            for ref_deg in [-45.0, -90.0] {
                pu.add(
                    HLine::new(format!("{ref_deg:.0}°"), ref_deg)
                        .color(Color32::from_gray(120))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            for (name, col, _, p) in &comps {
                let pts: Vec<[f64; 2]> = freqs.iter().zip(p).map(|(&f, &p)| [to_x(f), p]).collect();
                pu.add(
                    Line::new(name.clone(), PlotPoints::from(pts))
                        .color(col.gamma_multiply(0.75))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            if let Some((_, p)) = &orig {
                let pts: Vec<[f64; 2]> = freqs.iter().zip(p).map(|(&f, &p)| [to_x(f), p]).collect();
                pu.add(Line::new(o.orig_label, PlotPoints::from(pts)).color(orig_col).width(1.5));
            }
            let pts: Vec<[f64; 2]> = freqs.iter().zip(&total_phase).map(|(&f, &p)| [to_x(f), p]).collect();
            pu.add(
                Line::new(if orig.is_some() { "Phase (edited)" } else { "Phase" }, PlotPoints::from(pts))
                    .color(Color32::from_rgb(198, 160, 246))
                    .width(1.75),
            );
        });
}

fn capture_png(ui: &mut egui::Ui, st: &mut AppState, image_top: f32) {
    if let Some((path, wait)) = st.spectrum.png.take() {
        if wait > 0 {
            st.spectrum.png = Some((path, wait - 1));
            ui.ctx().request_repaint();
        } else {
            // Everything drawn from the info line down, axes included, with a small margin.
            let drawn = ui.min_rect();
            let rect = egui::Rect::from_x_y_ranges(drawn.x_range(), image_top..=drawn.bottom()).expand(3.0);
            let rect = rect.intersect(ui.clip_rect());
            crate::plot_export::capture(st, rect, Some(path), false);
        }
    }
}

/// Copy loop rate, `has_notches`, `new_nef_filters`, and each axis's `prefix` + `nef` from
/// `src` into `dst` without touching `dst`'s PID gains or `FLTE`/`FLTD`.
fn copy_nef_fields(dst: &mut RatePidConfig, src: &RatePidConfig) {
    dst.loop_rate_hz = src.loop_rate_hz;
    dst.fast_rate = src.fast_rate;
    dst.has_notches = src.has_notches;
    dst.new_nef_filters = src.new_nef_filters;
    for (a, o) in dst.axes.iter_mut().zip(&src.axes) {
        a.prefix = o.prefix.clone();
        a.nef = o.nef;
    }
}

/// Shared `.param` loader for Filter Sim, Bode (parameter mode), and Rate PID.
/// When `full_pid` is true, loads all PID gains and filters; otherwise loads only the gyro
/// filters and NEF-related fields (preserving Rate PID gains and keeping the no-log baseline
/// in sync). Returns `(used_param_count, any_loaded)`.
fn load_params_from_file(
    ss: &mut SpectrumState,
    file: &std::collections::HashMap<String, f64>,
    log: Option<&logcore::Log>,
    gyro_fs: Option<f64>,
    full_pid: bool,
) -> (usize, bool) {
    let fallback = |n: &str| log.and_then(|l| l.params.get(n).map(|x| x.value));
    let (flt_cfg, flt_used) = FilterConfig::from_param_file(file, &fallback);
    let rate_set = file.get("INS_GYRO_RATE").and_then(|&v| crate::filter_sim::gyro_rate_from_param(v));
    if let Some(r) = rate_set {
        ss.manual_fs = r;
    }
    if flt_used > 0 {
        ss.filter = flt_cfg.clone();
        if log.is_none() {
            ss.param_file_base = Some(flt_cfg);
        }
    }
    let (pid_cfg, pid_used, nef_used) = RatePidConfig::from_param_file_with_log(file, log, gyro_fs);
    if full_pid {
        if pid_used > 0 {
            ss.rate_pid = pid_cfg.clone();
            ss.nef_off = [None; 3];
            if log.is_none() {
                ss.rate_pid_file_base = Some(pid_cfg);
            }
        }
    } else if nef_used > 0 {
        copy_nef_fields(&mut ss.rate_pid, &pid_cfg);
        ss.nef_off = [None; 3];
        if log.is_none() {
            let base = ss.rate_pid_file_base.get_or_insert_with(RatePidConfig::default);
            copy_nef_fields(base, &pid_cfg);
        }
    }
    let pid_count = if full_pid { pid_used } else { nef_used };
    let total = flt_used + usize::from(rate_set.is_some()) + pid_count;
    (total, total > 0)
}

/// Bode view evaluated from parameters alone (when no log or plotted series is available).
/// Take the gyro filters (and NEF settings) of a .param file's `text` for parameter mode:
/// how many of its parameters were used. `INS_GYRO_RATE` alone sets the rate and leaves the
/// filters.
#[cfg(test)]
fn load_filter_params(ss: &mut SpectrumState, text: &str) -> usize {
    let file = crate::params::parse_param_file(text);
    load_params_from_file(ss, &file, None, None, false).0
}

/// A Bode plot's x for a frequency in Hz, and the frequency shown (Hz, or RPM) for an x.
/// The axis stays in Hz: RPM only relabels it, so switching keeps the zoom.
fn bode_axis(log_freq: bool, rpm: bool) -> (impl Fn(f64) -> f64 + Copy, impl Fn(f64) -> f64 + Copy) {
    let scale = if rpm { 60.0 } else { 1.0 };
    let to_x = move |f: f64| if log_freq { f.max(1e-9).log10() } else { f };
    let from_x = move |x: f64| scale * if log_freq { 10f64.powf(x) } else { x };
    (to_x, from_x)
}

/// Parameter mode's baseline filters, and their name: with a log open (but no gyro data to
/// show) the log's; without one, the .param file loaded, else firmware defaults. See
/// [`forget_closed_log`].
fn param_mode_base(ss: &mut SpectrumState, log: Option<&logcore::Log>) -> (FilterConfig, &'static str) {
    let (base, label) = match log {
        Some(l) => (FilterConfig::from_log(l), "As logged"),
        None => match &ss.param_file_base {
            Some(b) => (b.clone(), "As loaded"),
            None => (FilterConfig::default(), "Defaults"),
        },
    };
    forget_closed_log(ss, log.is_some());
    (base, label)
}

/// With no log open, filters and rate PIDs set from a log since closed go back to the
/// .param file loaded, else firmware defaults: they are no longer that log's.
fn forget_closed_log(ss: &mut SpectrumState, log_open: bool) {
    if !log_open && ss.filter_log.take().is_some() {
        ss.filter = ss.param_file_base.clone().unwrap_or_default();
        ss.rate_pid = ss.rate_pid_file_base.clone().unwrap_or_default();
        ss.nef_off = [None; 3];
    }
}

/// One axis's `NEF` error-notch row: checkbox to toggle on/off (allocating a free filter if
/// needed), plus its frequency, Q and attenuation controls when enabled.
fn nef_axis_row(
    ui: &mut egui::Ui,
    axis: RatePidAxis,
    rate_pid: &mut RatePidConfig,
    nef_off: &mut [Option<ControllerNotch>; 3],
    logged_nef: Option<ControllerNotch>,
    label: &str,
) {
    let idx = axis.index();
    let prefix = rate_pid.axes[idx].prefix.clone();
    let new = rate_pid.new_nef_filters[idx];
    let has_notches = rate_pid.has_notches;
    let existing: [Option<ControllerNotch>; 3] = rate_pid.axes.each_ref().map(|a| a.nef);
    let slot = &mut rate_pid.axes[idx].nef;
    let kept = &mut nef_off[idx];
    let mut on = slot.is_some();
    let filter = slot.or(*kept).or(logged_nef).map(|n| n.index).or(new);
    let enabled = (has_notches || slot.is_some()) && filter.is_some();
    let r = ui.add_enabled(enabled, egui::Checkbox::new(&mut on, label));
    let r = if !has_notches && slot.is_none() {
        r.on_disabled_hover_text("This log's firmware has no NEF error-notch parameters")
    } else {
        match filter {
            Some(n) => r.on_hover_text(format!("Error notch ({prefix}NEF): filter {n} (FILT{n}_NOTCH_*)")),
            None => r.on_disabled_hover_text("Every filter (FILTn) this firmware can use is taken"),
        }
    };
    if r.changed() {
        switch_notch(slot, kept, logged_nef, new, &existing);
    }
    if let Some(n) = slot {
        n.values_ui(ui);
    }
    rate_pid.share_notch(axis);
}

fn show_bode_param_mode(ui: &mut egui::Ui, st: &mut AppState) {
    let image_top = ui.cursor().top();
    let dark = ui.visuals().dark_mode;
    // With a log open (but no gyro data to show), its own filters and gyro rate; without
    // one, the .param file loaded, else firmware defaults.
    let log = st.current_log().map(|l| Arc::clone(&l.log));
    let ss = &mut st.spectrum;
    let (base, base_label) = param_mode_base(ss, log.as_deref());
    let base_pid = match log.as_deref() {
        Some(l) => RatePidConfig::from_log(l),
        None => ss.rate_pid_file_base.clone().unwrap_or_default(),
    };
    let log_fs = log.as_deref().and_then(|l| crate::filter_sim::gyro_filter_rate(l, 0));
    let fs = log_fs.unwrap_or(ss.manual_fs);
    let rate_hz = ss.rate_pid.loop_rate_hz.max(1.0);
    let bode_axis = ss.opts.pid_axis;
    let nefs: [Option<ControllerNotch>; 3] = ss.rate_pid.axes.each_ref().map(|a| a.nef);
    let base_nefs: [Option<ControllerNotch>; 3] = base_pid.axes.each_ref().map(|a| a.nef);
    let nef_edited = nefs != base_nefs;
    let edited = ss.filter != base || nef_edited;
    let lag_of = |bq: &[Biquad], nef: &[Biquad], f: f64| {
        let h = cascade_stages_response(&[(bq, fs), (nef, rate_hz)], f);
        -h.1.atan2(h.0).to_degrees()
    };
    let bank = ss.filter.bank(fs);
    let active: Vec<Vec<ActiveNotch>> = bank
        .notches
        .iter()
        .zip(&ss.filter.notches)
        .map(|(hn, cfg)| hn.as_ref().map_or(Vec::new(), |n| n.active(&cfg.manual_centers(&ss.manual_inputs))))
        .collect();
    let biquads = bank.biquads_of(&active);
    let nef_bq: Vec<Biquad> = nefs[bode_axis.index()].and_then(|n| n.biquad(rate_hz)).into_iter().collect();
    let orig_biquads = edited.then(|| {
        let ob = base.bank(fs);
        let oa: Vec<Vec<ActiveNotch>> = ob
            .notches
            .iter()
            .zip(&base.notches)
            .map(|(hn, cfg)| hn.as_ref().map_or(Vec::new(), |n| n.active(&cfg.manual_centers(&ss.manual_inputs))))
            .collect();
        ob.biquads_of(&oa)
    });
    let orig_nef_bq: Vec<Biquad> = base_nefs[bode_axis.index()].and_then(|n| n.biquad(rate_hz)).into_iter().collect();

    // A .param file loaded this frame: its curves are drawn, and fitted, from the next.
    let mut loaded = false;
    egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Gyro filters").strong()).on_hover_text(
                "Evaluate ArduPilot gyro filters from parameters alone, without opening a log.",
            );
            ui.separator();
            ui.label("Sample rate")
                .on_hover_text("Gyro filter sample rate (INS_GYRO_RATE: 1000, 2000, 4000 or 8000 Hz)");
            if let Some(r) = log_fs {
                ui.label(format!("{} Hz", logcore::fmt_sig(r, 4))).on_hover_text("The log's gyro filter rate");
            } else {
                ui.add(egui::DragValue::new(&mut ss.manual_fs).range(100.0..=16000.0).speed(10.0).suffix(" Hz"))
                    .on_hover_text("Gyro filter sample rate (INS_GYRO_RATE)");
            }
            ui.separator();
            ui.label("Low-pass").on_hover_text("INS_GYRO_FILTER: 2nd-order low-pass cutoff (0 = off)");
            ui.add(egui::DragValue::new(&mut ss.filter.gyro_lpf_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"))
                .on_hover_text("INS_GYRO_FILTER");
            ui.separator();
            if edited {
                crate::util::badge(ui, "edited").on_hover_text(
                    "These filters differ from the log's, the loaded .param file's, or firmware defaults.",
                );
            }
            if ui
                .add_enabled(edited, egui::Button::new("Reset"))
                .on_hover_text("Back to the log's filters, the loaded .param file's, or firmware defaults")
                .clicked()
            {
                ss.filter = base.clone();
                for (a, o) in ss.rate_pid.axes.iter_mut().zip(&base_pid.axes) {
                    a.nef = o.nef;
                }
                ss.nef_off = [None; 3];
            }
            if ui
                .button("Load .param…")
                .on_hover_text(
                    "Load INS_GYRO_RATE, INS_GYRO_FILTER, INS_HNTCH_* / INS_HNTC2_* / …, and *_NEF / FILTn_NOTCH_* from a parameter file.",
                )
                .clicked()
            {
                if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
                    .add_filter("Parameters", &["param", "parm", "params", "txt"])
                    .pick_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
                {
                    match std::fs::read_to_string(&p) {
                        Err(e) => st.notices.push((format!("Could not read {}: {e}", p.display()), true)),
                        Ok(text) => {
                            let file = crate::params::parse_param_file(&text);
                            let (total, any) = load_params_from_file(ss, &file, log.as_deref(), log_fs, false);
                            loaded |= any;
                            if total == 0 {
                                st.notices.push((format!("{} sets no gyro filter or NEF parameters", p.display()), true));
                            } else {
                                st.notices.push((
                                    format!("Loaded {total} filter parameter(s) from {}", p.display()),
                                    false,
                                ));
                            }
                        }
                    }
                }
            }
            if ui
                .button("Export .param…")
                .on_hover_text("Save INS_GYRO_FILTER, every harmonic notch parameter, and active/edited NEF parameters")
                .clicked()
            {
                if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
                    .add_filter("Parameters", &["param"])
                    .set_file_name("gyro_filters.param")
                    .save_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
                {
                    let mut text = ss.filter.to_param_text();
                    if ss.rate_pid.axes.iter().any(|a| a.nef.is_some()) || nef_edited {
                        text.push_str(&ss.rate_pid.nef_param_text());
                    }
                    match crate::util::write_atomic(&p, text.as_bytes()) {
                        Err(e) => st.notices.push((format!("Could not write {}: {e}", p.display()), true)),
                        Ok(()) => st.notices.push((format!("Saved {}", p.display()), false)),
                    }
                }
            }
            ui.separator();
            let nef_tag = if !nef_bq.is_empty() { format!(" (+ {} NEF)", bode_axis.label()) } else { String::new() };
            let mut text = format!(
                "Phase lag{nef_tag}: {:.1}° at 10 Hz, {:.1}° at 20 Hz",
                lag_of(&biquads, &nef_bq, 10.0),
                lag_of(&biquads, &nef_bq, 20.0)
            );
            if let Some(o) = &orig_biquads {
                text += &format!(
                    " (baseline: {:.1}°, {:.1}°)",
                    lag_of(o, &orig_nef_bq, 10.0),
                    lag_of(o, &orig_nef_bq, 20.0)
                );
            }
            ui.label(RichText::new(text).small()).on_hover_text(
                "Delay the filters add at typical control frequencies. More lag leaves less stability margin for the rate controllers.",
            );
        });
        notch_rows(ui, &mut ss.filter.notches, |_| &Ok(None));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("NEF axis").small().strong())
                .on_hover_text("Which axis's NEF error notch to include on the Bode plot");
            crate::util::segmented_value(
                ui,
                &mut ss.opts.pid_axis,
                &[
                    (RatePidAxis::Roll, "Roll", "Include Roll NEF"),
                    (RatePidAxis::Pitch, "Pitch", "Include Pitch NEF"),
                    (RatePidAxis::Yaw, "Yaw", "Include Yaw NEF"),
                ],
            );
            let ax = ss.opts.pid_axis;
            nef_axis_row(
                ui,
                ax,
                &mut ss.rate_pid,
                &mut ss.nef_off,
                base_nefs[ax.index()],
                &format!("NEF ({})", ax.label()),
            );
            ui.label(RichText::new(format!("runs at {} Hz", logcore::fmt_sig(rate_hz, 4))).small().weak());
        });
        test_inputs_ui(ui, &ss.filter, &mut ss.manual_inputs);
    });

    let scale_key = (ss.opts.bode_db, ss.opts.bode_unwrap, ss.opts.log_freq);
    let fit_all = std::mem::take(&mut ss.fit) || ss.bode_scale_key != Some(scale_key);
    ss.bode_scale_key = Some(scale_key);
    if loaded {
        ss.fit = true;
        ui.ctx().request_repaint();
    }
    let mut parts = bode_parts(&bank, fs, &active);
    if !nef_bq.is_empty() {
        let [r, g, b] = BODE_NEF;
        parts.push((format!("{} NEF", bode_axis.label()), nef_bq.clone(), rate_hz, Color32::from_rgb(r, g, b)));
    }
    let stages: &[(&[Biquad], f64)] = &[(&biquads, fs), (&nef_bq, rate_hz)];
    let orig_stages_buf = orig_biquads.as_deref().map(|o| [(o, fs), (orig_nef_bq.as_slice(), rate_hz)]);
    let bode_opts = BodePlotOpts {
        rate: fs,
        db: ss.opts.bode_db,
        unwrap: ss.opts.bode_unwrap,
        components: ss.opts.bode_components,
        log_freq: ss.opts.log_freq,
        rpm: ss.opts.rpm,
        fit_all,
        dark,
        orig_label: base_label,
        note: if log.is_some() {
            "No gyro data to show: the log's filter parameters, with dynamic notches drawn at the test inputs above."
        } else {
            "Parameter-only mode (no log open): dynamic notches are drawn at the test inputs above."
        },
    };
    show_bode_plots(ui, stages, orig_stages_buf.as_ref().map(|s| s.as_slice()), &parts, &bode_opts);
    capture_png(ui, st, image_top);
}

/// The sample values that place dynamic notches when no log tracks them: one control for
/// each source a dynamic notch in `filter` follows.
fn test_inputs_ui(ui: &mut egui::Ui, filter: &FilterConfig, inputs: &mut crate::filter_sim::ManualTracking) {
    let need_thr = filter.notches.iter().any(|n| n.is_dynamic() && n.mode == NotchMode::Throttle);
    let need_rpm1 = filter.notches.iter().any(|n| n.is_dynamic() && n.mode == NotchMode::Rpm);
    let need_rpm2 = filter.notches.iter().any(|n| n.is_dynamic() && n.mode == NotchMode::Rpm2);
    let need_esc = filter.notches.iter().any(|n| n.is_dynamic() && n.mode == NotchMode::Esc);
    let need_fft = filter.notches.iter().any(|n| n.is_dynamic() && n.mode == NotchMode::DynamicFft);
    let need_motors = filter.notches.iter().any(|n| {
        n.is_dynamic()
            && matches!(n.mode, NotchMode::Throttle | NotchMode::Esc)
            && n.has_opt(crate::filter_sim::opts::MULTI_SOURCE)
    });
    if need_thr || need_rpm1 || need_rpm2 || need_esc || need_fft {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Test inputs").small().strong())
                .on_hover_text("Sample values used to place dynamic notches where no log tracks them.");
            if need_thr {
                ui.label("Throttle");
                ui.add(egui::DragValue::new(&mut inputs.throttle).range(0.0..=1.0).speed(0.01));
            }
            if need_rpm1 {
                ui.label("RPM 1");
                ui.add(egui::DragValue::new(&mut inputs.rpm1).range(0.0..=60000.0).speed(50.0));
            }
            if need_rpm2 {
                ui.label("RPM 2");
                ui.add(egui::DragValue::new(&mut inputs.rpm2).range(0.0..=60000.0).speed(50.0));
            }
            if need_esc {
                ui.label("ESC RPM");
                ui.add(egui::DragValue::new(&mut inputs.esc_rpm).range(0.0..=60000.0).speed(50.0));
            }
            if need_fft {
                ui.label("FFT peak");
                ui.add(egui::DragValue::new(&mut inputs.fft_hz).range(0.0..=2000.0).speed(1.0).suffix(" Hz"));
            }
            if need_motors {
                ui.label("Motors");
                ui.add(egui::DragValue::new(&mut inputs.num_motors).range(1..=12).speed(1.0));
            }
        });
    }
}

/// Rate-PID Bode view from parameters (works with or without an open log).
fn show_rate_pid_view(ui: &mut egui::Ui, st: &mut AppState, active_log_id: Option<LogId>) {
    let image_top = ui.cursor().top();
    let dark = ui.visuals().dark_mode;
    let log_ref = active_log_id.and_then(|id| st.log(id)).map(|l| l.log.clone());
    let log_gyro_fs = log_ref.as_ref().and_then(|log| crate::filter_sim::gyro_filter_rate(log, 0));
    let has_log = log_ref.is_some();
    forget_closed_log(&mut st.spectrum, has_log);
    let mut base = match &log_ref {
        Some(log) => RatePidConfig::from_log(log),
        None => st.spectrum.rate_pid_file_base.clone().unwrap_or_default(),
    };
    let ss = &mut st.spectrum;
    let edited = ss.rate_pid != base;

    egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Rate PID").strong()).on_hover_text(
                "Rate-PID controller frequency response from parameters, with or without gyro filters.",
            );
            ui.separator();
            // Another axis has other gains: fit its curves.
            ss.fit |= crate::util::segmented_value(
                ui,
                &mut ss.opts.pid_axis,
                &[
                    (RatePidAxis::Roll, "Roll", "Roll rate controller"),
                    (RatePidAxis::Pitch, "Pitch", "Pitch rate controller"),
                    (RatePidAxis::Yaw, "Yaw", "Yaw rate controller"),
                ],
            );
            ui.separator();
            let from = if ss.rate_pid.fast_rate {
                "The rate controllers' rate: the fast rate thread's, the gyro rate over FSTRATE_DIV \
                 (not saved by Export .param…)"
            } else {
                "SCHED_LOOP_RATE: main control loop rate (Hz)"
            };
            ui.label("Loop rate").on_hover_text(from);
            ui.add(egui::DragValue::new(&mut ss.rate_pid.loop_rate_hz).range(25.0..=8000.0).speed(5.0).suffix(" Hz"))
                .on_hover_text(from);
            ui.checkbox(&mut ss.opts.pid_post_filter, "Include gyro filters").on_hover_text(
                "Cascade the current gyro low-pass and harmonic notches onto the rate-PID response (WebTools Post filtering)",
            );
            ui.separator();
            if edited {
                crate::util::badge(ui, "edited").on_hover_text(if has_log {
                    "These parameters differ from the log."
                } else {
                    "These parameters differ from the loaded .param file (or defaults)."
                });
            }
            let reset_label = if has_log { "Reset to log" } else { "Reset" };
            if ui
                .add_enabled(edited, egui::Button::new(reset_label))
                .on_hover_text(if has_log {
                    "Back to this log's rate-PID parameters"
                } else {
                    "Back to the loaded .param file, or defaults"
                })
                .clicked()
            {
                ss.rate_pid = base.clone();
                ss.nef_off = [None; 3];
            }
            if ui
                .button("Load .param…")
                .on_hover_text("Load SCHED_LOOP_RATE, rate-PID gains, and any INS_* gyro filter parameters from a file.")
                .clicked()
            {
                if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
                    .add_filter("Parameters", &["param", "parm", "params", "txt"])
                    .pick_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
                {
                    match std::fs::read_to_string(&p) {
                        Err(e) => st.notices.push((format!("Could not read {}: {e}", p.display()), true)),
                        Ok(text) => {
                            let file = crate::params::parse_param_file(&text);
                            let (total_used, any) =
                                load_params_from_file(ss, &file, log_ref.as_deref(), log_gyro_fs, true);
                            if !any {
                                st.notices
                                    .push((format!("{} sets no rate-PID or gyro filter parameters", p.display()), true));
                            } else {
                                if !has_log {
                                    base = ss.rate_pid_file_base.clone().unwrap_or_default();
                                }
                                ss.fit = true;
                                st.notices.push((
                                    format!("Loaded {total_used} parameter(s) from {}", p.display()),
                                    false,
                                ));
                            }
                        }
                    }
                }
            }
            if ui
                .button("Export .param…")
                .on_hover_text("Save the loop rate (SCHED_LOOP_RATE, unless the fast rate thread runs) and all three axes' rate-PID parameters")
                .clicked()
            {
                if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
                    .add_filter("Parameters", &["param"])
                    .set_file_name("rate_pids.param")
                    .save_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
                {
                    match crate::util::write_atomic(&p, ss.rate_pid.to_param_text().as_bytes()) {
                        Err(e) => st.notices.push((format!("Could not write {}: {e}", p.display()), true)),
                        Ok(()) => st.notices.push((format!("Saved {}", p.display()), false)),
                    }
                }
            }
        });
        // Read after the buttons above: an axis click or a file loaded shows (and fits)
        // this frame.
        let gyro_fs = log_gyro_fs.unwrap_or(ss.manual_fs);
        let pid_axis = ss.opts.pid_axis;
        let prefix = ss.rate_pid.axis(pid_axis).prefix.clone();
        ui.horizontal_wrapped(|ui| {
            {
                let ax = ss.rate_pid.axis_mut(pid_axis);
                ui.label(RichText::new(format!("{prefix}*")).small().weak());
                ui.label("P").on_hover_text(format!("{prefix}P: proportional gain"));
                ui.add(egui::DragValue::new(&mut ax.p).range(0.0..=5.0).speed(0.005).max_decimals(4))
                    .on_hover_text(format!("{prefix}P"));
                ui.label("I").on_hover_text(format!("{prefix}I: integral gain"));
                ui.add(egui::DragValue::new(&mut ax.i).range(0.0..=5.0).speed(0.005).max_decimals(4))
                    .on_hover_text(format!("{prefix}I"));
                ui.label("D").on_hover_text(format!("{prefix}D: derivative gain"));
                ui.add(egui::DragValue::new(&mut ax.d).range(0.0..=0.5).speed(0.0005).max_decimals(5))
                    .on_hover_text(format!("{prefix}D"));
                ui.label("FLTE").on_hover_text(format!("{prefix}FLTE: error 1st-order low-pass cutoff (0 = off)"));
                ui.add(egui::DragValue::new(&mut ax.flte_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"))
                    .on_hover_text(format!("{prefix}FLTE"));
                ui.label("FLTD").on_hover_text(format!("{prefix}FLTD: D-term 1st-order low-pass cutoff (0 = off)"));
                ui.add(egui::DragValue::new(&mut ax.fltd_hz).range(0.0..=500.0).speed(0.5).suffix(" Hz"))
                    .on_hover_text(format!("{prefix}FLTD"));
            }
            nef_axis_row(ui, pid_axis, &mut ss.rate_pid, &mut ss.nef_off, base.axis(pid_axis).nef, "NEF");
        });
        if ss.opts.pid_post_filter {
            ui.label(
                RichText::new(format!(
                    "Gyro filters included at {} Hz, with dynamic notches at the test inputs (edit the filters in Bode view).",
                    logcore::fmt_sig(gyro_fs, 4)
                ))
                .small()
                .weak(),
            );
            test_inputs_ui(ui, &ss.filter, &mut ss.manual_inputs);
        }
    });

    let opts = &ss.opts;
    let db = opts.bode_db;
    let unwrap = opts.bode_unwrap;
    let components = opts.bode_components;
    let log_freq = opts.log_freq;
    let rpm = opts.rpm;
    let post = opts.pid_post_filter;
    let unit = if rpm { "RPM" } else { "Hz" };
    let (to_x, from_x) = bode_axis(log_freq, rpm);
    let loop_hz = ss.rate_pid.loop_rate_hz.max(1.0);
    let f_lo = 0.1_f64;
    let f_hi = (0.49 * loop_hz).max(2.0);
    let n_pts = 600usize;
    let freqs: Vec<f64> = (0..n_pts)
        .map(|i| {
            let frac = i as f64 / (n_pts - 1) as f64;
            if log_freq {
                f_lo * (f_hi / f_lo).powf(frac)
            } else {
                f_lo + frac * (f_hi - f_lo)
            }
        })
        .collect();

    let gyro_fs = log_gyro_fs.unwrap_or(ss.manual_fs);
    let edited = ss.rate_pid != base;
    let gyro_biquads = post.then(|| {
        let bank = ss.filter.bank(gyro_fs);
        let active: Vec<Vec<ActiveNotch>> = bank
            .notches
            .iter()
            .zip(&ss.filter.notches)
            .map(|(hn, cfg)| hn.as_ref().map_or(Vec::new(), |n| n.active(&cfg.manual_centers(&ss.manual_inputs))))
            .collect();
        bank.biquads_of(&active)
    });
    let gyro_arg = gyro_biquads.as_deref().map(|bq| (bq, gyro_fs));
    let axis = ss.opts.pid_axis;
    let res = pid_bode(ss.rate_pid.axis(axis), loop_hz, gyro_arg, &freqs, db, unwrap);
    let orig = edited.then(|| pid_bode(base.axis(axis), base.loop_rate_hz.max(1.0), gyro_arg, &freqs, db, unwrap));

    let gains = ss.rate_pid.axis(axis);
    let (gp, gi, gd) = (gains.p, gains.i, gains.d);
    let term_on = move |name: &str| match name {
        "P" => gp > 0.0,
        "I" => gi > 0.0,
        _ => gd > 0.0,
    };
    let scale_key = (db, unwrap, log_freq);
    let fit_all = std::mem::take(&mut ss.fit) || ss.bode_scale_key != Some(scale_key);
    ss.bode_scale_key = Some(scale_key);

    let orig_label = if has_log {
        "As logged"
    } else if ss.rate_pid_file_base.is_some() {
        "As loaded"
    } else {
        "Defaults"
    };
    let orig_col = Color32::from_gray(if dark { 150 } else { 110 });
    let col_p = Color32::from_rgb(BODE_NOTCHES[0][0], BODE_NOTCHES[0][1], BODE_NOTCHES[0][2]);
    let col_i = Color32::from_rgb(BODE_NOTCHES[1][0], BODE_NOTCHES[1][1], BODE_NOTCHES[1][2]);
    let col_d = Color32::from_rgb(BODE_NOTCHES[2][0], BODE_NOTCHES[2][1], BODE_NOTCHES[2][2]);
    let col_gyro = Color32::from_rgb(BODE_LOW_PASS[0], BODE_LOW_PASS[1], BODE_LOW_PASS[2]);
    let avail_h = ui.available_height().max(160.0);
    let mag_h = avail_h * 0.55;
    let phase_h = (avail_h - mag_h - 6.0).max(60.0);
    let link_id = egui::Id::unique("pid-bode-link");
    let x_label = if log_freq { format!("{unit} (log)") } else { unit.to_string() };
    let y_mag_label = if db { "gain (dB)" } else { "gain" };
    let gain_text = level_text(db);

    Plot::new("pid-bode-mag")
        .height(mag_h)
        .link_axis(link_id, [true, false])
        .link_cursor(link_id, [true, false])
        .y_axis_label(y_mag_label)
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values("Gain", move |x| format!("{} {unit}", logcore::fmt_sig(from_x(x), 4)), gain_text))
        .show_wheel_zoomable(ui, |pu| {
            if fit_all {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
            if components {
                for (name, vals, col) in [("P", &res.p.0, col_p), ("I", &res.i.0, col_i), ("D", &res.d.0, col_d)] {
                    // A term switched off (gain 0, as Copter's yaw D) has no curve: drawn at
                    // its floor, it would stretch the axis far below the rest.
                    if !term_on(name) {
                        continue;
                    }
                    let pts: Vec<[f64; 2]> = freqs.iter().zip(vals).map(|(&f, &v)| [to_x(f), v]).collect();
                    pu.add(
                        Line::new(name, PlotPoints::from(pts))
                            .color(col.gamma_multiply(0.8))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                }
                if let Some(g) = &res.gyro {
                    let pts: Vec<[f64; 2]> = freqs.iter().zip(&g.0).map(|(&f, &v)| [to_x(f), v]).collect();
                    pu.add(
                        Line::new("Gyro filters", PlotPoints::from(pts))
                            .color(col_gyro.gamma_multiply(0.8))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                }
            }
            if let Some(o) = &orig {
                let pts: Vec<[f64; 2]> = freqs.iter().zip(&o.total.0).map(|(&f, &v)| [to_x(f), v]).collect();
                pu.add(Line::new(orig_label, PlotPoints::from(pts)).color(orig_col).width(1.5));
            }
            let pts: Vec<[f64; 2]> = freqs.iter().zip(&res.total.0).map(|(&f, &v)| [to_x(f), v]).collect();
            pu.add(
                Line::new(if orig.is_some() { "Combined (edited)" } else { "Combined" }, PlotPoints::from(pts))
                    .color(if dark { Color32::WHITE } else { Color32::BLACK })
                    .width(2.0),
            );
        });

    Plot::new("pid-bode-phase")
        .height(phase_h)
        .link_axis(link_id, [true, false])
        .link_cursor(link_id, [true, false])
        .x_axis_label(x_label)
        .y_axis_label("phase (°)")
        .x_axis_formatter(move |m, _| logcore::fmt_sig(from_x(m.value), 3))
        .label_formatter(hover_values(
            "Phase",
            move |x| format!("{} {unit}", logcore::fmt_sig(from_x(x), 4)),
            decimals(1, "°"),
        ))
        .show_wheel_zoomable(ui, |pu| {
            if fit_all {
                pu.set_auto_bounds(egui::Vec2b::TRUE);
            }
            for ref_deg in [-45.0, -90.0] {
                pu.add(
                    HLine::new(format!("{ref_deg:.0}°"), ref_deg)
                        .color(Color32::from_gray(120))
                        .style(LineStyle::dashed_dense())
                        .width(1.0),
                );
            }
            if components {
                for (name, vals, col) in [("P", &res.p.1, col_p), ("I", &res.i.1, col_i), ("D", &res.d.1, col_d)] {
                    // A term switched off (gain 0, as Copter's yaw D) has no curve: drawn at
                    // its floor, it would stretch the axis far below the rest.
                    if !term_on(name) {
                        continue;
                    }
                    let pts: Vec<[f64; 2]> = freqs.iter().zip(vals).map(|(&f, &v)| [to_x(f), v]).collect();
                    pu.add(
                        Line::new(name, PlotPoints::from(pts))
                            .color(col.gamma_multiply(0.8))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                }
                if let Some(g) = &res.gyro {
                    let pts: Vec<[f64; 2]> = freqs.iter().zip(&g.1).map(|(&f, &v)| [to_x(f), v]).collect();
                    pu.add(
                        Line::new("Gyro filters", PlotPoints::from(pts))
                            .color(col_gyro.gamma_multiply(0.8))
                            .style(LineStyle::dashed_dense())
                            .width(1.0),
                    );
                }
            }
            if let Some(o) = &orig {
                let pts: Vec<[f64; 2]> = freqs.iter().zip(&o.total.1).map(|(&f, &v)| [to_x(f), v]).collect();
                pu.add(Line::new(orig_label, PlotPoints::from(pts)).color(orig_col).width(1.5));
            }
            let pts: Vec<[f64; 2]> = freqs.iter().zip(&res.total.1).map(|(&f, &v)| [to_x(f), v]).collect();
            pu.add(
                Line::new(if orig.is_some() { "Phase (edited)" } else { "Phase" }, PlotPoints::from(pts))
                    .color(Color32::from_rgb(198, 160, 246))
                    .width(1.75),
            );
        });

    capture_png(ui, st, image_top);
}

/// What the filter simulation needs this frame.
struct SimContext {
    filter: FilterConfig,
    bank: FilterBank,
    /// The rate the filters run at, and where that number came from.
    fs: f64,
    fs_from: &'static str,
    /// The tracked log's offset on the timeline (tracking is in log time).
    off: f64,
    tracks: Arc<Tracks>,
    tracks_key: u64,
    /// The slew-limited notch timelines: this setup's when the worker has built them, else
    /// the last ones built for this log (they catch up a moment later).
    tl: Option<Arc<Timelines>>,
    /// Per source: logged after the vehicle's filters (shown as logged, not simulated).
    post: Vec<bool>,
    /// The log's gyro sample tables logged before its filters (`GYR[0]`, `ISBG[0]`), for the
    /// note when every series plotted is after them.
    pre_tables: Vec<String>,
    /// The log's own filters, when the edited ones differ from them.
    orig: Option<Setup>,
    /// The log's notch harmonics (`HMNCS`), for drawing the logged notch targets.
    log_harmonics: Vec<u32>,
    /// The log the setup came from, to keep stale timelines to their own log.
    log_key: LogKey,
    /// The main loop rate, which sets how often dynamic notches update.
    loop_hz: f64,
    /// Per source: inferred rate-controller axis (`GyrX`/`R` → Roll, etc.).
    axes: Vec<Option<RatePidAxis>>,
    /// Edited per-axis `NEF` error notches (Roll, Pitch, Yaw).
    nefs: [Option<ControllerNotch>; 3],
    /// Logged per-axis `NEF` error notches (Roll, Pitch, Yaw).
    orig_nefs: [Option<ControllerNotch>; 3],
    /// Rate controller sample rate (Hz): fast rate thread or `SCHED_LOOP_RATE`.
    rate_hz: f64,
    /// Whether any axis's `NEF` differs from the log's.
    nef_edited: bool,
}

/// One filter setup with its notch tracking.
struct Setup {
    filter: FilterConfig,
    bank: FilterBank,
    tracks: Arc<Tracks>,
    key: u64,
    /// The cache entry of its unscaled tracking (see `build_setup`).
    raw_key: u64,
    tl: Option<Arc<Timelines>>,
}

/// Where the dynamic notches tracked (cheap: built on the UI thread as notches are edited).
struct Tracks {
    /// Per notch, as in [`FilterConfig::notches`].
    notches: Vec<Track>,
    /// The notch targets the vehicle logged, per notch.
    logged: Arc<[Option<Tracking>; NOTCH_PREFIXES.len()]>,
    /// Per notch: the median of each tracked source (where the FFT view draws it).
    medians: Vec<Option<Vec<f64>>>,
}

/// What one notch follows, as [`crate::filter_sim::tracking`] gives it.
type Track = Result<Option<Tracking>, String>;

impl Tracks {
    fn new(notches: Vec<Track>, logged: Arc<[Option<Tracking>; NOTCH_PREFIXES.len()]>) -> Self {
        let median = |tr: &Track| tr.as_ref().ok().and_then(Option::as_ref).map(median_centers);
        Tracks { medians: notches.iter().map(median).collect(), notches, logged }
    }
}

/// Where the dynamic notches actually were after slew limiting: stepped at the notch
/// update rate over the whole range, so built on a worker. Per notch; `None` (or missing,
/// when they stand in for a setup with more notches) for one that isn't dynamic.
type Timelines = Vec<Option<NotchTimeline>>;

/// Simulated spectra for the shown results under one filter setup.
pub(crate) struct SimCache {
    key: u64,
    /// The `spec_gen` of the spectra these were computed from: a result for older spectra
    /// is not shown (its sources may differ).
    spec_gen: u64,
    /// Per source: amplitude after the simulated gyro filters and `NEF` (`None` for post-filter series).
    amps: Vec<Option<Vec<f64>>>,
    /// Per source: amplitude after the simulated gyro filters only (used before folding aliased spectra).
    gyro_amps: Vec<Option<Vec<f64>>>,
    /// Per source, per time block: `|H|²` at each frequency bin.
    gains: Vec<Option<Vec<Vec<f32>>>>,
}

/// What a filter-simulation worker hands back.
pub(crate) struct SimDone {
    /// Timelines built, by tracks key, with the log they belong to.
    timelines: Vec<(u64, LogKey, Arc<Timelines>)>,
    sim: SimCache,
}

fn sim_context(st: &mut AppState, log_id: Option<LogId>, sources: &[Source], range: (f64, f64)) -> Option<SimContext> {
    let l = st.log(log_id?)?;
    let log_key = l.key();
    let log_arc = l.log.clone();
    let log = &*log_arc;
    let off = l.offset();
    let filter = st.spectrum.filter.clone();
    // Marked as after the filters, so not simulated: logged after them, or from a compared
    // log (whose own filters this log's settings don't describe).
    let post: Vec<bool> = sources
        .iter()
        .map(|s| {
            s.log != l.id
                || st
                    .log(s.log)
                    .and_then(|l| source_stage(&l.log, &s.expr))
                    .is_some_and(|(_, st)| st == FilterStage::After)
        })
        .collect();
    // Only wanted for the note when nothing is simulated.
    let mut pre_tables: Vec<String> = if !post.is_empty() && post.iter().all(|&p| p) {
        log.messages
            .iter()
            .filter(|(k, t)| {
                (t.base == "GYR" || t.base == "ISBG")
                    && source_stage(log, k).is_some_and(|(_, st)| st == FilterStage::Before)
            })
            .map(|(k, _)| k.clone())
            .collect()
    } else {
        Vec::new()
    };
    pre_tables.sort();
    let imu =
        sources.iter().find_map(|s| st.log(s.log).and_then(|l| source_stage(&l.log, &s.expr))).map_or(0, |(i, _)| i);
    let data_rate =
        st.spectrum.shown.as_ref().and_then(|c| c.results.iter().find_map(|r| r.as_ref().ok().map(|s| s.rate)));
    let has_ghz = log.messages.values().any(|t| t.base == "IMU" && t.has_num("GHz"));
    let (fs, fs_from) = match crate::filter_sim::gyro_filter_rate(log, imu) {
        Some(r) => (r, if has_ghz { "IMU.GHz" } else { "INS_GYRO_RATE" }),
        None => (data_rate?, "sample rate of the data"),
    };
    let (t0, t1) = (range.0 - off, range.1 - off);
    let loop_hz = crate::filter_sim::loop_rate_hz(log);
    let log_filter = FilterConfig::from_log(log);
    let log_harmonics = log_filter.notches.iter().map(|n| n.harmonics).collect();
    let orig_pid = RatePidConfig::from_log(log);
    let axes: Vec<Option<RatePidAxis>> = sources.iter().map(|s| source_axis(&s.expr)).collect();
    let nefs: [Option<ControllerNotch>; 3] = st.spectrum.rate_pid.axes.each_ref().map(|a| a.nef);
    let orig_nefs: [Option<ControllerNotch>; 3] = orig_pid.axes.each_ref().map(|a| a.nef);
    let rate_hz = st.spectrum.rate_pid.loop_rate_hz.max(1.0);
    let nef_edited = nefs != orig_nefs;
    let ss = &mut st.spectrum;
    let cache = &mut ss.tracks;
    let mut cur = build_setup(cache, log, &log_key, filter, fs, (t0, t1), loop_hz);
    let mut orig =
        (log_filter != cur.filter).then(|| build_setup(cache, log, &log_key, log_filter, fs, (t0, t1), loop_hz));
    // Keep the entries in use (the edited setup and the log's), dropping older ones.
    let keep = |k: u64, s: &Setup| k == s.key || k == s.raw_key;
    cache.retain(|(k, _)| keep(*k, &cur) || orig.as_ref().is_some_and(|o| keep(*k, o)));
    let exact = |key: u64| ss.timelines.iter().find(|(k, _, _)| *k == key).map(|(_, _, t)| t.clone());
    // While the edited setup's timelines are being built, the last ones for this log stand in.
    cur.tl = exact(cur.key)
        .or_else(|| ss.timelines.iter().rev().find(|(_, lk, _)| *lk == log_key).map(|(_, _, t)| t.clone()));
    if let Some(o) = &mut orig {
        o.tl = exact(o.key);
    }
    Some(SimContext {
        bank: cur.bank,
        tracks: cur.tracks,
        tracks_key: cur.key,
        tl: cur.tl,
        filter: cur.filter,
        fs,
        fs_from,
        off,
        post,
        pre_tables,
        orig,
        log_harmonics,
        log_key,
        loop_hz,
        axes,
        nefs,
        orig_nefs,
        rate_hz,
        nef_edited,
    })
}

/// A filter setup with its tracking, from `cache` when it was built before.
fn build_setup(
    cache: &mut Vec<(u64, Arc<Tracks>)>,
    log: &logcore::Log,
    log_key: &LogKey,
    filter: FilterConfig,
    fs: f64,
    (t0, t1): (f64, f64),
    loop_hz: f64,
) -> Setup {
    let bank = filter.bank(fs);
    let (basis, scale): (Vec<_>, Vec<_>) = filter.notches.iter().map(tracking_basis).unzip();
    // The tracking itself: by what `filter_sim::tracking` reads only, so dragging a notch's
    // width, depth or harmonics (or a throttle notch's frequency) doesn't resample the log.
    let raw_key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        log_key.hash(&mut h);
        format!("{basis:?}").hash(&mut h);
        for v in [t0, t1] {
            v.to_bits().hash(&mut h);
        }
        h.finish()
    };
    // The setup: tracking scaled to this frequency, and what the timelines depend on.
    let key = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        raw_key.hash(&mut h);
        format!("{:?}", filter.notches).hash(&mut h);
        for v in [fs, loop_hz].iter().chain(&scale) {
            v.to_bits().hash(&mut h);
        }
        h.finish()
    };
    let find = |cache: &Vec<(u64, Arc<Tracks>)>, k: u64| cache.iter().find(|(c, _)| *c == k).map(|(_, t)| t.clone());
    let tracks = match find(cache, key) {
        Some(t) => t,
        None => {
            let raw = find(cache, raw_key).unwrap_or_else(|| {
                let t = Arc::new(Tracks::new(
                    basis.iter().map(|b| crate::filter_sim::tracking(log, b, t0, t1)).collect(),
                    Arc::new(std::array::from_fn(|i| crate::filter_sim::logged_notch(log, i, t0, t1))),
                ));
                cache.push((raw_key, t.clone()));
                t
            });
            let t = if scale.iter().all(|&k| k == 1.0) {
                raw
            } else {
                let notches = raw.notches.iter().zip(&scale).map(|(tr, &k)| scaled(tr, k)).collect();
                Arc::new(Tracks::new(notches, raw.logged.clone()))
            };
            cache.push((key, t.clone()));
            t
        }
    };
    Setup { filter, bank, tracks, key, raw_key, tl: None }
}

/// The notch `filter_sim::tracking` needs to see, and the factor to scale its centers by:
/// only the fields it reads, and for a throttle notch FREQ = 1, since its centers are
/// FREQ × √(throttle / REF).
fn tracking_basis(n: &crate::filter_sim::NotchConfig) -> (crate::filter_sim::NotchConfig, f64) {
    use crate::filter_sim::{NotchConfig, NotchMode};
    let throttle = n.mode == NotchMode::Throttle;
    let basis = NotchConfig {
        enabled: n.enabled,
        mode: n.mode,
        ref_val: n.ref_val,
        opts: n.opts,
        esc_mask: n.esc_mask,
        freq_hz: if throttle { 1.0 } else { n.freq_hz },
        ..Default::default()
    };
    (basis, if throttle { n.freq_hz } else { 1.0 })
}

fn scaled(tr: &Track, k: f64) -> Track {
    let mut tr = tr.clone();
    if let Ok(Some(t)) = &mut tr {
        t.sources.iter_mut().flatten().for_each(|v| *v *= k);
    }
    tr
}

/// The slew-limited timelines of a setup's dynamic notches.
fn build_timelines(filter: &FilterConfig, bank: &FilterBank, tracks: &Tracks, loop_hz: f64) -> Timelines {
    let of = |((hn, tr), cfg): ((&Option<crate::filter_sim::HarmonicNotch>, &Track), &NotchConfig)| {
        let (Some(hn), Ok(Some(tr))) = (hn, tr) else { return None };
        Some(hn.timeline(tr, crate::filter_sim::notch_update_hz(cfg, loop_hz)))
    };
    bank.notches.iter().zip(&tracks.notches).zip(&filter.notches).map(of).collect()
}

/// How to get something to simulate when every series was logged after the vehicle's
/// filters: the logging option that records them before (`INS_LOG_BAT_OPT` bits: 1 =
/// after filtering, 2 = before and after; `INS_RAW_LOG_OPT` bit 3 = before and after).
/// `pre_tables`: the log's gyro tables from before its filters; when it has some, the note
/// points at them instead.
fn all_post_note(sources: &[Source], pre_tables: &[String]) -> String {
    let base = |s: &Source| s.expr.split(['.', '[']).next().unwrap_or("").trim().to_string();
    let bases: Vec<String> = sources.iter().map(base).collect();
    if !pre_tables.is_empty() {
        format!(
            "This log has them: plot {} (Auto gyro picks them).",
            pre_tables.iter().take(3).map(|t| format!("{t}.GyrX")).collect::<Vec<_>>().join(", ")
        )
    } else if bases.iter().any(|b| b == "ISBG" || b == "ISBA") {
        "These batch samples were logged after filtering (INS_LOG_BAT_OPT bit 1). To simulate, log them \
         before filtering too: set INS_LOG_BAT_OPT bit 2 (add 4) for before and after."
            .into()
    } else if bases.iter().any(|b| b == "GYR" || b == "ACC") {
        "These raw IMU samples were logged after filtering (INS_RAW_LOG_OPT bit 2). To simulate, log them \
         before filtering too: set INS_RAW_LOG_OPT bit 3 (add 8) for before and after."
            .into()
    } else if bases.iter().any(|b| b == "IMU") {
        "IMU.Gyr* is the filtered gyro. To simulate, plot the samples from before filtering (GYR from raw \
         IMU logging, or ISBG batch samples): Auto gyro picks them when the log has them."
            .into()
    } else {
        "These series are from another log, or logged after filtering.".into()
    }
}

/// Which IMU a series comes from and whether it was logged before or after the gyro
/// filters, when its expression starts with an IMU sample table (`IMU`, `GYR`, `ISBG`).
fn source_stage(log: &logcore::Log, expr: &str) -> Option<(usize, FilterStage)> {
    let table = expr.split('.').next()?.trim();
    let t = log.messages.get(table)?;
    let inst = t.instance.unwrap_or(0).max(0) as usize;
    match t.base.as_str() {
        // IMU.Gyr* is the filtered gyro the controllers use.
        "IMU" => Some((inst, FilterStage::After)),
        "GYR" | "ISBG" => Some(log.imu_sample_source(&t.base, inst)),
        _ => None,
    }
}

/// Infer which rate-controller axis a gyro series expression measures, if any.
/// Only matches leading `GYR`/`ISBG`/`IMU` table references to `.GyrX`/`.GyrY`/`.GyrZ`
/// (ignoring non-gyro tables like `PIDR`/`RATE` and allowing trailing arithmetic such as `* 57.3`).
fn source_axis(expr: &str) -> Option<RatePidAxis> {
    let (table, rest) = expr.trim_start().split_once('.')?;
    let base = table.split('[').next()?.trim();
    if !matches!(base, "GYR" | "ISBG" | "IMU") {
        return None;
    }
    let field_end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    match &rest[..field_end] {
        "GyrX" => Some(RatePidAxis::Roll),
        "GyrY" => Some(RatePidAxis::Pitch),
        "GyrZ" => Some(RatePidAxis::Yaw),
        _ => None,
    }
}

/// Apply an axis's `NEF` notch magnitude to an already-folded spectrum, matching the order on
/// the vehicle (aliasing happens before the rate controller runs `NEF`).
fn apply_nef_to_folded(freq: &[f64], amp: &mut [f64], nef: Option<ControllerNotch>, rate_hz: f64) {
    let Some(n) = nef else { return };
    for (&f, a) in freq.iter().zip(amp.iter_mut()) {
        *a *= n.mag_sq(f, rate_hz).sqrt();
    }
}

fn sim_key(cx: &SimContext, spec_gen: u64) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    spec_gen.hash(&mut h);
    format!("{:?}", cx.filter).hash(&mut h);
    cx.fs.to_bits().hash(&mut h);
    cx.off.to_bits().hash(&mut h);
    cx.post.hash(&mut h);
    cx.tracks_key.hash(&mut h);
    cx.axes.hash(&mut h);
    format!("{:?}", cx.nefs).hash(&mut h);
    cx.rate_hz.to_bits().hash(&mut h);
    h.finish()
}

/// Keep the simulated spectra and the notch timelines current: collect a finished worker,
/// then start one when they are out of date. One runs at a time, so dragging a notch
/// recomputes as fast as the worker keeps up, showing the last result meanwhile.
fn ensure_sim(ctx: &egui::Context, st: &mut AppState, cx: &SimContext) {
    let ss = &mut st.spectrum;
    if let Some(rx) = &ss.sim_job {
        match rx.try_recv() {
            Ok(done) => {
                for (k, lk, t) in done.timelines {
                    ss.timelines.retain(|(k2, _, _)| *k2 != k);
                    ss.timelines.push((k, lk, t));
                }
                ss.sim = Some(done.sim);
                ss.sim_job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ss.sim_job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        }
    }
    // Timelines kept: this setup's, the log's own, and the newest (standing in while the
    // next is built).
    let keep = [Some(cx.tracks_key), cx.orig.as_ref().map(|o| o.key)];
    let newest = ss.timelines.last().map(|e| e.0);
    ss.timelines.retain(|(k, _, _)| keep.contains(&Some(*k)) || Some(*k) == newest);

    let key = sim_key(cx, ss.spec_gen);
    let have = |k: u64| ss.timelines.iter().any(|e| e.0 == k);
    let need_cur = !have(cx.tracks_key);
    let need_orig = cx.orig.as_ref().filter(|o| !have(o.key));
    if !need_cur && need_orig.is_none() && ss.sim.as_ref().is_some_and(|c| c.key == key) {
        return;
    }
    let Some(shown) = ss.shown.as_ref() else { return };
    let results = shown.results.clone();
    let spec_gen = ss.spec_gen;
    let mut builds: Vec<(u64, FilterConfig, FilterBank, Arc<Tracks>)> = Vec::new();
    builds.push((cx.tracks_key, cx.filter.clone(), cx.bank.clone(), cx.tracks.clone()));
    if let Some(o) = need_orig {
        builds.push((o.key, o.filter.clone(), o.bank.clone(), o.tracks.clone()));
    }
    // This setup's own, which may have been collected just above: `cx.tl` can still be the
    // one standing in for it.
    let cur_tl = ss.timelines.iter().find(|e| e.0 == cx.tracks_key).map(|e| e.2.clone());
    let (log_key, loop_hz, fs, off, post) = (cx.log_key, cx.loop_hz, cx.fs, cx.off, cx.post.clone());
    let (axes, nefs, rate_hz) = (cx.axes.clone(), cx.nefs, cx.rate_hz);
    let (filter, bank) = (cx.filter.clone(), cx.bank.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    let failed_keys: Vec<u64> = builds.iter().map(|b| b.0).collect();
    std::thread::spawn(move || {
        let done = crate::util::guarded("The filter simulation", || {
            let mut timelines = Vec::new();
            let mut cur = cur_tl;
            for (k, f, b, tr) in &builds {
                if *k == builds[0].0 && cur.is_some() {
                    continue;
                }
                let t = Arc::new(build_timelines(f, b, tr, loop_hz));
                if *k == builds[0].0 {
                    cur = Some(t.clone());
                }
                timelines.push((*k, log_key, t));
            }
            let tl = cur.unwrap_or_default();
            let (amps, gyro_amps, gains) =
                simulate(&results, &post, &axes, nefs, rate_hz, &filter, &bank, &tl, fs, off);
            Ok(SimDone { timelines, sim: SimCache { key, spec_gen, amps, gyro_amps, gains } })
        });
        // A failure still answers (with nothing simulated), so it isn't retried every frame.
        let done = done.unwrap_or_else(|_| SimDone {
            timelines: failed_keys.into_iter().map(|k| (k, log_key, Arc::default())).collect(),
            sim: SimCache { key, spec_gen, amps: Vec::new(), gyro_amps: Vec::new(), gains: Vec::new() },
        });
        let _ = tx.send(done);
        ctx.request_repaint();
    });
    ss.sim_job = Some(rx);
}

/// The shown spectra after the simulated filters: per source, the filtered amplitude (gyro + NEF),
/// the gyro-only amplitude (for folding aliased spectra before applying NEF), and each time block's gain.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn simulate(
    results: &[Result<Spectrum, String>],
    post: &[bool],
    axes: &[Option<RatePidAxis>],
    nefs: [Option<ControllerNotch>; 3],
    rate_hz: f64,
    filter: &FilterConfig,
    bank: &FilterBank,
    tl: &Timelines,
    fs: f64,
    off: f64,
) -> (Vec<Option<Vec<f64>>>, Vec<Option<Vec<f64>>>, Vec<Option<Vec<Vec<f32>>>>) {
    let fixed = static_of(filter, bank);
    let mut amps = Vec::new();
    let mut gyro_amps = Vec::new();
    let mut gains = Vec::new();
    for (k, r) in results.iter().enumerate() {
        let (Ok(sp), false) = (r, post.get(k).copied().unwrap_or(false)) else {
            amps.push(None);
            gyro_amps.push(None);
            gains.push(None);
            continue;
        };
        let z: Vec<ZTerms> = sp.freq.iter().map(|&f| ZTerms::new(f, fs)).collect();
        let nef_gain: Option<Vec<f64>> = axes
            .get(k)
            .copied()
            .flatten()
            .and_then(|ax| nefs[ax.index()])
            .map(|n| sp.freq.iter().map(|&f| n.mag_sq(f, rate_hz)).collect());
        let gain_at = |times: &[f64]| {
            let times: Vec<f64> = times.iter().map(|t| t - off).collect();
            gyro_gain(bank, &fixed, tl, &z, &times)
        };
        let mut g: Vec<Vec<f32>> = if tl.iter().all(Option::is_none) {
            // Static filters: one response for every block.
            let one = gain_at(&[0.0]);
            vec![one; sp.blocks.len()]
        } else {
            use rayon::prelude::*;
            sp.blocks
                .par_iter()
                .map(|b| {
                    // Up to three times spread over the block, so a long block still sees the
                    // notch move.
                    let n = b.times.len();
                    let pick: Vec<f64> =
                        if n <= 3 { b.times.clone() } else { vec![b.times[0], b.times[n / 2], b.times[n - 1]] };
                    gain_at(&pick)
                })
                .collect()
        };
        let mut pw_gyro = vec![0.0f64; sp.freq.len()];
        for (b, gb) in sp.blocks.iter().zip(&g) {
            for (i, p) in pw_gyro.iter_mut().enumerate() {
                *p += b.power[i] as f64 * gb[i] as f64;
            }
        }
        let gyro_amp = sp.amp_from_power(&pw_gyro);
        let amp = if let Some(ng) = &nef_gain {
            for gb in &mut g {
                for (gv, &nf) in gb.iter_mut().zip(ng) {
                    *gv = (*gv as f64 * nf) as f32;
                }
            }
            gyro_amp.iter().zip(ng).map(|(&a, &nf)| a * nf.sqrt()).collect()
        } else {
            gyro_amp.clone()
        };
        amps.push(Some(amp));
        gyro_amps.push(Some(gyro_amp));
        gains.push(Some(g));
    }
    (amps, gyro_amps, gains)
}

/// The gyro filters' `|H|²` at the frequencies `z`, averaged over `times` (log time):
/// dynamic notches where their timelines have them, `fixed` ones at `FREQ`.
fn gyro_gain(bank: &FilterBank, fixed: &[Vec<ActiveNotch>], tl: &Timelines, z: &[ZTerms], times: &[f64]) -> Vec<f32> {
    let mut acc = vec![0.0f64; z.len()];
    for &t in times {
        let on: Vec<&[ActiveNotch]> = fixed
            .iter()
            .enumerate()
            .map(|(i, at_freq)| tl.get(i).and_then(Option::as_ref).map_or(at_freq.as_slice(), |tl| tl.at(t)))
            .collect();
        let bq = bank.biquads_of(&on);
        acc.iter_mut().zip(z).for_each(|(a, z)| *a += cascade_mag_sq(&bq, z));
    }
    let inv = 1.0 / times.len().max(1) as f64;
    acc.iter().map(|a| (*a * inv) as f32).collect()
}

/// Per notch, the notches running with it at `FREQ`.
fn static_of(filter: &FilterConfig, bank: &FilterBank) -> Vec<Vec<ActiveNotch>> {
    let at = |(hn, cfg): (&Option<crate::filter_sim::HarmonicNotch>, &NotchConfig)| {
        hn.as_ref().map_or(Vec::new(), |n| n.active(&[cfg.freq_hz]))
    };
    bank.notches.iter().zip(&filter.notches).map(at).collect()
}

/// Notches for the Bode plot and phase-lag readout: where tracked notches were at the
/// plot cursor (after slew limiting) when the cursor is in the tracked range, else at `FREQ`.
fn bode_notches(cx: &SimContext, cursor: Option<f64>) -> Vec<Vec<ActiveNotch>> {
    notches_at(&cx.filter, &cx.bank, cx.tl.as_deref(), cx.off, cursor)
}

fn notches_at(
    filter: &FilterConfig,
    bank: &FilterBank,
    tl: Option<&Timelines>,
    off: f64,
    cursor: Option<f64>,
) -> Vec<Vec<ActiveNotch>> {
    let mut on = static_of(filter, bank);
    if let (Some(tl), Some(c)) = (tl, cursor) {
        for (on, tl) in on.iter_mut().zip(tl) {
            if let Some(tl) = tl.as_ref().filter(|tl| tl.covers(c - off)) {
                *on = tl.at(c - off).to_vec();
            }
        }
    }
    on
}

/// The log's own filters at the cursor, when the edited ones differ from them.
fn orig_biquads(cx: &SimContext, cursor: Option<f64>) -> Option<Vec<crate::filter_sim::Biquad>> {
    let o = cx.orig.as_ref()?;
    Some(o.bank.biquads_of(&notches_at(&o.filter, &o.bank, o.tl.as_deref(), cx.off, cursor)))
}

fn bode_biquads(cx: &SimContext, cursor: Option<f64>) -> Vec<crate::filter_sim::Biquad> {
    cx.bank.biquads_of(&bode_notches(cx, cursor))
}

/// The median of each tracked source over the range.
fn median_centers(tr: &Tracking) -> Vec<f64> {
    tr.sources
        .iter()
        .filter_map(|s| {
            let mut v: Vec<f64> = s.iter().copied().filter(|x| x.is_finite()).collect();
            if v.is_empty() {
                return None;
            }
            v.sort_by(f64::total_cmp);
            Some(v[v.len() / 2])
        })
        .collect()
}

/// The notches' controls: a row for each that is on, and one row for all that are off.
fn notch_rows<'a>(ui: &mut egui::Ui, notches: &mut [NotchConfig], track: impl Fn(usize) -> &'a Track) {
    // As they were before this frame's clicks, so none is drawn in both places.
    let on: Vec<bool> = notches.iter().map(|n| n.enabled).collect();
    let label = |i: usize| format!("Notch {}", i + 1);
    for (i, n) in notches.iter_mut().enumerate().filter(|(i, _)| on[*i]) {
        ui.horizontal_wrapped(|ui| notch_controls(ui, &label(i), NOTCH_PREFIXES[i], n, track(i)));
    }
    if on.contains(&false) {
        ui.horizontal_wrapped(|ui| {
            for (i, n) in notches.iter_mut().enumerate().filter(|(i, _)| !on[*i]) {
                ui.checkbox(&mut n.enabled, label(i)).on_hover_text(format!("{}_ENABLE", NOTCH_PREFIXES[i]));
            }
        });
    }
}

fn notch_controls(ui: &mut egui::Ui, label: &str, prefix: &str, n: &mut NotchConfig, track: &Track) {
    ui.checkbox(&mut n.enabled, RichText::new(label).strong()).on_hover_text(format!("{prefix}_ENABLE"));
    if !n.enabled {
        return;
    }
    egui::ComboBox::from_id_salt(("notch-mode", prefix))
        .width(96.0)
        .selected_text(n.mode.label())
        .show_ui(ui, |ui| {
            for m in NotchMode::ALL {
                ui.selectable_value(&mut n.mode, m, m.label());
            }
        })
        .response
        .on_hover_text(format!("{prefix}_MODE: what moves the notch in flight"));
    ui.add(egui::DragValue::new(&mut n.freq_hz).range(1.0..=1000.0).speed(0.5).prefix("at ").suffix(" Hz"))
        .on_hover_text(format!(
            "{prefix}_FREQ: center frequency. For throttle tracking, the center at hover throttle (REF); \
             for other modes, the lowest the notch goes (with FM_RAT)."
        ));
    ui.add(egui::DragValue::new(&mut n.bw_hz).range(1.0..=500.0).speed(0.5).prefix("width ").suffix(" Hz"))
        .on_hover_text(format!("{prefix}_BW: bandwidth at FREQ; harmonics get proportionally wider"));
    ui.add(egui::DragValue::new(&mut n.att_db).range(1.0..=100.0).speed(0.5).prefix("depth ").suffix(" dB"))
        .on_hover_text(format!("{prefix}_ATT: attenuation at the center"));
    let on: Vec<String> = (0..crate::filter_sim::MAX_HARMONICS)
        .filter(|b| n.harmonics & (1 << b) != 0)
        .map(|b| (b + 1).to_string())
        .collect();
    let summary = if on.is_empty() { "none".to_string() } else { on.join(", ") };
    crate::plot::toolbar_menu(ui, true, &format!("harmonics {summary}"), |ui| {
        ui.label(RichText::new(format!("{prefix}_HMNCS: notches at these multiples of the center")).small().weak());
        egui::Grid::new(("hmncs", prefix)).show(ui, |ui| {
            for bit in 0..crate::filter_sim::MAX_HARMONICS {
                let mut set = n.harmonics & (1 << bit) != 0;
                if ui.checkbox(&mut set, format!("{}×", bit + 1)).changed() {
                    n.harmonics ^= 1 << bit;
                }
                if bit % 4 == 3 {
                    ui.end_row();
                }
            }
        });
    })
    .on_hover_text(format!("{prefix}_HMNCS"));
    let mut comp = n.composite();
    egui::ComboBox::from_id_salt(("notch-comp", prefix))
        .width(64.0)
        .selected_text(match comp {
            2 => "double",
            3 => "triple",
            5 => "quintuple",
            _ => "single",
        })
        .show_ui(ui, |ui| {
            for (v, l) in [(1u8, "single"), (2, "double"), (3, "triple"), (5, "quintuple")] {
                ui.selectable_value(&mut comp, v, l);
            }
        })
        .response
        .on_hover_text(format!(
            "{prefix}_OPTS bits 0/4/6: several notches per harmonic, each narrower, for a wider, deeper cut"
        ));
    if comp != n.composite() {
        n.set_composite(comp);
    }
    if n.mode != NotchMode::Fixed {
        let r = egui::DragValue::new(&mut n.ref_val).range(0.0..=10.0).speed(0.01).prefix("REF ");
        ui.add(r).on_hover_text(format!(
            "{prefix}_REF: throttle mode — the hover throttle at FREQ; RPM/ESC modes — scale on the measured speed. \
             0 keeps the notch fixed at FREQ."
        ));
        ui.add(egui::DragValue::new(&mut n.fm_rat).range(0.1..=1.0).speed(0.01).prefix("min ×")).on_hover_text(
            format!(
                "{prefix}_FM_RAT: lowest center as a fraction of FREQ. Below it the notch fades out, and it is \
                 off under a quarter of it."
            ),
        );
        let mut multi = n.has_opt(crate::filter_sim::opts::MULTI_SOURCE);
        if matches!(n.mode, NotchMode::Esc | NotchMode::DynamicFft | NotchMode::Throttle)
            && ui
                .checkbox(&mut multi, "per motor")
                .on_hover_text(format!("{prefix}_OPTS bit 1: one notch per motor (ESC) or per noise peak (FFT)"))
                .changed()
        {
            n.opts ^= crate::filter_sim::opts::MULTI_SOURCE;
        }
        let mut low = n.has_opt(crate::filter_sim::opts::LOW_AS_MIN);
        if ui
            .checkbox(&mut low, "hold at min")
            .on_hover_text(format!(
                "{prefix}_OPTS bit 5: below the minimum, hold the notch there instead of fading it out"
            ))
            .changed()
        {
            n.opts ^= crate::filter_sim::opts::LOW_AS_MIN;
        }
    }
    match track {
        Ok(Some(tr)) => {
            let text = format!("follows {}", tr.label);
            let r = ui.label(RichText::new(text).small().weak());
            if let Some(note) = &tr.note {
                r.on_hover_text(note);
                let h = ui.text_style_height(&egui::TextStyle::Small);
                crate::util::warn_icon(ui, h).on_hover_text(note);
            }
        }
        Ok(None) if n.mode != NotchMode::Fixed && n.ref_val == 0.0 => {
            ui.label(RichText::new("fixed (REF = 0)").small().weak());
        }
        Ok(None) => {}
        Err(e) => {
            ui.label(RichText::new(format!("held at FREQ: {e}")).small().color(ui.visuals().warn_fg_color));
        }
    }
}

/// A compared log's color: the same hue, nearer gray, so the two logs tell apart.
fn muted(c: Color32) -> Color32 {
    let m = |v: u8| ((v as f32) * 0.55 + 128.0 * 0.45).round() as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

fn auto_gyro_sources(log_id: LogId, log: &logcore::Log, axis: GyroAxis) -> Vec<Source> {
    use logcore::FilterStage::After;
    use std::collections::BTreeMap;
    let mut found: BTreeMap<(usize, bool), String> = BTreeMap::new();
    for base in ["ISBG", "GYR"] {
        for t in log.messages.values().filter(|t| t.base == base && t.has_num("GyrX")) {
            let inst = t.instance.unwrap_or(0).max(0) as usize;
            let (imu, stage) = log.imu_sample_source(base, inst);
            let key = (imu, stage == After);
            if base == "GYR" || !found.contains_key(&key) {
                found.insert(key, t.name.clone());
            }
        }
    }
    let imu_idx = found.keys().next().map(|&(i, _)| i);
    let axes: &[(&str, &str)] = match axis {
        GyroAxis::Roll => &[("GyrX", "Roll")],
        GyroAxis::Pitch => &[("GyrY", "Pitch")],
        GyroAxis::Yaw => &[("GyrZ", "Yaw")],
        GyroAxis::All => &[("GyrX", "Roll"), ("GyrY", "Pitch"), ("GyrZ", "Yaw")],
    };
    let mut out = Vec::new();
    let colors = [
        Color32::from_rgb(237, 135, 150),
        Color32::from_rgb(138, 173, 244),
        Color32::from_rgb(166, 218, 149),
        Color32::from_rgb(245, 169, 127),
        Color32::from_rgb(198, 160, 246),
        Color32::from_rgb(139, 213, 202),
    ];
    let mut ci = 0usize;
    if let Some(imu) = imu_idx {
        if let Some(pre) = found.get(&(imu, false)) {
            for &(col, label) in axes {
                out.push(Source {
                    log: log_id,
                    expr: format!("{pre}.{col}"),
                    name: format!("{label} (pre)"),
                    color: colors[ci % colors.len()],
                });
                ci += 1;
            }
        }
        if let Some(post) = found.get(&(imu, true)) {
            for &(col, label) in axes {
                out.push(Source {
                    log: log_id,
                    expr: format!("{post}.{col}"),
                    name: format!("{label} (post, logged)"),
                    color: colors[ci % colors.len()],
                });
                ci += 1;
            }
        }
    } else if let Some(t) = log.messages.get("IMU").or_else(|| log.messages.get("IMU[0]")) {
        for &(col, label) in axes {
            if t.has_num(col) {
                out.push(Source {
                    log: log_id,
                    expr: format!("{}.{col}", t.name),
                    name: format!("{label} ({})", t.name),
                    color: colors[ci % colors.len()],
                });
                ci += 1;
            }
        }
    }
    out
}

/// Whether any of `sources` is from a log receiving live.
fn any_live(st: &AppState, sources: &[Source]) -> bool {
    sources.iter().any(|s| st.log(s.log).is_some_and(|l| l.is_live()))
}

/// Bring the shown spectra up to `key`: collect a finished job, and start a new one once
/// the wanted range has held still for `SETTLE` (at once when nothing is shown or running).
fn update(ctx: &egui::Context, st: &mut AppState, key: CacheKey, sources: &[Source], range: (f64, f64)) {
    let ss = &mut st.spectrum;
    if let Some((_, rx)) = &ss.job {
        match rx.try_recv() {
            Ok(done) => {
                ss.shown = Some(done);
                ss.spec_gen += 1;
                ss.job = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => ss.job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
    let shown = ss.shown.as_ref().is_some_and(|c| c.key == key);
    let running = ss.job.as_ref().is_some_and(|j| j.0 == key);
    if shown || running {
        ss.wanted = None;
        return;
    }
    let now = std::time::Instant::now();
    let since = match &ss.wanted {
        Some((k, t)) if *k == key => *t,
        _ => {
            ss.wanted = Some((key.clone(), now));
            now
        }
    };
    let waited = now.duration_since(since);
    // At once only for the first job: while one runs, a new one waits for the key to settle
    // (one per pause in panning, not one per frame).
    if (ss.shown.is_some() || ss.job.is_some()) && waited < SETTLE {
        // Live data never settles: a new one at intervals instead, once the last is done.
        let live = any_live(st, sources);
        let ss = &st.spectrum;
        let since_start = ss.started.map_or(LIVE_EVERY, |t| now.duration_since(t));
        if !live || ss.job.is_some() || since_start < LIVE_EVERY {
            ctx.request_repaint_after(SETTLE - waited);
            return;
        }
    }
    // Fields not read from the log yet are read on a worker first (which repaints when
    // done): evaluating them here would decode them on this thread. Each is asked, so all
    // are read at once.
    let reading = sources.iter().filter(|s| st.log(s.log).is_some_and(|l| !l.ready(&s.expr, ctx))).count() > 0;
    if reading {
        return;
    }
    let ss = &mut st.spectrum;
    // The series' data (evaluated here, shared with the plots), then the FFTs off this thread.
    let seg = ss.opts.segment;
    // Each series' time to analyze: the range, or with a filter its stretches in it.
    let spans: Vec<Vec<(f64, f64)>> = sources
        .iter()
        .map(|s| crate::time_filter::within(crate::time_filter::spans(st, s.log).as_deref(), range))
        .collect();
    let data: Vec<Result<Arc<crate::state::CachedSeries>, String>> = sources
        .iter()
        .map(|s| st.log_mut(s.log).ok_or_else(|| "log closed".to_string()).and_then(|l| l.series(&s.expr)))
        .collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let (job_key, sources, ctx) = (key.clone(), sources.to_vec(), ctx.clone());
    std::thread::spawn(move || {
        let results = crate::util::guarded("The spectrum", || {
            Ok(data
                .iter()
                .zip(&spans)
                .map(|(d, spans)| {
                    d.as_ref().map_err(Clone::clone).and_then(|cs| {
                        if spans.is_empty() {
                            return Err("the filter hides all of this range".to_string());
                        }
                        spectrum_spans(&cs.time, &cs.values, spans, seg)
                    })
                })
                .collect())
        })
        .unwrap_or_else(|e| sources.iter().map(|_| Err(e.clone())).collect());
        let _ = tx.send(Computed { key: job_key, sources, range, results: Arc::new(results) });
        ctx.request_repaint();
    });
    let ss = &mut st.spectrum;
    ss.job = Some((key, rx));
    ss.started = Some(now);
    ss.wanted = None;
}

/// The most time blocks a spectrum keeps (consecutive segments are pooled to fit).
const MAX_BLOCKS: usize = 256;

/// The amplitude spectrum of the samples with `t0 <= time <= t1`: resampled evenly at the
/// median sample rate (linear interpolation), mean removed, then Welch's average over
/// Hann-windowed segments of `segment` samples (half overlapping).
///
/// The median time between samples (`t` increasing): the step to resample them at.
pub(crate) fn median_step(t: &[f64]) -> Option<f64> {
    let mut dt: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0.0).collect();
    if dt.is_empty() {
        return None;
    }
    let mid = dt.len() / 2;
    Some(*dt.select_nth_unstable_by(mid, f64::total_cmp).1)
}

/// Runs of samples (`t` increasing) split at gaps of more than 4 steps, each as its first
/// and last index and its sample count resampled at `step`. `None` past `max_total`
/// samples in all: counted in floating point first, so a tiny step (or a huge span) cannot
/// overflow.
pub(crate) fn even_runs(t: &[f64], step: f64, max_total: f64) -> Option<Vec<(usize, usize, usize)>> {
    let gap = 4.0 * step;
    let mut runs = Vec::new();
    let mut total = 0.0;
    let mut first = 0;
    for i in 1..=t.len() {
        if i == t.len() || t[i] - t[i - 1] > gap {
            // Rounded: a burst whose rate is a hair above the median must not lose its
            // last sample (and with it a whole segment).
            let n = ((t[i - 1] - t[first]) / step).round() + 1.0;
            total += n;
            if total.is_nan() || total > max_total {
                return None;
            }
            runs.push((first, i - 1, n as usize));
            first = i;
        }
    }
    Some(runs)
}

/// `runs` (from [`even_runs`]) split where a span's samples start (`starts`, indices into
/// `t`), so that no run, and no segment, crosses from one span into the next.
fn split_runs(runs: Vec<(usize, usize, usize)>, starts: &[usize], t: &[f64], step: f64) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::with_capacity(runs.len() + starts.len());
    let count = |a: usize, b: usize| ((t[b] - t[a]) / step).round() as usize + 1;
    for (a, b, n) in runs {
        let mut first = a;
        // `starts` repeats an index where a span had no samples: only real splits count.
        for &s in starts.iter().filter(|&&s| s > a && s <= b) {
            if s <= first {
                continue;
            }
            out.push((first, s - 1, count(first, s - 1)));
            first = s;
        }
        out.push(if first == a { (a, b, n) } else { (first, b, count(first, b)) });
    }
    out
}

/// One run from [`even_runs`] of `v` resampled at `step` (linear interpolation), into `out`.
pub(crate) fn resample_run(t: &[f64], v: &[f64], (a, b, n): (usize, usize, usize), step: f64, out: &mut Vec<f64>) {
    out.clear();
    let mut j = a;
    for k in 0..n {
        let x = t[a] + k as f64 * step;
        while j + 1 < b && t[j + 1] <= x {
            j += 1;
        }
        let f = if b > j { ((x - t[j]) / (t[j + 1] - t[j])).clamp(0.0, 1.0) } else { 0.0 };
        let next = if b > j { v[j + 1] } else { v[j] };
        out.push(v[j] + (next - v[j]) * f);
    }
}

/// A gap (more than a few sample steps without data) splits the samples into runs that are
/// analyzed separately and averaged together, so bursts such as IMU batch samples give the
/// spectrum of what was sampled, not of straight lines drawn across the gaps. If no run is
/// as long as a segment, the longest runs are analyzed whole, padded with zeros to a power
/// of two.
///
/// Segment powers are also kept in up to [`MAX_BLOCKS`] time blocks, for the spectrogram and
/// for filtering the spectrum with time-varying filters.
pub fn spectrum(time: &[f64], values: &[f64], t0: f64, t1: f64, segment: usize) -> Result<Spectrum, String> {
    spectrum_spans(time, values, &[(t0, t1)], segment)
}

/// [`spectrum`] over the samples in any of `spans` (sorted, not overlapping: a mode
/// filter's stretches). Each span is analyzed apart, as a gap is: no segment straddles
/// the time between them.
pub fn spectrum_spans(time: &[f64], values: &[f64], spans: &[(f64, f64)], segment: usize) -> Result<Spectrum, String> {
    let time = &time[..time.len().min(values.len())];
    // Valid samples in time order (a time going backwards, or repeating, is dropped), and
    // where each span's samples start.
    let mut t: Vec<f64> = Vec::new();
    let mut v: Vec<f64> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    for &(t0, t1) in spans {
        let i0 = time.partition_point(|&t| t < t0);
        let i1 = time.partition_point(|&t| t <= t1);
        starts.push(t.len());
        for i in i0..i1 {
            if values[i].is_finite() && time[i].is_finite() && t.last().is_none_or(|&last| time[i] > last) {
                t.push(time[i]);
                v.push(values[i]);
            }
        }
    }
    let (t0, t1) = match (spans.first(), spans.last()) {
        (Some(a), Some(b)) => (a.0, b.1),
        _ => return Err("too few samples in this range".into()),
    };
    if t.len() < 16 {
        return Err("too few samples in this range".into());
    }
    let step = median_step(&t).ok_or("no time between samples")?;
    let runs = even_runs(&t, step, 4_000_000.0).ok_or("too many samples: zoom in to a shorter time range")?;
    let runs = split_runs(runs, &starts, &t, step);
    let longest = runs.iter().map(|r| r.2).max().unwrap_or(0);
    if longest < 16 {
        return Err("too few samples without a gap in this range".into());
    }
    // Window length and FFT size: a full segment; or, with no run that long, the whole of
    // the longest runs, padded. "Longest" allows for clock drift: bursts of one length can
    // differ by a sample or two, and the window is the shortest of those within 2%.
    let (win_len, seg) = if longest >= segment {
        (segment, segment)
    } else {
        let near = runs.iter().map(|r| r.2).filter(|&n| n as f64 >= 0.98 * longest as f64).min().unwrap_or(longest);
        (near, longest.next_power_of_two())
    };
    let window: Vec<f64> =
        (0..win_len).map(|k| 0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / win_len as f64).cos()).collect();
    let gain: f64 = window.iter().sum();
    let enbw = seg as f64 * window.iter().map(|w| w * w).sum::<f64>() / (gain * gain);
    let bins = seg / 2 + 1;
    let mut power = vec![0.0; bins];
    let mut used_runs = 0;
    let hop = (win_len / 2).max(1);
    let mut segs: Vec<Segment> = Vec::new();
    let (mut re, mut im) = (vec![0.0; seg], vec![0.0; seg]);
    let mut even = Vec::new();
    for (run, &(a, b, n)) in runs.iter().enumerate() {
        if n < win_len {
            continue; // shorter than a window: too short to say anything at these frequencies
        }
        // This run resampled evenly, its mean removed.
        resample_run(&t, &v, (a, b, n), step, &mut even);
        let mean = even.iter().sum::<f64>() / n as f64;
        even.iter_mut().for_each(|x| *x -= mean);
        used_runs += 1;
        let mut start = 0;
        while start + win_len <= n {
            re.iter_mut().for_each(|x| *x = 0.0);
            im.iter_mut().for_each(|x| *x = 0.0);
            for (k, w) in window.iter().enumerate() {
                re[k] = even[start + k] * w;
            }
            fft(&mut re, &mut im);
            let mut col = Vec::with_capacity(bins);
            for (b, p) in power.iter_mut().enumerate() {
                let pwr = re[b] * re[b] + im[b] * im[b];
                *p += pwr;
                col.push(pwr as f32);
            }
            let t_center = t[a] + (start as f64 + 0.5 * win_len as f64) * step;
            segs.push(Segment { t: t_center, run, power: col });
            if win_len < segment {
                break; // a whole run, once
            }
            start += hop;
        }
    }
    let segments = segs.len();
    // Time covered by any segment, counted once (they overlap), over the part of the range
    // the series spans.
    let usable = {
        let first = time.iter().copied().find(|x| x.is_finite());
        let last = time.iter().rev().copied().find(|x| x.is_finite());
        let (start, end) = (t0.max(first.unwrap_or(t0)), t1.min(last.unwrap_or(t1)));
        let half_win = 0.5 * win_len as f64 * step;
        let mut covered = 0.0;
        let mut to = start;
        for tc in segs.iter().map(|s| s.t) {
            let (a, b) = ((tc - half_win).max(to), (tc + half_win).min(end));
            if b > a {
                covered += b - a;
                to = b;
            }
        }
        // Over the time analyzed: the spans' time within the series.
        let analyzed: f64 = spans.iter().map(|s| (s.1.min(end) - s.0.max(start)).max(0.0)).sum();
        (analyzed > 0.0).then(|| (covered / analyzed).clamp(0.0, 1.0))
    };
    // Pool consecutive segments of one run into at most MAX_BLOCKS blocks. A block covers
    // its segments' centers plus half a hop either side (half the window for a whole-run
    // segment), so blocks of continuous data touch and gaps between bursts stay empty.
    let per_block = segments.div_ceil(MAX_BLOCKS).max(1);
    let half = if win_len < segment { win_len } else { hop } as f64 * step * 0.5;
    let mut blocks: Vec<Block> = Vec::new();
    for Segment { t: tc, run, power: col } in &segs {
        let (tc, run) = (*tc, *run);
        match blocks.last_mut() {
            Some(bl) if bl.run == run && bl.times.len() < per_block => {
                bl.times.push(tc);
                bl.t1 = tc + half;
                bl.power.iter_mut().zip(col).for_each(|(p, c)| *p += c);
            }
            _ => blocks.push(Block { t0: tc - half, t1: tc + half, times: vec![tc], run, power: col.clone() }),
        }
    }
    let rate = 1.0 / step;
    let freq = (0..bins).map(|b| b as f64 * rate / seg as f64).collect();
    let mut sp = Spectrum {
        freq,
        amp: Vec::new(),
        rate,
        segments,
        samples: t.len(),
        runs: used_runs,
        blocks,
        segs,
        seg,
        gain,
        enbw,
        usable,
    };
    sp.amp = sp.amp_from_power(&power);
    Ok(sp)
}

impl Spectrum {
    /// RMS of the signal (its mean left out) from `amp`, amplitudes in this spectrum's bins
    /// (its own, or a filtered copy). By Parseval over the FFT's bins: each bin between DC
    /// and Nyquist holds amplitude²/2 of a sine, Nyquist's amplitude is not doubled, and the
    /// sum is divided by the window's noise bandwidth.
    pub fn noise_rms(&self, amp: &[f64]) -> f64 {
        let nyq = self.seg / 2;
        let power: f64 = amp.iter().enumerate().skip(1).map(|(b, &a)| if b == nyq { a * a } else { a * a / 2.0 }).sum();
        (power / self.enbw.max(1e-12)).sqrt()
    }

    /// Single-sided amplitude from power summed over all segments: a sine of amplitude A
    /// peaks at A (DC and Nyquist aren't doubled).
    pub fn amp_from_power(&self, power: &[f64]) -> Vec<f64> {
        self.amp_from(power, self.segments)
    }

    fn amp_from(&self, power: &[f64], count: usize) -> Vec<f64> {
        power
            .iter()
            .enumerate()
            .map(|(b, p)| {
                let a = (p / count.max(1) as f64).sqrt() / self.gain;
                if b == 0 || b == self.seg / 2 {
                    a
                } else {
                    2.0 * a
                }
            })
            .collect()
    }
}

/// A spectrogram ready to color: `height × width` values, row 0 at 0 Hz.
pub struct SpecGrid {
    pub t0: f64,
    pub t1: f64,
    /// Frequency at the top edge of the top row, Hz.
    pub f_top: f64,
    pub width: usize,
    pub height: usize,
    /// Amplitude (or, for [`SpecDisplay::Attenuation`], filter gain in dB); `NaN` where
    /// there is no data (between bursts).
    pub vals: Vec<f32>,
}

const SPEC_WIDTH: usize = 512;

/// A heatmap column from the power summed over `count` segments: the largest amplitude of the
/// bins in each row (narrow peaks stay visible).
fn amp_rows(sp: &Spectrum, power: &[f64], count: usize, height: usize) -> Vec<f32> {
    let mut out = vec![f32::NEG_INFINITY; height];
    for (i, a) in sp.amp_from(power, count).iter().enumerate() {
        let r = (i * height / power.len()).min(height - 1);
        out[r] = out[r].max(*a as f32);
    }
    out
}

/// A heatmap column from filter gains (`|H|²`): the mean over the bins in each row, in dB.
fn gain_rows(gain: &[f32], height: usize) -> Vec<f32> {
    let (mut out, mut n) = (vec![0.0f32; height], vec![0u32; height]);
    for (i, &g) in gain.iter().enumerate() {
        let r = (i * height / gain.len()).min(height - 1);
        out[r] += g;
        n[r] += 1;
    }
    out.iter_mut().zip(n).for_each(|(o, n)| *o = 10.0 * (*o / n.max(1) as f32).max(1e-12).log10());
    out
}

/// The spectrogram of `sp`'s time blocks, as logged, after the filters (`gains`: `|H|²` per
/// block and bin), or the filters' attenuation. `None` with fewer than two blocks.
fn spectrogram_grid(sp: &Spectrum, display: SpecDisplay, gains: Option<&[Vec<f32>]>) -> Option<SpecGrid> {
    if sp.blocks.len() < 2 {
        return None;
    }
    let bins = sp.freq.len();
    let height = bins.min(256);
    let width = SPEC_WIDTH;
    let t0 = sp.blocks.first()?.t0;
    let t1 = sp.blocks.last()?.t1;
    if t1.partial_cmp(&t0) != Some(std::cmp::Ordering::Greater) {
        return None;
    }
    // Each block's rows.
    let rows: Vec<Vec<f32>> = sp
        .blocks
        .iter()
        .enumerate()
        .map(|(k, b)| {
            let g = gains.as_ref().and_then(|g| g.get(k));
            match (display, g) {
                (SpecDisplay::Attenuation, Some(g)) => gain_rows(g, height),
                (SpecDisplay::Attenuation, None) => vec![f32::NAN; height],
                _ => {
                    let g = g.filter(|_| display == SpecDisplay::Filtered);
                    let power: Vec<f64> =
                        b.power.iter().enumerate().map(|(i, &p)| p as f64 * g.map_or(1.0, |g| g[i] as f64)).collect();
                    amp_rows(sp, &power, b.times.len(), height)
                }
            }
        })
        .collect();
    let ends: Vec<f64> = sp.blocks.iter().map(|b| b.t1).collect();
    let mut vals = vec![f32::NAN; width * height];
    for x in 0..width {
        let tc = t0 + (x as f64 + 0.5) / width as f64 * (t1 - t0);
        let k = ends.partition_point(|&e| e < tc);
        if !sp.blocks.get(k).is_some_and(|b| b.t0 <= tc) {
            continue;
        }
        for r in 0..height {
            vals[r * width + x] = rows[k][r];
        }
    }
    Some(SpecGrid { t0, t1, f_top: bins as f64 * sp.rate / sp.seg as f64, width, height, vals })
}

/// Color a spectrogram grid. Amplitudes use the color scale of `raw` (the as-logged grid),
/// so filtered peaks visibly darken; attenuation maps 0 to −40 dB.
fn spectrogram_image(grid: &SpecGrid, raw: &SpecGrid, db: bool, display: SpecDisplay) -> egui::ColorImage {
    let (w, h) = (grid.width, grid.height);
    let mut pixels = vec![Color32::from_gray(24); w * h];
    let val = |v: f32| if db { 20.0 * (v as f64).max(1e-6).log10() } else { v as f64 };
    let (lo, span) = if display == SpecDisplay::Attenuation {
        (0.0, 1.0)
    } else {
        let mut finite: Vec<f64> = raw.vals.iter().copied().filter(|v| v.is_finite()).map(val).collect();
        finite.sort_by(f64::total_cmp);
        let (lo, hi) = if finite.is_empty() {
            (0.0, 1.0)
        } else if db {
            (finite[finite.len() / 20], finite[finite.len() * 99 / 100])
        } else {
            (0.0, finite[finite.len() * 99 / 100])
        };
        (lo, (hi - lo).max(1e-9))
    };
    for r in 0..h {
        // Texture row 0 is at the top (f_top); grid row 0 is 0 Hz.
        let tex_r = h - 1 - r;
        for x in 0..w {
            let v = grid.vals[r * w + x];
            if !v.is_finite() {
                continue;
            }
            let norm = if display == SpecDisplay::Attenuation {
                (-(v as f64) / 40.0).clamp(0.0, 1.0)
            } else {
                ((val(v) - lo) / span).clamp(0.0, 1.0)
            };
            pixels[tex_r * w + x] = crate::util::turbo(norm);
        }
    }
    egui::ColorImage::new([w, h], pixels)
}

/// In-place radix-2 FFT; the length must be a power of two.
pub(crate) fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -std::f64::consts::TAU / len as f64;
        let (wr, wi) = (ang.cos(), ang.sin());
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (s + k, s + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr * wr - ci * wi, cr * wi + ci * wr);
            }
        }
        len <<= 1;
    }
}

/// The Spectrum pane's view options kept between sessions (not the filter simulation, its held range or a comparison: those belong to a tuning session's logs).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    mode: ViewMode,
    source_mode: SourceMode,
    gyro_axis: GyroAxis,
    spec_display: SpecDisplay,
    segment: usize,
    db: bool,
    log_freq: bool,
    bode_db: bool,
    bode_unwrap: bool,
    bode_components: bool,
    pid_axis: RatePidAxis,
    pid_post_filter: bool,
    rpm: bool,
    logged_notches: bool,
    campbell_notches: bool,
    alias: Alias,
}

impl Default for Prefs {
    fn default() -> Self {
        SpectrumState::default().prefs()
    }
}

impl SpectrumState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        let o = &self.opts;
        Prefs {
            mode: o.mode,
            source_mode: o.source_mode,
            gyro_axis: o.gyro_axis,
            spec_display: o.spec_display,
            segment: o.segment,
            db: o.db,
            log_freq: o.log_freq,
            bode_db: o.bode_db,
            bode_unwrap: o.bode_unwrap,
            bode_components: o.bode_components,
            pid_axis: o.pid_axis,
            pid_post_filter: o.pid_post_filter,
            rpm: o.rpm,
            logged_notches: o.logged_notches,
            campbell_notches: o.campbell_notches,
            alias: o.alias,
        }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        let o = &mut self.opts;
        o.mode = p.mode;
        o.source_mode = p.source_mode;
        o.gyro_axis = p.gyro_axis;
        o.spec_display = p.spec_display;
        // One the menu offers.
        if SEGMENTS.contains(&p.segment) {
            o.segment = p.segment;
        }
        o.db = p.db;
        o.log_freq = p.log_freq;
        o.bode_db = p.bode_db;
        o.bode_unwrap = p.bode_unwrap;
        o.bode_components = p.bode_components;
        o.pid_axis = p.pid_axis;
        o.pid_post_filter = p.pid_post_filter;
        o.rpm = p.rpm;
        o.logged_notches = p.logged_notches;
        o.campbell_notches = p.campbell_notches;
        o.alias = p.alias;
    }
}

#[cfg(test)]
mod tests {

    /// Parameter mode: a file with INS_GYRO_RATE alone sets the rate and leaves the filters;
    /// a log closed leaves no filters of its own behind; RPM relabels the Bode axis only.
    #[test]
    fn parameter_mode_keeps_what_it_should() {
        let mut ss = SpectrumState::default();
        ss.filter.gyro_lpf_hz = 33.0;
        assert_eq!(load_filter_params(&mut ss, "INS_GYRO_RATE,2\n"), 1);
        assert_eq!(ss.manual_fs, 4000.0);
        assert_eq!(ss.filter.gyro_lpf_hz, 33.0, "the filters stay");
        assert!(ss.param_file_base.is_none());
        assert_eq!(load_filter_params(&mut ss, "INS_GYRO_FILTER,40\n"), 1);
        assert_eq!(ss.filter.gyro_lpf_hz, 40.0);

        // Filters seeded from a log, then the log closed: back to the file loaded.
        let mut log = logcore::Log::new(logcore::LogFormat::DataFlashBin);
        let name = "INS_GYRO_FILTER".to_string();
        log.params.insert(name.clone(), logcore::Param { name, value: 80.0, default: None, history: Vec::new() });
        ss.filter = FilterConfig::from_log(&log);
        ss.filter_log = Some(1);
        let (base, label) = param_mode_base(&mut ss, Some(&log));
        assert_eq!((base.gyro_lpf_hz, label), (80.0, "As logged"));
        let (base, label) = param_mode_base(&mut ss, None);
        assert_eq!((base.gyro_lpf_hz, label), (40.0, "As loaded"));
        assert_eq!(ss.filter.gyro_lpf_hz, 40.0, "not the closed log's");
        // The rate PIDs set from that log go back too.
        ss.rate_pid.axis_mut(crate::filter_sim::RatePidAxis::Roll).p = 9.0;
        ss.filter_log = Some(1);
        forget_closed_log(&mut ss, false);
        assert_eq!(ss.rate_pid, crate::filter_sim::RatePidConfig::default());

        for log_freq in [false, true] {
            let (hz, _) = bode_axis(log_freq, false);
            let (rpm, from_x) = bode_axis(log_freq, true);
            assert_eq!(hz(25.0), rpm(25.0), "the same place on the axis");
            assert!((from_x(rpm(25.0)) - 1500.0).abs() < 1e-9, "labeled in RPM");
        }
    }
    use super::*;

    /// With nothing before the filters, the note names the option that logs it.
    #[test]
    fn all_post_note_names_the_option() {
        let src = |expr: &str| super::Source {
            log: Default::default(),
            expr: expr.into(),
            name: String::new(),
            color: egui::Color32::WHITE,
        };
        assert!(super::all_post_note(&[src("ISBG[0].GyrX")], &[]).contains("INS_LOG_BAT_OPT bit 2"));
        assert!(super::all_post_note(&[src("GYR[1].GyrZ")], &[]).contains("INS_RAW_LOG_OPT bit 3"));
        assert!(super::all_post_note(&[src("IMU.GyrX")], &[]).contains("Auto gyro"));
        // the log already has samples from before the filters: plot those
        let note = super::all_post_note(&[src("ISBG[2].GyrX")], &["ISBG[0]".to_string()]);
        assert!(note.contains("plot ISBG[0].GyrX") && !note.contains("INS_LOG_BAT_OPT"));
    }

    #[test]
    fn notch_colors_stay_apart() {
        use crate::color_check::contrast;
        // Seen on the spectrogram's blue, and on a white and a dark plot.
        for c in NOTCH_LINES.iter().chain(&LOGGED_NOTCH_LINES) {
            let k = contrast(*c, [70, 60, 160]);
            assert!(k > 2.5, "{c:?} on the spectrogram: {k:.1}");
        }
        let bode: Vec<_> = std::iter::once(BODE_LOW_PASS).chain(BODE_NOTCHES).collect();
        for c in &bode {
            let k = contrast(*c, [255; 3]).min(contrast(*c, [17, 17, 27]));
            assert!(k > 1.8, "{c:?} on a plot: {k:.1}");
        }
        for set in [&NOTCH_LINES[..], &LOGGED_NOTCH_LINES, &bode] {
            for (i, a) in set.iter().enumerate() {
                for b in &set[i + 1..] {
                    let d = crate::color_check::de_all(*a, *b);
                    assert!(d > 10.0, "{a:?} and {b:?}: {d:.1}");
                }
            }
        }
    }

    /// A third notch, tracking the throttle, is simulated like the first two.
    #[test]
    fn a_third_notch_filters_the_spectrum() {
        use crate::filter_sim::{NotchConfig, NotchMode};
        let off = NotchConfig { enabled: false, ..Default::default() };
        let third =
            NotchConfig { enabled: true, mode: NotchMode::Throttle, ref_val: 0.25, harmonics: 1, ..off.clone() };
        let filter = FilterConfig { gyro_lpf_hz: 0.0, notches: vec![off.clone(), off, third] };
        let bank = filter.bank(1000.0);
        let tr = |f: f64| Tracking { label: String::new(), note: None, t: vec![0.0, 10.0], sources: vec![vec![f; 2]] };
        let tracks = Tracks::new(vec![Ok(None), Ok(None), Ok(Some(tr(120.0)))], Arc::new([None, None, None, None]));
        assert_eq!(tracks.medians, [None, None, Some(vec![120.0])]);
        let tl = build_timelines(&filter, &bank, &tracks, 400.0);
        let gain = |on: &[Vec<ActiveNotch>], f| cascade_mag_sq(&bank.biquads_of(on), &ZTerms::new(f, 1000.0));
        // At the cursor it is where it tracked; without one, at FREQ (80).
        let tracked = notches_at(&filter, &bank, Some(&tl), 0.0, Some(5.0));
        assert!(gain(&tracked, 120.0) < 0.01 && gain(&tracked, 80.0) > 0.1);
        let fixed = notches_at(&filter, &bank, Some(&tl), 0.0, None);
        assert!(gain(&fixed, 80.0) < 0.01 && gain(&fixed, 120.0) > 0.1);
        // Timelines standing in from a setup with fewer notches leave the third at FREQ.
        let short = notches_at(&filter, &bank, Some(&vec![None, None]), 0.0, Some(5.0));
        assert!(gain(&short, 80.0) < 0.01);
    }

    /// A throttle notch tracked once at 1 Hz and scaled matches tracking at its own
    /// frequency, and moving the frequency, width or depth reuses the tracking.
    #[test]
    fn notch_tracking_reused_across_edits() {
        use crate::filter_sim::{NotchConfig, NotchMode};
        use logcore::{Column, FieldMeta, LogFormat, MsgTable};
        let mut log = logcore::Log::new(LogFormat::DataFlashBin);
        let time: Vec<f64> = (0..200).map(|i| i as f64 * 0.05).collect();
        let aout: Vec<f64> = time.iter().map(|t| 0.3 + 0.1 * (t * 2.0).sin()).collect();
        log.messages.insert(
            "RATE".into(),
            MsgTable {
                name: "RATE".into(),
                base: "RATE".into(),
                fields: vec![FieldMeta { name: "AOut".into(), ..Default::default() }],
                columns: vec![Column::Num(aout)],
                time,
                ..Default::default()
            },
        );
        let notch = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 83.0,
            bw_hz: 20.0,
            ref_val: 0.3,
            ..Default::default()
        };
        let (basis, k) = tracking_basis(&notch);
        let direct = crate::filter_sim::tracking(&log, &notch, 0.0, 10.0).unwrap().unwrap();
        let via = scaled(&crate::filter_sim::tracking(&log, &basis, 0.0, 10.0), k).unwrap().unwrap();
        for (a, b) in direct.sources[0].iter().zip(&via.sources[0]) {
            assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        }

        let key = LogKey::default();
        let mut cache = Vec::new();
        let filter = |n: NotchConfig| FilterConfig { notches: vec![n], ..Default::default() };
        let a = build_setup(&mut cache, &log, &key, filter(notch.clone()), 1000.0, (0.0, 10.0), 400.0);
        let edited = NotchConfig { freq_hz: 95.0, bw_hz: 30.0, att_db: 20.0, ..notch };
        let b = build_setup(&mut cache, &log, &key, filter(edited), 1000.0, (0.0, 10.0), 400.0);
        assert_eq!(a.raw_key, b.raw_key, "same tracking");
        assert_ne!(a.key, b.key);
        let med = |s: &Setup| s.tracks.medians[0].as_ref().unwrap()[0];
        assert!((med(&b) / med(&a) - 95.0 / 83.0).abs() < 1e-9);
    }

    /// The noise RMS readout matches the signal's own RMS: white noise, a sine (A/√2), and
    /// a burst too short for a segment, padded with zeros.
    #[test]
    fn noise_rms_matches_time_domain_rms() {
        let mut seed: u64 = 12345;
        let mut uniform = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        };
        let fs = 1000.0;
        let time: Vec<f64> = (0..20_000).map(|i| i as f64 / fs).collect();
        let noise: Vec<f64> = time.iter().map(|_| uniform() * 2.0).collect();
        let true_rms = |v: &[f64]| {
            let m = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
        };
        let sp = spectrum(&time, &noise, 0.0, 20.0, 1024).unwrap();
        let (got, want) = (sp.noise_rms(&sp.amp), true_rms(&noise));
        assert!((got / want - 1.0).abs() < 0.03, "noise {got} vs {want}");
        assert!((sp.enbw - 1.5).abs() < 0.01, "{}", sp.enbw);

        let sine: Vec<f64> = time.iter().map(|t| 3.0 * (std::f64::consts::TAU * 87.3 * t).sin()).collect();
        let sp = spectrum(&time, &sine, 0.0, 20.0, 1024).unwrap();
        let got = sp.noise_rms(&sp.amp);
        assert!((got / (3.0 / 2f64.sqrt()) - 1.0).abs() < 0.03, "sine {got}");

        // 700 samples with a 1024 segment: one window of 700, padded to 1024.
        let sp = spectrum(&time[..700], &noise[..700], 0.0, 1.0, 1024).unwrap();
        assert!(sp.enbw > 2.0, "{}", sp.enbw);
        let (got, want) = (sp.noise_rms(&sp.amp), true_rms(&noise[..700]));
        assert!((got / want - 1.0).abs() < 0.1, "padded {got} vs {want}");
    }

    /// With a filter's stretches, each is analyzed apart: no block crosses into the
    /// hidden time or from one stretch into the next (even with none between them), the
    /// tone is found, and "% usable" is over the stretches' time.
    #[test]
    fn spectrum_over_spans_keeps_each_stretch_apart() {
        let fs = 1000.0;
        let time: Vec<f64> = (0..20_000).map(|i| i as f64 / fs).collect();
        let sine: Vec<f64> = time.iter().map(|t| 3.0 * (std::f64::consts::TAU * 87.3 * t).sin()).collect();
        let spans = [(0.0, 5.0), (5.0005, 8.0), (15.0, 20.0)];
        let sp = spectrum_spans(&time, &sine, &spans, 1024).unwrap();
        for b in &sp.blocks {
            assert!(spans.iter().any(|s| s.0 - 1e-3 <= b.t0 && b.t1 <= s.1 + 1e-3), "block {}..{}", b.t0, b.t1);
        }
        assert_eq!(sp.runs, 3);
        let got = sp.noise_rms(&sp.amp);
        assert!((got / (3.0 / 2f64.sqrt()) - 1.0).abs() < 0.03, "sine {got}");
        let usable = sp.usable.unwrap();
        assert!(usable > 0.8 && usable <= 1.0, "{usable}");
        // A stretch with no samples (a short mode between bursts) adds no run, and none is
        // inverted.
        let gap = [(0.0, 5.0), (8.0004, 8.0006), (15.0, 20.0)];
        let sp = spectrum_spans(&time, &sine, &gap, 1024).unwrap();
        assert_eq!(sp.runs, 2);
        assert!(sp.blocks.iter().all(|b| b.t0 <= b.t1));
        assert_eq!(split_runs(vec![(0, 199, 200)], &[0, 100, 100], &time, 0.001), [(0, 99, 100), (100, 199, 100)]);
        // One span is the plain range.
        let one = spectrum_spans(&time, &sine, &[(0.0, 20.0)], 1024).unwrap();
        let plain = spectrum(&time, &sine, 0.0, 20.0, 1024).unwrap();
        assert_eq!((one.segments, one.amp.len()), (plain.segments, plain.amp.len()));
    }

    #[test]
    fn fft_matches_a_direct_transform() {
        let x: Vec<f64> = (0..16).map(|k| ((k * 7) % 5) as f64 - 1.5).collect();
        let (mut re, mut im) = (x.clone(), vec![0.0; 16]);
        fft(&mut re, &mut im);
        for b in 0..16 {
            let (mut r, mut i) = (0.0, 0.0);
            for (k, v) in x.iter().enumerate() {
                let a = -std::f64::consts::TAU * (b * k) as f64 / 16.0;
                r += v * a.cos();
                i += v * a.sin();
            }
            assert!((re[b] - r).abs() < 1e-9 && (im[b] - i).abs() < 1e-9, "bin {b}");
        }
    }

    #[test]
    fn a_sine_reads_its_frequency_and_amplitude() {
        // 3 units at 12.5 Hz plus an offset, sampled at 400 Hz with a little jitter.
        let time: Vec<f64> = (0..8000).map(|k| k as f64 / 400.0 + if k % 3 == 0 { 1e-4 } else { 0.0 }).collect();
        let values: Vec<f64> = time.iter().map(|t| 7.0 + 3.0 * (std::f64::consts::TAU * 12.5 * t).sin()).collect();
        let sp = spectrum(&time, &values, 2.0, 18.0, 1024).unwrap();
        assert!((sp.rate - 400.0).abs() < 1.0, "{}", sp.rate);
        assert!(sp.segments > 10);
        let (peak, amp) = sp.freq.iter().zip(&sp.amp).max_by(|a, b| a.1.total_cmp(b.1)).map(|(f, a)| (*f, *a)).unwrap();
        assert!((peak - 12.5).abs() <= sp.rate / 1024.0, "{peak}");
        // Hann scalloping loses up to ~15% between bins; 12.5 Hz falls on a bin here.
        assert!((amp - 3.0).abs() < 0.15, "{amp}");
        assert!(sp.amp[0] < 0.01, "mean removed");
        // 16 s of continuous data in 2.56 s segments, half overlapping: whole segments
        // reach 15.36 s.
        assert!((sp.usable.unwrap() - 15.36 / 16.0).abs() < 0.01, "{:?}", sp.usable);
    }

    #[test]
    fn repeated_backward_and_invalid_times_do_not_poison_the_result() {
        let mut time: Vec<f64> = (0..512).map(|k| k as f64 * 0.01).collect();
        time[100] = time[99]; // repeated
        time[200] = 0.5; // backwards
        time[300] = f64::NAN;
        time.push(time[511]); // repeated at the end
        let values: Vec<f64> = time.iter().map(|t| (std::f64::consts::TAU * 5.0 * t).sin()).collect();
        let sp = spectrum(&time, &values, 0.0, 10.0, 256).unwrap();
        assert!(sp.amp.iter().all(|a| a.is_finite()));
        // All the same time: an error, not NaN.
        assert!(spectrum(&[1.0; 64], &[0.0; 64], 0.0, 2.0, 256).is_err());
    }

    #[test]
    fn bursts_are_analyzed_without_their_gaps() {
        // Five bursts of 1024 samples at about 1 kHz (each a little off, as logged), 3 s
        // apart: a 40 Hz sine of amplitude 2 with a different offset in each burst.
        let mut time = Vec::new();
        let mut values = Vec::new();
        for b in 0..5 {
            let rate = 1000.0 + [0.0, 0.08, -0.1, 0.05, 0.0][b];
            for k in 0..1024 {
                let t = b as f64 * 3.0 + k as f64 / rate;
                time.push(t);
                values.push(b as f64 * 10.0 + 2.0 * (std::f64::consts::TAU * 40.0 * t).sin());
            }
        }
        let sp = spectrum(&time, &values, 0.0, 20.0, 1024).unwrap();
        assert_eq!((sp.runs, sp.segments), (5, 5), "one segment per burst, none across a gap");
        assert!((sp.rate - 1000.0).abs() < 0.2);
        // Five 1.024 s bursts over the 13.02 s the data spans (not the 20 s asked for).
        assert!((sp.usable.unwrap() - 5.12 / 13.023).abs() < 0.01, "{:?}", sp.usable);
        let (peak, amp) = sp.freq.iter().zip(&sp.amp).max_by(|a, b| a.1.total_cmp(b.1)).map(|(f, a)| (*f, *a)).unwrap();
        assert!((peak - 40.0).abs() <= 1.0, "{peak}");
        assert!((amp - 2.0).abs() < 0.35, "{amp}");
        // The offsets between bursts don't leak in as low-frequency content.
        assert!(sp.amp[1..4].iter().all(|a| *a < 0.05), "{:?}", &sp.amp[..4]);
        // Longer segments than any burst: each burst whole, even one a sample short.
        let sp = spectrum(&time, &values, 0.0, 20.0, 4096).unwrap();
        assert_eq!((sp.runs, sp.segments, sp.freq.len()), (5, 5, 513));
        let short = |n: usize| time[..n].iter().chain(&time[1024..]).copied().collect::<Vec<_>>();
        let vals = |n: usize| values[..n].iter().chain(&values[1024..]).copied().collect::<Vec<_>>();
        let sp = spectrum(&short(1022), &vals(1022), 0.0, 20.0, 4096).unwrap();
        assert_eq!((sp.runs, sp.segments), (5, 5), "a burst two samples short still counts");
    }

    #[test]
    fn too_many_samples_once_resampled_are_refused() {
        // Steps of 1 and 3.5 ms in turn: one run (no step is a gap), but resampled at the
        // 1 ms median it would be about 4.7 million samples.
        let mut t = Vec::with_capacity(2_100_000);
        let mut x = 0.0;
        for k in 0..2_100_000 {
            t.push(x);
            x += if k % 2 == 0 { 1e-3 } else { 3.5e-3 };
        }
        let v = vec![1.0; t.len()];
        let r = spectrum(&t, &v, f64::NEG_INFINITY, f64::INFINITY, 1024);
        assert!(r.as_ref().is_err_and(|e| e.contains("too many")), "{:?}", r.map(|s| s.samples));
    }

    #[test]
    fn short_ranges_and_empty_ones() {
        let time: Vec<f64> = (0..100).map(|k| k as f64 * 0.01).collect();
        let values: Vec<f64> = time.iter().map(|t| (std::f64::consts::TAU * 10.0 * t).sin()).collect();
        let sp = spectrum(&time, &values, 0.0, 1.0, 1024).unwrap();
        assert_eq!((sp.segments, sp.freq.len()), (1, 65));
        assert!(spectrogram_grid(&sp, SpecDisplay::Raw, None).is_none(), "one segment cannot form a spectrogram");
        assert!(spectrum(&time, &values, 5.0, 6.0, 1024).is_err());
    }

    #[test]
    fn spectrogram_tracks_sine_and_keeps_burst_gaps() {
        let mut time = Vec::new();
        let mut values = Vec::new();
        for b in 0..3 {
            for k in 0..256 {
                let t = b as f64 * 5.0 + k as f64 * 0.005; // 200 Hz
                time.push(t);
                values.push(2.0 * (std::f64::consts::TAU * 25.0 * t).sin());
            }
        }
        let sp = spectrum(&time, &values, 0.0, 20.0, 256).unwrap();
        let sg = spectrogram_grid(&sp, SpecDisplay::Raw, None).expect("three bursts make a spectrogram");
        assert!(sg.vals.iter().any(|v| v.is_nan()), "gaps between bursts stay empty");
        let mut peak = (0, 0.0f32);
        for r in 0..sg.height {
            let m = (0..sg.width).map(|x| sg.vals[r * sg.width + x]).filter(|v| v.is_finite()).fold(0.0, f32::max);
            if m > peak.1 {
                peak = (r, m);
            }
        }
        let peak_f = (peak.0 as f64 + 0.5) * sg.f_top / sg.height as f64;
        assert!((peak_f - 25.0).abs() < 3.0, "peak_f={peak_f}");
    }

    #[test]
    fn spectrogram_of_continuous_data_has_no_gaps() {
        // 20 s at 1 kHz: 38 half-overlapping segments of 1024, and 300 of 128.
        let time: Vec<f64> = (0..20_000).map(|k| k as f64 * 0.001).collect();
        let values: Vec<f64> = time.iter().map(|t| (std::f64::consts::TAU * 80.0 * t).sin()).collect();
        for seg in [1024, 128] {
            let sp = spectrum(&time, &values, 0.0, 20.0, seg).unwrap();
            assert!(sp.blocks.len() <= MAX_BLOCKS);
            let sg = spectrogram_grid(&sp, SpecDisplay::Raw, None).unwrap();
            assert!(sg.vals.iter().all(|v| v.is_finite()), "segment {seg}: a striped spectrogram");
        }
    }

    #[test]
    fn blocks_hold_all_the_power() {
        let time: Vec<f64> = (0..20_000).map(|k| k as f64 * 0.001).collect();
        let values: Vec<f64> = time.iter().map(|t| 0.5 * (std::f64::consts::TAU * 80.0 * t).sin()).collect();
        let sp = spectrum(&time, &values, 0.0, 20.0, 128).unwrap();
        let mut pw = vec![0.0f64; sp.freq.len()];
        for b in &sp.blocks {
            pw.iter_mut().zip(&b.power).for_each(|(p, &q)| *p += q as f64);
        }
        let again = sp.amp_from_power(&pw);
        for (a, b) in sp.amp.iter().zip(&again) {
            assert!((a - b).abs() < 1e-4 * a.max(1e-3), "{a} vs {b}");
        }
    }

    #[test]
    fn folding_puts_content_where_the_loop_sees_it() {
        // 1 Hz bins to 1 kHz; tones of 2 at 50 Hz, 3 at 300 Hz and 4 at 650 Hz. A 400 Hz loop
        // sees 300 Hz at 100 Hz and 650 Hz at 150 Hz.
        let freq: Vec<f64> = (0..=1000).map(f64::from).collect();
        let mut amp = vec![0.0; freq.len()];
        amp[50] = 2.0;
        amp[300] = 3.0;
        amp[650] = 4.0;
        amp[100] = 1.0; // in-band content where 300 Hz lands: adds as power
        let (f, a) = fold_spectrum(&freq, &amp, 200.0, false);
        assert_eq!((f.len(), f[200]), (201, 200.0));
        assert_eq!((a[50], a[150]), (2.0, 4.0));
        assert!((a[100] - 10f64.sqrt()).abs() < 1e-12, "{}", a[100]);
        let (_, only) = fold_spectrum(&freq, &amp, 200.0, true);
        assert_eq!((only[50], only[100], only[150]), (0.0, 3.0, 4.0));
    }

    /// A log with a throttle (RATE.AOut, 20 Hz) that rises from 0.2 to 0.6, and `n` samples
    /// of a 1 kHz gyro.
    fn gyro_log(n: usize) -> logcore::Log {
        use logcore::{Column, FieldMeta, LogFormat, MsgTable};
        let mut log = logcore::Log::new(LogFormat::DataFlashBin);
        let mut add = |name: &str, field: &str, time: Vec<f64>, v: Vec<f64>| {
            log.messages.insert(
                name.into(),
                MsgTable {
                    name: name.into(),
                    base: name.into(),
                    fields: vec![FieldMeta { name: field.into(), ..Default::default() }],
                    columns: vec![Column::Num(v)],
                    time,
                    ..Default::default()
                },
            );
        };
        let t: Vec<f64> = (0..n).map(|i| i as f64 * 1e-3).collect();
        let v = t.iter().map(|t| (std::f64::consts::TAU * 80.0 * t).sin()).collect();
        let end = n as f64 * 1e-3;
        let rt: Vec<f64> = (0..n / 50).map(|i| i as f64 * 0.05).collect();
        let out = rt.iter().map(|t| 0.2 + 0.4 * t / end).collect();
        add("GYR", "GyrX", t, v);
        add("RATE", "AOut", rt, out);
        log.t_max = end;
        log
    }

    /// While live data comes in faster than a range settles, the spectrum follows it.
    #[test]
    fn a_live_log_growing_updates_the_spectrum() {
        let mut p = crate::ui_test::Pane::new(gyro_log(4000), true, |_, _| ());
        let src = [Source { log: 1, expr: "GYR.GyrX".into(), name: "x".into(), color: Color32::WHITE }];
        let ctx = p.st.ctx.clone();
        let started = std::time::Instant::now();
        let mut n = 4000;
        let mut seen: Vec<f64> = Vec::new();
        while started.elapsed().as_secs_f64() < 2.5 {
            n += 50;
            p.st.logs[0].set_log(gyro_log(n));
            let range = (0.0f64, n as f64 * 1e-3);
            let key = (
                vec![(p.st.logs[0].key(), src[0].expr.clone())],
                (range.0.to_bits(), range.1.to_bits()),
                1024,
                Default::default(),
            );
            update(&ctx, &mut p.st, key, &src, range);
            if let Some(c) = &p.st.spectrum.shown {
                if seen.last() != Some(&c.range.1) {
                    seen.push(c.range.1);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(seen.len() >= 3, "followed the data: {seen:?}");
        // Paced: not one for every update.
        assert!(seen.len() <= 8, "{seen:?}");
    }

    /// A filter edited while the notch's timeline is being built is simulated with that
    /// timeline, not with the one of the setup before.
    #[test]
    fn an_edit_during_a_simulation_uses_the_new_notch() {
        let mut p = crate::ui_test::Pane::new(gyro_log(8000), false, |_, _| ());
        let st = &mut p.st;
        let ctx = st.ctx.clone();
        let src = [Source { log: 1, expr: "GYR.GyrX".into(), name: "x".into(), color: Color32::WHITE }];
        let range = (0.0, 8.0);
        let log = st.logs[0].log.clone();
        let g = &log.messages["GYR"];
        let sp = spectrum(&g.time, &g.num("GyrX").unwrap(), 0.0, 8.0, 1024);
        st.spectrum.shown = Some(Computed {
            key: (Vec::new(), (0, 0), 1024, Default::default()),
            sources: src.to_vec(),
            range,
            results: Arc::new(vec![sp]),
        });
        st.spectrum.filter = FilterConfig::default();
        st.spectrum.filter.gyro_lpf_hz = 200.0;
        st.spectrum.filter.notches[0] = NotchConfig {
            enabled: true,
            mode: NotchMode::Throttle,
            freq_hz: 40.0,
            bw_hz: 20.0,
            att_db: 40.0,
            ref_val: 0.35,
            harmonics: 1,
            ..Default::default()
        };
        // Wait for the worker, leaving its answer to be collected by `ensure_sim`.
        let finish = |st: &mut AppState| {
            let done = st.spectrum.sim_job.take().expect("a simulation started").recv().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(done).unwrap();
            st.spectrum.sim_job = Some(rx);
        };
        let step = |st: &mut AppState| {
            let cx = sim_context(st, Some(1), &src, range).unwrap();
            ensure_sim(&ctx, st, &cx);
            cx
        };
        step(st);
        finish(st);
        step(st);
        // Another notch frequency; and while its timeline is built, another low-pass.
        st.spectrum.filter.notches[0].freq_hz = 90.0;
        step(st);
        finish(st);
        st.spectrum.filter.gyro_lpf_hz = 100.0;
        let cx = step(st);
        finish(st);
        step(st);
        let got = st.spectrum.sim.as_ref().unwrap().amps[0].clone().unwrap();
        let tl = build_timelines(&cx.filter, &cx.bank, &cx.tracks, cx.loop_hz);
        let results = st.spectrum.shown.as_ref().unwrap().results.clone();
        let want = simulate(
            &results,
            &[false],
            &[Some(RatePidAxis::Roll)],
            [None; 3],
            400.0,
            &cx.filter,
            &cx.bank,
            &tl,
            cx.fs,
            0.0,
        )
        .0[0]
            .clone()
            .unwrap();
        let worst = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(worst < 1e-9, "the new notch's timeline: off by {worst}");
    }

    #[test]
    fn source_axis_matches_only_gyro_tables_and_fields() {
        assert_eq!(source_axis("GYR.GyrX"), Some(RatePidAxis::Roll));
        assert_eq!(source_axis("GYR.GyrX * 57.3"), Some(RatePidAxis::Roll));
        assert_eq!(source_axis("ISBG[0].GyrY"), Some(RatePidAxis::Pitch));
        assert_eq!(source_axis("IMU.GyrZ"), Some(RatePidAxis::Yaw));
        assert_eq!(source_axis("PIDR.P"), None);
        assert_eq!(source_axis("RATE.ROut"), None);
        assert_eq!(source_axis("RATE.R"), None);
        assert_eq!(source_axis("RATE.POut"), None);
        assert_eq!(source_axis("CTUN.ThO"), None);
    }

    #[test]
    fn aliased_folding_applies_nef_after_folding() {
        let freq: Vec<f64> = (0..=500).map(|i| i as f64).collect();
        let mut amp = vec![0.0; freq.len()];
        amp[340] = 1.0; // 340 Hz tone on a 400 Hz loop (Nyquist 200 Hz) folds to 60 Hz.
        let (fr, mut folded) = fold_spectrum(&freq, &amp, 200.0, true);
        let nef = ControllerNotch { index: 1, freq_hz: 60.0, q: 2.0, att_db: 40.0 };
        apply_nef_to_folded(&fr, &mut folded, Some(nef), 400.0);
        assert!((folded[60] - 0.01).abs() < 0.001, "expected ~-40 dB (0.01) at 60 Hz, got {}", folded[60]);
    }

    #[test]
    fn shared_param_loader_keeps_rate_prefix_free_filters_and_log_nef() {
        // Without a log: SCHED_LOOP_RATE, QuadPlane prefix, and free filters are loaded,
        // and Rate PID's no-log baseline stays in sync (not falsely edited).
        let mut ss = SpectrumState::default();
        let text = "SCHED_LOOP_RATE,500\nQ_A_RAT_RLL_NEF,2\nFILT2_TYPE,1\nFILT2_NOTCH_FREQ,75\n";
        let file = crate::params::parse_param_file(text);
        let (used, any) = load_params_from_file(&mut ss, &file, None, None, false);
        assert!(any && used == 4);
        assert_eq!(ss.rate_pid.loop_rate_hz, 500.0);
        assert_eq!(ss.rate_pid.axis(RatePidAxis::Roll).prefix, "Q_A_RAT_RLL_");
        assert_eq!(ss.rate_pid.axis(RatePidAxis::Roll).nef.unwrap().index, 2);
        assert_ne!(ss.rate_pid.new_nef_filters[1], Some(2));
        assert_eq!(Some(&ss.rate_pid), ss.rate_pid_file_base.as_ref());

        // With a log open: a gains-only file keeps the log's NEF notch.
        let mut log = gyro_log(1000);
        for (k, v) in [
            ("ATC_RAT_RLL_NEF", 1.0),
            ("FILT1_TYPE", 1.0),
            ("FILT1_NOTCH_FREQ", 60.0),
            ("FILT1_NOTCH_Q", 2.0),
            ("FILT1_NOTCH_ATT", 40.0),
            ("ATC_RAT_RLL_P", 0.12),
        ] {
            log.params
                .insert(k.into(), logcore::Param { name: k.into(), value: v, default: None, history: Vec::new() });
        }
        let mut ss2 = SpectrumState::default();
        let gains_only = crate::params::parse_param_file("ATC_RAT_RLL_P,0.2\n");
        let (used2, _) = load_params_from_file(&mut ss2, &gains_only, Some(&log), Some(1000.0), false);
        assert_eq!(used2, 0);
        assert_eq!(ss2.rate_pid.axis(RatePidAxis::Roll).nef, None, "untouched when nef_used == 0");
        let with_lpf = crate::params::parse_param_file("INS_GYRO_FILTER,50\nATC_RAT_RLL_NEF,1\n");
        let (used3, _) = load_params_from_file(&mut ss2, &with_lpf, Some(&log), Some(1000.0), false);
        assert_eq!(used3, 2);
        assert_eq!(ss2.rate_pid.axis(RatePidAxis::Roll).nef.unwrap().freq_hz, 60.0);
    }

    #[test]
    fn simulate_applies_nef_per_axis_and_respects_loop_nyquist() {
        let log = gyro_log(4000);
        let g = &log.messages["GYR"];
        let sp = spectrum(&g.time, &g.num("GyrX").unwrap(), 0.0, 4.0, 512).unwrap();
        let freqs = sp.freq.clone();
        let results = vec![Ok(spectrum(&g.time, &g.num("GyrX").unwrap(), 0.0, 4.0, 512).unwrap()), Ok(sp)];
        let filter = FilterConfig { gyro_lpf_hz: 0.0, notches: vec![] };
        let bank = filter.bank(1000.0);
        let tl: Timelines = Vec::new();
        let roll_nef = ControllerNotch { index: 1, freq_hz: 60.0, q: 2.0, att_db: 40.0 };
        let (_, _, gains) = simulate(
            &results,
            &[false, false],
            &[Some(RatePidAxis::Roll), Some(RatePidAxis::Pitch)],
            [Some(roll_nef), None, None],
            400.0,
            &filter,
            &bank,
            &tl,
            1000.0,
            0.0,
        );
        let roll_g = &gains[0].as_ref().unwrap()[0];
        let pitch_g = &gains[1].as_ref().unwrap()[0];
        // Pitch has no NEF: unity gain across every bin.
        assert!(pitch_g.iter().all(|&v| (v - 1.0).abs() < 1e-6));
        // Roll is strongly attenuated near 60 Hz and untouched at or above 200 Hz (400 / 2).
        let idx_60 = freqs.iter().position(|&f| f >= 60.0).unwrap();
        assert!(roll_g[idx_60] < 0.01, "expected strong attenuation near 60 Hz, got {}", roll_g[idx_60]);
        for (&f, &gv) in freqs.iter().zip(roll_g) {
            if f >= 200.0 {
                assert!((gv - 1.0).abs() < 1e-6, "expected unity at {f} Hz >= loop Nyquist, got {gv}");
            }
        }
    }
}
