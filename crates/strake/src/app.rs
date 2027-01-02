//! Main window: menu bar, notices and the dockable pane layout.

mod actions;
mod complete;
mod mavexplorer;
mod palette;
mod scrub;
mod timecmd;

pub(crate) use mavexplorer::COMMANDS as MAVEXPLORER_COMMANDS;
pub(crate) use palette::{PALETTE, PALETTE_ALT, PALETTE_CHAR};

use crate::browser::BrowserState;
use crate::layout::{
    default_layout, place_tab, restore_layout, save_layout, FieldsWidth, Pane, SavedTab, Workspace, EXTRA_PANES_KEY,
    LAYOUT_KEY, WORKSPACE_KEY,
};
use crate::plot::PlotTab;
use crate::state::{AppState, Settings};
use crate::tool_sources::Tool;
use egui::RichText;
use egui_dock::{DockArea, DockState, Style, TabViewer};

pub(crate) enum Tab {
    Browser,
    // Boxed: a plot's state is far larger than the other panes' (nothing).
    Plot(Box<PlotTab>),
    Map,
    View3D,
    Params,
    Messages,
    Mission,
    Rows,
    Xy,
    Hud,
    Video,
    Info,
    Spectrum,
    PidReview,
    MagFit,
    AirspeedFit,
    SysId,
    AnalyticTune,
    LogFinder,
    Notes,
}

type NewTab = fn() -> Tab;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaneGroup {
    Views,
    LogData,
    Analysis,
}

impl PaneGroup {
    fn label(self) -> &'static str {
        match self {
            PaneGroup::Views => "Views",
            PaneGroup::LogData => "Log data",
            PaneGroup::Analysis => "Analysis",
        }
    }
}

/// The single-instance panes, in menu order, with their titles (also used on their tabs).
const PANES: [(&str, PaneGroup, NewTab); 19] = [
    ("Fields", PaneGroup::Views, || Tab::Browser),
    ("Map", PaneGroup::Views, || Tab::Map),
    ("3D view", PaneGroup::Views, || Tab::View3D),
    ("XY plot", PaneGroup::Views, || Tab::Xy),
    ("HUD", PaneGroup::Views, || Tab::Hud),
    ("Video", PaneGroup::Views, || Tab::Video),
    ("Parameters", PaneGroup::LogData, || Tab::Params),
    ("Events & messages", PaneGroup::LogData, || Tab::Messages),
    ("Mission", PaneGroup::LogData, || Tab::Mission),
    ("Rows", PaneGroup::LogData, || Tab::Rows),
    ("Info", PaneGroup::LogData, || Tab::Info),
    ("Log finder", PaneGroup::LogData, || Tab::LogFinder),
    ("Notes", PaneGroup::LogData, || Tab::Notes),
    ("Spectrum", PaneGroup::Analysis, || Tab::Spectrum),
    ("PID review", PaneGroup::Analysis, || Tab::PidReview),
    ("Analytic Tune", PaneGroup::Analysis, || Tab::AnalyticTune),
    ("SysID", PaneGroup::Analysis, || Tab::SysId),
    ("MAGFit", PaneGroup::Analysis, || Tab::MagFit),
    ("Airspeed Fit", PaneGroup::Analysis, || Tab::AirspeedFit),
];

/// The Tools menu: each opens its pane in the Tuning / Analysis workspace. Label, hover
/// text, pane.
pub(super) const TOOLS: [(&str, &str, NewTab); 6] = [
    ("Spectrum / Filter Tool", "Gyro noise spectrum and filter Bode simulator", || Tab::Spectrum),
    ("PID review", "Step response and PID tuning review", || Tab::PidReview),
    ("Analytic Tune", "Rate and attitude loop predictions from RATE or SIDP", || Tab::AnalyticTune),
    ("SysID", "Frequency response (H1) and transfer-function fit", || Tab::SysId),
    ("MAGFit", "Compass orientation, offsets and motor interference fit", || Tab::MagFit),
    ("Airspeed Fit", "ARSPD_RATIO calibration from the wind triangle", || Tab::AirspeedFit),
];

/// The tool a pane is, for its Plot sources.
fn tool_of(tab: &Tab) -> Option<Tool> {
    Some(match tab {
        Tab::Spectrum => Tool::Spectrum,
        Tab::PidReview => Tool::PidReview,
        Tab::AnalyticTune => Tool::AnalyticTune,
        Tab::SysId => Tool::SysId,
        Tab::MagFit => Tool::MagFit,
        Tab::AirspeedFit => Tool::AirspeedFit,
        _ => return None,
    })
}

/// Tools that read DataFlash logs and have nothing to show on a live MAVLink stream.
pub(super) fn is_dataflash_only(tab: &Tab) -> bool {
    matches!(tab, Tab::PidReview | Tab::MagFit | Tab::AirspeedFit | Tab::SysId | Tab::AnalyticTune)
}

fn pane_title(tab: &Tab) -> &'static str {
    let d = std::mem::discriminant(tab);
    PANES.iter().find(|(_, _, mk)| std::mem::discriminant(&mk()) == d).map(|(n, _, _)| *n).unwrap_or("")
}

/// The tab bars' cursor. The dock shows a grab hand on every tab it hovers, which reads as
/// noise; here it is the plain pointer until a tab is pressed, then the closed hand for as
/// long as it is held (the dock itself waits for the pointer to move first).
fn tab_cursor(ctx: &egui::Context, dock: &DockState<Tab>) {
    let bars: Vec<egui::Rect> = dock
        .iter_leaves()
        .filter(|(_, l)| !l.tab_bar_hidden)
        .map(|(_, l)| egui::Rect::from_min_max(l.rect.min, egui::pos2(l.rect.max.x, l.viewport.min.y)))
        .filter(|r| r.height() > 0.0)
        .collect();
    let in_bar = |p: Option<egui::Pos2>| p.is_some_and(|p| bars.iter().any(|r| r.contains(p)));
    let (hover, origin, down) =
        ctx.input(|i| (i.pointer.hover_pos(), i.pointer.press_origin(), i.pointer.primary_down()));
    let cursor = ctx.output(|o| o.cursor_icon);
    if down && in_bar(origin) && ctx.dragged_id().is_some() {
        // A tab held, moved or not (the tab bar's buttons don't drag).
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if cursor == egui::CursorIcon::Grab && in_bar(hover) {
        ctx.set_cursor_icon(egui::CursorIcon::Default);
    }
}

/// A tab button as drawn this frame, for [`hide_idle_close_buttons`].
struct TabButton {
    key: TabKey,
    rect: egui::Rect,
    /// The part of it not scrolled out of the tab bar.
    visible: egui::Rect,
    layer: egui::LayerId,
    pointed: bool,
}

/// Each tab's close × shows only on the tabs in front and the one under the pointer: the
/// rest are covered with the tab's own color. Their widths stay put, and a pointer on the way
/// to an × is over its tab, so the × is in view before it can be clicked.
fn hide_idle_close_buttons(ctx: &egui::Context, dock: &DockState<Tab>, buttons: &[TabButton], style: &Style) {
    if ctx.dragged_id().is_some() {
        return;
    }
    let front: Vec<TabKey> = dock.iter_leaves().filter_map(|(_, l)| l.tabs.get(l.active.0).map(TabKey::of)).collect();
    // egui_dock's × sits centered in a square this wide at the tab's right end.
    let size = style.tab_bar.height.min(24.0);
    for b in buttons.iter().filter(|b| !b.pointed && !front.contains(&b.key)) {
        let center = egui::pos2(b.rect.right() - size / 2.0, b.rect.center().y);
        let cover = egui::Rect::from_center_size(center, egui::vec2(12.0, 12.0));
        ctx.layer_painter(b.layer).with_clip_rect(b.visible).rect_filled(cover, 0.0, style.tab.inactive.bg_fill);
    }
}

/// Names one tab, wherever it is: a plot by its id, any other pane by its kind (one of each).
#[derive(Clone, Copy, PartialEq)]
enum TabKey {
    Plot(u64),
    Pane(std::mem::Discriminant<Tab>),
}

impl TabKey {
    fn of(tab: &Tab) -> TabKey {
        match tab {
            Tab::Plot(p) => TabKey::Plot(p.id),
            other => TabKey::Pane(std::mem::discriminant(other)),
        }
    }

    fn matches(self, tab: &Tab) -> bool {
        TabKey::of(tab) == self
    }
}

/// A tab's right-click menu choice, carried out once the dock has been drawn.
enum PaneAction {
    /// Show the pane in its own OS window.
    PopOut,
    /// Dock the pane along an outer edge of the main window.
    ToEdge(egui_dock::Split),
}

/// A pane popped out of the dock into its own OS window. Closing the window docks it again.
struct PoppedOut {
    tab: Tab,
    viewport: egui::ViewportId,
    /// Where the pane was, in screen points, for the new window's first place and size.
    rect: Option<egui::Rect>,
}

pub struct App {
    dock: DockState<Tab>,
    /// Panes in their own windows, outside the dock.
    popped: Vec<PoppedOut>,
    st: AppState,
    browser: BrowserState,
    next_plot: u64,
    /// Plots closed this session, kept so they can be reopened with their series.
    closed_plots: Vec<PlotTab>,
    /// Last workspace preset applied (or `None` if unknown from older saved state).
    workspace: Option<Workspace>,
    /// Single-instance panes explicitly opened outside the current workspace preset.
    extra_panes: Vec<Pane>,
    toasts: crate::toasts::Toasts,
    help: crate::help::HelpState,
    prefs: crate::preferences::PrefsState,
    /// Help → Notices this session.
    notices_open: bool,
    /// How many of `st.notice_log` the user has seen in the history: the rest are counted
    /// in the menu bar.
    notices_seen: usize,
    palette: palette::Palette,
    screenshot: Option<crate::screenshot::Screenshot>,
    fields: FieldsWidth,
    last_title: String,
    /// `STRAKE_CLOCK`'s mode and the saved one it stands in for this run: saved back
    /// unless the user picks another clock meanwhile.
    env_clock: Option<(crate::clock::ClockMode, crate::clock::ClockMode)>,
    /// The log Close log closed last, for File → Reopen closed log.
    /// What Close log or Close all logs closed last, for Reopen closed log.
    closed_logs: Vec<ClosedLog>,
    /// The saved workspace deleted last, and its place in the list, to undo that.
    deleted_workspace: Option<(usize, crate::saved_workspaces::SavedWorkspace)>,
    /// Workspaces saved with Window → Save workspace….
    saved_workspaces: Vec<crate::saved_workspaces::SavedWorkspace>,
    /// The Save workspace dialog, while open: the name and whether to keep the series.
    save_workspace: Option<(String, bool)>,
    /// The File → Connect… dialog: UDP (true) or TCP, and the address.
    connect: Option<ConnectDialog>,
    /// Series a saved workspace gives its plots (plot id, graph spec), added once a log is open.
    pending_series: Vec<(u64, String)>,
}

/// A closed log: enough to read it again and put its series back. The log
/// itself isn't kept (closing one frees its memory).
struct ClosedLog {
    path: std::path::PathBuf,
    name: String,
    id: crate::state::LogId,
    offset: f64,
    /// (plot id, row, series) for every plot, open or closed, that showed it.
    series: Vec<(u64, usize, crate::state::SeriesSpec)>,
}

/// Why Reload tlogs can't run.
const NO_TLOG: &str = "No .tlog file is open (a live log is read again once it is disconnected)";
const SETTINGS_KEY: &str = "settings";
pub(crate) const OPEN: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::O);
pub(crate) const NEW_PLOT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::N);
pub(crate) const FIT_ALL: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Num0);
pub(crate) const PREFS: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Comma);
pub(crate) const CLOSE_LOG: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::W);
/// The A/B ruler at the cursor, as Shift+click under the pointer: A, then B, then A again.
pub(crate) const RULER_MARK: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::M);
/// The same at the peak or trough nearest the cursor.
pub(crate) const RULER_PEAK: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::M);
/// A note at the cursor (or across the ruler), when not typing.
pub(crate) const ADD_NOTE: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::N);
pub(crate) const QUIT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Q);
pub(crate) const REOPEN_LOG: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers { shift: true, ..egui::Modifiers::COMMAND }, egui::Key::T);
/// Window → workspaces, in `Workspace::ALL` order.
pub(crate) const WORKSPACE_KEYS: [egui::KeyboardShortcut; 5] = {
    use egui::{Key, KeyboardShortcut, Modifiers};
    [
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Num1),
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Num2),
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Num3),
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Num4),
        KeyboardShortcut::new(Modifiers::COMMAND, Key::Num5),
    ]
};

