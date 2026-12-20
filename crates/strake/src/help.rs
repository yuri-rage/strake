//! Help window (F1): short pages instead of text crammed into a menu.

use egui::{RichText, Ui};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Page {
    #[default]
    Start,
    Controls,
    Expressions,
    Map,
    Files,
    About,
}

impl Page {
    const ALL: [Page; 6] = [Page::Start, Page::Controls, Page::Expressions, Page::Map, Page::Files, Page::About];

    fn label(self) -> &'static str {
        match self {
            Page::Start => "Getting started",
            Page::Controls => "Mouse & keys",
            Page::Expressions => "Expressions",
            Page::Map => "Map, missions & fences",
            Page::Files => "Files & exports",
            Page::About => "About",
        }
    }
}

#[derive(Default)]
pub struct HelpState {
    pub open: bool,
    pub page: Page,
    filter: String,
}

impl HelpState {
    /// Open the page whose title starts with `name` (any case).
    pub fn open_named(&mut self, name: &str) {
        let n = name.to_ascii_lowercase();
        if let Some(p) = Page::ALL.into_iter().find(|p| p.label().to_ascii_lowercase().starts_with(&n)) {
            self.show_page(p);
        }
    }

    pub fn show_page(&mut self, page: Page) {
        self.open = true;
        self.page = page;
    }
}

/// The Help menu's entries.
pub fn menu(ui: &mut Ui, h: &mut HelpState) {
    for (page, shortcut) in [
        (Page::Start, Some("F1")),
        (Page::Controls, None),
        (Page::Expressions, None),
        (Page::Map, None),
        (Page::Files, None),
    ] {
        let mut b = egui::Button::new(page.label());
        if let Some(s) = shortcut {
            b = b.shortcut_text(s);
        }
        if ui.add(b).clicked() {
            h.show_page(page);
            ui.close();
        }
    }
    ui.separator();
    if ui.button("About Strake").clicked() {
        h.show_page(Page::About);
        ui.close();
    }
}

pub fn window(ctx: &egui::Context, h: &mut HelpState) {
    if ctx.input(|i| i.key_pressed(egui::Key::F1)) {
        h.open = !h.open;
    }
    let mut open = h.open;
    egui::Window::new("Strake help")
        .open(&mut open)
        .default_size([640.0, 560.0])
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for p in Page::ALL {
                    ui.selectable_value(&mut h.page, p, p.label());
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match h.page {
                Page::Start => start(ui),
                Page::Controls => controls(ui),
                Page::Expressions => expressions(ui, &mut h.filter),
                Page::Map => map(ui),
                Page::Files => files(ui),
                Page::About => about(ui),
            });
        });
    h.open = open;
}

fn heading(ui: &mut Ui, s: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(s).strong());
}

/// Two-column table: what to do, what it does. Keys and gestures in the regular font
/// (monospace makes O and 0 look alike); expressions in monospace.
fn table(ui: &mut Ui, id: &str, rows: &[(&str, &str)]) {
    table_in(ui, id, rows, false)
}

fn code_table(ui: &mut Ui, id: &str, rows: &[(&str, &str)]) {
    table_in(ui, id, rows, true)
}

fn table_in(ui: &mut Ui, id: &str, rows: &[(&str, &str)], code: bool) {
    egui::Grid::new(id).striped(true).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        for (a, b) in rows {
            let t = RichText::new(*a);
            ui.label(if code { t.monospace() } else { t.strong() });
            ui.label(*b);
            ui.end_row();
        }
    });
}

fn start(ui: &mut Ui) {
    ui.label("Strake shows ArduPilot logs: DataFlash .bin and text .log files from the vehicle, and .tlog telemetry recorded by a ground station.");
    heading(ui, "1. Open a log");
    let open = ui.ctx().format_shortcut(&crate::app::OPEN);
    ui.label(format!("File → Open ({open}), or drop files on the window. Several logs can be open at once; the log menu at the top of a pane picks which one it shows."));
    heading(ui, "2. Plot something");
    ui.label("Click a field in the Fields pane to add it to the active plot, or drag it onto any plot. \"+ Add series\" takes an expression such as ATT.DesRoll - ATT.Roll; Presets has common graphs.");
    heading(ui, "3. Place the cursor");
    ui.label("Click a plot, the map track or an event row. Every pane follows the cursor: the map and 3D view show the vehicle there, the parameter table shows values in effect there, and the event list scrolls to it.");
    heading(ui, "4. Look around");
    ui.label("Events & messages lists text, events, errors, mode changes and parameter changes in one timeline. Info summarizes the log. View reopens closed panes and plots.");
}

