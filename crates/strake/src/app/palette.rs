//! The command palette (Ctrl+K): every action in the menus, found by typing part of its
//! name. It runs the same code as the menus, so decluttering a pane or a menu never makes an
//! action unreachable.

use super::actions::ExportKind;
use super::*;

pub(crate) const PALETTE: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
/// The same, as in VS Code.
pub(crate) const PALETTE_ALT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers { shift: true, ..egui::Modifiers::COMMAND }, egui::Key::P);
/// The same, when not typing.
pub(crate) const PALETTE_CHAR: &str = "/";
const SPACE: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Space);
const SHIFT_SPACE: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Space);
const F1: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::F1);
/// Rows shown at once; more scroll.
const LIST_H: f32 = 360.0;
/// Why a line that needs a log can't run.
pub(super) const NO_LOG: &str = "Open a log first";
const WIDTH: f32 = 560.0;

/// An action, as a value: what a menu item or a palette entry does.
#[derive(Clone)]
pub(super) enum Cmd {
    Open,
    Scrub(super::scrub::Scrub),
    Connect,
    OpenVideo,
    SyncVideo,
    CloseVideo,
    /// Show or hide the video's overlay, its HUD, or one of its widgets.
    VideoOverlay,
    VideoOverlayHud,
    VideoOverlayWidget(usize),
    /// Put an overlay widget in front of the others, or behind them.
    OverlayGrid,
    OverlayGroup,
    OverlayScript(usize),
    OverlayEnterGroup(usize),
    OverlayWidgetOrder(usize, crate::video::overlay_ui::Op),
    OverlayPreset(usize),
    EditVideoOverlay,
    AddOverlayWidget(usize),
    SaveOverlayLayout,
    SaveForWebTools,
    LoadOverlayLayout,
    ExportVideo,
    VideoSound,
    /// One live connection, or all of them.
    Disconnect(Option<crate::state::LogId>),
    /// The Download logs dialog of a live log.
    DownloadLogs(crate::state::LogId),
    /// Every parameter of a live log's vehicle: download them, or stop (false).
    DownloadParams(crate::state::LogId, bool),
    /// Turn Download new logs when a vehicle connects on or off.
    AutoDownload(bool),
    /// The Request rates dialog of a live log.
    RequestRates(crate::state::LogId),
    /// Start a live log's plots afresh (the recording keeps everything).
    ClearLive(crate::state::LogId),
    OpenRecent(std::path::PathBuf),
    CloseLog,
    ReopenLog,
    CloseAllLogs,
    ReloadTlogs,
    CheckReleases,
    /// Info's thrust curve, unfolded and scrolled to.
    ShowThrustCurve,
    Export(ExportKind),
    /// File → Export's notes choices: into slices (false), into anonymized logs (true).
    ToggleExportNotes(bool),
    /// Analytic Tune's crossover markers on the Rate OL view, on or off.
    AnalyticTuneMarks,
    Preferences,
    Exit,
    Theme(crate::theme::ThemeChoice),
    ThemeFamily(crate::theme::ThemeFamily),
    Clock(crate::clock::ClockMode),
    FitAll,
    AddNote,
    UndoDeleteNote,
    RulerMark,
    RulerPeak,
    ClearRuler,
    /// Keep the active plot as the selected note's view (true), or show its view.
    NoteView(bool),
    PauseAtNotes,
    MapNotes,
    MapProfile,
    View3dProfile,
    /// Plot the terrain under the track; with the track's altitude (true).
    PlotTerrain(bool),
    /// Show the Mission pane with this version, or the one in effect at the cursor.
    MissionVersion(Option<usize>),
    ClearMissionSelection,
    /// Play forward (false) or backward, or pause.
    Play(bool),
    Pause,
    /// Show the RC sticks under the HUD, or hide them.
    HudSticks,
    /// Link the analysis tools' time with the plots, or not.
    LinkToolTime,
    /// Show or hide the descriptions beside the messages in Fields.
    FieldDescriptions,
    /// Open and close the messages in Fields.
    Fields(crate::browser::Fold),
    /// The transmitter mode of the HUD's sticks.
    HudStickMode(crate::sticks::StickMode),
    /// Put the cursor at a time on the plots' timeline.
    Cursor(f64),
    /// Set the A/B ruler, and show it.
    Measure(f64, f64),
    /// Zoom the plots to a time range.
    Range(f64, f64),
    Workspace(Workspace),
    ResetLayout,
    SavedWorkspace(usize),
    SaveWorkspace,
    DeleteSavedWorkspace(usize),
    UndoDeleteWorkspace,
    /// An index into `PANES`.
    TogglePane(usize),
    NewPlot,
    TogglePlot(u64),
    ForgetClosedPlots,
    AddSeries,
    ClearPlot,
    UndoClear,
    AutoY(bool),
    Axes(crate::plot::Arrange),
    OnAxis(crate::plot::AxisAction),
    /// Show or hide a kind of marker on the plots.
    Marker(Marker),
    /// Add a flight mode to the filter, or take it out.
    ToggleMode(String),
    ClearModeFilter,
    /// Set the filter's condition (empty: none).
    SetCondition(String),
    ImportGraphs,
    PresetsFolder,
    Screenshot,
    Preset {
        name: String,
        spec: String,
        spectrum: bool,
    },
    SavePreset,
    ShowLog(usize),
    Help(crate::help::Page),
    ShowHints,
    Notices,
    CheckUpdates,
    CacheLimit,
    TrustedCerts,
    // MAVExplorer's commands (app/mavexplorer.rs).
    /// Plot a graph spec in a new plot.
    Graph(String),
    PresetNewPlot {
        name: String,
        spec: String,
        spectrum: bool,
    },
    ParamsFilter {
        filter: String,
        non_default: bool,
    },
    /// Parameters, with its New value column.
    EditParams,
    /// Save the current log's edited parameters as a .param file.
    ExportEditedParams,
    /// Drop the current log's edited parameters.
    DiscardParamEdits,
    /// Events & messages, filtered: parameter changes only, or text, events and errors.
    Events {
        filter: String,
        params_only: bool,
    },
    /// A message's rows in Rows.
    Dump(String),
    ShowPane(&'static str),
    /// Open `TOOLS[i]` in the Tuning / Analysis workspace.
    OpenTool(usize),
    /// Plot a tool's sources (as its Plot sources button).
    PlotSources(crate::tool_sources::Tool),
    /// Open Spectrum in Bode view with Filter sim enabled (works without a log).
    OpenFilterTool,
    /// Spectrum's Campbell view.
    OpenCampbell,
    /// Open Spectrum in Rate-PID view (works with or without a log).
    OpenRatePidTool,
    /// Fields, filtered.
    Find(String),
    /// Put this text in the palette, to type a command's arguments after it.
    Complete(String),
    /// Add a graph spec's series to the active plot.
    AddToActive(String),
    /// For a line that only explains (a command without an equivalent).
    Nothing,
    NewCustom,
    ImportCustom,
    ExportCustom,
}

/// What the switches under the plots show.
#[derive(Clone, Copy)]
pub(super) enum Marker {
    Modes,
    Events,
    Messages,
    Parameters,
}

impl Marker {
    const ALL: [(Marker, &'static str); 4] = [
        (Marker::Modes, "flight modes"),
        (Marker::Events, "events"),
        (Marker::Messages, "messages"),
        (Marker::Parameters, "parameter changes"),
    ];

    fn switch(self, s: &mut crate::state::Settings) -> &mut bool {
        match self {
            Marker::Modes => &mut s.show_modes,
            Marker::Events => &mut s.show_events,
            Marker::Messages => &mut s.show_text_markers,
            Marker::Parameters => &mut s.show_param_markers,
        }
    }
}

/// One line of the palette.
#[derive(Clone)]
pub(super) struct Entry {
    /// Where the action lives in the menus (File, Window, …), shown before its name.
    pub group: &'static str,
    pub label: String,
    pub shortcut: Option<egui::KeyboardShortcut>,
    /// A unit, a value or what Enter does, dimmed at the right (when there's no shortcut).
    pub detail: String,
    pub enabled: bool,
    /// Why it can't run now, on hover (else "Not available now").
    pub why: Option<String>,
    pub cmd: Cmd,
}

impl Entry {
    pub(super) fn new(group: &'static str, label: impl Into<String>, cmd: Cmd) -> Self {
        Entry { group, label: label.into(), shortcut: None, detail: String::new(), enabled: true, why: None, cmd }
    }

    pub(super) fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = d.into();
        self
    }