impl App {
    /// Every open tab: the dock's, then the popped-out panes'.
    fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.dock.iter_all_tabs().map(|(_, t)| t).chain(self.popped.iter().map(|p| &p.tab))
    }

    fn tabs_mut(&mut self) -> impl Iterator<Item = &mut Tab> {
        self.dock.iter_all_tabs_mut().map(|(_, t)| t).chain(self.popped.iter_mut().map(|p| &mut p.tab))
    }

    /// Bring a tab to the front: its tab in the dock, or its own window.
    fn focus(&mut self, ctx: &egui::Context, key: TabKey) -> bool {
        if let Some(path) = self.dock.find_tab_from(|t| key.matches(t)) {
            let _ = self.dock.set_active_tab(path);
            true
        } else if let Some(p) = self.popped.iter().find(|p| key.matches(&p.tab)) {
            ctx.send_viewport_cmd_to(p.viewport, egui::ViewportCommand::Focus);
            true
        } else {
            false
        }
    }

    /// Bring the pane whose title starts with `name` (case ignored) to the front, opening it
    /// in its usual place if it isn't in the layout.
    fn bring_forward(&mut self, name: &str) {
        let name = name.to_ascii_lowercase();
        let named = |t: &Tab| pane_title(t).to_ascii_lowercase().starts_with(&name);
        let found = self.tabs().find(|t| !matches!(t, Tab::Plot(_)) && named(t)).map(TabKey::of);
        if let Some(key) = found {
            let ctx = self.st.ctx.clone();
            self.focus(&ctx, key);
        } else if let Some((_, _, make)) = PANES.iter().find(|(_, _, make)| named(&make())) {
            self.place(make());
        }
    }

    /// Move a tab out of the dock into its own window.
    fn pop_out(&mut self, key: TabKey) {
        let Some(path) = self.dock.find_tab_from(|t| key.matches(t)) else {
            return;
        };
        // The pane's place on screen: its leaf's area, offset by the main window's position.
        let leaf_rect = match &self.dock[path.surface][path.node] {
            egui_dock::Node::Leaf(l) => Some(l.rect),
            _ => None,
        };
        let origin = self.st.ctx.input(|i| i.viewport().inner_rect.map(|r| r.min));
        let rect = leaf_rect.zip(origin).map(|(r, o)| r.translate(o.to_vec2()));
        let Some(tab) = self.dock.remove_tab(path) else {
            return;
        };
        let viewport = egui::ViewportId::from_hash_of(("popped-out", popped_salt(&tab)));
        self.popped.push(PoppedOut { tab, viewport, rect });
    }

    /// Dock a popped-out pane again, in its usual place.
    fn dock_back(&mut self, i: usize) {
        let p = self.popped.remove(i);
        let key = TabKey::of(&p.tab);
        self.place(p.tab);
        let ctx = self.st.ctx.clone();
        self.focus(&ctx, key);
    }

    /// Move a tab to an outer edge of the main window, a quarter of its width or height.
    fn move_to_edge(&mut self, key: TabKey, edge: egui_dock::Split) {
        let Some(path) = self.dock.find_tab_from(|t| key.matches(t)) else {
            return;
        };
        let Some(tab) = self.dock.remove_tab(path) else {
            return;
        };
        let main = self.dock.main_surface_mut();
        if main.is_empty() {
            main.push_to_focused_leaf(tab);
        } else {
            // The fraction is the left or top part's share, whichever side the new pane takes.
            use egui_dock::Split;
            let fraction = if matches!(edge, Split::Left | Split::Above) { 0.25 } else { 0.75 };
            main.split(egui_dock::NodeIndex::root(), edge, fraction, egui_dock::Node::leaf(tab));
        }
        let _ = self.dock.find_tab_from(|t| key.matches(t)).map(|p| self.dock.set_active_tab(p));
        self.fields = FieldsWidth::default();
    }

    /// A rebuilt layout must not also hold a pane that has its own window: the window keeps it.
    fn drop_popped_from_dock(&mut self) {
        let keys: Vec<TabKey> = self.popped.iter().map(|p| TabKey::of(&p.tab)).collect();
        for key in keys {
            if let Some(path) = self.dock.find_tab_from(|t| key.matches(t)) {
                self.dock.remove_tab(path);
            }
        }
    }

    /// Draw the popped-out panes, each in its own window; a closed window docks its pane.
    fn show_popped(&mut self, ctx: &egui::Context) {
        let mut back = Vec::new();
        for (i, p) in self.popped.iter_mut().enumerate() {
            let title = match &p.tab {
                Tab::Plot(plot) => plot.title.clone(),
                other => pane_title(other).to_string(),
            };
            let mut builder = egui::ViewportBuilder::default()
                .with_title(format!("{title} — Strake"))
                .with_app_id("strake")
                .with_min_inner_size([240.0, 160.0]);
            match p.rect {
                Some(r) => {
                    builder = builder.with_position(r.min).with_inner_size(r.size().max(egui::vec2(320.0, 240.0)))
                }
                None => builder = builder.with_inner_size([640.0, 480.0]),
            }
            let (st, browser) = (&mut self.st, &mut self.browser);
            let close = ctx.show_viewport_immediate(p.viewport, builder, |ui, _class| {
                let mut dock = false;
                egui::Panel::top("popped-out-bar").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&title).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            dock = ui
                                .button("Dock")
                                .on_hover_text("Put this pane back in the main window (closing this window does too)")
                                .clicked();
                        });
                    });
                });
                egui::CentralPanel::default().show(ui, |ui| tab_ui(ui, &mut p.tab, st, browser));
                dock || ui.ctx().input(|i| i.viewport().close_requested())
            });
            if close {
                back.push(i);
            }
        }
        // Last first, so the earlier indices still hold.
        for i in back.into_iter().rev() {
            self.dock_back(i);
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>, files: Vec<std::path::PathBuf>) -> Self {
        let mut settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, SETTINGS_KEY)).unwrap_or_default();
        settings.vehicle_color = crate::vehicle_icon::saved_color(settings.vehicle_color);
        crate::theme::install(&cc.egui_ctx, crate::theme::ThemeFamily::from_env().unwrap_or(settings.theme_family));
        // STRAKE_THEME applies to this run only; the saved setting is untouched.
        crate::theme::apply(&cc.egui_ctx, crate::theme::ThemeChoice::from_env().unwrap_or(settings.theme));
        // Plots' zoom is not carried over: egui_plot keeps each plot's bounds in the saved
        // memory, by plot id, and ids start again each session, so a new plot (or one from
        // a saved workspace) would open at the zoom of whichever plot had its id last time.
        cc.egui_ctx.data_mut(|d| d.remove_by_type::<egui_plot::PlotMemory>());
        crate::util::set_learned(&cc.egui_ctx, crate::util::Learned(settings.learned_hints.clone()));
        // Before the map opens its tiles: they may be due to be cleared.
        crate::cache::start(settings.cache_limit_mb);
        let mut st = AppState::new(cc.egui_ctx.clone(), settings);
        let saved_workspaces = crate::saved_workspaces::load().unwrap_or_else(|e| {
            st.notices.push((
                format!("Saved workspaces: {e:#}. It is left as it is: fix or remove it to save workspaces"),
                true,
            ));
            Vec::new()
        });
        // In tests, apps start while another test may be using the app-wide definitions.
        #[cfg(test)]
        let held = crate::custom::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let loaded = crate::custom::load();
        #[cfg(test)]
        drop(held);
        match loaded {
            Ok(bad) if !bad.is_empty() => st.notices.push((
                format!(
                    "Custom series {} can't be used (a name defined twice, one that uses itself, or no field); \
                     edit them in the Fields pane",
                    bad.join(", ")
                ),
                true,
            )),
            Ok(_) => {}
            Err(e) => st.notices.push((
                format!(
                    "Couldn't read custom series: {e:#}. The file is unchanged; fix or remove it to save custom series"
                ),
                true,
            )),
        }
        st.settings.panes.clone().apply(&mut st);
        crate::dialogs::set(crate::dialogs::Dir::Open, st.settings.open_dir.clone());
        crate::dialogs::set(crate::dialogs::Dir::Save, st.settings.save_dir.clone());
        st.wgpu = cc.wgpu_render_state.clone();
        if let Some(rs) = &st.wgpu {
            crate::terrain::gpu::init(rs);
        }
        // STRAKE_CLOCK (boot, logstart, utc, local) applies to this run only, as STRAKE_THEME does.
        let mut env_clock = None;
        if let Ok(c) = std::env::var("STRAKE_CLOCK") {
            let key = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
            if let Some(m) = crate::clock::ClockMode::ALL.into_iter().find(|m| key(m.label()) == key(&c)) {
                env_clock = Some((m, st.settings.clock));
                st.settings.clock = m;
            }
        }
        for f in files {
            st.open(f);
        }
        // STRAKE_CONNECT (udp:14550, tcp:5760…) connects live at start, for screenshot runs.
        if let Ok(s) = std::env::var("STRAKE_CONNECT") {
            match crate::live::Source::parse(&s) {
                Ok(src) => st.connect(src),
                Err(e) => st.notices.push((format!("STRAKE_CONNECT: {e}"), true)),
            }
        }
        let screenshot = crate::screenshot::Screenshot::from_env();
        // Screenshot runs use the standard layout, unless STRAKE_LAYOUT=saved asks for the
        // stored one (for a run with its own data directory, XDG_DATA_HOME).
        let saved_layout = screenshot.is_none() || std::env::var("STRAKE_LAYOUT").is_ok_and(|v| v == "saved");
        let saved = cc
            .storage
            .filter(|_| saved_layout)
            .and_then(|s| eframe::get_value::<DockState<SavedTab>>(s, LAYOUT_KEY))
            .and_then(|d| restore_layout(&d));
        let (dock, next_plot, workspace, extra_panes) = match saved {
            Some((dock, next_plot)) => {
                let workspace =
                    cc.storage.and_then(|s| eframe::get_value::<Option<Workspace>>(s, WORKSPACE_KEY)).flatten();
                let open_panes: Vec<Pane> = dock.iter_all_tabs().filter_map(|(_, t)| Pane::from_tab(t)).collect();
                let raw_extra = cc.storage.and_then(|s| eframe::get_value::<Vec<Pane>>(s, EXTRA_PANES_KEY));
                let mut extra_panes: Vec<Pane> = Vec::new();
                let candidates: Vec<Pane> = raw_extra.unwrap_or_else(|| {
                    open_panes.iter().copied().filter(|&p| !Workspace::ALL.iter().any(|ws| ws.contains(p))).collect()
                });
                for p in candidates {
                    if open_panes.contains(&p) && !extra_panes.contains(&p) {
                        extra_panes.push(p);
                    }
                }
                (dock, next_plot, workspace, extra_panes)
            }
            None => (default_layout(vec![PlotTab::new(1, "Plot 1")]), 2, Some(Workspace::Review), Vec::new()),
        };
        st.shared.active_plot =
            dock.iter_all_tabs().find_map(|(_, t)| if let Tab::Plot(p) = t { Some(p.id) } else { None });
        App {
            dock,
            popped: Vec::new(),
            st,
            browser: BrowserState::default(),
            next_plot,
            closed_plots: Vec::new(),
            workspace,
            extra_panes,
            toasts: Default::default(),
            help: Default::default(),
            prefs: Default::default(),
            notices_open: false,
            notices_seen: 0,
            palette: Default::default(),
            screenshot,
            fields: FieldsWidth::default(),
            last_title: "Strake — ArduPilot log viewer".into(),
            env_clock,
            closed_logs: Vec::new(),
            deleted_workspace: None,
            saved_workspaces,
            save_workspace: None,
            connect: None,
            pending_series: Vec::new(),
        }
    }

    fn open_dialog(&mut self) {
        if let Some(files) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
            .add_filter(
                "Logs and CSV tables",
                &["bin", "BIN", "log", "LOG", "tlog", "TLOG", "csv", "CSV", "tsv", "TSV"],
            )
            .add_filter("ArduPilot logs", &["bin", "BIN", "log", "LOG", "tlog", "TLOG"])
            .add_filter("CSV tables", &["csv", "CSV", "tsv", "TSV"])
            .add_filter("All files", &["*"])
            .pick_files()
        {
            if let Some(f) = files.first() {
                crate::dialogs::used(crate::dialogs::Dir::Open, f);
            }
            for f in files {
                self.st.open(f);
            }
        }
    }

    fn new_plot(&mut self) -> &mut PlotTab {
        let id = self.next_plot;
        self.next_plot += 1;
        let tab = PlotTab::new(id, format!("Plot {id}"));
        self.place(Tab::Plot(Box::new(tab)));
        self.focus_plot(id);
        self.st.shared.active_plot = Some(id);
        self.plot_mut(id).unwrap()
    }

    /// Bring a plot's tab to the front.
    fn focus_plot(&mut self, id: u64) {
        let ctx = self.st.ctx.clone();
        self.focus(&ctx, TabKey::Plot(id));
    }

    /// The tab bar's "+" button: a new plot in that tab group, whatever else the group holds.
    /// It opens ready to type a series.
    fn add_plot_from_button(&mut self, at: egui_dock::NodePath) {
        let id = self.next_plot;
        self.next_plot += 1;
        let mut tab = PlotTab::new(id, format!("Plot {id}"));
        tab.start_new_series();
        let tab = Tab::Plot(Box::new(tab));
        match &mut self.dock[at.surface][at.node] {
            egui_dock::Node::Leaf(leaf) => leaf.append_tab(tab),
            _ => self.place(tab),
        }
        self.focus_plot(id);
        self.st.shared.active_plot = Some(id);
    }

    fn place(&mut self, tab: Tab) {
        place_tab(&mut self.dock, tab);
    }

    /// Close an open single-instance pane, or open it in its usual place.
    fn toggle_pane(&mut self, make: fn() -> Tab) {
        let tab = make();
        let pane = Pane::from_tab(&tab);
        let d = std::mem::discriminant(&tab);
        if let Some(i) = self.popped.iter().position(|p| std::mem::discriminant(&p.tab) == d) {
            self.popped.remove(i);
            if let Some(p) = pane {
                self.extra_panes.retain(|&x| x != p);
            }
            return;
        }
        match self.dock.find_tab_from(|t| std::mem::discriminant(t) == d) {
            Some(path) => {
                self.dock.remove_tab(path);
                if let Some(p) = pane {
                    self.extra_panes.retain(|&x| x != p);
                }
            }
            None => {
                let tool = tool_of(&tab);
                self.place(tab);
                self.fill_with_sources(&tool);
                if let Some(p) = pane {
                    if !self.workspace.is_some_and(|ws| ws.contains(p)) && !self.extra_panes.contains(&p) {
                        self.extra_panes.push(p);
                    }
                }
            }
        }
    }

    fn close_plot(&mut self, id: u64) {
        if let Some(i) = self.popped.iter().position(|p| TabKey::Plot(id).matches(&p.tab)) {
            if let Tab::Plot(p) = self.popped.remove(i).tab {
                self.closed_plots.push(*p);
            }
            return;
        }
        if let Some(path) = self.dock.find_tab_from(|t| matches!(t, Tab::Plot(p) if p.id == id)) {
            if let Some(Tab::Plot(p)) = self.dock.remove_tab(path) {
                self.closed_plots.push(*p);
            }
        }
    }

    fn reopen_plot(&mut self, id: u64) {
        if let Some(i) = self.closed_plots.iter().position(|p| p.id == id) {
            let p = self.closed_plots.remove(i);
            self.place(Tab::Plot(Box::new(p)));
            self.st.shared.active_plot = Some(id);
        }
    }

    /// Whether the active plot is one popped out into its own window.
    fn active_is_popped(&self) -> bool {
        let active = self.st.shared.active_plot;
        self.popped.iter().any(|p| matches!(&p.tab, Tab::Plot(t) if Some(t.id) == active))
    }

    fn take_plots_for_workspace(&mut self, min_plots: usize) -> Vec<PlotTab> {
        let mut plots: Vec<PlotTab> = Vec::new();
        for (_, t) in self.dock.iter_all_tabs_mut() {
            if let Tab::Plot(p) = t {
                plots.push(std::mem::replace(p, PlotTab::new(0, "")));
            }
        }
        // The layout's plot area needs a plot (the 2×2 grid, four); a popped-out one stays
        // the active plot.
        while plots.len() < min_plots {
            let id = self.next_plot;
            self.next_plot += 1;
            if plots.is_empty() && !self.active_is_popped() {
                self.st.shared.active_plot = Some(id);
            }
            plots.push(PlotTab::new(id, format!("Plot {id}")));
        }
        plots
    }

    fn apply_workspace(&mut self, ws: Workspace) {
        let plots = self.take_plots_for_workspace(ws.min_plots());
        self.dock = crate::layout::workspace_layout(ws, plots, &self.extra_panes);
        self.drop_popped_from_dock();
        self.workspace = Some(ws);
        self.fields = Default::default();
    }

    /// Open an analysis tool in the tall Tuning / Analysis workspace, focusing it if that
    /// workspace is already active. MAGFit brings the Map beside it, as the workspace lays
    /// it out, unless the Map is open already.
    pub(super) fn open_tool(&mut self, tab: Tab) {
        let tool = tool_of(&tab);
        self.arrange_tool(tab);
        self.fill_with_sources(&tool);
    }

    /// [`Self::open_tool`] without plotting the tool's sources.
    fn arrange_tool(&mut self, tab: Tab) {
        if self.workspace == Some(Workspace::Tuning) {
            let d = std::mem::discriminant(&tab);
            if !self.tabs().any(|t| std::mem::discriminant(t) == d) {
                let magfit = matches!(tab, Tab::MagFit);
                self.place(tab);
                if magfit && !self.tabs().any(|t| matches!(t, Tab::Map)) {
                    if let Some(path) = self.dock.find_tab_from(|t| matches!(t, Tab::MagFit)) {
                        self.dock[path.surface][path.node].append_tab(Tab::Map);
                    }
                }
            }
            let found = self.tabs().find(|t| std::mem::discriminant(*t) == d).map(TabKey::of);
            if let Some(key) = found {
                let ctx = self.st.ctx.clone();
                self.focus(&ctx, key);
            }
        } else {
            let plots = self.take_plots_for_workspace(Workspace::Tuning.min_plots());
            self.dock = crate::layout::tuning_layout(tab, plots, &self.extra_panes);
            self.drop_popped_from_dock();
            self.workspace = Some(Workspace::Tuning);
            self.fields = Default::default();
        }
    }

    /// A tool just opened by hand fills the active plot with its sources when that plot is
    /// empty: never a plot with series in it, nor on a layout restore. Not Spectrum: with
    /// the active plot empty it reads the gyro itself, and analyzes the plot otherwise.
    fn fill_with_sources(&mut self, tool: &Option<Tool>) {
        if let Some(tool) = tool.filter(|&t| t != Tool::Spectrum) {
            if self.st.current_log().is_some_and(|l| !l.is_live()) {
                self.plot_tool_sources(tool, true);
            }
        }
    }

    /// Plot `tool`'s sources: in the active plot if it is empty, else (unless `only_empty`)
    /// in a new plot.
    pub(super) fn plot_tool_sources(&mut self, tool: Tool, only_empty: bool) {
        let Some(src) = tool.sources(&self.st) else {
            if !only_empty {
                let what = tool.label();
                self.st.notices.push((format!("{what}: this log has none of the fields {what} reads."), true));
            }
            return;
        };
        let empty = self.st.shared.active_plot.filter(|&id| self.plot_mut(id).is_some_and(|t| t.series.is_empty()));
        let fill = |st: &mut AppState, tab: &mut PlotTab| {
            tab.title = src.title.clone();
            if let Some(e) = crate::plot::add_spec(st, tab, &src.spec) {
                st.notices.push((format!("Plot sources: {e}"), true));
            }
        };
        match empty {
            Some(id) => {
                let Some(slot) = self.plot_mut(id) else { return };
                let mut tab = std::mem::replace(slot, PlotTab::new(id, ""));
                fill(&mut self.st, &mut tab);
                if let Some(slot) = self.plot_mut(id) {
                    *slot = tab;
                }
                self.focus_plot(id);
            }
            None if !only_empty => self.in_new_plot(fill),
            None => {}
        }
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui) {
        let live = self.st.current_log().is_some_and(|l| l.is_live());
        for (label, hint, make) in TOOLS {
            let tab = make();
            let enabled = !(live && is_dataflash_only(&tab));
            let r = ui
                .add_enabled(enabled, egui::Button::new(label))
                .on_hover_text(hint)
                .on_disabled_hover_text(format!("{label} {}", crate::tool_hints::LIVE_NO_DATAFLASH));
            if r.clicked() {
                self.open_tool(tab);
                ui.close();
            }
        }
        ui.separator();
        if ui
            .button("Filter tool (Bode from parameters)")
            .on_hover_text("Open the gyro filter Bode simulator from parameters, with or without a log")
            .clicked()
        {
            self.st.spectrum.open_filter_tool();
            self.open_tool(Tab::Spectrum);
            ui.close();
        }
        if ui
            .button("Rate-PID response from parameters")
            .on_hover_text("Open the rate-PID Bode response from parameters, with or without a log")
            .clicked()
        {
            self.st.spectrum.open_rate_pid_tool();
            self.open_tool(Tab::Spectrum);
            ui.close();
        }
    }

    /// View: how things are shown (the window's arrangement is under Window).
    fn view_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Theme", |ui| {
            for t in crate::theme::ThemeChoice::ALL {
                if ui.radio_value(&mut self.st.settings.theme, t, t.label()).clicked() {
                    crate::theme::apply(ui.ctx(), t);
                    ui.close();
                }
            }
            ui.separator();
            for f in crate::theme::ThemeFamily::ALL {
                if ui.radio_value(&mut self.st.settings.theme_family, f, f.label()).clicked() {
                    crate::theme::set_family(ui.ctx(), f);
                    ui.close();
                }
            }
        });
        ui.menu_button("Time", |ui| {
            for m in crate::clock::ClockMode::ALL {
                if ui.radio_value(&mut self.st.settings.clock, m, m.label()).clicked() {
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.add(egui::Button::new("Fit all plots").shortcut_text(ui.ctx().format_shortcut(&FIT_ALL))).clicked() {
            self.st.fit_plots_to_data();
            ui.close();
        }
    }

    /// Window: the workspaces, then the panes and plots one by one.
    fn window_menu(&mut self, ui: &mut egui::Ui) {
        for (ws, key) in crate::layout::Workspace::ALL.into_iter().zip(&WORKSPACE_KEYS) {
            let b = egui::Button::new(ws.label()).shortcut_text(ui.ctx().format_shortcut(key));
            if ui.add(b).on_hover_text(ws.hint()).clicked() {
                self.apply_workspace(ws);
                ui.close();
            }
        }
        if ui.button("Reset layout").on_hover_text("Restore the standard arrangement; open plots are kept").clicked() {
            self.reset_layout();
            ui.close();
        }
        ui.separator();
        let mut apply = None;
        for (i, ws) in self.saved_workspaces.iter().enumerate() {
            if ui.button(&ws.name).on_hover_text(ws.hint()).clicked() {
                apply = Some(i);
                ui.close();
            }
        }
        if let Some(i) = apply {
            self.apply_saved_workspace(i);
        }
        if ui
            .button("Save workspace…")
            .on_hover_text("Save this arrangement, and optionally the plots' series, under a name")
            .clicked()
        {
            self.save_workspace = Some((String::new(), false));
            ui.close();
        }
        if !self.saved_workspaces.is_empty() {
            ui.menu_button("Delete saved workspace", |ui| {
                let mut gone = None;
                for (i, ws) in self.saved_workspaces.iter().enumerate() {
                    if ui.button(&ws.name).clicked() {
                        gone = Some(i);
                        ui.close();
                    }
                }
                if let Some(i) = gone {
                    self.delete_saved_workspace(i);
                }
            });
        }
        if let Some((_, ws)) = &self.deleted_workspace {
            if ui.button(format!("Undo deleting {}", ws.name)).clicked() {
                self.undo_delete_workspace();
                ui.close();
            }
        }
        ui.separator();
        crate::plot::keep_open_menu(ui, "Panes", |ui| {
            let live = self.st.current_log().is_some_and(|l| l.is_live());
            let mut last_group = None;
            for (name, group, make) in PANES {
                if last_group != Some(group) {
                    if last_group.is_some() {
                        ui.separator();
                    }
                    ui.label(RichText::new(group.label()).small().weak());
                    last_group = Some(group);
                }
                let tab = make();
                let d = std::mem::discriminant(&tab);
                let mut open = self.tabs().any(|t| std::mem::discriminant(t) == d);
                // Tools that read DataFlash logs have nothing while the log shown is live
                // (an open one can still be closed).
                let r = ui
                    .add_enabled(open || !(live && is_dataflash_only(&tab)), egui::Checkbox::new(&mut open, name))
                    .on_disabled_hover_text(format!("{name} {}", crate::tool_hints::LIVE_NO_DATAFLASH));
                if r.clicked() {
                    self.toggle_pane(make);
                }
            }
        });
        crate::plot::keep_open_menu(ui, "Plots", |ui| {
            if ui.add(egui::Button::new("New plot").shortcut_text(ui.ctx().format_shortcut(&NEW_PLOT))).clicked() {
                self.new_plot().start_new_series();
                ui.close();
            }
            // Open and closed plots in creation order: untick to close, tick to reopen.
            let mut all: Vec<(u64, String, bool)> = self
                .tabs()
                .filter_map(|t| if let Tab::Plot(p) = t { Some((p.id, p.title.clone(), true)) } else { None })
                .chain(self.closed_plots.iter().map(|p| (p.id, p.title.clone(), false)))
                .collect();
            all.sort_by_key(|(id, _, _)| *id);
            if !all.is_empty() {
                ui.separator();
            }
            for (id, title, open) in all {
                let label = if open {
                    title
                } else {
                    let n = self.closed_plots.iter().find(|p| p.id == id).map_or(0, |p| p.series.len());
                    format!("{title}  (closed, {n} series)")
                };
                let mut o = open;
                if ui.checkbox(&mut o, label).clicked() {
                    if open {
                        self.close_plot(id);
                    } else {
                        self.reopen_plot(id);
                    }
                }
            }
            if !self.closed_plots.is_empty() {
                ui.separator();
                if ui.button("Forget closed plots").clicked() {
                    self.closed_plots.clear();
                    ui.close();
                }
            }
        });
    }

    /// The layout as saved: popped-out panes go in docked.
    fn layout_to_save(&self) -> DockState<SavedTab> {
        let mut layout = save_layout(&self.dock);
        for p in &self.popped {
            layout.push_to_first_leaf(crate::layout::saved_tab(&p.tab));
        }
        layout
    }

    /// Save the layout (and each plot's series, if asked) as a named workspace, replacing one
    /// of the same name.
    fn save_workspace(&mut self, name: &str, with_series: bool) {
        let series: Option<std::collections::BTreeMap<u64, String>> = with_series.then(|| {
            self.tabs().filter_map(|t| if let Tab::Plot(p) = t { Some((p.id, p.graph_spec())) } else { None }).collect()
        });
        let layout = self.layout_to_save();
        // The XY plot's expressions go with the series, when the layout has an XY plot.
        let xy = (with_series && layout.iter_all_tabs().any(|(_, t)| matches!(t, crate::layout::SavedTab::Xy)))
            .then(|| self.st.xy.exprs())
            .filter(|(x, y)| !x.is_empty() || !y.is_empty())
            .map(|(x, y)| (x.to_string(), y.to_string()));
        // The custom series the plots use go with them, for a workspace used elsewhere.
        let custom = series
            .as_ref()
            .map(|s| {
                let mut exprs: Vec<String> =
                    s.values().flat_map(|spec| expr::split_graph_spec(spec)).map(|(e, _)| e).collect();
                if let Some((x, y)) = &xy {
                    exprs.push(x.clone());
                    exprs.extend(expr::split_graph_spec(y).into_iter().map(|(e, _)| e));
                }
                crate::custom::used_by(&exprs)
            })
            .unwrap_or_default();
        let ws = crate::saved_workspaces::SavedWorkspace { name: name.to_string(), layout, series, xy, custom };
        match self.saved_workspaces.iter_mut().find(|w| w.name == name) {
            Some(w) => *w = ws,
            None => self.saved_workspaces.push(ws),
        }
        self.store_workspaces(format!("Saved workspace \"{name}\""));
    }

    fn delete_saved_workspace(&mut self, i: usize) {
        if i < self.saved_workspaces.len() {
            let ws = self.saved_workspaces.remove(i);
            self.store_workspaces(format!(
                "Deleted workspace \"{0}\": Window → Undo deleting {0} brings it back",
                ws.name
            ));
            self.deleted_workspace = Some((i, ws));
        }
    }

    /// Put the workspace deleted last back in its place; one saved since under its name stays.
    fn undo_delete_workspace(&mut self) {
        let Some((i, ws)) = self.deleted_workspace.take() else { return };
        if self.saved_workspaces.iter().any(|w| w.name == ws.name) {
            self.st.notices.push((format!("Another workspace is now named \"{}\"", ws.name), true));
            return;
        }
        let done = format!("Workspace \"{}\" is back", ws.name);
        self.saved_workspaces.insert(i.min(self.saved_workspaces.len()), ws);
        self.store_workspaces(done);
    }

    fn store_workspaces(&mut self, done: String) {
        match crate::saved_workspaces::store(&self.saved_workspaces) {
            Ok(()) => self.st.notices.push((done, false)),
            Err(e) => self.st.notices.push((format!("Couldn't save workspaces: {e:#}"), true)),
        }
    }

    /// Arrange the window as a saved workspace. With saved series its plots get them (once a
    /// log is open) and the open plots close; without, the open plots fill its plot places,
    /// and any left over join the first.
    fn apply_saved_workspace(&mut self, i: usize) {
        let Some(ws) = self.saved_workspaces.get(i) else {
            return;
        };
        match crate::custom::merge(&ws.custom) {
            Ok((_, clashes)) if !clashes.is_empty() => self.st.notices.push((
                format!(
                    "Kept your own custom series instead of the workspace's ({}): same name, or it would form a loop with yours",
                    clashes.join(", ")
                ),
                true,
            )),
            Ok(_) => {}
            Err(e) => self.st.notices.push((format!("Couldn't save custom series: {e}"), true)),
        }
        let mut open: std::collections::VecDeque<PlotTab> = std::collections::VecDeque::new();
        for (_, t) in self.dock.iter_all_tabs_mut() {
            if let Tab::Plot(p) = t {
                open.push_back(std::mem::replace(p, PlotTab::new(0, "")));
            }
        }
        let mut next = self.next_plot;
        let mut pending = Vec::new();
        let mut dock = ws.layout.map_tabs(|t| {
            if let Some(pane) = crate::layout::pane_of(t) {
                return pane;
            }
            let SavedTab::Plot { id, title } = t else { unreachable!("pane_of covers the rest") };
            let plot = match &ws.series {
                Some(series) => {
                    let p = PlotTab::new(next, title.clone());
                    if let Some(spec) = series.get(id).filter(|s| !s.is_empty()) {
                        pending.push((next, spec.clone()));
                    }
                    next += 1;
                    p
                }
                None => open.pop_front().unwrap_or_else(|| {
                    next += 1;
                    PlotTab::new(next - 1, title.clone())
                }),
            };
            Tab::Plot(Box::new(plot))
        });
        let with_series = ws.series.is_some();
        if let Some((x, y)) = &ws.xy {
            self.st.xy.set(x, y);
        }
        self.next_plot = next;
        if with_series {
            self.closed_plots.extend(open);
        } else {
            for p in open {
                place_tab(&mut dock, Tab::Plot(Box::new(p)));
            }
        }
        if dock.iter_all_tabs().all(|(_, t)| !matches!(t, Tab::Plot(_)))
            && !self.popped.iter().any(|p| matches!(p.tab, Tab::Plot(_)))
        {
            let id = self.next_plot;
            self.next_plot += 1;
            place_tab(&mut dock, Tab::Plot(Box::new(PlotTab::new(id, format!("Plot {id}")))));
        }
        self.dock = dock;
        self.drop_popped_from_dock();
        if with_series {
            self.st.shared.active_plot =
                self.dock.iter_all_tabs().find_map(|(_, t)| if let Tab::Plot(p) = t { Some(p.id) } else { None });
        }
        self.pending_series = pending;
        self.workspace = None;
        self.extra_panes.clear();
        self.fields = FieldsWidth::default();
    }

    /// Give saved workspaces' plots their series, once there is a log to show them from.
    fn add_pending_series(&mut self) {
        if self.pending_series.is_empty() || self.st.current_id().is_none() {
            return;
        }
        for (id, spec) in std::mem::take(&mut self.pending_series) {
            if let Some(tab) = plot_in(&mut self.dock, &mut self.popped, id) {
                if let Some(err) = crate::plot::add_spec(&mut self.st, tab, &spec) {
                    self.st.notices.push((format!("{}: {err}", tab.title), true));
                }
            }
        }
    }

    /// File → Connect…: where live telemetry comes from.
    fn connect_dialog(&mut self, ctx: &egui::Context) {
        let Some(dlg) = &mut self.connect else { return };
        let mut go = false;
        let closed = crate::dialog::modal(ctx, "live-connect", "Connect", 440.0, |ui| {
            let was = dlg.kind;
            crate::util::segmented_value(
                ui,
                &mut dlg.kind,
                &[
                    (
                        LinkKind::Udp,
                        "UDP",
                        "Listen for telemetry sent to this computer (MAVProxy --out, SITL, a radio bridge)",
                    ),
                    (
                        LinkKind::Tcp,
                        "TCP",
                        "Connect to a server that sends telemetry (SITL's serial port 0 is tcp:5760)",
                    ),
                    (
                        LinkKind::Serial,
                        "USB/Serial",
                        "A USB cable to the flight controller, or a telemetry radio on a serial port",
                    ),
                    (
                        LinkKind::WebSocket,
                        "WebSocket",
                        "Connect to a WebSocket server that passes MAVLink on (Mission Planner's, on port 56781, or a bridge)",
                    ),
                ],
            );
            if dlg.kind == LinkKind::Serial && was != LinkKind::Serial {
                dlg.find_ports();
            }
            ui.add_space(4.0);
            let r = match dlg.kind {
                LinkKind::Udp | LinkKind::Tcp => {
                    let udp = dlg.kind == LinkKind::Udp;
                    ui.label(if udp { "Listen on (address:port)" } else { "Connect to (host:port)" });
                    let addr = if udp { &mut dlg.udp_addr } else { &mut dlg.tcp_addr };
                    Some(ui.add(egui::TextEdit::singleline(addr).desired_width(f32::INFINITY)))
                }
                LinkKind::WebSocket => {
                    ui.label("Address (ws://host:port or wss://host:port)");
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut dlg.ws_url)
                            .hint_text("ws://localhost:56781")
                            .desired_width(f32::INFINITY),
                    );
                    crate::dialog::note(
                        ui,
                        "Mission Planner serves one at ws://localhost:56781 on the computer it runs on. \
                         A bridge that asks for a pairing token takes it in the address (…/?token=…).",
                    );
                    Some(r)
                }
                LinkKind::Serial => {
                    let mut r = None;
                    ui.horizontal(|ui| {
                        ui.label("Port");
                        let finding = dlg.ports_found();
                        if finding {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                        }
                        let listed = dlg.ports.iter().find(|p| p.name == dlg.serial_dev);
                        let shown = match (listed, dlg.other) {
                            _ if finding => "Looking for ports…".to_string(),
                            (Some(p), false) => p.label(),
                            _ if dlg.other => "Other…".to_string(),
                            _ if dlg.ports.is_empty() => "No ports found".to_string(),
                            _ => "Choose a port".to_string(),
                        };
                        let width = ui.available_width() - 30.0;
                        egui::ComboBox::from_id_salt("live-port").selected_text(shown).width(width).show_ui(ui, |ui| {
                            for p in &dlg.ports {
                                let on = !dlg.other && dlg.serial_dev == p.name;
                                if ui.selectable_label(on, p.label()).clicked() {
                                    (dlg.serial_dev, dlg.other, dlg.typed) = (p.name.clone(), false, false);
                                }
                            }
                            if ui
                                .selectable_label(dlg.other, "Other…")
                                .on_hover_text("A port not listed, by name")
                                .clicked()
                            {
                                (dlg.other, dlg.typed) = (true, true);
                            }
                        });
                        let again = ui.add_enabled(!finding, egui::Button::new("⟳").small()).on_hover_text(
                            "Look for ports again (a port no longer there gives way to a USB device found)",
                        );
                        if again.clicked() {
                            dlg.find_ports();
                        }
                    });
                    if dlg.other {
                        r = Some(
                            ui.add(
                                egui::TextEdit::singleline(&mut dlg.serial_dev)
                                    .hint_text(if cfg!(windows) { "COM3" } else { "/dev/ttyACM0" })
                                    .desired_width(f32::INFINITY),
                            ),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.label("Baud");
                        egui::ComboBox::from_id_salt("live-baud").selected_text(dlg.baud.to_string()).show_ui(
                            ui,
                            |ui| {
                                for b in [57_600u32, 115_200, 230_400, 460_800, 921_600, 1_500_000] {
                                    ui.selectable_value(&mut dlg.baud, b, b.to_string());
                                }
                            },
                        );
                        ui.weak("(USB ignores it; a radio needs its own)");
                    });
                    r
                }
            };
            if r.is_some_and(|r| r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = true;
            }
            let source = dlg.source();
            // (Enter on an address that isn't one leaves the dialog open, with why.)
            go &= source.is_ok();
            if let Err(e) = &source {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            crate::dialog::note(
                ui,
                "Strake listens and sends nothing to the vehicle unless you request message rates \
                 (Info → Request rates…), or download its logs (File → Download logs…) or its parameters (in Parameters). For SITL: sim_vehicle.py already sends to 127.0.0.1:14550.",
            );
            if let Some(dir) = crate::live::recordings_dir() {
                crate::dialog::note(ui, format!("Everything received is also saved as a .tlog in {}", dir.display()));
            }
            crate::dialog::buttons(ui, |ui| {
                if ui.add_enabled(source.is_ok(), egui::Button::new("Connect")).clicked() {
                    go = true;
                }
            });
        });
        if go {
            if let Some(Ok(src)) = self.connect.take().map(|d| d.source()) {
                self.st.connect(src);
            }
        } else if closed {
            self.connect = None;
        }
    }

    /// The Save workspace dialog.
    fn save_workspace_dialog(&mut self, ctx: &egui::Context) {
        let Some((name, with_series)) = &mut self.save_workspace else {
            return;
        };
        let mut save = false;
        let closed = crate::dialog::modal(ctx, "save-workspace", "Save workspace", 420.0, |ui| {
            ui.label("Name");
            let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                save = true;
            }
            ui.checkbox(with_series, "Include each plot's series");
            crate::dialog::note(
                ui,
                if *with_series {
                    "The plots open with these series, from whichever log is open then (as presets do). \
                     Series on the right axis stay there; other axes are regrouped. An XY plot keeps \
                     its X and Y."
                } else {
                    "Only the arrangement is saved: the plots you have open move into its places and keep their series."
                },
            );
            if self.saved_workspaces.iter().any(|w| w.name == name.trim()) {
                crate::dialog::note(ui, "A saved workspace has this name: it will be replaced.");
            }
            crate::dialog::buttons(ui, |ui| {
                if ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Save")).clicked() {
                    save = true;
                }
            });
        });
        let (name, with_series) = (name.trim().to_string(), *with_series);
        if save && !name.is_empty() {
            self.save_workspace = None;
            self.save_workspace(&name, with_series);
        } else if closed {
            self.save_workspace = None;
        }
    }

    /// The standard arrangement, keeping the open plots.
    fn reset_layout(&mut self) {
        let mut plots: Vec<PlotTab> = Vec::new();
        for (_, t) in self.dock.iter_all_tabs_mut() {
            if let Tab::Plot(p) = t {
                plots.push(std::mem::replace(p, PlotTab::new(0, "")));
            }
        }
        if plots.is_empty() {
            let p = self.closed_plots.pop().unwrap_or_else(|| {
                let id = self.next_plot;
                self.next_plot += 1;
                PlotTab::new(id, format!("Plot {id}"))
            });
            plots.push(p);
        }
        // Keep the active-plot marker on a plot that is still open (docked or popped out).
        if !plots.iter().any(|p| Some(p.id) == self.st.shared.active_plot) && !self.active_is_popped() {
            self.st.shared.active_plot = Some(plots[0].id);
        }
        self.dock = default_layout(plots);
        self.drop_popped_from_dock();
        self.extra_panes.clear();
        self.workspace = Some(Workspace::Review);
        self.fields = FieldsWidth::default();
    }

    fn close_current_log(&mut self) {
        if self.st.logs.is_empty() {
            return;
        }
        let closed = self.st.logs.remove(self.st.current);
        self.closed_logs = self.closed(&closed).into_iter().collect();
        if !self.closed_logs.is_empty() {
            let key = self.st.ctx.format_shortcut(&REOPEN_LOG);
            self.st
                .notices
                .push((format!("Closed {}: File → Reopen closed log ({key}) brings it back", closed.name), false));
        }
        self.forget_log(closed.id);
    }

    /// What is kept of a log to undo closing it: the file's path and the series that showed
    /// it. (Not of a live log nothing came to: it has no recording.)
    fn closed(&self, closed: &crate::state::LoadedLog) -> Option<ClosedLog> {
        let nothing = closed.live.as_ref().is_some_and(|k| k.stats.frames == 0);
        closed.log.path.clone().filter(|_| !nothing).map(|path| {
            let open = self.tabs().filter_map(|t| if let Tab::Plot(p) = t { Some(&**p) } else { None });
            let series = open
                .chain(&self.closed_plots)
                .flat_map(|p| {
                    p.series.iter().enumerate().filter(|(_, s)| s.log == closed.id).map(|(i, s)| (p.id, i, s.clone()))
                })
                .collect();
            ClosedLog { path, name: closed.name.clone(), id: closed.id, offset: closed.offset(), series }
        })
    }

    /// Reopen closed log's name in the menu and the palette.
    fn reopen_label(&self) -> String {
        match self.closed_logs.as_slice() {
            [] => "Reopen closed log".into(),
            [c] => format!("Reopen closed log ({})", c.name),
            all => format!("Reopen {} closed logs", all.len()),
        }
    }

    /// Read what Close log or Close all logs closed last again, with the series back on their
    /// plots.
    fn reopen_closed_logs(&mut self) {
        for c in std::mem::take(&mut self.closed_logs) {
            self.reopen(c);
        }
    }

    fn reopen(&mut self, c: ClosedLog) {
        if !self.st.reopen(c.path, c.id, c.offset) {
            return;
        }
        // The series name the log's old id, which the reopened log takes again; they show
        // once it has loaded. In row order, so each goes back to its old place.
        for (plot, row, spec) in c.series {
            let tab = plot_in(&mut self.dock, &mut self.popped, plot)
                .or_else(|| self.closed_plots.iter_mut().find(|p| p.id == plot));
            if let Some(tab) = tab {
                crate::plot::restore_series(tab, row, spec);
            }
        }
    }

    fn close_all_logs(&mut self) {
        let (n, live) = (self.st.logs.len(), self.st.logs.iter().filter(|l| l.is_live()).count());
        // All of them before any goes: closing one takes its series off the plots.
        self.closed_logs = self.st.logs.iter().filter_map(|l| self.closed(l)).collect();
        while !self.st.logs.is_empty() {
            let closed = self.st.logs.remove(0);
            self.forget_log(closed.id);
        }
        let ended = match live {
            0 => String::new(),
            1 => " and ended the live connection".into(),
            k => format!(" and ended {k} live connections"),
        };
        let mut said = format!("Closed {n} logs{ended}");
        if !self.closed_logs.is_empty() {
            let key = self.st.ctx.format_shortcut(&REOPEN_LOG);
            said += &format!(": File → {} ({key}) brings back what can be read again", self.reopen_label());
        }
        self.st.notices.push((said, false));
    }

    /// Hold the Fields pane at its width (see `FieldsWidth`), when it sits beside other
    /// panes on the main surface.
    fn size_fields_pane(&mut self, ui: &egui::Ui) {
        let content = self.browser.content_width(ui, &self.st);
        if (content - self.fields.content).abs() > 0.5 {
            self.fields.content = content;
            self.fields.user = None;
        }
        let at = self
            .dock
            .find_tab_from(|t| matches!(t, Tab::Browser))
            .filter(|p| p.surface.is_main())
            .and_then(|p| Some((p.node, p.node.parent()?)));
        let Some((node, parent)) = at else {
            self.fields.set = None;
            return;
        };
        let egui_dock::Node::Horizontal(split) = &mut self.dock.main_surface_mut()[parent] else {
            self.fields.set = None;
            return;
        };
        let w = split.rect.width();
        if !w.is_finite() || w < 100.0 {
            return; // not laid out yet
        }
        let on_right = node.is_right();
        let width_of = |f: f32| if on_right { w * (1.0 - f) } else { w * f };
        if let Some((p, f)) = self.fields.set {
            if p == parent && (split.fraction - f).abs() > 1e-4 {
                self.fields.user = Some(width_of(split.fraction));
            }
        }
        // At least 120 points, unless the split is narrower than that allows.
        let max_w = w * 0.6;
        let target = self.fields.user.unwrap_or(content).clamp(120.0_f32.min(max_w), max_w);
        let f = if on_right { 1.0 - target / w } else { target / w };
        split.fraction = f.clamp(0.05, 0.95);
        self.fields.set = Some((parent, split.fraction));
    }

    fn plot_mut(&mut self, id: u64) -> Option<&mut PlotTab> {
        plot_in(&mut self.dock, &mut self.popped, id)
    }

    /// Clear what still refers to a log that is gone (closed, or a reload that failed): its
    /// series on every plot, a comparison against it, and, with no log left, the zoom,
    /// cursor and tool results.
    fn forget_log(&mut self, id: crate::state::LogId) {
        // Its health report goes with it (it holds results computed from the log).
        if self.st.diagnostics.as_ref().is_some_and(|(k, _)| k.0 == id) {
            self.st.diagnostics = None;
        }
        for t in self.tabs_mut() {
            if let Tab::Plot(p) = t {
                crate::plot::remove_log(p, id);
            }
        }
        for p in &mut self.closed_plots {
            crate::plot::remove_log(p, id);
        }
        for sources in self.st.plot_sources.values_mut() {
            sources.retain(|s| s.log != id);
        }
        self.st.current = self.st.current.min(self.st.logs.len().saturating_sub(1));
        self.st.params.edits.clear(id);
        // (a parameter file, or a log still open, stays compared with)
        if matches!(self.st.params.compare, crate::params::Compare::Log(l) if l == id) {
            self.st.params.compare = Default::default();
        }
        self.st.shared.hover_t = None;
        if self.st.logs.is_empty() {
            // The next log starts afresh, not at this one's zoom and cursor, or its modes.
            self.st.shared.filter = Default::default();
            self.st.shared.condition_draft = Default::default();
            self.st.shared.view_before_filter = None;
            self.st.shared.view_x = None;
            self.st.shared.zoom_to = None;
            self.st.shared.cursor_t = None;
            self.st.shared.ruler = None;
            // The tools start afresh, keeping how they show things.
            let keep = (
                self.st.spectrum.prefs(),
                self.st.pid_review.prefs(),
                self.st.magfit.prefs(),
                self.st.airspeed_fit.prefs(),
                self.st.sysid.prefs(),
                self.st.analytic_tune.prefs(),
            );
            self.st.spectrum = Default::default();
            self.st.pid_review = Default::default();
            self.st.magfit = Default::default();
            self.st.airspeed_fit = Default::default();
            self.st.sysid = Default::default();
            self.st.analytic_tune = Default::default();
            self.st.spectrum.set_prefs(&keep.0);
            self.st.pid_review.set_prefs(&keep.1);
            self.st.magfit.set_prefs(&keep.2);
            self.st.airspeed_fit.set_prefs(&keep.3);
            self.st.sysid.set_prefs(&keep.4);
            self.st.analytic_tune.set_prefs(&keep.5);
        }
    }

    fn handle_requests(&mut self) {
        self.add_pending_series();
        if let Some(r) = self.st.view_request.take() {
            self.note_view(r);
        }
        match self.st.start_request.take() {
            Some(crate::plot::StartAction::Open) => self.open_dialog(),
            Some(crate::plot::StartAction::Connect) => {
                self.connect = Some(ConnectDialog::new(&self.st.settings.live_source));
            }
            None => {}
        }
        if let Some(tool) = self.st.plot_sources_request.take() {
            self.plot_tool_sources(tool, false);
        }
        if let Some(spec) = self.st.toggle_request.take() {
            // Off if the active plot has it (hidden or not), else on.
            let shown = self
                .st
                .shared
                .active_plot
                .and_then(|id| self.plot_mut(id))
                .is_some_and(|tab| crate::plot::remove_series(tab, |s| s.log == spec.log && s.expr == spec.expr));
            if !shown {
                self.st.add_requests.push(spec);
            }
        }
        let adds = std::mem::take(&mut self.st.add_requests);
        if !adds.is_empty() {
            let target = self.st.shared.active_plot.filter(|id| self.plot_mut(*id).is_some()).or_else(|| {
                self.tabs_mut().find_map(|t| match t {
                    Tab::Plot(p) => Some(p.id),
                    _ => None,
                })
            });
            let id = match target {
                Some(id) => id,
                None => self.new_plot().id,
            };
            if let Some(tab) = plot_in(&mut self.dock, &mut self.popped, id) {
                for spec in adds {
                    crate::plot::push_series(&mut self.st, tab, spec);
                }
            }
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.add(egui::Button::new("Open…").shortcut_text(ui.ctx().format_shortcut(&OPEN))).clicked() {
                    ui.close();
                    self.open_dialog();
                }
                if ui
                    .button("Connect…")
                    .on_hover_text(
                        "Plot telemetry from a vehicle or SITL as it arrives (UDP, TCP, WebSocket or serial)",
                    )
                    .clicked()
                {
                    ui.close();
                    self.connect = Some(ConnectDialog::new(&self.st.settings.live_source));
                }
                download_menu(ui, &mut self.st);
                if ui
                    .add_enabled(!self.st.logs.is_empty(), egui::Button::new("Open video…"))
                    .on_hover_text("A camera's recording to play alongside the log, in the Video pane")
                    .on_disabled_hover_text("Open a log first")
                    .clicked()
                {
                    ui.close();
                    crate::video::open_dialog(ui.ctx(), &mut self.st);
                }
                disconnect_menu(ui, &self.st);
                ui.menu_button("Open recent", |ui| {
                    if self.st.settings.recent.is_empty() {
                        ui.label("None");
                    }
                    for p in self.st.settings.recent.clone() {
                        if ui.button(p.display().to_string()).clicked() {
                            self.st.open(p);
                            ui.close();
                        }
                    }
                });
                let n = self.st.logs.len();
                let close = egui::Button::new("Close log").shortcut_text(ui.ctx().format_shortcut(&CLOSE_LOG));
                let tip = if self.st.current_log().is_some_and(|l| l.is_live()) {
                    "Close the log the panes show, disconnecting its live connection"
                } else {
                    "Close the log the panes show"
                };
                if ui.add_enabled(n > 0, close).on_hover_text(tip).clicked() {
                    self.close_current_log();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        !self.closed_logs.is_empty(),
                        egui::Button::new(self.reopen_label()).shortcut_text(ui.ctx().format_shortcut(&REOPEN_LOG)),
                    )
                    .on_hover_text("Open what was closed last again (one log, or all that Close all logs closed), with the series back on the plots")
                    .clicked()
                {
                    self.reopen_closed_logs();
                    ui.close();
                }
                let live = self.st.logs.iter().any(|l| l.is_live());
                let tip = if live { "Close every log, disconnecting the live ones" } else { "Close every log" };
                if ui.add_enabled(n > 1, egui::Button::new("Close all logs")).on_hover_text(tip).clicked() {
                    self.close_all_logs();
                    ui.close();
                }
                if ui
                    .add_enabled(self.st.can_reload_tlogs(), egui::Button::new("Reload tlogs"))
                    .on_hover_text("Re-read .tlog files with the current MAVLink definitions")
                    .on_disabled_hover_text(NO_TLOG)
                    .clicked()
                {
                    self.st.reload_tlogs();
                    ui.close();
                }
                ui.separator();
                crate::plot::keep_open_menu(ui, "Export", |ui| self.export_menu(ui));
                ui.menu_button("Custom series", |ui| crate::custom::file_items(ui, &mut self.st));
                ui.separator();
                if ui.add(egui::Button::new("Preferences…").shortcut_text(ui.ctx().format_shortcut(&PREFS))).clicked()
                {
                    self.prefs.open = true;
                    ui.close();
                }
                ui.separator();
                if ui.add(egui::Button::new("Exit").shortcut_text(ui.ctx().format_shortcut(&QUIT))).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| self.view_menu(ui));
            ui.menu_button("Tools", |ui| self.tools_menu(ui));
            ui.menu_button("Window", |ui| self.window_menu(ui));
            ui.menu_button("Help", |ui| {
                let palette =
                    egui::Button::new("Command palette…").shortcut_text(ui.ctx().format_shortcut(&palette::PALETTE));
                if ui.add(palette).on_hover_text("Find any action by typing part of its name").clicked() {
                    self.palette.show();
                    ui.close();
                }
                ui.separator();
                crate::help::menu(ui, &mut self.help);
                let any = !self.st.settings.learned_hints.is_empty();
                if ui
                    .add_enabled(any, egui::Button::new("Show hints again"))
                    .on_hover_text(
                        "Bring back the small how-to lines (\"click a series to edit it\" and the like), each \
                         shown until its gesture is used once",
                    )
                    .clicked()
                {
                    crate::util::set_learned(ui.ctx(), crate::util::Learned::default());
                    ui.close();
                }
                ui.separator();
                let n = self.st.notice_log.len();
                if ui
                    .button(format!("Notices this session ({n})…"))
                    .on_hover_text("The notices shown so far: exports, warnings, errors")
                    .clicked()
                {
                    self.notices_open = true;
                    ui.close();
                }
                if ui.button("Check for updates…").clicked() {
                    self.st.check_app_updates(true);
                    self.prefs.open_section(crate::preferences::PrefSection::Updates);
                    ui.close();
                }
            });
            if !self.st.logs.is_empty() {
                ui.separator();
                crate::browser::log_picker(ui, &mut self.st);
            }
            live_badge(ui, &mut self.st);
            // New notices count beside the log they're most likely about.
            let unseen = &self.st.notice_log[self.notices_seen.min(self.st.notice_log.len())..];
            if crate::toasts::unseen_badge(ui, unseen) {
                self.notices_open = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.st.loading.is_empty() {
                    loading_status(ui, &self.st);
                }
                if self.st.jobs > 0 {
                    ui.spinner();
                    ui.label(format!("Exporting {}…", self.st.jobs));
                }
                if let Some((text, log)) = crate::live::download_badge(&self.st) {
                    let b = ui.add(egui::Button::new(text).frame(false)).on_hover_text("Show Download logs");
                    ui.spinner();
                    if b.clicked() {
                        self.st.download_dialog = Some(crate::live::DownloadDialog::new(&self.st, log));
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                }
                if let Some(text) = crate::video::export_badge(&self.st) {
                    let b = ui.add(egui::Button::new(text).frame(false)).on_hover_text("Show the Video pane");
                    ui.spinner();
                    if b.clicked() {
                        self.st.show_pane = Some("Video");
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                }
                crate::playback::controls(ui, &mut self.st);
                // Left of the controls (the bar is laid out right to left), so its changing
                // width doesn't move them.
                if let Some(t) = self.st.shared.cursor_t {
                    let clock = self.st.clock();
                    ui.label(RichText::new(format!("cursor {}", clock.fmt(t))).monospace())
                        .on_hover_text(clock.fmt_full(t));
                }
                if let crate::updates::UpdateStatus::Available(rel) = self.st.app_update.clone() {
                    if self.st.settings.dismissed_app_release.as_deref() != Some(rel.tag.as_str()) {
                        if ui.small_button("×").on_hover_text("Dismiss this release notice").clicked() {
                            self.st.settings.dismissed_app_release = Some(rel.tag.clone());
                        }
                        // Filled, as `util::badge`, but a button.
                        let (fill, fg) = (crate::theme::highlight(ui.visuals()), ui.visuals().panel_fill);
                        let text = RichText::new(format!("Update: {}", rel.tag)).strong().color(fg);
                        if ui
                            .add(egui::Button::new(text).fill(fill))
                            .on_hover_text(format!("Open {} in your browser", rel.url))
                            .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&rel.url));
                        }
                    }
                }
            });
        });
    }

    /// File → Export → Missions, fences & rally points: choose versions, then a file (one
    /// version) or a folder (several).
    fn plan_export_window(&mut self, ctx: &egui::Context) {
        let Some(mut dlg) = self.st.export_plans.take() else { return };
        let Some(l) = self.st.log(dlg.log) else { return };
        let (log, name) = (l.log.clone(), l.name.clone());
        let stem = name.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or(name);
        let mut go = false;
        let closed = crate::dialog::modal(ctx, "plan-export", "Export missions, fences & rally points", 460.0, |ui| {
            ui.label("Versions in this log, from when each took effect:");
            ui.add_space(2.0);
            for (_, _, desc, on) in &mut dlg.pick {
                ui.checkbox(on, desc.as_str());
            }
            ui.horizontal(|ui| {
                if ui.small_button("Select all").clicked() {
                    dlg.pick.iter_mut().for_each(|p| p.3 = true);
                }
                if ui.small_button("Select none").clicked() {
                    dlg.pick.iter_mut().for_each(|p| p.3 = false);
                }
            });
            ui.add_space(6.0);
            crate::dialog::note(
                ui,
                "Saved as .waypoints files (QGC WPL 110), the format ground stations use for missions.",
            );
            let n = dlg.pick.iter().filter(|p| p.3).count();
            crate::dialog::buttons(ui, |ui| {
                let label = match n {
                    1 => "Save…".to_string(),
                    n => format!("Save {n} files to a folder…"),
                };
                go = ui.add_enabled(n > 0, egui::Button::new(label)).clicked();
            });
        });
        let mut open = !closed;
        if go {
            let which: Vec<(logcore::PlanKind, usize)> = dlg.pick.iter().filter(|p| p.3).map(|p| (p.0, p.1)).collect();
            let dest = if let [(kind, k)] = which[..] {
                crate::dialogs::dialog(crate::dialogs::Dir::Save)
                    .set_file_name(crate::export::plan_file_name(&log, &stem, kind, k))
                    .add_filter("Waypoints", &["waypoints", "txt"])
                    .save_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
                    .map(|p| crate::dialogs::with_extension(p, "waypoints"))
            } else {
                crate::dialogs::dialog(crate::dialogs::Dir::Save)
                    .pick_folder()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
            };
            if let Some(dest) = dest {
                self.st.spawn_job(move || {
                    crate::export::write_plans(&log, &which, &dest, &stem).map(|files| match &files[..] {
                        [one] => format!("Wrote {}", one.display()),
                        many => format!("Wrote {} files to {}", many.len(), dest.display()),
                    })
                });
                open = false;
            }
        }
        if open {
            self.st.export_plans = Some(dlg);
        }
    }
}