fn controls(ui: &mut Ui) {
    heading(ui, "Keys");
    // As the platform writes them: Ctrl+O, or ⌘O on a Mac.
    let key = |s| ui.ctx().format_shortcut(s);
    let (open, new_plot, fit_all) = (key(&crate::app::OPEN), key(&crate::app::NEW_PLOT), key(&crate::app::FIT_ALL));
    table(
        ui,
        "help-keys",
        &[
            (&open, "Open logs"),
            (&new_plot, "New plot"),
            (&fit_all, "Fit all plots (undo zoom and pan)"),
            ("F1", "This help"),
        ],
    );
    heading(ui, "Plots");
    table(
        ui,
        "help-plot",
        &[
            ("click", "Place the cursor"),
            ("wheel", "Zoom time around the pointer"),
            ("shift + wheel", "Zoom values"),
            ("drag", "Pan"),
            ("horizontal scroll", "Pan in time (trackpad)"),
            ("right-drag", "Zoom to a box"),
            ("double-click / Fit", "Show all of the plot's data"),
            ("click a P badge", "Cursor to that parameter change (hover lists the changes)"),
            ("click a series name", "Edit its expression"),
            ("right-click a series", "Transforms, combine, color, axis, remove"),
            ("drag a field in", "Add it to this plot"),
        ],
    );
    heading(ui, "Map");
    table(
        ui,
        "help-map",
        &[
            ("wheel", "Zoom"),
            ("drag", "Pan"),
            ("click the track", "Cursor to that moment"),
            ("Fit", "Frame the flight track"),
        ],
    );
    heading(ui, "3D view");
    table(ui, "help-3d", &[("drag", "Orbit"), ("shift + drag, right-drag", "Pan"), ("wheel", "Zoom")]);
    heading(ui, "Spectrum");
    ui.label("View → Panes → Spectrum shows the frequency content of the active plot's series (● in its tab) over the plots' time range: zoom or right-drag a box to choose the range, and tick Hold range to keep it. Longer segments give finer frequency steps; shorter ones average more and look smoother. Hover reads out frequency and amplitude; RPM reads frequencies as revolutions per minute (Hz × 60), to compare peaks with motor speed. For the harmonic notch, Presets → Notch tuning plots each IMU's gyro before and after filtering and brings this pane forward: peaks before filtering are the vibration the notch should sit on, and after filtering they should be gone. Batch samples come in bursts, and each burst is analyzed on its own. PNG… saves the spectrum as an image. Fit (or a double-click) shows the whole spectrum; switching dB or log frequency fits the new axes, and a new time range refits the amplitudes but keeps a frequency zoom.");
}

fn expressions(ui: &mut Ui, filter: &mut String) {
    ui.label("Series use MAVExplorer's expression syntax: message fields, arithmetic and functions.");
    code_table(
        ui,
        "help-expr",
        &[
            ("ATT.Roll", "A field"),
            ("GPS[1].Spd", "An instance of a multi-instance message"),
            ("ATT.DesRoll - ATT.Roll", "Arithmetic: + - * / % ** and comparisons"),
            ("sqrt(VIBE.VibeX**2 + VIBE.VibeY**2)", "Functions (below)"),
            ("BAT.Curr:2", "Draw against the right axis"),
        ],
    );
    ui.label(RichText::new("Fields from different messages are matched up by time. Several expressions separated by spaces add several series, as in MAVExplorer graphs.").weak());
    heading(ui, "Functions");
    ui.add(egui::TextEdit::singleline(filter).hint_text("Search functions").desired_width(200.0));
    let f = filter.to_ascii_lowercase();
    egui::Grid::new("help-functions").striped(true).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        for func in expr::FUNCTIONS
            .iter()
            .filter(|x| f.is_empty() || x.name.contains(&f) || x.help.to_ascii_lowercase().contains(&f))
        {
            ui.label(RichText::new(func.signature).monospace());
            ui.label(func.help);
            ui.end_row();
        }
    });
}