    pub(super) fn group(mut self, g: &'static str) -> Self {
        self.group = g;
        self
    }

    fn keys(mut self, k: egui::KeyboardShortcut) -> Self {
        self.shortcut = Some(k);
        self
    }

    pub(super) fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }

    /// Disabled unless `on`, saying `why` on hover (the first reason given stands: a video
    /// not open, before its sound).
    pub(super) fn needs(mut self, on: bool, why: impl Into<String>) -> Self {
        if self.enabled && !on {
            self.why = Some(why.into());
        }
        self.enabled &= on;
        self
    }
}

#[derive(Default)]
pub(super) struct Palette {
    pub open: bool,
    pub(super) query: String,
    /// The highlighted row, among those that match.
    sel: usize,
    /// Focus the text box (the frame it opens).
    focus: bool,
    /// Put the text cursor at the end (after a completion).
    cursor_end: bool,
    /// The typed command's line and the completions, for the query, log, custom series
    /// and presets they were made for: redone when one changes, not every frame.
    cached: Option<Cached>,
}

type CacheKey = (String, Option<crate::state::LogKey>, u64, SamePresets, bool);

/// The presets the cache was made for, compared by identity. Held, not just its address:
/// a freed one's address can come back for new presets.
#[derive(Clone)]
struct SamePresets(Option<std::sync::Arc<crate::presets::Applicable>>);

impl PartialEq for SamePresets {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}
type Cached = (CacheKey, Option<Entry>, Vec<Entry>, Vec<Entry>);

impl Palette {
    pub(super) fn show(&mut self) {
        self.open = true;
        self.query.clear();
        self.sel = 0;
        self.focus = true;
    }

    /// Open with `query` typed (screenshot runs).
    pub(super) fn show_with(&mut self, query: &str) {
        self.show();
        self.query = query.to_string();
    }
}