struct Viewer<'a> {
    st: &'a mut AppState,
    browser: &'a mut BrowserState,
    closed_plots: &'a mut Vec<PlotTab>,
    extra_panes: &'a mut Vec<Pane>,
    /// The tab group whose "+" was pressed this frame.
    add_at: Option<egui_dock::NodePath>,
    /// A tab's right-click menu choice this frame.
    pane_action: Option<(TabKey, PaneAction)>,
    tab_buttons: Vec<TabButton>,
}

/// The open plot `id`, docked or popped out (split from `App`, so other fields stay free).
fn plot_in<'a>(dock: &'a mut DockState<Tab>, popped: &'a mut [PoppedOut], id: u64) -> Option<&'a mut PlotTab> {
    dock.iter_all_tabs_mut().map(|(_, t)| t).chain(popped.iter_mut().map(|p| &mut p.tab)).find_map(|t| match t {
        Tab::Plot(p) if p.id == id => Some(&mut **p),
        _ => None,
    })
}

/// One pane's contents, in the dock or in its own window.
fn tab_ui(ui: &mut egui::Ui, tab: &mut Tab, st: &mut AppState, browser: &mut BrowserState) {
    match tab {
        Tab::Browser => crate::browser::ui(ui, st, browser),
        Tab::Plot(p) => crate::plot::ui(ui, p, st),
        Tab::Map => crate::map::ui(ui, st),
        Tab::View3D => crate::view3d::ui(ui, st),
        Tab::Params => crate::params::ui(ui, st),
        Tab::Messages => crate::messages::ui(ui, st),
        Tab::Mission => crate::mission_pane::ui(ui, st),
        Tab::Rows => crate::rows::ui(ui, st),
        Tab::Xy => crate::xy::ui(ui, st),
        Tab::Hud => crate::hud::ui(ui, st),
        Tab::Video => crate::video::ui(ui, st),
        Tab::Info => crate::info::ui(ui, st),
        Tab::Spectrum => crate::spectrum::ui(ui, st),
        Tab::PidReview => crate::pid_review::ui(ui, st),
        Tab::MagFit => crate::magfit::ui(ui, st),
        Tab::AirspeedFit => crate::airspeed_fit::ui(ui, st),
        Tab::SysId => crate::sysid::ui(ui, st),
        Tab::AnalyticTune => crate::analytic_tune::ui(ui, st),
        Tab::LogFinder => crate::log_finder::ui(ui, st),
        Tab::Notes => crate::notes_pane::ui(ui, st),
    }
}

