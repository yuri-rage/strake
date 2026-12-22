//! The command palette (Ctrl+K): every action in the menus, found by typing part of its
//! name. It runs the same code as the menus, so decluttering a pane or a menu never makes an
//! action unreachable.

use super::actions::ExportKind;
use super::*;

pub(crate) const PALETTE: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
/// The same, as in VS Code.
pub(crate) const PALETTE_ALT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers { shift: true, ..egui::Modifiers::COMMAND }, egui::Key::P);
const F1: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::F1);
/// Rows shown at once; more scroll.
const LIST_H: f32 = 360.0;
const WIDTH: f32 = 560.0;

/// An action, as a value: what a menu item or a palette entry does.
#[derive(Clone)]
pub(super) enum Cmd {
    Open,
    Connect,
    /// One live connection, or all of them.
    Disconnect(Option<crate::state::LogId>),
    OpenRecent(std::path::PathBuf),
    CloseLog,
    ReopenLog,
    CloseAllLogs,
    ReloadTlogs,
    Export(ExportKind),
    Preferences,
    Exit,
    Theme(crate::theme::ThemeChoice),
    Clock(crate::clock::ClockMode),
    FitAll,
    Workspace(Workspace),
    ResetLayout,
    SavedWorkspace(usize),
    SaveWorkspace,
    DeleteSavedWorkspace(usize),
    /// An index into `PANES`.
    TogglePane(usize),
    NewPlot,
    TogglePlot(u64),
    ForgetClosedPlots,
    AddSeries,
    ClearPlot,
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
}

/// One line of the palette.
pub(super) struct Entry {
    /// Where the action lives in the menus (File, Window, …), shown before its name.
    pub group: &'static str,
    pub label: String,
    pub shortcut: Option<egui::KeyboardShortcut>,
    pub enabled: bool,
    pub cmd: Cmd,
}

impl Entry {
    fn new(group: &'static str, label: impl Into<String>, cmd: Cmd) -> Self {
        Entry { group, label: label.into(), shortcut: None, enabled: true, cmd }
    }

    fn keys(mut self, k: egui::KeyboardShortcut) -> Self {
        self.shortcut = Some(k);
        self
    }

    fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
}