impl App {
    /// Every action available now, in menu order.
    pub(super) fn commands(&mut self) -> Vec<Entry> {
        let mut v = Vec::new();
        let st = &self.st;
        let n_logs = st.logs.len();
        // File
        v.push(Entry::new("File", "Open…", Cmd::Open).keys(OPEN));
        v.push(Entry::new("File", "Connect…", Cmd::Connect));
        let auto = st.settings.auto_download;
        v.push(Entry::new(
            "File",
            if auto {
                "Stop downloading new logs when a vehicle connects"
            } else {
                "Download new logs when a vehicle connects"
            },
            Cmd::AutoDownload(!auto),
        ));
        let sources = super::download_sources(st);
        if sources.is_empty() {
            for label in [
                "Download logs from the vehicle…",
                "Download parameters from the vehicle",
                "Request message rates from the vehicle…",
            ] {
                v.push(
                    Entry::new("File", label, Cmd::Nothing)
                        .needs(false, "Connect to a vehicle first (File → Connect…)"),
                );
            }
        }
        for (id, name) in &sources {
            let label = if sources.len() == 1 {
                "Download logs from the vehicle…".to_string()
            } else {
                format!("Download logs from {name}…")
            };
            v.push(Entry::new("File", label, Cmd::DownloadLogs(*id)));
            let coming = st.log(*id).and_then(|l| l.live.as_ref()).is_some_and(|k| k.params_state().active());
            let what = if coming { "Stop downloading parameters" } else { "Download parameters" };
            let label =
                if sources.len() == 1 { format!("{what} from the vehicle") } else { format!("{what} from {name}") };
            v.push(Entry::new("File", label, Cmd::DownloadParams(*id, !coming)));
            let label = if sources.len() == 1 {
                "Request message rates from the vehicle…".to_string()
            } else {
                format!("Request message rates from {name}…")
            };
            v.push(Entry::new("File", label, Cmd::RequestRates(*id)));
        }
        let has_video = st.video.player.is_some();
        // The overlay and sound act on a video read: as the Video pane's toolbar.
        let info = st.video.player.as_ref().and_then(|p| p.info());
        let no_video = if has_video { "The video hasn't been read (or isn't one)" } else { "Open a video first" };
        let video = |e: Entry| e.needs(info.is_some(), no_video);
        v.push(Entry::new("File", "Open video… (plays alongside the log)", Cmd::OpenVideo).needs(n_logs > 0, NO_LOG));
        v.push(video(Entry::new("File", "Sync video with the log…", Cmd::SyncVideo)));
        v.push(Entry::new("File", "Close video", Cmd::CloseVideo).needs(has_video, "No video is open"));
        v.push(video(Entry::new("Video", "Export the video with its overlay…", Cmd::ExportVideo)));
        let sound = if crate::video::muted(&st.settings.video_sound) {
            "Play the video's sound"
        } else {
            "Mute the video's sound"
        };
        let audio = info.as_ref().is_some_and(|i| i.audio);
        v.push(video(Entry::new("Video", sound, Cmd::VideoSound)).needs(audio, "This video has no sound"));
        let o = &st.settings.video_overlay;
        let label = if o.on { "Hide the video overlay" } else { "Show the video overlay" };
        v.push(video(Entry::new("Video", label, Cmd::VideoOverlay)));
        let label = if o.hud { "Hide the HUD over the video" } else { "Show the HUD over the video" };
        v.push(video(Entry::new("Video", label, Cmd::VideoOverlayHud)));
        for (i, w) in o.widgets.iter().enumerate() {
            let title = w.title();
            let label =
                if w.shown { format!("Hide {title} over the video") } else { format!("Show {title} over the video") };
            v.push(video(Entry::new("Video", label, Cmd::VideoOverlayWidget(i))));
            use crate::video::overlay_ui::Op;
            v.push(video(Entry::new(
                "Video",
                format!("Bring {title} to the front of the video overlay"),
                Cmd::OverlayWidgetOrder(i, Op::Front),
            )));
            v.push(video(Entry::new(
                "Video",
                format!("Send {title} to the back of the video overlay"),
                Cmd::OverlayWidgetOrder(i, Op::Back),
            )));
            if matches!(w.kind, crate::video::overlay::Kind::Script { .. }) {
                let label = format!("Edit the script of {title} over the video…");
                v.push(video(Entry::new("Video", label, Cmd::OverlayScript(i))));
            }
            if matches!(w.kind, crate::video::overlay::Kind::Group { .. }) {
                let label = format!("Edit the widgets in {title} over the video");
                v.push(video(Entry::new("Video", label, Cmd::OverlayEnterGroup(i))));
                let label = format!("Ungroup {title} over the video");
                v.push(video(Entry::new("Video", label, Cmd::OverlayWidgetOrder(i, Op::Ungroup))));
            }
        }
        for (k, (name, what, _, _)) in crate::video::overlay::presets().iter().enumerate() {
            let label = format!("Start the video overlay from {name} ({what})");
            v.push(video(Entry::new("Video", label, Cmd::OverlayPreset(k))));
        }
        let label = if st.video.edit.on { "Stop editing the video overlay" } else { "Edit the video overlay's layout" };
        v.push(video(Entry::new("Video", label, Cmd::EditVideoOverlay)));
        let label = if crate::video::overlay_ui::grid_on(st) {
            "Stop snapping the video overlay to a grid"
        } else {
            "Snap the video overlay to a grid while editing"
        };
        v.push(video(Entry::new("Video", label, Cmd::OverlayGrid)));
        for (k, (name, _)) in crate::video::overlay::KINDS.iter().enumerate() {
            let label = format!("Add a {name} widget to the video overlay");
            v.push(video(Entry::new("Video", label, Cmd::AddOverlayWidget(k))));
        }
        let several = st.video.edit.selection().len() > 1;
        v.push(
            video(Entry::new("Video", "Group the selected widgets of the video overlay", Cmd::OverlayGroup))
                .needs(several, "Select several widgets first (Shift+click them while editing the layout)"),
        );
        v.push(video(Entry::new("Video", "Save the video overlay's layout…", Cmd::SaveOverlayLayout)));
        v.push(video(Entry::new("Video", "Save the video overlay's layout for WebTools…", Cmd::SaveForWebTools)));
        v.push(video(Entry::new("Video", "Load a video overlay layout…", Cmd::LoadOverlayLayout)));
        let live: Vec<&crate::state::LoadedLog> = st.logs.iter().filter(|l| l.is_live()).collect();
        for l in &live {
            v.push(Entry::new("File", format!("Disconnect {}", l.name), Cmd::Disconnect(Some(l.id))));
            v.push(Entry::new("File", format!("Clear {} (start the plots afresh)", l.name), Cmd::ClearLive(l.id)));
        }
        if live.len() > 1 {
            v.push(Entry::new("File", "Disconnect all", Cmd::Disconnect(None)));
        }
        v.push(Entry::new("File", "Close log", Cmd::CloseLog).keys(CLOSE_LOG).needs(n_logs > 0, NO_LOG));
        v.push(
            Entry::new("File", self.reopen_label(), Cmd::ReopenLog)
                .keys(REOPEN_LOG)
                .needs(!self.closed_logs.is_empty(), "No log closed yet"),
        );
        v.push(Entry::new("File", "Close all logs", Cmd::CloseAllLogs).needs(n_logs > 1, "One log or none open"));
        v.push(Entry::new("File", "Reload tlogs", Cmd::ReloadTlogs).needs(st.can_reload_tlogs(), super::NO_TLOG));
        {
            let any = st.current_log().is_some_and(|l| {
                crate::releases::firmware_hash(&l.log).is_some() || l.log.messages.values().any(|t| t.base == "CAND")
            });
            v.push(
                Entry::new("Info", "Check firmware releases (asks GitHub)", Cmd::CheckReleases)
                    .needs(any, "This log names no firmware commit"),
            );
            let thrust = st.current_log().is_some_and(|l| crate::motor_diagram::thrust_curve_for(&l.log).is_some());
            v.push(Entry::new("Info", "Show thrust curve", Cmd::ShowThrustCurve).needs(
                thrust,
                "This log has no multicopter motor parameters (MOT_SPIN_MIN, or Q_M_SPIN_MIN with Q_ENABLE)",
            ));
        }
        for k in ExportKind::ALL {
            let why = self.export_why(k);
            v.push(
                Entry::new("Export", k.palette_label(), Cmd::Export(k)).needs(why.is_none(), why.unwrap_or_default()),
            );
        }
        for (anon, on, what) in
            [(false, st.notes.in_exports, "slices"), (true, st.notes.in_anonymized, "anonymized logs")]
        {
            let label = if on { format!("Leave notes out of {what}") } else { format!("Include notes in {what}") };
            v.push(Entry::new("Export", label, Cmd::ToggleExportNotes(anon)));
        }
        let marks = if crate::analytic_tune::marks_on(st) {
            "Hide crossover markers (Rate OL)"
        } else {
            "Show crossover markers (Rate OL)"
        };
        v.push(Entry::new("Analytic Tune", marks, Cmd::AnalyticTuneMarks));
        {
            let any = !crate::custom::all().is_empty();
            v.push(Entry::new("Custom series", "New custom series…", Cmd::NewCustom));
            v.push(Entry::new("Custom series", "Import custom series…", Cmd::ImportCustom));
            v.push(
                Entry::new("Custom series", "Export custom series…", Cmd::ExportCustom)
                    .needs(any, "No custom series yet"),
            );
        }
        v.push(Entry::new("File", "Preferences…", Cmd::Preferences).keys(PREFS));
        v.push(Entry::new("File", "Cache limit…", Cmd::CacheLimit));
        v.push(Entry::new("File", "Trusted certificates…", Cmd::TrustedCerts));
        v.push(Entry::new("File", "Exit", Cmd::Exit).keys(QUIT));
        // View
        for t in crate::theme::ThemeChoice::ALL {
            v.push(Entry::new("View", format!("Theme: {}", t.label()), Cmd::Theme(t)));
        }
        for f in crate::theme::ThemeFamily::ALL {
            v.push(Entry::new("View", format!("Theme: {}", f.label()), Cmd::ThemeFamily(f)));
        }
        for m in crate::clock::ClockMode::ALL {
            v.push(Entry::new("View", format!("Time: {}", m.label()), Cmd::Clock(m)));
        }
        v.push(Entry::new("View", "Fit all plots", Cmd::FitAll).keys(FIT_ALL));
        for (k, s, label) in super::scrub::KEYS {
            v.push(Entry::new("View", label, Cmd::Scrub(s)).keys(k).needs(n_logs > 0, NO_LOG));
        }
        // Playback (a live log follows its data instead: ▶ there).
        let recorded = self.st.current_log().is_some_and(|l| !l.is_live());
        let not_rec = if n_logs > 0 { "The log shown is live: ▶ follows its data" } else { NO_LOG };
        v.push(Entry::new("View", "Play forward", Cmd::Play(false)).keys(SPACE).needs(recorded, not_rec));
        v.push(Entry::new("View", "Play backward", Cmd::Play(true)).keys(SHIFT_SPACE).needs(recorded, not_rec));
        v.push(Entry::new("View", "Pause playback", Cmd::Pause).needs(self.st.playback.playing, "Nothing is playing"));
        let at_cursor = n_logs > 0 && self.st.shared.cursor_t.is_some();
        let no_cursor = if n_logs > 0 { "Place the cursor first (click a plot)" } else { NO_LOG };
        let mark = match self.st.shared.ruler {
            Some((_, None)) => "Set the A/B ruler's B at the cursor",
            _ => "Set the A/B ruler's A at the cursor",
        };
        v.push(Entry::new("View", mark, Cmd::RulerMark).keys(crate::app::RULER_MARK).needs(at_cursor, no_cursor));
        let peak = match self.st.shared.ruler {
            Some((_, None)) => "Set the A/B ruler's B at the nearest peak or trough",
            _ => "Set the A/B ruler's A at the nearest peak or trough",
        };
        v.push(
            Entry::new("View", peak, Cmd::RulerPeak)
                .keys(crate::app::RULER_PEAK)
                .needs(at_cursor, no_cursor)
                .needs(self.st.shared.active_plot.is_some(), "Click a plot first, to choose where to look"),
        );
        v.push(
            Entry::new("View", "Clear the A/B ruler", Cmd::ClearRuler)
                .needs(self.st.shared.ruler.is_some(), "No ruler is set"),
        );
        let cant = crate::notes::cant_add(&self.st);
        v.push(
            Entry::new("Notes", "Add note at the cursor (or across the A/B ruler)", Cmd::AddNote)
                .keys(crate::app::ADD_NOTE)
                .needs(cant.is_none(), cant.unwrap_or_default()),
        );
        let deleted = self.st.notes.deleted.is_some();
        v.push(
            Entry::new("Notes", "Undo deleting the note", Cmd::UndoDeleteNote)
                .needs(deleted, "No note deleted since one was last added or selected"),
        );
        let pause = if self.st.settings.pause_at_notes {
            "Stop pausing playback at notes"
        } else {
            "Pause playback at each note"
        };
        let sel = self.selected_note();
        v.push(
            Entry::new("Notes", "Keep the active plot as the selected note's view", Cmd::NoteView(true))
                .needs(sel.as_ref().is_some_and(|s| s.mine), "Select one of your notes first (Notes pane)")
                .needs(self.st.shared.active_plot.is_some(), "No plot is active"),
        );
        v.push(
            Entry::new("Notes", "Show the selected note's saved view", Cmd::NoteView(false))
                .needs(sel.is_some(), "Select a note first (Notes pane)")
                .needs(sel.as_ref().is_some_and(|s| s.note.view.is_some()), "The selected note has no saved view"),
        );
        v.push(Entry::new("Notes", pause, Cmd::PauseAtNotes));
        let pins = if self.st.map.show_notes { "Hide notes on the map" } else { "Show notes on the map" };
        v.push(Entry::new("Notes", pins, Cmd::MapNotes));
        let profile = if self.st.map.show_profile {
            "Hide the map's vertical profile (altitude over terrain)"
        } else {
            "Show the map's vertical profile (altitude over terrain)"
        };
        v.push(Entry::new("View", profile, Cmd::MapProfile));
        let profile = if self.st.view3d.show_profile {
            "Hide the 3D view's vertical profile (altitude over terrain)"
        } else {
            "Show the 3D view's vertical profile (altitude over terrain)"
        };
        v.push(Entry::new("View", profile, Cmd::View3dProfile));
        let tracked = self.st.current_log().is_some_and(|l| !l.track.is_empty());
        for (name, altitude) in
            [("Plot terrain under the track (DEM.Alt)", false), ("Plot altitude and terrain under the track", true)]
        {
            v.push(
                Entry::new("Plots", name, Cmd::PlotTerrain(altitude))
                    .needs(n_logs > 0, NO_LOG)
                    .needs(tracked, "This log has no position data"),
            );
        }
        let selected = self.st.current_log().is_some_and(|l| self.st.mission.has_selection(l.id));
        v.push(
            Entry::new("Mission", "Clear the selected mission command", Cmd::ClearMissionSelection)
                .needs(n_logs > 0, NO_LOG)
                .needs(selected, "No command is selected in the Mission pane"),
        );
        // As the Mission pane's menu: only with several versions to choose from.
        let missions = self.st.current_log().map_or(&[][..], |l| l.log.plans.get(logcore::PlanKind::Mission));
        if missions.len() > 1 {
            v.push(Entry::new("Mission", "Mission version: follow cursor", Cmd::MissionVersion(None)));
            for (k, m) in missions.iter().enumerate() {
                let from = crate::util::fmt_time(m.time);
                let label = format!("Mission version: {} of {} · from {from}", k + 1, missions.len());
                v.push(Entry::new("Mission", label, Cmd::MissionVersion(Some(k))));
            }
        }
        let sticks = if self.st.settings.hud_sticks.on {
            "Hide the RC sticks under the HUD"
        } else {
            "Show the RC sticks under the HUD"
        };
        v.push(Entry::new("HUD", sticks, Cmd::HudSticks));
        for m in crate::sticks::StickMode::ALL {
            v.push(Entry::new("HUD", format!("RC sticks: {} ({})", m.label(), m.describe()), Cmd::HudStickMode(m)));
        }
        for (name, args, what) in super::timecmd::COMMANDS {
            let e = Entry::new("View", format!("{what}… ({name} {args})"), Cmd::Complete(format!("{name} ")));
            v.push(e.needs(n_logs > 0, NO_LOG));
        }
        // Window
        for (ws, key) in crate::layout::Workspace::ALL.into_iter().zip(WORKSPACE_KEYS) {
            v.push(Entry::new("Workspace", ws.label(), Cmd::Workspace(ws)).keys(key));
        }
        v.push(Entry::new("Window", "Reset layout", Cmd::ResetLayout));
        for (i, ws) in self.saved_workspaces.iter().enumerate() {
            v.push(Entry::new("Workspace", ws.name.clone(), Cmd::SavedWorkspace(i)));
        }
        v.push(Entry::new("Window", "Save workspace…", Cmd::SaveWorkspace));
        for (i, ws) in self.saved_workspaces.iter().enumerate() {
            v.push(Entry::new("Window", format!("Delete saved workspace: {}", ws.name), Cmd::DeleteSavedWorkspace(i)));
        }
        if let Some((_, ws)) = &self.deleted_workspace {
            v.push(Entry::new("Window", format!("Undo deleting workspace: {}", ws.name), Cmd::UndoDeleteWorkspace));
        }
        let live = self.st.current_log().is_some_and(|l| l.is_live());
        for (i, (name, _, make)) in PANES.iter().enumerate() {
            let tab = make();
            let d = std::mem::discriminant(&tab);
            let open = self.tabs().any(|t| std::mem::discriminant(t) == d);
            let label = if open { format!("Close pane: {name}") } else { format!("Show pane: {name}") };
            // As the Panes menu: tools that read DataFlash logs are grayed while live.
            let why = format!("{name} {}", crate::tool_hints::LIVE_NO_DATAFLASH);
            v.push(
                Entry::new("Panes", label, Cmd::TogglePane(i)).needs(open || !(live && is_dataflash_only(&tab)), why),
            );
        }
        for (i, (label, _, make)) in super::TOOLS.iter().enumerate() {
            let why = format!("{label} {}", crate::tool_hints::LIVE_NO_DATAFLASH);
            v.push(Entry::new("Tools", *label, Cmd::OpenTool(i)).needs(!(live && is_dataflash_only(&make())), why));
        }
        for tool in crate::tool_sources::Tool::ALL {
            let e = Entry::new("Tools", format!("Plot sources: {}", tool.label()), Cmd::PlotSources(tool));
            let e = e.needs(n_logs > 0, NO_LOG);
            let why = format!("{} {}", tool.label(), crate::tool_hints::LIVE_NO_DATAFLASH);
            v.push(e.needs(!(live && tool.dataflash_only()), why));
        }
        let edited = self.st.logs.get(self.st.current).map_or(0, |l| self.st.params.edits.count(l.id));
        v.push(
            Entry::new("Parameters", "Edit parameters (note new values for a .param file)", Cmd::EditParams)
                .needs(n_logs > 0, NO_LOG),
        );
        v.push(
            Entry::new("Parameters", "Export edited parameters (.param)…", Cmd::ExportEditedParams)
                .needs(n_logs > 0, NO_LOG)
                .needs(edited > 0, crate::params::NO_EDITS),
        );
        v.push(
            Entry::new("Parameters", "Discard edited parameters (all new values)", Cmd::DiscardParamEdits)
                .needs(n_logs > 0, NO_LOG)
                .needs(edited > 0, crate::params::NO_EDITS),
        );
        v.push(Entry::new("Tools", "Campbell plot (gyro noise against motor speed)", Cmd::OpenCampbell));
        v.push(Entry::new("Tools", "Filter tool (Bode from parameters)", Cmd::OpenFilterTool));
        v.push(Entry::new("Tools", "Filter tool: Rate-PID response from parameters", Cmd::OpenRatePidTool));
        v.push(Entry::new("Plots", "New plot", Cmd::NewPlot).keys(NEW_PLOT));
        let mut plots: Vec<(u64, String, bool)> = self
            .tabs()
            .filter_map(|t| if let Tab::Plot(p) = t { Some((p.id, p.title.clone(), true)) } else { None })
            .chain(self.closed_plots.iter().map(|p| (p.id, p.title.clone(), false)))
            .collect();
        plots.sort_by_key(|(id, _, _)| *id);
        for (id, title, open) in plots {
            let label = if open { format!("Close plot: {title}") } else { format!("Reopen plot: {title}") };
            v.push(Entry::new("Plots", label, Cmd::TogglePlot(id)));
        }
        if !self.closed_plots.is_empty() {
            v.push(Entry::new("Plots", "Forget closed plots", Cmd::ForgetClosedPlots));
        }
        // The switches under the plots, and the filter.
        for (m, what) in Marker::ALL {
            let verb = if *m.switch(&mut self.st.settings) { "Hide" } else { "Show" };
            v.push(Entry::new("Plots", format!("{verb} {what} on the plots"), Cmd::Marker(m)));
        }
        let filter = &self.st.shared.filter;
        let mut modes: Vec<&String> = self.st.logs.iter().flat_map(|l| l.log.modes.iter().map(|m| &m.name)).collect();
        modes.sort();
        modes.dedup();
        for m in modes {
            let label = if filter.modes.contains(m) {
                format!("Filter: leave out mode {m}")
            } else {
                format!("Filter: only mode {m}")
            };
            v.push(Entry::new("Plots", label, Cmd::ToggleMode(m.clone())));
        }
        v.push(
            Entry::new("Plots", "Filter: clear modes (all modes)", Cmd::ClearModeFilter)
                .needs(!filter.modes.is_empty(), "No flight modes are filtered"),
        );
        v.push(Entry::new(
            "Plots",
            "Filter: only where a condition is true… (condition EXPR)",
            Cmd::Complete("condition ".into()),
        ));
        let label = if self.st.settings.link_tool_time {
            "Unlink the tuning tools' time from the plots"
        } else {
            "Link the tuning tools' time with the plots"
        };
        v.push(Entry::new("Plots", label, Cmd::LinkToolTime));
        {
            use crate::browser::{Fold, NOTHING_PLOTTED};
            let st = &self.st;
            let any = crate::browser::any_plotted(st);
            let e = Entry::new("Fields", "Collapse all messages in Fields", Cmd::Fields(Fold::CollapseAll));
            v.push(e.needs(n_logs > 0, NO_LOG));
            let e = Entry::new("Fields", "Expand only the plotted messages in Fields", Cmd::Fields(Fold::OnlyPlotted));
            v.push(e.needs(n_logs > 0, NO_LOG).needs(any, NOTHING_PLOTTED));
            let verb = if st.settings.field_descriptions { "Hide" } else { "Show" };
            v.push(Entry::new("Fields", format!("{verb} descriptions in Fields"), Cmd::FieldDescriptions));
        }
        v.push(
            Entry::new("Plots", "Filter: clear condition", Cmd::SetCondition(String::new()))
                .needs(!filter.condition.is_empty(), "No condition is set"),
        );
        // The active plot's toolbar.
        let active = self.st.shared.active_plot.and_then(|id| {
            self.tabs().find_map(|t| match t {
                Tab::Plot(p) if p.id == id => Some((p.series.len(), p.can_undo_clear(), p.auto_y(), p.axes())),
                _ => None,
            })
        });
        if let Some((n_series, can_undo_clear, auto_y, axes)) = &active {
            let (n_series, can_undo_clear, auto_y) = (*n_series, *can_undo_clear, *auto_y);
            let has_series = n_series > 0;
            v.push(Entry::new("Active plot", "Add series", Cmd::AddSeries));
            v.push(Entry::new(
                "Active plot",
                "Add fields, expressions or a preset… (add EXPR… | NAME)",
                Cmd::Complete("add ".into()),
            ));
            v.push(
                Entry::new("Active plot", "Clear", Cmd::ClearPlot).needs(has_series, "The active plot has no series"),
            );
            v.push(
                Entry::new("Active plot", "Undo clear", Cmd::UndoClear)
                    .needs(can_undo_clear, "Nothing cleared since a series was last added"),
            );
            let label = if auto_y { "Turn Auto Y off" } else { "Turn Auto Y on (fit the values in view)" };
            v.push(Entry::new("Active plot", label, Cmd::AutoY(!auto_y)));
            for how in crate::plot::Arrange::ALL {
                v.push(
                    Entry::new("Active plot", format!("Axes: {}", how.label()), Cmd::Axes(how))
                        .needs(n_series > 1, "The active plot has fewer than two series"),
                );
            }
            // As on each value axis' right-click menu (combining two either way is the same).
            use crate::plot::AxisAction;
            for (k, (ax, names, n)) in axes.iter().enumerate() {
                let mut add = |what: String, a| v.push(Entry::new("Active plot", what, Cmd::OnAxis(a)));
                for (to, with, _) in &axes[..k] {
                    let what = format!("Axes: Combine axis {} ({names}) with axis {} ({with})", ax + 1, to + 1);
                    add(what, AxisAction::Combine { from: *ax, to: *to });
                }
                if *n > 1 {
                    let what = format!("Axes: Split axis {} ({names}) into one axis per series", ax + 1);
                    add(what, AxisAction::Split(*ax));
                }
                add(format!("Axes: Fit axis {} ({names}) to the data in view", ax + 1), AxisAction::Fit(*ax));
            }
            v.push(
                Entry::new("Active plot", "Screenshot", Cmd::Screenshot)
                    .needs(has_series, "The active plot has no series"),
            );
            v.push(
                Entry::new("Active plot", "Save as a preset…", Cmd::SavePreset)
                    .needs(has_series, "The active plot has no series"),
            );
        }
        v.push(Entry::new("Preset", "Import graph file…", Cmd::ImportGraphs));
        v.push(Entry::new("Preset", "Open presets folder", Cmd::PresetsFolder));
        // Presets: into the active plot, as its Presets menu does, or a new one.
        let presets = self.applicable_presets();
        for (group, items) in presets.iter().flat_map(|a| a.groups.iter()) {
            for it in items {
                let (name, spec, spectrum) = (it.name.clone(), it.spec.clone(), it.show_spectrum);
                let (cmd, where_) = if active.is_some() {
                    (Cmd::Preset { name, spec, spectrum }, "in the active plot")
                } else {
                    (Cmd::PresetNewPlot { name, spec, spectrum }, "in a new plot")
                };
                v.push(Entry::new("Preset", format!("{group} › {}", it.name), cmd).detail(where_));
            }
        }
        // The log the panes show.
        if self.st.logs.len() > 1 {
            for (i, l) in self.st.logs.iter().enumerate() {
                v.push(Entry::new("Log", format!("Show #{} {}", i + 1, l.name), Cmd::ShowLog(i)));
            }
        }
        // Help
        for p in crate::help::Page::ALL {
            let e = Entry::new("Help", p.label(), Cmd::Help(p));
            v.push(if p == crate::help::Page::Start { e.keys(F1) } else { e });
        }
        let any = !self.st.settings.learned_hints.is_empty();
        v.push(Entry::new("Help", "Show hints again", Cmd::ShowHints).needs(any, "No hints have been dismissed"));
        v.push(Entry::new("Help", format!("Notices this session ({})…", self.st.notice_log.len()), Cmd::Notices));
        v.push(Entry::new("Help", "Check for updates…", Cmd::CheckUpdates));
        // Last, and by name and folder: full paths would fill the list and match almost
        // any letters typed.
        for p in &self.st.settings.recent {
            let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
            let dir = p.parent().and_then(|d| d.file_name()).map(|d| format!("  ({})", d.to_string_lossy()));
            v.push(Entry::new("Open recent", format!("{name}{}", dir.unwrap_or_default()), Cmd::OpenRecent(p.clone())));
        }
        // MAVExplorer's commands: one with arguments is put in the box to type them after.
        for (name, args, what) in super::mavexplorer::COMMANDS {
            let label = if args.is_empty() { format!("{name}: {what}") } else { format!("{name} {args}: {what}") };
            let e = match self.typed(name).filter(|_| args.is_empty() || args.starts_with('[')) {
                Some(t) => Entry::new("MAVExplorer", label, t.cmd).enabled(t.enabled),
                None => Entry::new("MAVExplorer", label, Cmd::Complete(format!("{name} "))),
            };
            v.push(e);
        }
        v
    }