/// What a popped-out window is named by, so it keeps its place while open.
fn popped_salt(tab: &Tab) -> String {
    match tab {
        Tab::Plot(p) => format!("plot-{}", p.id),
        other => pane_title(other).to_string(),
    }
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        match tab {
            Tab::Plot(p) => egui::Id::unique(("plot-tab", p.id)),
            other => egui::Id::unique(("tab", std::mem::discriminant(other))),
        }
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        match tab {
            Tab::Browser
            | Tab::Map
            | Tab::View3D
            | Tab::Params
            | Tab::Messages
            | Tab::Mission
            | Tab::Rows
            | Tab::Xy
            | Tab::Hud
            | Tab::Video
            | Tab::Info
            | Tab::Spectrum
            | Tab::PidReview
            | Tab::MagFit
            | Tab::AirspeedFit
            | Tab::SysId
            | Tab::AnalyticTune
            | Tab::LogFinder
            | Tab::Notes => pane_title(tab).into(),
            Tab::Plot(p) => {
                if self.st.shared.active_plot == Some(p.id) {
                    format!("● {}", p.title).into()
                } else {
                    p.title.clone().into()
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Tab) {
        tab_ui(ui, tab, self.st, self.browser);
    }

    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        self.tab_buttons.push(TabButton {
            key: TabKey::of(tab),
            rect: response.rect,
            visible: response.interact_rect,
            layer: response.layer_id,
            pointed: response.contains_pointer(),
        });
        if let Tab::Plot(p) = tab {
            if response.clicked() {
                self.st.shared.active_plot = Some(p.id);
            }
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Tab, _path: egui_dock::NodePath) {
        if let Tab::Plot(p) = tab {
            ui.label("Title");
            ui.text_edit_singleline(&mut p.title);
            ui.separator();
        }
        let key = TabKey::of(tab);
        if ui
            .button("Pop out")
            .on_hover_text("Show this pane in its own window, which can go anywhere, another screen too. Close that window to dock it again")
            .clicked()
        {
            self.pane_action = Some((key, PaneAction::PopOut));
            ui.close();
        }
        ui.menu_button("Move to edge", |ui| {
            use egui_dock::Split;
            for (label, edge) in
                [("Left", Split::Left), ("Right", Split::Right), ("Top", Split::Above), ("Bottom", Split::Below)]
            {
                if ui
                    .button(label)
                    .on_hover_text("Dock along this edge of the window, beside all the other panes")
                    .clicked()
                {
                    self.pane_action = Some((key, PaneAction::ToEdge(edge)));
                    ui.close();
                }
            }
        });
    }

    fn on_close(&mut self, tab: &mut Tab) -> egui_dock::tab_viewer::OnCloseResponse {
        // Keep closed plots (with their series) so Window → Plots can reopen them.
        if let Tab::Plot(p) = tab {
            self.st.plot_sources.remove(&p.id);
            self.closed_plots.push(std::mem::replace(p, PlotTab::new(0, "")));
        } else if let Some(p) = Pane::from_tab(tab) {
            self.extra_panes.retain(|&x| x != p);
        }
        egui_dock::tab_viewer::OnCloseResponse::Close
    }

    fn on_add(&mut self, path: egui_dock::NodePath) {
        self.add_at = Some(path);
    }

    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false]
    }
}