#[derive(Default)]
pub(super) struct Palette {
    pub open: bool,
    query: String,
    /// The highlighted row, among those that match.
    sel: usize,
    /// Focus the text box (the frame it opens).
    focus: bool,
}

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
        let live: Vec<&crate::state::LoadedLog> = st.logs.iter().filter(|l| l.is_live()).collect();
        for l in &live {
            v.push(Entry::new("File", format!("Disconnect {}", l.name), Cmd::Disconnect(Some(l.id))));
        }
        if live.len() > 1 {
            v.push(Entry::new("File", "Disconnect all", Cmd::Disconnect(None)));
        }
        v.push(Entry::new("File", "Close log", Cmd::CloseLog).keys(CLOSE_LOG).enabled(n_logs > 0));
        let reopen = match &self.closed_log {
            Some(c) => format!("Reopen closed log ({})", c.name),
            None => "Reopen closed log".into(),
        };
        v.push(Entry::new("File", reopen, Cmd::ReopenLog).keys(REOPEN_LOG).enabled(self.closed_log.is_some()));
        v.push(Entry::new("File", "Close all logs", Cmd::CloseAllLogs).enabled(n_logs > 1));
        v.push(Entry::new("File", "Reload tlogs", Cmd::ReloadTlogs));
        for k in ExportKind::ALL {
            v.push(Entry::new("Export", k.palette_label(), Cmd::Export(k)).enabled(self.export_ok(k)));
        }
        v.push(Entry::new("File", "Preferences…", Cmd::Preferences).keys(PREFS));
        v.push(Entry::new("File", "Exit", Cmd::Exit).keys(QUIT));
        // View
        for t in crate::theme::ThemeChoice::ALL {
            v.push(Entry::new("View", format!("Theme: {}", t.label()), Cmd::Theme(t)));
        }
        for m in crate::clock::ClockMode::ALL {
            v.push(Entry::new("View", format!("Time: {}", m.label()), Cmd::Clock(m)));
        }
        v.push(Entry::new("View", "Fit all plots", Cmd::FitAll).keys(FIT_ALL));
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
        for (i, (name, make)) in PANES.iter().enumerate() {
            let d = std::mem::discriminant(&make());
            let open = self.tabs().any(|t| std::mem::discriminant(t) == d);
            let label = if open { format!("Close pane: {name}") } else { format!("Show pane: {name}") };
            v.push(Entry::new("Panes", label, Cmd::TogglePane(i)));
        }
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
        // The active plot's toolbar.
        let active = self.st.shared.active_plot.and_then(|id| {
            self.tabs().find_map(|t| match t {
                Tab::Plot(p) if p.id == id => Some(!p.series.is_empty()),
                _ => None,
            })
        });
        if let Some(has_series) = active {
            v.push(Entry::new("Active plot", "Add series", Cmd::AddSeries));
            v.push(Entry::new("Active plot", "Clear", Cmd::ClearPlot).enabled(has_series));
            v.push(Entry::new("Active plot", "Screenshot", Cmd::Screenshot).enabled(has_series));
            v.push(Entry::new("Active plot", "Save as a preset…", Cmd::SavePreset).enabled(has_series));
            let presets = self.applicable_presets();
            for (group, items) in presets.iter().flat_map(|a| a.groups.iter()) {
                for it in items {
                    let cmd = Cmd::Preset { name: it.name.clone(), spec: it.spec.clone(), spectrum: it.show_spectrum };
                    v.push(Entry::new("Preset", format!("{group} › {}", it.name), cmd));
                }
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
        v.push(Entry::new("Help", "Show hints again", Cmd::ShowHints).enabled(any));
        v.push(Entry::new("Help", format!("Notices this session ({})…", self.st.notice_log.len()), Cmd::Notices));
        v.push(Entry::new("Help", "Check for updates…", Cmd::CheckUpdates));
        // Last, and by name and folder: full paths would fill the list and match almost
        // any letters typed.
        for p in &self.st.settings.recent {
            let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
            let dir = p.parent().and_then(|d| d.file_name()).map(|d| format!("  ({})", d.to_string_lossy()));
            v.push(Entry::new("Open recent", format!("{name}{}", dir.unwrap_or_default()), Cmd::OpenRecent(p.clone())));
        }
        v
    }

    /// The presets that apply to the current log, worked out once per log.
    fn applicable_presets(&mut self) -> Option<std::sync::Arc<crate::presets::Applicable>> {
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
            Cmd::Disconnect(id) => {
                for l in self.st.logs.iter().filter(|l| id.is_none_or(|id| l.id == id)) {
                    if let Some(k) = &l.live {
                        k.stop();
                    }
                }
            }
            Cmd::OpenRecent(p) => self.st.open(p),
            Cmd::CloseLog => self.close_current_log(),
            Cmd::ReopenLog => self.reopen_closed_log(),
            Cmd::CloseAllLogs => self.close_all_logs(),
            Cmd::ReloadTlogs => self.st.reload_tlogs(),
            Cmd::Export(k) => self.export(k),
            Cmd::Preferences => self.prefs.open = true,
            Cmd::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Theme(t) => {
                self.st.settings.theme = t;
                crate::theme::apply(ctx, t);
            }
            Cmd::Clock(m) => self.st.settings.clock = m,
            Cmd::FitAll => self.st.fit_all_plots(),
            Cmd::Workspace(ws) => self.apply_workspace(ws),
            Cmd::ResetLayout => self.reset_layout(),
            Cmd::SavedWorkspace(i) => {
                if i < self.saved_workspaces.len() {
                    self.apply_saved_workspace(i);
                }
            }
            Cmd::SaveWorkspace => self.save_workspace = Some((String::new(), false)),
            Cmd::DeleteSavedWorkspace(i) => {
                if i < self.saved_workspaces.len() {
                    let ws = self.saved_workspaces.remove(i);
                    self.store_workspaces(format!("Deleted workspace \"{}\"", ws.name));
                }
            }
            Cmd::TogglePane(i) => self.toggle_pane(PANES[i].1),
            Cmd::NewPlot => self.new_plot().start_new_series(),
            Cmd::TogglePlot(id) => {
                if self.closed_plots.iter().any(|p| p.id == id) {
                    self.reopen_plot(id);
                } else {
                    self.close_plot(id);
                }
            }
            Cmd::ForgetClosedPlots => self.closed_plots.clear(),
            Cmd::AddSeries | Cmd::ClearPlot | Cmd::Screenshot | Cmd::SavePreset | Cmd::Preset { .. } => {
                let Some(id) = self.st.shared.active_plot else { return };
                // Taken out for the call, which needs the app state too.
                let Some(slot) = self.plot_mut(id) else { return };
                let mut tab = std::mem::replace(slot, PlotTab::new(id, ""));
                match cmd {
                    Cmd::AddSeries => tab.start_new_series(),
                    Cmd::ClearPlot => tab.clear(),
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
        }
    }

    /// Ctrl+K opens (or closes) the palette; draw it while open.
    pub(super) fn palette(&mut self, ctx: &egui::Context) {
        // Ctrl+K, or Ctrl+Shift+P from VS Code habit.
        if ctx.input_mut(|i| i.consume_shortcut(&PALETTE_ALT) || i.consume_shortcut(&PALETTE)) {
            if self.palette.open {
                self.palette.open = false;
            } else {
                self.palette.show();
            }
        }
        if !self.palette.open {
            return;
        }
        let entries = self.commands();
        let q = crate::util::Fuzzy::new(&self.palette.query);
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
        let n = shown.len();
        let (up, down, enter, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        let p = &mut self.palette;
        if down && n > 0 {
            p.sel = (p.sel + 1) % n;
        }
        if up && n > 0 {
            p.sel = (p.sel + n - 1) % n;
        }
        p.sel = p.sel.min(n.saturating_sub(1));
        let mut chosen = enter.then(|| shown.get(p.sel).map(|&(_, i)| i)).flatten();
        let mut scroll_to_sel = up || down;
        let area = egui::Area::new(egui::Id::unique("command-palette"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(WIDTH);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut p.query)
                            .hint_text("Type an action: open, export kml, workspace, theme…")
                            .desired_width(f32::INFINITY),
                    );
                    if std::mem::take(&mut p.focus) {
                        r.request_focus();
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
                    ui.label(RichText::new("↑↓ choose · Enter run · Esc close").small().weak());
                });
            });
        let clicked_away = ctx.input(|i| i.pointer.any_pressed())
            && !area.response.rect.contains(ctx.pointer_interact_pos().unwrap_or_default());
        if esc || clicked_away {
            self.palette.open = false;
        }
        if let Some(i) = chosen {
            let e = &entries[i];
            if e.enabled {
                self.palette.open = false;
                let cmd = e.cmd.clone();
                self.run(ctx, cmd);
            }
        }
    }
}

/// One palette line: where it lives (weak), its name, and its shortcut at the right.
fn palette_row(ui: &mut egui::Ui, e: &Entry, selected: bool) -> egui::Response {
    let h = ui.spacing().interact_size.y;
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::click());
    let v = ui.visuals();
    if selected {
        ui.painter().rect_filled(rect, 3.0, v.selection.bg_fill);
    }
    let text = if e.enabled { v.text_color() } else { v.weak_text_color() };
    let weak = v.weak_text_color();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let y = rect.center().y;
    let mut x = rect.left() + 6.0;
    let g = ui.painter().text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, e.group, font.clone(), weak);
    x = g.right() + 8.0;
    ui.painter().text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, &e.label, font.clone(), text);
    if let Some(k) = &e.shortcut {
        ui.painter().text(
            egui::pos2(rect.right() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            ui.ctx().format_shortcut(k),
            font,
            weak,
        );
    }
    if e.enabled {
        r
    } else {
        r.on_hover_text("Not available now")
    }
}