fn map(ui: &mut Ui) {
    heading(ui, "Missions, fences and rally points");
    ui.label("A log can hold several versions of each: uploaded before flight, replaced in flight, or with single items changed. Strake keeps them all.");
    ui.label("• By default the map shows the version in effect at the cursor, and rings the waypoint being flown.");
    ui.label("• The dropdowns above the map pin a version instead. One that isn't in effect at the cursor is drawn faded, with an amber label saying so.");
    ui.label("• Each new version is an event in the timeline.");
    heading(ui, "What the shapes mean");
    table(
        ui,
        "help-shapes",
        &[
            ("bold track", "The vehicle over the time range shown in the plots (colored by mode, or as chosen)"),
            ("faint track", "The rest of the flight"),
            ("thin blue / pink lines", "GPS1 / GPS2's own positions over the plots' range (toggle: GPS traces)"),
            ("numbered circle", "Mission waypoint (navigation command)"),
            ("numbered square", "Command with a position the vehicle doesn't fly to (ROI, set home, …)"),
            ("red outline", "Fence inclusion area"),
            ("shaded orange", "Fence exclusion area"),
            ("red cross", "Fence return point"),
            ("dashed red circle", "Circle fence from parameters while the fence is off (solid when on)"),
            ("R1, R2 diamonds", "Rally points"),
        ],
    );
    heading(ui, "Parameter changes");
    ui.label("Changes a person made are in teal; the firmware's own bookkeeping (flight statistics, ground pressure and airspeed offset set at boot, mission/fence/rally counts, learned values) in gray. They show as plot badges, timeline rows, and ↻ buttons in the Parameters pane.");
}

fn files(ui: &mut Ui) {
    heading(ui, "File → Export");
    table(
        ui,
        "help-export",
        &[
            ("KML / KMZ", "Flight path per mode, missions, fences, rally points, events"),
            ("Missions, fences & rally points", ".waypoints files, any versions"),
            ("Text log (.log)", "Exact text copy of a .bin; converts back bit-identically"),
            ("Binary log from text", "A .bin from a text log"),
            ("Anonymized .bin", "Positions moved to a random place; see the README for what it can't hide"),
            ("Parameters", "Export .param from the Parameters pane"),
        ],
    );
    heading(ui, "Plot → Export");
    table(
        ui,
        "help-plot-export",
        &[
            ("CSV", "The visible series, in view or the whole log; one row per sample time, empty where a series has no sample"),
            ("PNG image", "The plot and its legend, as shown"),
        ],
    );
    heading(ui, "Command line");
    ui.label(
        RichText::new("strake-convert to-text | to-bin | anonymize | kml | plans  IN  OUT\nstrake-dump LOG [MESSAGE]")
            .monospace(),
    );
    heading(ui, "Your files");
    if let Some(d) = crate::presets::config_dir() {
        let p = d.join("presets");
        ui.label("Custom graph presets (MAVExplorer mavgraphs.xml format) go in:");
        ui.horizontal(|ui| {
            ui.label(RichText::new(p.display().to_string()).monospace());
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(p.display().to_string());
            }
        });
    }
    ui.label("MAVLink definitions for .tlog files, names for discrete log values, and app updates can be configured in File → Preferences.");
}

fn about(ui: &mut Ui) {
    ui.label(RichText::new(format!("Strake {}", env!("STRAKE_BUILD_VERSION"))).heading());
    ui.label("ArduPilot log viewer.");
    ui.hyperlink("https://github.com/yuri-rage/strake");
    heading(ui, "License");
    ui.label("The app is GPL-3.0-or-later. Its log-reading libraries (logcore, dataflash, tlog, expr) are MIT OR Apache-2.0.");
    heading(ui, "Uses");
    ui.label("• MAVLink message definitions (LGPL-3), bundled and updatable.");
    ui.label("• ArduPilot's log and parameter metadata (GPL-3), from autotest.ardupilot.org.");
    ui.label("• egui, egui_plot, egui_dock and walkers; map tiles from OpenStreetMap, Esri and OpenTopoMap (credited on the map).");
    ui.label("• Catppuccin colors (MIT).");
}