impl eframe::App for App {
    /// Screenshot runs ignore the pointer: one resting over the window would leave hover
    /// highlights and tooltips in the picture, wherever it happened to be. `STRAKE_POINTER`
    /// puts one where the picture wants it instead.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(s) = &self.screenshot {
            raw_input.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseMoved(_)
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Touch { .. }
                )
            });
            if let Some(p) = s.pointer {
                raw_input.events.push(egui::Event::PointerMoved(p));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let t = std::time::Instant::now();
        self.frame(ui, frame);
        // What a live update cost the UI (every pane re-evaluating), to pace the next.
        self.st.live_frame_done(t.elapsed());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(e) = self.st.notes.flush() {
            self.st.notices.push((e, true));
        }
        if self.screenshot.is_none() {
            let mut settings = self.st.settings.clone();
            if let Some((env, saved)) = self.env_clock {
                if settings.clock == env {
                    settings.clock = saved;
                }
            }
            settings.panes = crate::pane_prefs::PanePrefs::capture(&self.st);
            settings.open_dir = crate::dialogs::get(crate::dialogs::Dir::Open);
            settings.save_dir = crate::dialogs::get(crate::dialogs::Dir::Save);
            eframe::set_value(storage, SETTINGS_KEY, &settings);
            // Popped-out panes are saved docked: they open in the main window next time.
            eframe::set_value(storage, LAYOUT_KEY, &self.layout_to_save());
            eframe::set_value(storage, WORKSPACE_KEY, &self.workspace);
            eframe::set_value(storage, EXTRA_PANES_KEY, &self.extra_panes);
        }
    }

    fn persist_egui_memory(&self) -> bool {
        self.screenshot.is_none()
    }
}