    /// The presets that apply to the current log, worked out once per log.
    pub(super) fn applicable_presets(&mut self) -> Option<std::sync::Arc<crate::presets::Applicable>> {
        let l = self.st.current_log()?;
        let key = l.key();
        if self.st.presets_for.as_ref().is_none_or(|(k, _)| *k != key) {
            let a = crate::presets::applicable(&self.st.presets, &l.log);
            self.st.presets_for = Some((key, std::sync::Arc::new(a)));
        }
        self.st.presets_for.as_ref().map(|p| p.1.clone())
    }

    /// Do what `cmd` names, as its menu item does.
    pub(super) fn run(&mut self, ctx: &egui::Context, cmd: Cmd) {
        match cmd {
            Cmd::Open => self.open_dialog(),
            Cmd::Connect => self.connect = Some(ConnectDialog::new(&self.st.settings.live_source)),
            Cmd::OpenVideo => crate::video::open_dialog(ctx, &mut self.st),
            Cmd::SyncVideo => crate::video::start_sync(&mut self.st),
            Cmd::CloseVideo => crate::video::close(&mut self.st),
            Cmd::VideoOverlay => self.st.settings.video_overlay.on ^= true,
            Cmd::VideoOverlayHud => {
                let o = &mut self.st.settings.video_overlay;
                o.hud ^= true;
                o.on |= o.hud;
            }
            Cmd::OverlayWidgetOrder(i, op) => {
                let sel = crate::video::overlay_ui::apply(&mut self.st.settings.video_overlay.widgets, i, op);
                if self.st.video.edit.on {
                    self.st.video.edit.enter(Vec::new());
                    self.st.video.edit.select(sel);
                }
            }
            Cmd::OverlayPreset(k) => {
                crate::video::apply_overlay_preset(&mut self.st, k);
                self.st.show_pane = Some("Video");
            }
            Cmd::VideoOverlayWidget(i) => {
                let o = &mut self.st.settings.video_overlay;
                if let Some(w) = o.widgets.get_mut(i) {
                    w.shown ^= true;
                    // Shown with the overlay off: show the overlay too, as the HUD does.
                    o.on |= w.shown;
                }
            }
            Cmd::EditVideoOverlay => {
                let on = !self.st.video.edit.on;
                crate::video::edit_overlay(&mut self.st, on);
                self.st.show_pane = Some("Video");
            }
            Cmd::OverlayGroup => crate::video::overlay_ui::act(&mut self.st, crate::video::overlay_ui::Op::Group),
            Cmd::OverlayEnterGroup(i) => {
                crate::video::overlay_ui::enter_group(&mut self.st, i);
                self.st.show_pane = Some("Video");
            }
            Cmd::OverlayScript(i) => {
                crate::video::overlay_ui::edit_script(&mut self.st, i);
                self.st.show_pane = Some("Video");
            }
            Cmd::OverlayGrid => {
                crate::video::overlay_ui::toggle_grid(&mut self.st);
                if self.st.video.edit.on {
                    self.st.show_pane = Some("Video");
                }
            }
            Cmd::AddOverlayWidget(k) => {
                crate::video::add_overlay_widget(&mut self.st, k);
                self.st.show_pane = Some("Video");
            }
            Cmd::SaveForWebTools => crate::video::overlay_ui::save_for_webtools(&mut self.st),
            Cmd::SaveOverlayLayout => crate::video::save_layout(&mut self.st),
            Cmd::LoadOverlayLayout => crate::video::load_layout(&mut self.st),
            Cmd::VideoSound => crate::video::toggle_sound(&mut self.st.settings.video_sound),
            Cmd::ExportVideo => {
                self.st.video.exporting = true;
                self.st.show_pane = Some("Video");
            }
            Cmd::ClearLive(id) => {
                if let Some(k) = self.st.log(id).and_then(|l| l.live.as_ref()) {
                    k.control.clear.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Cmd::DownloadLogs(id) => self.st.download_dialog = Some(crate::live::DownloadDialog::new(&self.st, id)),
            Cmd::DownloadParams(id, go) => {
                if let Some(i) = self.st.log_index(id) {
                    self.st.current = i;
                    if let Some(k) = &self.st.logs[i].live {
                        k.download_params(go);
                    }
                    self.bring_forward("Parameters");
                }
            }
            Cmd::RequestRates(id) => {
                if let Some(l) = self.st.log(id) {
                    self.st.rates_dialog = Some(crate::live::RatesDialog::new(l));
                }
            }
            Cmd::Disconnect(id) => {
                for l in self.st.logs.iter().filter(|l| id.is_none_or(|id| l.id == id)) {
                    if let Some(k) = &l.live {
                        k.stop();
                    }
                }
            }
            Cmd::OpenRecent(p) => self.st.open(p),
            Cmd::CloseLog => self.close_current_log(),
            Cmd::ReopenLog => self.reopen_closed_logs(),
            Cmd::CloseAllLogs => self.close_all_logs(),
            Cmd::ReloadTlogs => self.st.reload_tlogs(),
            Cmd::ShowThrustCurve => {
                self.st.show_pane = Some("Info");
                self.st.info_reveal = Some("info-hw-thrust-curve");
            }
            Cmd::CheckReleases => {
                if let Some(l) = self.st.current_log() {
                    let hashes = crate::releases::hashes(&l.log, &crate::dronecan::nodes(&l.log));
                    self.st.releases.check(hashes, ctx.clone());
                    self.st.show_pane = Some("Info");
                }
            }
            Cmd::Export(k) => self.export(k),
            Cmd::Preferences => self.prefs.open = true,
            Cmd::AutoDownload(on) => {
                self.st.settings.auto_download = on;
                let dir = crate::live::download_dir(&self.st).map(|d| d.display().to_string()).unwrap_or_default();
                let what = if on {
                    format!(
                        "New logs will download into {dir} from the vehicles connected now, and each one that connects"
                    )
                } else {
                    "New logs won't download on their own".into()
                };
                self.st.notices.push((what, false));
            }
            Cmd::CacheLimit => self.prefs.open_section(crate::preferences::PrefSection::Storage),
            Cmd::TrustedCerts => self.prefs.open_section(crate::preferences::PrefSection::Connections),
            Cmd::Scrub(s) => self.scrub(s),
            Cmd::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Theme(t) => {
                self.st.settings.theme = t;
                crate::theme::apply(ctx, t);
            }
            Cmd::ThemeFamily(f) => {
                self.st.settings.theme_family = f;
                crate::theme::set_family(ctx, f);
            }
            Cmd::Clock(m) => self.st.settings.clock = m,
            Cmd::AnalyticTuneMarks => crate::analytic_tune::toggle_marks(&mut self.st),
            Cmd::ToggleExportNotes(false) => self.st.notes.in_exports ^= true,
            Cmd::ToggleExportNotes(true) => self.st.notes.in_anonymized ^= true,
            Cmd::FitAll => self.st.fit_all_plots(),
            Cmd::AddNote => crate::notes::add_here(&mut self.st),
            Cmd::RulerMark => {
                if let Some(t) = self.st.shared.cursor_t {
                    crate::plot::ruler_mark(&mut self.st.shared.ruler, t);
                }
            }
            Cmd::RulerPeak => self.st.shared.peak_asked = Some(false),
            Cmd::ClearRuler => self.st.shared.ruler = None,
            Cmd::UndoDeleteNote => {
                let st = &mut self.st;
                // Its log shown, if it was another: the Notes pane shows the current log's.
                let log = st.notes.deleted.as_ref().map(|(id, _)| *id);
                if let Some(i) = log.and_then(|id| st.log_index(id)) {
                    st.current = i;
                }
                if st.notes.undo_delete(&st.logs) {
                    st.show_pane = Some("Notes");
                }
            }
            Cmd::NoteView(save) => {
                if let (Some(s), Some(log)) = (self.selected_note(), self.st.current_log().map(|l| l.id)) {
                    self.note_view(match (save, s.note.view) {
                        (true, _) => crate::notes::ViewRequest::Save { log, id: s.note.id },
                        (false, Some(view)) => crate::notes::ViewRequest::Show { log, view },
                        (false, None) => return,
                    });
                }
            }
            Cmd::PauseAtNotes => self.st.settings.pause_at_notes ^= true,
            Cmd::MapNotes => self.st.map.show_notes ^= true,
            Cmd::PlotTerrain(altitude) => {
                if let Some(id) = self.st.current_log().map(|l| l.id) {
                    self.st.plot_terrain(id, altitude);
                }
            }
            Cmd::View3dProfile => {
                self.st.view3d.show_profile ^= true;
                if self.st.view3d.show_profile {
                    self.st.show_pane = Some("3D view");
                }
            }
            Cmd::MapProfile => {
                self.st.map.show_profile ^= true;
                if self.st.map.show_profile {
                    self.st.show_pane = Some("Map");
                }
            }
            Cmd::ClearMissionSelection => self.st.mission.clear_selection(),
            Cmd::MissionVersion(k) => {
                if let Some(id) = self.st.current_log().map(|l| l.id) {
                    self.st.mission.show_version(id, k);
                    self.run(ctx, Cmd::ShowPane("Mission"));
                }
            }
            Cmd::Play(reverse) => crate::playback::start(&mut self.st, reverse),
            Cmd::Pause => self.st.playback.playing = false,
            Cmd::LinkToolTime => self.st.settings.link_tool_time ^= true,
            Cmd::HudSticks => self.st.settings.hud_sticks.on ^= true,
            Cmd::HudStickMode(m) => self.st.settings.hud_sticks = crate::sticks::HudSticks { on: true, mode: m },
            Cmd::Cursor(t) => self.place_cursor(t),
            Cmd::Measure(a, b) => self.measure(a, b),
            Cmd::Range(a, b) => self.goto_range(a, b),
            Cmd::Workspace(ws) => self.apply_workspace(ws),
            Cmd::ResetLayout => self.reset_layout(),
            Cmd::SavedWorkspace(i) => {
                if i < self.saved_workspaces.len() {
                    self.apply_saved_workspace(i);
                }
            }
            Cmd::SaveWorkspace => self.save_workspace = Some((String::new(), false)),
            Cmd::DeleteSavedWorkspace(i) => {
                self.delete_saved_workspace(i);
            }
            Cmd::UndoDeleteWorkspace => self.undo_delete_workspace(),
            Cmd::TogglePane(i) => self.toggle_pane(PANES[i].2),
            Cmd::NewPlot => self.new_plot().start_new_series(),
            Cmd::TogglePlot(id) => {
                if self.closed_plots.iter().any(|p| p.id == id) {
                    self.reopen_plot(id);
                } else {
                    self.close_plot(id);
                }
            }
            Cmd::ForgetClosedPlots => self.closed_plots.clear(),
            Cmd::Marker(m) => *m.switch(&mut self.st.settings) ^= true,
            Cmd::ToggleMode(name) => {
                let mut f = self.st.shared.filter.modes.clone();
                match f.iter().position(|m| *m == name) {
                    Some(i) => {
                        f.remove(i);
                    }
                    None => f.push(name),
                }
                crate::time_filter::set_modes(&mut self.st, f);
            }
            Cmd::ClearModeFilter => crate::time_filter::set_modes(&mut self.st, Vec::new()),
            Cmd::SetCondition(c) => crate::time_filter::set_condition(&mut self.st, &c),
            Cmd::ImportGraphs => crate::presets::import_dialog(&mut self.st),
            Cmd::PresetsFolder => crate::presets::open_folder(&mut self.st),
            Cmd::AddSeries
            | Cmd::ClearPlot
            | Cmd::UndoClear
            | Cmd::AutoY(_)
            | Cmd::Axes(_)
            | Cmd::OnAxis(_)
            | Cmd::Screenshot
            | Cmd::SavePreset
            | Cmd::Preset { .. } => {
                let Some(id) = self.st.shared.active_plot else { return };
                // Taken out for the call, which needs the app state too.
                let Some(slot) = self.plot_mut(id) else { return };
                let mut tab = std::mem::replace(slot, PlotTab::new(id, ""));
                match cmd {
                    Cmd::AddSeries => tab.start_new_series(),
                    Cmd::ClearPlot => tab.clear(),
                    Cmd::UndoClear => tab.undo_clear(),
                    Cmd::AutoY(on) => tab.set_auto_y(on),
                    Cmd::OnAxis(action) => tab.act_on_axis(action),
                    Cmd::Axes(how) => crate::plot::arrange_axes(&mut self.st, &mut tab, how),
                    Cmd::Screenshot => crate::plot::screenshot(&mut tab),
                    Cmd::SavePreset => tab.open_save_preset(),
                    Cmd::Preset { name, spec, spectrum } => {
                        crate::plot::apply_preset(&mut self.st, &mut tab, name, &spec, spectrum)
                    }
                    _ => {}
                }
                if let Some(slot) = self.plot_mut(id) {
                    *slot = tab;
                }
            }
            Cmd::ShowLog(i) => {
                if i < self.st.logs.len() {
                    self.st.current = i;
                }
            }
            Cmd::Help(p) => self.help.show_page(p),
            Cmd::ShowHints => crate::util::set_learned(ctx, crate::util::Learned::default()),
            Cmd::Notices => self.notices_open = true,
            Cmd::CheckUpdates => {
                self.st.check_app_updates(true);
                self.prefs.open_section(crate::preferences::PrefSection::Updates);
            }
            Cmd::Graph(spec) => self.in_new_plot(|st, tab| {
                if spec.chars().count() <= 40 {
                    tab.title = spec.clone();
                }
                if let Some(e) = crate::plot::add_typed_spec(st, tab, &spec) {
                    st.notices.push((format!("graph: {e}"), true));
                }
            }),
            Cmd::AddToActive(spec) => {
                let Some(id) = self.st.shared.active_plot else { return };
                let Some(slot) = self.plot_mut(id) else { return };
                let mut tab = std::mem::replace(slot, PlotTab::new(id, ""));
                if let Some(e) = crate::plot::add_typed_spec(&mut self.st, &mut tab, &spec) {
                    self.st.notices.push((format!("Plot: {e}"), true));
                }
                if let Some(slot) = self.plot_mut(id) {
                    *slot = tab;
                }
            }
            Cmd::PresetNewPlot { name, spec, spectrum } => {
                self.in_new_plot(|st, tab| crate::plot::apply_preset(st, tab, name, &spec, spectrum))
            }
            Cmd::ParamsFilter { filter, non_default } => {
                self.st.params.filter = filter;
                self.st.params.only_non_default = non_default;
                self.bring_forward("Parameters");
            }
            Cmd::EditParams => {
                self.st.params.edits.on = true;
                self.bring_forward("Parameters");
            }
            Cmd::ExportEditedParams => crate::params::export_edited(&mut self.st),
            Cmd::DiscardParamEdits => {
                if let Some(id) = self.st.current_log().map(|l| l.id) {
                    self.st.params.edits.discard(id);
                }
            }
            Cmd::Events { filter, params_only } => {
                let m = &mut self.st.messages;
                m.filter = filter;
                (m.text, m.events, m.errors, m.modes, m.params) =
                    if params_only { (false, false, false, false, true) } else { (true, true, true, false, false) };
                self.bring_forward("Events");
            }
            Cmd::Dump(msg) => {
                self.st.rows.msg = msg;
                self.st.rows.field = None;
                self.bring_forward("Rows");
            }
            Cmd::ShowPane(name) => self.bring_forward(name),
            Cmd::OpenTool(i) => self.open_tool((super::TOOLS[i].2)()),
            Cmd::PlotSources(tool) => self.plot_tool_sources(tool, false),
            Cmd::OpenFilterTool => {
                self.st.spectrum.open_filter_tool();
                self.open_tool(Tab::Spectrum);
            }
            Cmd::OpenCampbell => {
                self.st.spectrum.open_campbell();
                self.open_tool(Tab::Spectrum);
            }
            Cmd::OpenRatePidTool => {
                self.st.spectrum.open_rate_pid_tool();
                self.open_tool(Tab::Spectrum);
            }
            Cmd::FieldDescriptions => self.st.settings.field_descriptions ^= true,
            Cmd::Fields(fold) => {
                // A filter would hold every message it matches open.
                self.browser.filter.clear();
                self.browser.fold = Some(fold);
                self.bring_forward("Fields");
            }
            Cmd::Find(text) => {
                self.browser.filter = text;
                self.bring_forward("Fields");
            }
            Cmd::NewCustom => crate::custom::open_editor(ctx, None, ""),
            Cmd::ImportCustom => crate::custom::import_dialog(&mut self.st),
            Cmd::ExportCustom => crate::custom::export_dialog(&mut self.st),
            // Handled by the palette, which stays open.
            Cmd::Complete(_) | Cmd::Nothing => {}
        }
    }

    /// A new plot, filled by `fill` (which also gets the app state), made the active one.
    pub(super) fn in_new_plot(&mut self, fill: impl FnOnce(&mut AppState, &mut PlotTab)) {
        let id = self.new_plot().id;
        let Some(slot) = self.plot_mut(id) else { return };
        let mut tab = std::mem::replace(slot, PlotTab::new(id, ""));
        tab.edit = None;
        fill(&mut self.st, &mut tab);
        if let Some(slot) = self.plot_mut(id) {
            *slot = tab;
        }
        self.st.shared.active_plot = Some(id);
    }

    /// Ctrl+K opens (or closes) the palette, and / opens it; draw it while open.
    pub(super) fn palette(&mut self, ctx: &egui::Context) {
        // Ctrl+K, or Ctrl+Shift+P from VS Code habit.
        if ctx.input_mut(|i| i.consume_shortcut(&PALETTE_ALT) || i.consume_shortcut(&PALETTE)) {
            if self.palette.open {
                self.palette.open = false;
            } else {
                self.palette.show();
            }
        }
        // Or /, unless typing (it divides in expressions). By the character, not the key: /
        // is Shift+7 on many keyboards. Taken out, so the palette's box doesn't get it.
        if crate::util::bare_keys_free(ctx) {
            let slash = |e: &egui::Event| matches!(e, egui::Event::Text(t) if t == PALETTE_CHAR);
            let typed = ctx.input_mut(|i| {
                let n = i.events.len();
                i.events.retain(|e| !slash(e));
                i.events.len() < n
            });
            if typed {
                self.palette.show();
            }
        }
        crate::util::hold_bare_keys(ctx, self.palette.open);
        if !self.palette.open {
            return;
        }
        let mut entries = self.commands();
        let query = self.palette.query.clone();
        let presets = SamePresets(self.applicable_presets());
        let has_plot = self.st.shared.active_plot.is_some();
        let key: CacheKey =
            (query.clone(), self.st.current_log().map(|l| l.key()), crate::custom::generation(), presets, has_plot);
        if self.palette.cached.as_ref().is_none_or(|c| c.0 != key) {
            let typed = self.typed(&query);
            let (front, ranked) = self.completions(&query);
            self.palette.cached = Some((key, typed, front, ranked));
        }
        let (_, typed, front, ranked) = self.palette.cached.clone().expect("just made");
        // Not cached: a time counts from the cursor, which playback moves, and is read on
        // the clock, which can change while the palette is open.
        let typed = self.typed_time(&query).or(typed);
        entries.extend(ranked);
        let q = crate::util::Fuzzy::new(&query);
        let mut shown: Vec<(i32, usize)> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| q.score(&format!("{} {}", e.group, e.label)).map(|s| (s, i)))
            .collect();
        // Best first; ties keep menu order. Letters merely in order ("kml" in a long file name)
        // are dropped when there are better matches than them.
        shown.sort_by_key(|&(s, i)| (std::cmp::Reverse(s), i));
        if let Some(&(best, _)) = shown.first() {
            shown.retain(|&(s, _)| s * 2 >= best);
        }
        // A MAVExplorer command being typed comes first (Enter runs it), then completions.
        let mut first = Vec::new();
        for e in typed.into_iter().chain(front) {
            entries.push(e);
            first.push((i32::MAX, entries.len() - 1));
        }
        shown.splice(0..0, first);
        let n = shown.len();
        let (up, down, enter, esc, tab) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
            )
        });
        let is_completion = |&(_, i): &(i32, usize)| entries[i].enabled && matches!(entries[i].cmd, Cmd::Complete(_));
        let p = &mut self.palette;
        if down && n > 0 {
            p.sel = (p.sel + 1) % n;
        }
        if up && n > 0 {
            p.sel = (p.sel + n - 1) % n;
        }
        p.sel = p.sel.min(n.saturating_sub(1));
        // Nothing typed: Tab takes only the line chosen (the first completion would be one
        // of the commands listed far down). After the arrows, so the key line is this frame's.
        let typed_any = !query.trim().is_empty();
        let sel_completes = shown.get(p.sel).is_some_and(is_completion);
        let can_complete = sel_completes || (typed_any && shown.iter().any(is_completion));
        let mut chosen = enter.then(|| enter_target(&entries, &shown, p.sel)).flatten();
        // Tab: the chosen completion, or the first.
        if tab {
            chosen = shown
                .get(p.sel)
                .filter(|r| is_completion(r))
                .or_else(|| shown.iter().find(|r| typed_any && is_completion(r)))
                .map(|&(_, i)| i);
        }
        let mut scroll_to_sel = up || down;
        let area = egui::Area::new(egui::Id::unique("command-palette"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(WIDTH);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut p.query)
                            .hint_text(
                                "Type an action (open, export kml, theme…) or a MAVExplorer command (graph ATT.Roll)",
                            )
                            .desired_width(f32::INFINITY),
                    );
                    if std::mem::take(&mut p.focus) {
                        r.request_focus();
                    }
                    if std::mem::take(&mut p.cursor_end) {
                        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                            let end = egui::text::CCursor::new(p.query.chars().count());
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                            state.store(ui.ctx(), r.id);
                        }
                    }
                    if r.changed() {
                        p.sel = 0;
                        scroll_to_sel = true;
                    }
                    ui.separator();
                    if shown.is_empty() {
                        ui.label(RichText::new("Nothing matches").weak());
                    }
                    egui::ScrollArea::vertical().max_height(LIST_H).show(ui, |ui| {
                        for (row, &(_, i)) in shown.iter().enumerate() {
                            let e = &entries[i];
                            let selected = row == p.sel;
                            let r = palette_row(ui, e, selected);
                            if selected && scroll_to_sel {
                                r.scroll_to_me(None);
                            }
                            if r.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                                p.sel = row;
                            }
                            if r.clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                    let keys = if can_complete {
                        "↑↓ choose · Tab complete · Enter run · Esc close"
                    } else {
                        "↑↓ choose · Enter run · Esc close"
                    };
                    ui.label(RichText::new(keys).small().weak());
                });
            });
        let clicked_away = ctx.input(|i| i.pointer.any_pressed())
            && !area.response.rect.contains(ctx.pointer_interact_pos().unwrap_or_default());
        if esc || clicked_away {
            self.palette.open = false;
        }
        if let Some(i) = chosen {
            let e = &entries[i];
            if !e.enabled {
                // (a line that can't run: nothing, even a completion)
            } else if let Cmd::Complete(text) = &e.cmd {
                let p = &mut self.palette;
                p.query = text.clone();
                p.sel = 0;
                p.focus = true;
                p.cursor_end = true;
            } else {
                self.palette.open = false;
                let cmd = e.cmd.clone();
                self.run(ctx, cmd);
            }
        }
    }
}