impl App {
    /// One frame of the whole window.
    fn frame(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(s) = &mut self.screenshot {
            s.tick(&ctx);
        }
        let loaded = self.st.poll();
        crate::playback::tick(&ctx, &mut self.st);
        for id in std::mem::take(&mut self.st.dropped_logs) {
            self.forget_log(id);
        }
        if let Some(e) = self.st.notes.refresh(&self.st.logs) {
            self.st.notices.push((e, true));
        }
        if self.st.notes.unsaved() {
            ctx.request_repaint_after(crate::notes::SAVE_DELAY);
        }
        if !loaded.is_empty() && self.st.logs.len() == loaded.len() {
            // STRAKE_WORKSPACE (start of a workspace's name, built-in or saved, or of a Tools
            // menu item's) arranges the window, for screenshot runs.
            if let Ok(name) = std::env::var("STRAKE_WORKSPACE") {
                let name = name.trim().to_ascii_lowercase();
                let starts = |label: &str| label.to_ascii_lowercase().starts_with(&name);
                if let Some(ws) = Workspace::ALL.into_iter().find(|w| starts(w.label())) {
                    self.apply_workspace(ws);
                } else if let Some(i) = self.saved_workspaces.iter().position(|w| starts(&w.name)) {
                    self.apply_saved_workspace(i);
                } else if let Some((_, _, make)) = TOOLS.iter().find(|(label, _, _)| starts(label)) {
                    // Without the tool's sources: STRAKE_SERIES says what the plot shows.
                    self.arrange_tool(make());
                }
            }
            // First log(s) loaded: the plot starts empty. STRAKE_SERIES (a graph spec) fills
            // it and STRAKE_TITLE names it, for screenshot runs.
            let spec = std::env::var("STRAKE_SERIES").ok().filter(|s| !s.trim().is_empty());
            let pending: Vec<u64> = self.pending_series.iter().map(|(id, _)| *id).collect();
            let target = self.tabs_mut().find_map(|t| match t {
                Tab::Plot(p) if p.series.is_empty() && !pending.contains(&p.id) => Some(p.id),
                _ => None,
            });
            if let (Some(spec), Some(id)) = (spec, target) {
                let mut tab = std::mem::replace(self.plot_mut(id).unwrap(), PlotTab::new(id, ""));
                crate::plot::add_spec(&mut self.st, &mut tab, &spec);
                if let Ok(t) = std::env::var("STRAKE_TITLE") {
                    tab.title = t;
                }
                *self.plot_mut(id).unwrap() = tab;
            }
            // STRAKE_PLAY (a speed) starts playback, for screenshot runs.
            if let Some(v) = std::env::var("STRAKE_PLAY").ok().and_then(|s| s.parse::<f64>().ok()) {
                (self.st.playback.playing, self.st.playback.speed) = (true, v);
            }
            // STRAKE_STICKS (a mode, 1 to 4) shows the RC sticks under the HUD, for screenshot runs.
            if let Some(m) = std::env::var("STRAKE_STICKS").ok().and_then(|s| s.parse::<usize>().ok()) {
                let mode = crate::sticks::StickMode::ALL[m.clamp(1, 4) - 1];
                self.st.settings.hud_sticks = crate::sticks::HudSticks { on: true, mode };
            }
            // STRAKE_CURSOR (seconds) places the cursor, also for screenshot runs.
            if let Some(t) = std::env::var("STRAKE_CURSOR").ok().and_then(|s| s.parse::<f64>().ok()) {
                self.st.shared.cursor_t = Some(t);
            }
            // STRAKE_RATES (a preset's name) opens Request rates with it filled in, once a
            // live log's vehicle is known: for screenshot runs.
            if let (Ok(p), Some(l)) = (std::env::var("STRAKE_RATES"), self.st.logs.iter().find(|l| l.live.is_some())) {
                let mut d = crate::live::RatesDialog::new(l);
                d.preset(&p);
                self.st.rates_dialog = Some(d);
            }
            // STRAKE_TAB brings a pane to the front and STRAKE_HELP opens a help page, by
            // (start of) name: also for screenshot runs.
            if let Ok(name) = std::env::var("STRAKE_TAB") {
                self.bring_forward(&name);
            }
            // STRAKE_PALETTE opens the command palette with this text typed.
            if let Ok(q) = std::env::var("STRAKE_PALETTE") {
                self.palette.show_with(&q);
            }
            // STRAKE_RULER (A or A,B in seconds) sets the ruler.
            if let Ok(r) = std::env::var("STRAKE_RULER") {
                let mut it = r.split(',').filter_map(|x| x.trim().parse::<f64>().ok());
                self.st.shared.ruler = it.next().map(|a| (a, it.next()));
            }
            // STRAKE_TERRAIN (words: off, srtm, terrarium, none, satellite, wire) sets terrain.
            if let Ok(v) = std::env::var("STRAKE_TERRAIN") {
                use crate::terrain::source::{Elevation, Imagery};
                let t = &mut self.st.settings.terrain;
                for w in v.split(',').map(str::trim) {
                    match w {
                        "off" => t.show = false,
                        "srtm" => t.elevation = Elevation::Srtm,
                        "terrarium" => t.elevation = Elevation::Terrarium,
                        "none" => t.imagery = Imagery::None,
                        "satellite" => t.imagery = Imagery::Satellite,
                        "wire" => t.wireframe = true,
                        _ => {}
                    }
                }
            }
            // STRAKE_3D (yaw,pitch,distance[,vertical scale][,ground][,chase][,profile]) places the 3D
            // view's camera; `ground` ticks Start on ground, `chase` ticks Chase (the angles
            // then turn around the vehicle's heading).
            if let Ok(v) = std::env::var("STRAKE_3D") {
                let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                if v.split(',').any(|w| w.trim() == "ground") {
                    self.st.view3d.start_on_ground = true;
                }
                if v.split(',').any(|w| w.trim() == "chase") {
                    self.st.view3d.chase = true;
                }
                if v.split(',').any(|w| w.trim() == "profile") {
                    self.st.view3d.show_profile = true;
                }
                if let [y, p, d, ..] = n[..] {
                    self.st.view3d.set_camera(y, p, d);
                }
                if let Some(&z) = n.get(3) {
                    self.st.view3d.z_scale = z;
                }
            }
            // STRAKE_MAP sets the map's options (see `MapState::script`).
            if let Ok(v) = std::env::var("STRAKE_MAP") {
                self.st.map.script(&v);
            }
            // STRAKE_SPECTRUM sets the Spectrum pane's options (see `SpectrumState::script`).
            if let Ok(v) = std::env::var("STRAKE_SPECTRUM") {
                self.st.spectrum.script(&v);
            }
            // STRAKE_XY (X;Y) fills the XY plot.
            if let Some((x, y)) = std::env::var("STRAKE_XY").ok().as_deref().and_then(|v| v.split_once(';')) {
                self.st.xy.set(x, y);
            }
            // STRAKE_PARAMS (words: changed, nondefault, edit, filter=TEXT, or new=NAME:VALUE)
            // sets the Parameters pane's filters, shows its New value column, and fills it in.
            if let Ok(v) = std::env::var("STRAKE_PARAMS") {
                for w in v.split(',').map(str::trim) {
                    match w.split_once('=') {
                        None if w == "changed" => self.st.params.only_changed = true,
                        None if w == "nondefault" => self.st.params.only_non_default = true,
                        None if w == "edit" => self.st.params.edits.on = true,
                        Some(("filter", f)) => self.st.params.filter = f.to_string(),
                        Some(("new", v)) => {
                            let (name, v) = v.split_once(':').unwrap_or((v, ""));
                            if let Some(l) = self.st.logs.get(self.st.current) {
                                if let Some(p) = l.log.params.get(name) {
                                    self.st.params.edits.set(l.id, name, p.value, v.parse().ok());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            // STRAKE_OVERLAY sets up the video overlay: `start=NAME` (a ready-made layout, by the
            // start of its name), `edit` and `select=N` (editing, with widget N selected).
            if let Ok(v) = std::env::var("STRAKE_OVERLAY") {
                for part in v.split(',').map(str::trim) {
                    match part.split_once('=') {
                        Some(("start", name)) => {
                            let k = crate::video::overlay::presets().iter().position(|p| p.0.starts_with(name));
                            if let Some(k) = k {
                                crate::video::apply_overlay_preset(&mut self.st, k);
                            }
                        }
                        Some(("select", n)) => self.st.video.edit.selected = n.parse().ok(),
                        _ if part == "edit" => crate::video::edit_overlay(&mut self.st, true),
                        _ => {}
                    }
                }
            }
            // STRAKE_ROWS (MSG, or MSG:condition) fills the Rows pane.
            if let Ok(r) = std::env::var("STRAKE_ROWS") {
                let (m, c) = r.split_once(':').unwrap_or((&r, ""));
                (self.st.rows.msg, self.st.rows.cond) = (m.trim().to_string(), c.trim().to_string());
            }
            if let Some((a, b)) = std::env::var("STRAKE_VIEW").ok().and_then(|v| {
                let (a, b) = v.split_once(',')?;
                Some((a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?))
            }) {
                self.st.shared.zoom(Some((a, b)));
            }
            if let Ok(name) = std::env::var("STRAKE_HELP") {
                self.help.open_named(&name);
            }
            // STRAKE_DIALOG opens a dialog: "prefs", "updates", "notices", "plans" (the plan export),
            // "minimal" (the minimal parameters export), "preset" (save the first plot with series as a preset) or "workspace" (Save
            // workspace, with a sample name).
            match std::env::var("STRAKE_DIALOG").as_deref() {
                Ok("preset") => {
                    if let Some(p) = self.tabs_mut().find_map(|t| match t {
                        Tab::Plot(p) if !p.series.is_empty() => Some(p),
                        _ => None,
                    }) {
                        p.open_save_preset();
                    }
                }
                Ok("prefs") => self.prefs.open = true,
                Ok("notices") => self.notices_open = true,
                Ok("workspace") => self.save_workspace = Some(("Takeoff review".into(), true)),
                Ok("updates") => self.prefs.open_section(crate::preferences::PrefSection::Updates),
                Ok("minimal") => self.export(actions::ExportKind::MinimalParams),
                Ok("plans") => {
                    if let Some(l) = self.st.current_log() {
                        let last: Vec<(logcore::PlanKind, usize)> = logcore::PlanKind::ALL
                            .iter()
                            .filter_map(|&k| Some((k, l.log.plans.get(k).len().checked_sub(1)?)))
                            .collect();
                        self.st.export_plans = Some(crate::state::PlanExport::new(l.id, &l.log, &last));
                    }
                }
                _ => {}
            }
            // STRAKE_MAP_COLOR colors the map track by an expression.
            if let Some(e) = std::env::var("STRAKE_MAP_COLOR").ok().filter(|e| !e.trim().is_empty()) {
                self.st.map.set_color_expr(e.trim());
            }
        }

        if let Some(name) = self.st.show_pane.take() {
            self.bring_forward(name);
        }

        let title = crate::util::window_title(self.st.current_log());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        // Shortcuts
        let (reopen, open, newplot, fit, prefs, close, quit, ws) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&REOPEN_LOG),
                i.consume_shortcut(&OPEN),
                i.consume_shortcut(&NEW_PLOT),
                i.consume_shortcut(&FIT_ALL),
                i.consume_shortcut(&PREFS),
                i.consume_shortcut(&CLOSE_LOG),
                i.consume_shortcut(&QUIT),
                WORKSPACE_KEYS.iter().position(|k| i.consume_shortcut(k)),
            )
        });
        if close {
            self.close_current_log();
        }
        if reopen {
            self.reopen_closed_logs();
        }
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(k) = ws {
            self.apply_workspace(crate::layout::Workspace::ALL[k]);
        }
        if fit {
            self.st.fit_plots_to_data();
        }
        if prefs {
            self.prefs.open = !self.prefs.open;
        }
        if open {
            self.open_dialog();
        }
        if newplot {
            self.new_plot().start_new_series();
        }
        self.palette(&ctx);
        crate::log_finder::tick(&ctx, &mut self.st);
        // N: a note at the cursor (or across the ruler), unless the key is another's.
        if crate::util::bare_keys_free(&ctx) && ctx.input_mut(|i| i.consume_shortcut(&ADD_NOTE)) {
            crate::notes::add_here(&mut self.st);
        }
        // Shift+M (before M, which would take it too): the ruler at the nearest peak or trough,
        // found by the plot under the mouse (else the active one) next time it is drawn.
        if crate::util::bare_keys_free(&ctx)
            && !self.st.logs.is_empty()
            && ctx.input_mut(|i| i.consume_shortcut(&RULER_PEAK))
        {
            self.st.shared.peak_asked = Some(false);
            ctx.request_repaint();
        }
        // M: the ruler at the cursor, as Shift+click puts it under the pointer.
        if let Some(t) =
            self.st.shared.cursor_t.filter(|_| crate::util::bare_keys_free(&ctx) && !self.st.logs.is_empty())
        {
            if ctx.input_mut(|i| i.consume_shortcut(&RULER_MARK)) {
                crate::plot::ruler_mark(&mut self.st.shared.ruler, t);
            }
        }
        // Dropped files
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for f in dropped {
            // A graph file (no log is XML) goes to Presets.
            if f.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml")) {
                crate::presets::import(&mut self.st, &f);
            } else if crate::video::is_video(&f) {
                crate::video::open(&ctx, &mut self.st, &f);
            } else {
                self.st.open(f);
            }
        }

        egui::Panel::top("menu").show(ui, |ui| {
            self.menu(ui);
        });

        self.size_fields_pane(ui);
        // Requests made before the panes are drawn reach every plot this frame.
        self.st.shared.zoom_used = false;
        self.st.shared.zoom_new = false;
        // Fit's spans of plots since closed.
        let plots: Vec<u64> =
            self.tabs().filter_map(|t| if let Tab::Plot(p) = t { Some(p.id) } else { None }).collect();
        self.st.shared.plot_spans.retain(|(id, ..)| plots.contains(id));
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let mut viewer = Viewer {
                st: &mut self.st,
                browser: &mut self.browser,
                closed_plots: &mut self.closed_plots,
                extra_panes: &mut self.extra_panes,
                add_at: None,
                pane_action: None,
                tab_buttons: Vec::new(),
            };
            // The dock's own "Eject" floats a pane inside this window; "Pop out" is ours.
            let eject = &mut self.dock.translations.tab_context_menu.eject_button;
            if eject != "Float in this window" {
                *eject = "Float in this window".into();
            }
            let style = Style::from_egui(ui.style());
            DockArea::new(&mut self.dock)
                .style(style.clone())
                .show_leaf_collapse_buttons(false)
                .show_add_buttons(true)
                .show_inside(ui, &mut viewer);
            hide_idle_close_buttons(ui.ctx(), &self.dock, &viewer.tab_buttons, &style);
            let pane_action = viewer.pane_action.take();
            if let Some(at) = viewer.add_at {
                self.add_plot_from_button(at);
            }
            match pane_action {
                Some((key, PaneAction::PopOut)) => self.pop_out(key),
                Some((key, PaneAction::ToEdge(edge))) => self.move_to_edge(key, edge),
                None => {}
            }
            tab_cursor(ui.ctx(), &self.dock);
        });
        // Popped-out plots are drawn before a zoom request is cleared, so they follow it too.
        self.show_popped(&ctx);
        if std::mem::take(&mut self.st.shared.fit_asked) {
            self.st.fit_plots_to_data();
            ctx.request_repaint();
        }
        if std::mem::take(&mut self.st.shared.zoom_used) && !self.st.shared.zoom_new {
            self.st.shared.zoom_to = None;
        }
        // After the panes, which keep the arrows they use; a view it moves to is drawn next
        // frame.
        self.scrub_keys(&ctx);
        // The active plot (where browser clicks go, what the spectrum shows) must be open.
        let open: Vec<u64> = self.tabs().filter_map(|t| if let Tab::Plot(p) = t { Some(p.id) } else { None }).collect();
        if !self.st.shared.active_plot.is_some_and(|id| open.contains(&id)) {
            self.st.shared.active_plot = open.first().copied();
        }
        // And in sight, when a plot is: one hidden behind another tab of its pane (after a
        // workspace switch, or another tab brought forward) would take the next series
        // where it can't be seen.
        let shown: Vec<u64> = self
            .dock
            .iter_leaves()
            .filter_map(|(_, l)| l.tabs.get(l.active.0))
            .chain(self.popped.iter().map(|p| &p.tab))
            .filter_map(|t| if let Tab::Plot(p) = t { Some(p.id) } else { None })
            .collect();
        if !shown.is_empty() && !self.st.shared.active_plot.is_some_and(|id| shown.contains(&id)) {
            self.st.shared.active_plot = shown.first().copied();
            // The tab titles (its ●) are already drawn this frame.
            ctx.request_repaint();
        }
        self.st.plot_sources.retain(|id, _| open.contains(id));
        self.plan_export_window(&ctx);
        crate::minimal_params::window(&ctx, &mut self.st);
        crate::live::rates_window(&ctx, &mut self.st);
        crate::live::auto_download(&mut self.st, &ctx);
        crate::live::open_finished(&mut self.st);
        crate::live::download_window(&ctx, &mut self.st);
        if let Some(name) = self.st.help_request.take() {
            self.help.open_named(name);
        }
        crate::help::window(&ctx, &mut self.help);
        crate::preferences::window(&ctx, &mut self.prefs, &mut self.st);
        self.save_workspace_dialog(&ctx);
        crate::custom::editor_window(&ctx, &mut self.st);
        // A renamed custom series: the plots using it follow, open, popped out or closed.
        for (old, new) in std::mem::take(&mut self.st.renamed_custom) {
            // The expression and its undo history, so Undo doesn't bring back the old name.
            let rename = |s: &mut crate::state::SeriesSpec| {
                for e in std::iter::once(&mut s.expr).chain(s.history.iter_mut()) {
                    if let Some(r) = expr::rename_name(e, &old, &new) {
                        *e = r;
                    }
                }
            };
            for t in self.tabs_mut() {
                if let Tab::Plot(p) = t {
                    p.series.iter_mut().for_each(rename);
                }
            }
            for p in &mut self.closed_plots {
                p.series.iter_mut().for_each(rename);
            }
            self.st.xy.rename_custom(&old, &new);
            self.st.map.rename_custom(&old, &new);
        }
        // An expression just saved as a custom series: the plots showing it, open, popped
        // out or closed, show the name instead (Undo brings the expression back).
        for (from, name) in std::mem::take(&mut self.st.named_custom) {
            let take_name = |s: &mut crate::state::SeriesSpec| {
                if s.expr.trim() == from {
                    s.history.push(std::mem::replace(&mut s.expr, name.clone()));
                }
            };
            for t in self.tabs_mut() {
                if let Tab::Plot(p) = t {
                    p.series.iter_mut().for_each(take_name);
                }
            }
            for p in &mut self.closed_plots {
                p.series.iter_mut().for_each(take_name);
            }
        }
        self.connect_dialog(&ctx);
        trust_dialog(&mut self.st, &ctx);
        if self.notices_open {
            self.notices_seen = self.st.notice_log.len();
        }
        crate::toasts::history_window(&ctx, &mut self.notices_open, &self.st);
        self.toasts.show(&ctx, &mut self.st);
        // Shift+M unanswered for a whole frame: no plot was under the mouse or active.
        match self.st.shared.peak_asked {
            Some(true) => {
                self.st.shared.peak_asked = None;
                self.st.notices.push(("Point at a plot, or click one, to find a peak in it".into(), false));
            }
            Some(false) => {
                self.st.shared.peak_asked = Some(true);
                ui.ctx().request_repaint();
            }
            None => {}
        }
        // A mapped log faulted during this frame (read where a pane needed it): next frame
        // says so, without waiting for input.
        if self.st.shared.end_frame() || self.st.mapped_faults_pending() {
            ui.ctx().request_repaint();
        }
        self.handle_requests();
        crate::video::drop_stale(&mut self.st);
        crate::video::export_tick(ui.ctx(), &mut self.st);
        if crate::timing::frame_end() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Hints learned this frame go into the settings, to be saved.
        let learned = crate::util::learned_set(ui.ctx());
        if learned.0 != self.st.settings.learned_hints {
            self.st.settings.learned_hints = learned.0;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum LinkKind {
    Udp,
    Tcp,
    Serial,
    WebSocket,
}

/// File → Connect…'s choices.
struct ConnectDialog {
    kind: LinkKind,
    udp_addr: String,
    tcp_addr: String,
    ws_url: String,
    serial_dev: String,
    baud: u32,
    /// The serial ports found when USB/Serial was chosen (or ⟳), and whether the port is
    /// one typed in (Other…) rather than chosen from them.
    ports: Vec<crate::live::SerialPort>,
    other: bool,
    /// Other… was picked in this dialog: the port typed in stays, found or not.
    typed: bool,
    /// Ports being looked for, off the UI thread (slow on some systems: Bluetooth ports
    /// on Windows, slow USB drivers).
    finding: Option<std::sync::mpsc::Receiver<Vec<crate::live::SerialPort>>>,
}

impl ConnectDialog {
    /// Starting from the last source connected to.
    fn new(last: &str) -> Self {
        use crate::live::Source;
        let mut d = ConnectDialog {
            kind: LinkKind::Udp,
            udp_addr: "0.0.0.0:14550".into(),
            tcp_addr: "127.0.0.1:5760".into(),
            ws_url: "ws://localhost:56781".into(),
            serial_dev: String::new(),
            baud: crate::live::DEFAULT_BAUD,
            ports: Vec::new(),
            other: false,
            typed: false,
            finding: None,
        };
        match Source::parse(last) {
            Ok(Source::Udp(a)) => d.udp_addr = a,
            Ok(Source::Tcp(a)) => (d.kind, d.tcp_addr) = (LinkKind::Tcp, a),
            Ok(Source::WebSocket(u)) => (d.kind, d.ws_url) = (LinkKind::WebSocket, u),
            Ok(Source::Serial(dev, baud)) => {
                (d.kind, d.serial_dev, d.baud) = (LinkKind::Serial, dev, baud);
                d.find_ports();
            }
            Err(_) => {}
        }
        d
    }

    /// Look for serial ports, on a thread of their own ([`ConnectDialog::ports_found`]
    /// takes them).
    fn find_ports(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("serial-ports".into()).spawn(move || {
            let _ = tx.send(crate::live::serial_ports());
        });
        if spawned.is_ok() {
            self.finding = Some(rx);
        }
    }

    /// The ports, once found: true while they are still being looked for.
    fn ports_found(&mut self) -> bool {
        let Some(rx) = &self.finding else { return false };
        match rx.try_recv() {
            Ok(ports) => {
                self.finding = None;
                self.ports = ports;
                (self.serial_dev, self.other) = choose_port(&self.ports, &self.serial_dev, self.typed);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.finding = None;
                false
            }
        }
    }

    fn source(&self) -> Result<crate::live::Source, String> {
        crate::live::Source::parse(&match self.kind {
            LinkKind::Udp => format!("udp:{}", self.udp_addr.trim()),
            LinkKind::Tcp => format!("tcp:{}", self.tcp_addr.trim()),
            LinkKind::Serial => format!("serial:{}:{}", self.serial_dev.trim(), self.baud),
            LinkKind::WebSocket => self.ws_url.trim().to_string(),
        })
    }
}

/// A `wss://` server's certificate no authority signed (a bridge's self-signed one): trust
/// it, for that host and port, and connect again, or not.
fn trust_dialog(st: &mut AppState, ctx: &egui::Context) {
    let Some(p) = &st.trust_prompt else { return };
    let mut trust = false;
    let mut cancel = false;
    let closed = crate::dialog::modal(ctx, "trust-cert", "Trust this certificate?", 460.0, |ui| {
        ui.label(format!(
            "{} sent a certificate that no certificate authority known to Strake signed. A bridge with a \
             self-signed certificate does this.",
            p.source.name()
        ));
        ui.add_space(4.0);
        ui.label("SHA-256 fingerprint");
        let mut text = crate::live::ws::fingerprint_text(&p.fingerprint);
        ui.add(
            egui::TextEdit::multiline(&mut text)
                .font(egui::TextStyle::Monospace)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        crate::dialog::note(
            ui,
            format!(
                "Trust it only if this is the fingerprint of your bridge's certificate (a browser shows it for \
                 https://{}). Strake then accepts this certificate from {} until you remove it in Preferences.",
                p.host, p.host
            ),
        );
        crate::dialog::buttons(ui, |ui| {
            if ui.button("Trust and connect").clicked() {
                trust = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
    });
    if trust {
        let p = st.trust_prompt.take().expect("shown");
        let entry = (p.host, crate::live::ws::fingerprint_text(&p.fingerprint));
        if !st.settings.trusted_certs.contains(&entry) {
            st.settings.trusted_certs.push(entry);
        }
        st.connect(p.source);
    } else if cancel || closed {
        st.trust_prompt = None;
    }
}

/// The port to show among `ports` found, from the one chosen before (`current`), and
/// whether it is one typed in (Other…). One found stays chosen; one typed in by hand
/// (`typed`) stays as it is. Otherwise (none chosen yet, or one no longer there, as when the
/// flight controller is plugged in again and gets another number) the first USB device is
/// chosen, else the only port; with neither, the one before stays, as typed in.
fn choose_port(ports: &[crate::live::SerialPort], current: &str, typed: bool) -> (String, bool) {
    let current = current.trim();
    if ports.iter().any(|p| p.name == current) {
        return (current.to_string(), false);
    }
    if typed && !current.is_empty() {
        return (current.to_string(), true);
    }
    let usb = ports.iter().find(|p| p.device.is_some());
    let only = (ports.len() == 1).then(|| &ports[0]);
    match usb.or(only) {
        Some(p) => (p.name.clone(), false),
        None => (current.to_string(), !current.is_empty()),
    }
}

/// The live logs whose link knows a vehicle to download logs from.
pub(crate) fn download_sources(st: &AppState) -> Vec<(crate::state::LogId, String)> {
    st.logs
        .iter()
        .filter(|l| l.live.as_ref().is_some_and(|k| k.running() && crate::live::lock(&k.rates).vehicle.is_some()))
        .map(|l| (l.id, l.name.clone()))
        .collect()
}

/// File → Download logs…: the vehicle's logs, over a live connection.
fn download_menu(ui: &mut egui::Ui, st: &mut AppState) {
    let tip = "Download the vehicle's DataFlash logs (.bin) over a live connection";
    match download_sources(st).as_slice() {
        [] => {
            ui.add_enabled(false, egui::Button::new("Download logs…"))
                .on_disabled_hover_text("Connect to a vehicle first (File → Connect…)");
        }
        [(id, _)] => {
            if ui.button("Download logs…").on_hover_text(tip).clicked() {
                st.download_dialog = Some(crate::live::DownloadDialog::new(st, *id));
                ui.close();
            }
        }
        many => {
            let many = many.to_vec();
            ui.menu_button("Download logs", |ui| {
                for (id, name) in many {
                    if ui.button(format!("From {name}…")).clicked() {
                        st.download_dialog = Some(crate::live::DownloadDialog::new(st, id));
                        ui.close();
                    }
                }
            });
        }
    }
}

/// File → Disconnect: ends a live connection, leaving its log (the recording) open.
fn disconnect_menu(ui: &mut egui::Ui, st: &AppState) {
    let live: Vec<&crate::state::LoadedLog> = st.logs.iter().filter(|l| l.is_live()).collect();
    let tip = "End the live connection. Its log stays open, and its recording is a .tlog to open again later.";
    match live.as_slice() {
        [] => {
            ui.add_enabled(false, egui::Button::new("Disconnect")).on_disabled_hover_text("No live connection");
        }
        [one] => {
            if ui.button(format!("Disconnect {}", one.name)).on_hover_text(tip).clicked() {
                if let Some(k) = &one.live {
                    k.stop();
                }
                ui.close();
            }
        }
        _ => {
            crate::plot::toolbar_menu(ui, true, "Disconnect", |ui| disconnect_items(ui, st)).on_hover_text(tip);
        }
    }
}

/// One Disconnect item per live connection, and one for all of them when there are several.
fn disconnect_items(ui: &mut egui::Ui, st: &AppState) {
    let live: Vec<&crate::state::LoadedLog> = st.logs.iter().filter(|l| l.is_live()).collect();
    for l in &live {
        if ui.button(format!("Disconnect {}", l.name)).clicked() {
            if let Some(k) = &l.live {
                k.stop();
            }
            ui.close();
        }
    }
    if live.len() > 1 && ui.button("Disconnect all").clicked() {
        for k in live.iter().filter_map(|l| l.live.as_ref()) {
            k.stop();
        }
        ui.close();
    }
}

/// The status bar while logs load: a bar with how far one has come once it has taken a
/// moment (a large log from an SD card or hard disk takes a while), otherwise a
/// spinner.
fn loading_status(ui: &mut egui::Ui, st: &AppState) {
    let more = st.loading.len().saturating_sub(1);
    // The first with a bar to show (a .tlog or .csv ahead of it reports nothing).
    let shown = st.load_progress.iter().find_map(|(path, p, since)| {
        let (done, total) = p.get();
        let elapsed = since.elapsed().as_secs_f64();
        let text = load_progress_text(done, total, elapsed)?;
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        Some((done as f32 / total as f32, format!("{name}: {text}")))
    });
    // (the bar is laid out right to left)
    match shown {
        Some((frac, text)) => {
            ui.add(egui::ProgressBar::new(frac).desired_width(120.0).show_percentage());
            let and_more = if more > 0 { format!(" (and {more} more)") } else { String::new() };
            ui.label(format!("{text}{and_more}"));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        None => {
            ui.spinner();
            ui.label(format!("Loading {}…", st.loading.len()));
        }
    }
}

/// What a log's progress bar says, `done` of `total` bytes read after `elapsed` seconds:
/// its speed and the time left. None while there is nothing worth a bar: in the first half
/// second, for a size not known, or once read (what follows is quick).
fn load_progress_text(done: u64, total: u64, elapsed: f64) -> Option<String> {
    if elapsed < 0.5 || total == 0 || done >= total {
        return None;
    }
    let rate = done as f64 / elapsed;
    let mb_s = rate / 1e6;
    if done == 0 || !rate.is_finite() {
        return Some("reading…".into());
    }
    let left = ((total - done) as f64 / rate).ceil() as u64;
    let left = if left < 60 { format!("{left} s") } else { format!("{} min {} s", left / 60, left % 60) };
    let mb_s = if mb_s < 10.0 { format!("{mb_s:.1}") } else { format!("{mb_s:.0}") };
    Some(format!("{mb_s} MB/s, {left} left"))
}

/// A red ● LIVE in the menu bar while a log is receiving: it brings that log forward, and
/// once that log is shown, its Info (the connection and the recording).
fn live_badge(ui: &mut egui::Ui, st: &mut AppState) {
    let live: Vec<usize> = (0..st.logs.len()).filter(|&i| st.logs[i].is_live()).collect();
    if live.is_empty() {
        return;
    }
    // Red while any is receiving; one line each in the tooltip.
    let mut any_data = false;
    let mut reconnecting = 0;
    let lines: Vec<String> = live
        .iter()
        .map(|&i| {
            let l = &st.logs[i];
            let k = l.live.as_ref().expect("live");
            // (as Info's State says it)
            let lost = k.control.reconnecting.lock().map(|g| g.clone()).unwrap_or(None);
            if let Some((_, why)) = lost {
                reconnecting += 1;
                return format!("{}: link lost ({why}); connecting again…", l.name);
            }
            match k.stats.last_rx {
                None => format!("{}: waiting for data", l.name),
                Some(t) if t.elapsed().as_secs_f64() > 2.0 => {
                    format!("{}: no data for {:.0} s", l.name, t.elapsed().as_secs_f64())
                }
                Some(_) => {
                    any_data = true;
                    format!("{}: {:.0} messages/s", l.name, k.stats.rate)
                }
            }
        })
        .collect();
    let red = egui::Color32::from_rgb(220, 50, 47);
    let color = if any_data { red } else { ui.visuals().weak_text_color() };
    let mut text = if live.len() > 1 { format!("● LIVE ×{}", live.len()) } else { "● LIVE".into() };
    if reconnecting > 0 {
        text.push_str(" · reconnecting");
    }
    ui.separator();
    let r = ui.add(egui::Label::new(egui::RichText::new(text).color(color).strong()).sense(egui::Sense::click()));
    let how = if live.len() > 1 {
        "Click to show the next one."
    } else if st.current == live[0] {
        "Click to show its Info."
    } else {
        "Click to show it, again for its Info."
    };
    let r = r.on_hover_text(format!("{}\n{how} Right-click for Info or to disconnect.", lines.join("\n")));
    if r.clicked() {
        if live.len() == 1 && st.current == live[0] {
            // Already shown: its connection and recording.
            st.show_pane = Some("Info");
        } else {
            // The next live log after the one shown.
            st.current = live.iter().copied().find(|&i| i > st.current).unwrap_or(live[0]);
        }
    }
    r.context_menu(|ui| {
        for &i in &live {
            let l = &st.logs[i];
            if ui.button(format!("Show {}", l.name)).clicked() {
                st.current = i;
                ui.close();
            }
        }
        // A live log's Info: the one shown if it is live, else the first, shown with it.
        let target = if live.contains(&st.current) { st.current } else { live[0] };
        let label = format!("Info for {}", st.logs[target].name);
        if ui.button(label).on_hover_text("Its connection and recording").clicked() {
            st.current = target;
            st.show_pane = Some("Info");
            ui.close();
        }
        ui.separator();
        disconnect_items(ui, st);
    });
    // Ages and rates change without new data: redraw now and then.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
}

#[cfg(test)]
mod gui_tests;

#[cfg(test)]
mod tests {
    use super::load_progress_text as text;

    /// A port chosen before stays while it is there; one gone gives way to a USB device
    /// found (plugged in again under another number), unless it was typed in by hand.
    #[test]
    fn a_port_gone_gives_way_to_a_usb_device() {
        use super::choose_port;
        use crate::live::SerialPort;
        let port = |n: &str, usb: bool| SerialPort { name: n.into(), device: usb.then(|| "CubeOrange".into()) };
        let ports = [port("/dev/ttyS0", false), port("/dev/ttyACM1", true)];
        assert_eq!(choose_port(&ports, "/dev/ttyS0", false), ("/dev/ttyS0".into(), false), "still there");
        assert_eq!(choose_port(&ports, "/dev/ttyACM0", false), ("/dev/ttyACM1".into(), false), "plugged in again");
        assert_eq!(choose_port(&ports, "", false), ("/dev/ttyACM1".into(), false), "none chosen yet");
        assert_eq!(choose_port(&ports, "/dev/ttyUSB7", true), ("/dev/ttyUSB7".into(), true), "typed in");
        let plain = [port("/dev/ttyS0", false), port("/dev/ttyS1", false)];
        assert_eq!(choose_port(&plain, "/dev/ttyACM0", false), ("/dev/ttyACM0".into(), true), "nothing better");
        assert_eq!(choose_port(&plain[..1], "/dev/ttyACM0", false), ("/dev/ttyS0".into(), false), "the only port");
    }

    #[test]
    fn load_progress_says_speed_and_time_left() {
        // Nothing in the first half second, for an unknown size, or once read.
        assert_eq!(text(10, 100, 0.2), None);
        assert_eq!(text(10, 0, 3.0), None);
        assert_eq!(text(100, 100, 3.0), None);
        assert_eq!(text(0, 100, 1.0).as_deref(), Some("reading…"));
        // 90 MB/s with 450 MB to go (an SD card), and a slow 5 MB/s with 400 MB to go.
        assert_eq!(text(90_000_000, 540_000_000, 1.0).as_deref(), Some("90 MB/s, 5 s left"));
        assert_eq!(text(10_000_000, 410_000_000, 2.0).as_deref(), Some("5.0 MB/s, 1 min 20 s left"));
    }
}