/// What Enter takes, with line `sel` of `shown` selected: that line, unless it is the typed
/// command and can't run (graph ATT.R, graph roll); then a suggestion for it instead: a
/// preset listed for the text (as MAVExplorer's graph runs a named graph), else the first
/// completion. Only the typed command's own suggestions, which come first (`i32::MAX`):
/// another line that can't run (Close log, with none open) is left as it is. Tab still
/// takes any completion.
fn enter_target(entries: &[Entry], shown: &[(i32, usize)], sel: usize) -> Option<usize> {
    let &(score, i) = shown.get(sel)?;
    if entries[i].enabled || score != i32::MAX {
        return Some(i);
    }
    let own = || shown.iter().filter(|r| r.0 == i32::MAX).map(|r| r.1);
    own()
        .find(|&k| entries[k].enabled && matches!(entries[k].cmd, Cmd::PresetNewPlot { .. } | Cmd::AddToActive(_)))
        .or_else(|| own().find(|&k| entries[k].enabled && matches!(entries[k].cmd, Cmd::Complete(_))))
        .or(Some(i))
}

/// One palette line: where it lives (weak), its name, and its shortcut at the right.
fn palette_row(ui: &mut egui::Ui, e: &Entry, selected: bool) -> egui::Response {
    let v = ui.visuals().clone();
    let text = if e.enabled { v.text_color() } else { v.weak_text_color() };
    let weak = v.weak_text_color();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = ui.available_width();
    let painter = ui.painter().clone();
    let group = painter.layout_no_wrap(e.group.to_string(), font.clone(), weak);
    let right = match &e.shortcut {
        Some(k) => ui.ctx().format_shortcut(k),
        None => e.detail.clone(),
    };
    let key = (!right.is_empty()).then(|| {
        // A long detail (a function's help) is cut, not the name.
        let mut job = egui::text::LayoutJob::simple_singleline(right, font.clone(), weak);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width * 0.45);
        painter.layout_job(job)
    });
    let label_x = 6.0 + group.size().x + 8.0;
    let key_w = key.as_ref().map_or(0.0, |k| k.size().x + 12.0);
    // Long lines (a command's explanation) wrap rather than run off the box.
    let label = painter.layout(e.label.clone(), font, text, (width - label_x - key_w - 6.0).max(80.0));
    let h = ui.spacing().interact_size.y.max(label.size().y + 4.0);
    let (rect, r) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::click());
    if selected {
        painter.rect_filled(rect, 3.0, v.selection.bg_fill);
    }
    let top = rect.top() + (h - label.size().y) / 2.0;
    painter.galley(egui::pos2(rect.left() + 6.0, top), group, weak);
    painter.galley(egui::pos2(rect.left() + label_x, top), label, text);
    if let Some(k) = key {
        painter.galley(egui::pos2(rect.right() - 6.0 - k.size().x, top), k, weak);
    }
    match &e.why {
        _ if e.enabled => r,
        Some(why) => r.on_hover_text(why),
        None if e.group == "MAVExplorer" => r,
        None => r.on_hover_text("Not available now"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enter on the typed command that can't run takes its own suggestion; on any other
    /// line it takes that line, even one that can't run (which then does nothing).
    #[test]
    fn enter_takes_only_the_typed_commands_suggestions() {
        let entries = vec![
            Entry::new("MAVExplorer", "graph ATT.R", Cmd::Nothing).enabled(false),
            Entry::new("MAVExplorer", "ATT.Roll", Cmd::Complete("graph ATT.Roll".into())),
            Entry::new("File", "Close log", Cmd::Nothing).enabled(false),
            Entry::new("View", "Place the cursor at a time… (cursor TIME)", Cmd::Complete("cursor ".into())),
            Entry::new("File", "Open…", Cmd::Nothing),
        ];
        let typed = [(i32::MAX, 0), (i32::MAX, 1), (300, 2), (200, 3), (100, 4)];
        assert_eq!(enter_target(&entries, &typed, 0), Some(1), "the typed command's completion");
        assert_eq!(enter_target(&entries, &typed, 2), Some(2), "Close log stays Close log");
        assert_eq!(enter_target(&entries, &typed, 4), Some(4));
        assert_eq!(enter_target(&entries, &typed, 9), None);
        // Nothing typed: no suggestion is the typed command's.
        let plain = [(300, 2), (200, 3), (100, 4)];
        assert_eq!(enter_target(&entries, &plain, 0), Some(2), "not the cursor completion");
        // A preset named by the text comes before completions.
        let mut with_preset = entries.clone();
        with_preset.push(Entry::new(
            "Presets",
            "Attitude",
            Cmd::PresetNewPlot { name: "Attitude".into(), spec: "ATT.Roll".into(), spectrum: false },
        ));
        let typed = [(i32::MAX, 0), (i32::MAX, 1), (i32::MAX, 5), (200, 3)];
        assert_eq!(enter_target(&with_preset, &typed, 0), Some(5));
        // So does one that `add` would put on the active plot.
        with_preset[5].cmd = Cmd::AddToActive("ATT.Roll".into());
        assert_eq!(enter_target(&with_preset, &typed, 0), Some(5));
    }
}
