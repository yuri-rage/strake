//! Help window (F1): short pages instead of text crammed into a menu.

use egui::{RichText, Ui};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Page {
    #[default]
    Start,
    Controls,
    Expressions,
    Map,
    Tuning,
    LogFinder,
    Files,
    About,
}

impl Page {
    pub const ALL: [Page; 8] = [
        Page::Start,
        Page::Controls,
        Page::Expressions,
        Page::Map,
        Page::Tuning,
        Page::LogFinder,
        Page::Files,
        Page::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Start => "Getting started",
            Page::Controls => "Mouse & keys",
            Page::Expressions => "Expressions",
            Page::Map => "Map, missions & fences",
            Page::Tuning => "Tuning tools",
            Page::LogFinder => "Log finder",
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
        let n = name.trim().to_ascii_lowercase();
        if n.is_empty() {
            return;
        }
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
        (Page::Tuning, None),
        (Page::LogFinder, None),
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
    // Escape is for a dialog over it (Preferences, plan export), or for leaving a text box
    // (the function search) first.
    let modal = ctx.memory(|m| m.top_modal_layer().is_some());
    if h.open
        && !modal
        && !ctx.egui_wants_keyboard_input()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        h.open = false;
    }
    let mut open = h.open;
    // Not modal: it can stay open beside what it explains. It opens centered, at a size
    // that suits reading, within the window.
    let screen = ctx.content_rect();
    // Never negative, in a tiny (or minimized) window.
    let size =
        egui::vec2(680.0f32.min(screen.width() - 48.0).max(200.0), 560.0f32.min(screen.height() - 96.0).max(160.0));
    egui::Window::new("Strake help")
        .open(&mut open)
        .default_rect(egui::Rect::from_center_size(screen.center(), size))
        .max_width((screen.width() - 24.0).max(200.0))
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
                Page::Tuning => tuning(ui),
                Page::LogFinder => log_finder(ui),
                Page::Files => files(ui),
                Page::About => about(ui),
            });
        });
    h.open = open;
}

/// The full manual, on GitHub.
const MANUAL: &str = "https://github.com/yuri-rage/strake/blob/master/docs/README.md";

fn heading(ui: &mut Ui, s: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(s).strong());
}

/// Two-column table: what to do, what it does. Keys and gestures in the regular font
/// (monospace makes O and 0 look alike); expressions in monospace.
fn table(ui: &mut Ui, id: &str, rows: &[(&str, &str)]) {
    table_in(ui, id, rows, false)
}

/// Terms with longer explanations: each term, then its text indented and wrapped.
fn defs(ui: &mut Ui, id: &str, rows: &[(&str, &str)]) {
    ui.push_id(id, |ui| {
        for (term, text) in rows {
            ui.label(RichText::new(*term).strong());
            ui.indent(term, |ui| ui.label(*text));
            ui.add_space(2.0);
        }
    });
}

/// Short points, one per line, for what would otherwise be a long paragraph.
fn bullets(ui: &mut Ui, items: &[&str]) {
    for item in items {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label("•");
            ui.label(*item);
        });
    }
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
    ui.label("Strake shows ArduPilot logs: DataFlash .bin and text .log files from the vehicle, and .tlog telemetry recorded by a ground station. CSV tables of numbers (from a thrust stand or a script, for example) open as logs too, with one message named CSV: Info shows how the file was read (time column, delimiter, title lines, commas in numbers) and lets you change it, and Plot time offset lines it up with a flight.");
    ui.horizontal_wrapped(|ui| {
        ui.label("This help is a quick reference. The full manual, with pictures, is online:");
        ui.hyperlink_to("Strake manual", MANUAL);
    });
    heading(ui, "1. Open a log");
    let open = ui.ctx().format_shortcut(&crate::app::OPEN);
    ui.label(format!("File → Open ({open}), or drop files on the window. Several logs can be open at once, in the order opened, the last one shown: the log menu in the menu bar picks the one the panes show, and plots can mix series from all of them."));
    ui.label("A .bin log, a text .log or a .tlog opens quickly whatever its size: its fields are read the first time something shows them, in the background (\"reading…\" meanwhile), with progress at the right of the menu bar. A log on an SD card or other removable drive is copied into memory when there's room, so removing the card while it's open is safe. Files & exports → Large logs has the details.");
    heading(ui, "2. Plot something");
    ui.label("Click a field in the Fields pane to add it to the active plot (click again to take it off), or drag it onto any plot. The active plot, marked ● in its tab, is the one you last clicked in, or another plot in view when that one is hidden behind a tab. Point at a message or field to read what it holds in the strip under the list; fields the active plot shows are marked with a dot in their series' color. Servo outputs (RCOU.C1 …) are labeled with what their SERVOn_FUNCTION drives, such as C1 (Motor1), and the filter finds them by it. \"+ Add series\" takes an expression such as ATT.DesRoll - ATT.Roll; Presets has common graphs, and MAVExplorer's own under Presets → MAVExplorer (those the log has the data for).");
    heading(ui, "3. Place the cursor");
    ui.label("Click a plot, the map track or an event row. Every pane follows the cursor: the map and 3D view show the vehicle there, the parameter table shows values in effect there, and the event list scrolls to it.");
    heading(ui, "Live telemetry");
    ui.label("File → Connect… plots MAVLink telemetry as it arrives, from SITL or a vehicle on the bench. Use UDP to listen on 0.0.0.0:14550 (where sim_vehicle.py's MAVProxy sends by default; for another port, use MAVProxy's --out or output add), TCP to connect to 127.0.0.1:5760 (SITL's first serial port), or USB/Serial for a USB cable or telemetry radio (pick its port from the list, which names the USB device on each; a port no longer there gives way to the USB device found). A cut TCP or serial link is connected again automatically, in the same log (the ● LIVE badge reads reconnecting meanwhile). Strake sends nothing to the vehicle unless you request message rates (Info → Request rates…) or download logs (File → Download logs…). Those are SET_MESSAGE_INTERVAL commands and MAVLink FTP requests only, never a heartbeat, so the vehicle never treats Strake as a ground station for failsafe purposes.");
    ui.label("File → Download logs… (also in Info) lists the DataFlash logs on the vehicle's SD card, newest first, over MAVLink FTP. Tick some (the header's box ticks all or none; Shift+click ticks a run) and download them, or Download newest. They are saved as .bin files named for their time, in the downloads folder inside the data folder (Choose… for another), and open when done unless you untick that. Delete ticked… deletes logs from the vehicle one by one, after you confirm (never the newest, which may still be being written). Strake downloads and deletes only while the vehicle is disarmed. Stop keeps what has arrived: downloading the same log again goes on from there, even after reconnecting; Stop and discard removes what came of the downloads it stops. Closing the dialog doesn't stop them: the status bar shows the one under way (click it for the dialog), and a notice tells when each ends. Lost packets are asked for again, so the file is exact, and progress never goes back. Strake times bursts and single reads on the link and uses the quicker; hover over a download's progress bar (or its file name once done) for both speeds and how much came each way. Over a telemetry radio this is still slow (under 5 kB/s at 57600 baud, and other telemetry slows meanwhile); take the SD card out for big logs. This needs ArduPilot 4.3 or later; releases up to 4.6 list no times, so their logs are named by number. A board that logs to a flash chip has no log folder, and its logs can't be downloaded this way.");
    ui.label("The plots follow the newest data of the live log shown (not while a recorded log is), scrolling smoothly a fraction of a second behind it. Dragging, scrolling sideways, a box zoom or a typed time (cursor, goto, measure) stops following; the mouse wheel, Fit and double-click keep following at the new width. ▶ (Space) turns following back on. Click ● LIVE to show the live log, again for its Info. File → Disconnect (or right-click ● LIVE, or Disconnect in Info) ends the connection and keeps the log open. Info shows the connection status and the recording: everything received is saved as a .tlog in the recordings folder inside the data folder. In Info, Clear starts the plots afresh and Keep sets a rolling window (the last few minutes), so long sessions stay quick; parameters, messages and missions received earlier stay, and the recording keeps everything. PID review and MAGFit need DataFlash logs, so they are grayed out while the log shown is live; Spectrum works on plotted series.");
    heading(ui, "4. Look around");
    ui.label("Events & messages lists text, events, errors, mode changes and parameter changes in one timeline. Info summarizes the log. Window switches workspaces (arrangements of panes for a job), saves your own (Save workspace…, with or without the plots' series and the XY plot's expressions) and reopens closed panes and plots.");
    ui.label("Notes mark a moment or a stretch with text: press N in a plot for one at the cursor (or across the A/B ruler), and type in the Notes pane (Delete removes one; Undo there puts it back). They stay with the flight, also in a renamed file, a slice or an anonymized copy, and File → Export → Copy with notes (.bin) writes them into a copy of the log to share (Include notes: into a slice). A note shows on the plots as a label along the bottom (the selected one also shows where it is), and on the map as a pin. Fields named in a note's text (ATT.Roll) and expressions in backticks become links that plot them. Keep the active plot, under a note, saves that plot and the time it shows as the note's view; click the view's name to show it again in the active plot. Pause at notes, in the playback speed menu, stops playback at each one. Notes that came in a log file are shown in violet, read-only; Copy to my notes makes them yours. Yours are kept in notes.json in the data folder; the log is never changed.");
    ui.label("A tab's × closes it; it shows on the tab in front and on the one under the pointer. Drag a tab onto another pane to dock it there. Right-click a tab to pop the pane out into its own window (close that window to dock it again), or to move it to an outer edge of the main window.");
    ui.label("Ctrl+K (or Ctrl+Shift+P) opens the command palette: type part of an action's name (open, export kml, workspace, theme, a preset…) and press Enter. It lists everything in the menus, so nothing is out of reach. It completes as you type: a field or expression (ATT.Roll - ATT.DesRoll) offers to plot it, and lists the fields and functions that complete the last name (roll finds ATT.Roll, AHR2.Roll…); Tab takes a completion. A gray line can't run now: hover over it for why.");
    ui.label("Small gray how-to lines (\"Click a series to edit it\" and the like) each disappear once you have used their gesture; Help → Show hints again brings them back.");
}

fn controls(ui: &mut Ui) {
    heading(ui, "Keys");
    // As the platform writes them: Ctrl+O, or ⌘O on a Mac.
    let key = |s| ui.ctx().format_shortcut(s);
    let (open, new_plot, fit_all, prefs) =
        (key(&crate::app::OPEN), key(&crate::app::NEW_PLOT), key(&crate::app::FIT_ALL), key(&crate::app::PREFS));
    let (close, reopen, quit) = (key(&crate::app::CLOSE_LOG), key(&crate::app::REOPEN_LOG), key(&crate::app::QUIT));
    let ws = format!("{} … {}", key(&crate::app::WORKSPACE_KEYS[0]), key(&crate::app::WORKSPACE_KEYS[6]));
    let palette = format!("{} or {}", key(&crate::app::PALETTE), key(&crate::app::PALETTE_ALT));
    const SHIFT_LEFT: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    const SHIFT_RIGHT: egui::KeyboardShortcut =
        egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::ArrowRight);
    const ALT_LEFT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::ALT, egui::Key::ArrowLeft);
    const ALT_RIGHT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::ALT, egui::Key::ArrowRight);
    let shift_arrows = format!("{} / {}", key(&SHIFT_LEFT), key(&SHIFT_RIGHT));
    let alt_arrows = format!("{} / {}", key(&ALT_LEFT), key(&ALT_RIGHT));
    table(
        ui,
        "help-keys",
        &[
            (&palette, "Command palette: any action by name"),
            (&open, "Open logs"),
            (&close, "Close the log the panes show"),
            (&reopen, "Reopen the last closed log, with its series"),
            (&new_plot, "New plot"),
            (&fit_all, "Fit all plots (undo zoom and pan)"),
            (&prefs, "Preferences"),
            (&ws, "Workspaces, in Window menu order"),
            (&quit, "Exit"),
            ("F1", "This help"),
            ("Space", "Play / pause (live: follow / stop following)"),
            ("← / →", "Cursor to the previous / next sample of the active plot"),
            (&shift_arrows, "Cursor back / forward a second"),
            (&alt_arrows, "Cursor back / forward ten seconds"),
            ("Home / End", "Cursor to the start / end (also ⏮ / ⏭)"),
            ("N", "A note at the cursor, or across the A/B ruler (Notes pane)"),
            ("Esc", "Clear the A/B ruler; close this help or Preferences"),
        ],
    );
    heading(ui, "Exact times");
    ui.label("In the command palette, cursor TIME (or goto TIME) puts the cursor at a time, and measure T0 T1 sets the A/B ruler and zooms to it: cursor 754.2, cursor +1.5s, measure 120 +500ms, or measure +500ms from the cursor. Times are read as the plots' clock shows them: seconds or 12:34.5 on Boot or Log start, a time of day (14:32:10.25) on UTC or Local. Units s, ms, us, min and h; + or - counts from the cursor (or from A); boot:, start:, utc: or local: in front reads a time on that clock. The first line shows where they will go.");
    heading(ui, "MAVExplorer commands");
    ui.label("The command palette also takes MAVExplorer's commands, with their arguments (graph ATT.Roll ATT.DesRoll, param RLL*, dump GPS). Its first line says what Enter will do; fields, messages, presets and parameter names complete after the command. A wildcard (* or ?) in the Events & messages filter matches whole rows, as MAVExplorer does.");
    let cmds: Vec<(String, &str)> = crate::app::MAVEXPLORER_COMMANDS
        .iter()
        .map(|(name, args, what)| (if args.is_empty() { name.to_string() } else { format!("{name} {args}") }, *what))
        .collect();
    let rows: Vec<(&str, &str)> = cmds.iter().map(|(c, w)| (c.as_str(), *w)).collect();
    table(ui, "help-mavexplorer", &rows);
    heading(ui, "Plots");
    table(
        ui,
        "help-plot",
        &[
            ("click", "Place the cursor"),
            ("shift + click", "A/B ruler: A, then B (again to start over); Esc clears"),
            ("space", "Play / pause (top right: speed); while the log shown is live, follow / stop following"),
            ("wheel", "Zoom time around the pointer"),
            ("shift + wheel", "Zoom values"),
            ("drag", "Pan"),
            ("horizontal scroll", "Pan in time (trackpad)"),
            ("right-drag", "Zoom to a box (dragged past an edge, to that edge); Auto Y goes off"),
            ("Fit", "Every plot fits all its plotted data, in time and value (the whole log when nothing is plotted)"),
            ("double-click", "Fit the time to this plot's data only"),
            ("click a P badge", "Cursor to that parameter change (hover lists the changes)"),
            ("click a note's label", "Cursor to the note, shown in Notes (hover reads it)"),
            ("click a series name", "Edit its expression"),
            ("right-click a series", "Transforms, combine, color, axis, remove"),
            ("drag a field in", "Add it to this plot"),
        ],
    );
    ui.label(
        "The legend gives each series' minimum, maximum and mean over the time in view, and its value at \
         the cursor. Hover over the mean to see the standard deviation. A row's numbers all have the same \
         decimals, enough for five significant figures of its largest, and each column lines up on the \
         decimal point.",
    );
    ui.label(
        "A new series takes the least-used of eight colors, chosen to stay apart on either theme and for \
         color-blind readers; with all eight in use, a series repeats one, drawn dashed. Flight modes shade the plot faintly, with a strip of the \
         mode's color and its name along the top (AUTO green, RTL red, LAND orange, GUIDED purple, \
         LOITER and holds teal, manual modes gray). Click a mode's strip or name along the top to zoom every \
         plot to that stretch; the map, Spectrum and HUD follow the plots' time. In an expression, \
         mode(\"AUTO\") is 1 while in AUTO: where(BAT.Curr, mode(\"AUTO\")).",
    );
    heading(ui, "Mode filter");
    ui.label(
        "Mode filter, beside the Modes switch, limits everything that summarizes the data to the flight \
         modes you tick, in every open log: the mean current in AUTO, the vibration in LOITER, two logs \
         compared mode for mode. It lists each mode's time, share and count, then the active log's mode \
         changes to zoom to.",
    );
    bullets(
        ui,
        &[
            "Ticking a mode zooms the plots to the first to the last kept stretch; clearing the filter goes back to the view before it.",
            "The plots leave the other time out as shaded gaps; the legend's min, max and mean, Auto Y and Fit use only the kept time.",
            "Spectrum analyzes each kept stretch on its own. PID review and MAGFit (with their plot range option), XY and Rows (with Plots' range), the map's bold track and Plot data (CSV) over the time in view follow it too.",
            "Playback skips hidden time. A click can still land there: the legend's values are dimmed.",
            "The A/B ruler's values at A and B, the change and its rate are as logged; only its min, max and mean leave hidden time out.",
            "Everything is computed on the whole log first (filters, delta(), the filter sim), then the filter picks the results. Log slices and KML aren't filtered.",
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
            ("click a mode in the legend", "Zoom the plots to it (again for its next stretch)"),
            ("Fit", "Frame the flight track"),
        ],
    );
    heading(ui, "3D view");
    table(ui, "help-3d", &[("drag", "Orbit"), ("shift + drag, right-drag", "Pan"), ("wheel", "Zoom")]);
    ui.label("Layers holds the terrain (on or off, elevation, imagery, wireframe, Plot terrain) and the track (vertical scale, curtain, start on ground). Reset view puts the camera back; Chase follows the vehicle at the cursor.");
    ui.label("The vehicle is a model of its type, at its real size but never smaller than a few dozen pixels across. A multirotor's arms follow FRAME_CLASS and FRAME_TYPE. Props turn with their motor's output at the cursor (RCOU, teal at low output through amber to red at full; blades at zero; gray when not logged), a plane's exhaust glows with the throttle, nav lights show red on the left and green on the right, and a shadow lies on the ground under it.");
    ui.label("The HUD pane's Terrain menu shows the ground behind the symbols, Symbology sets their color and brightness, and the line under them reads out the time and the battery.");
    heading(ui, "Video");
    ui.label("The Video pane plays a camera's recording (FPV, gimbal, a phone on the ground) alongside the log, following the cursor and playback. Open one with File → Open video… or drop it on the window; each flight remembers its own, so a slice or a copy of the log shows it too. Its start is guessed from the file's creation time. To line it up exactly, press Sync…, step the video to a moment you can find in the log (takeoff, a quick roll), click that moment on a plot, and press Sync: this frame is at the cursor. Or drag or type the log time it starts at, watching the frame it puts at the cursor, and press Enter. Videos are read with FFmpeg's ffmpeg and ffprobe programs, which must be installed.");
    ui.label("A video's sound plays with playback, from the cursor, at 2× or slower (its pitch kept), while the Video pane is shown; playback keeps time by it (each start holds the cursor until the sound begins; a sound device that failed is tried again at the next ▶). The pane's Sound menu mutes it and sets the volume.");
    ui.label("The pane's Overlay menu draws the log over the video: the HUD, over the whole picture and always beneath, and widgets placed above it: flight data (speed, altitude, mode and more), the time, the battery, any field or expression as a value or a scrolling graph, the active plot's values, the track as a map, the log's messages, and text with values written in ({BARO.Alt:1}). Start from sets up a ready-made layout (HUD, OSD, HUD and telemetry, Data). Drag a field from Fields onto the video to show its value, or onto a graph to add it. The HUD moves smoothly between the log's samples.");
    ui.label("Edit layout opens a panel beside the video: Add, Undo and Redo, the layers (front at the top; drag to reorder, tick to show or hide), and the selected widget's order (To front, To back…), what it shows, its look and its place. On the video, drag a widget to move it and its handles to resize it; it snaps to the edges, the center, the safe areas and other widgets (Alt to place freely). Right-click for order, Duplicate, Hide and Delete. Arrows nudge, Delete removes, Ctrl+D duplicates, Ctrl+] and Ctrl+[ move forward and backward (with Shift: to the front and back), Esc ends editing. Save layout… and Load layout… keep layouts as files.");
    ui.label("Export… saves the video with the overlay drawn in, as an MP4 with its sound: the whole video or the plots' time range, as recorded, 1080p or 720p. Frames are drawn on all cores; the status bar shows the progress while the pane is hidden, and the export carries on if the video is closed. With the overlay off it is the video alone, cut to the range.");
    heading(ui, "Spectrum");
    table(
        ui,
        "help-spectrum-keys",
        &[
            ("zoom or right-drag in a plot", "Choose the time range analyzed (Hold range keeps it)"),
            ("hover", "Read out frequency and amplitude"),
            ("drag a notch's lowest line", "Move a fixed or throttle-tracked notch onto a peak (sets FREQ)"),
            ("Fit, double-click", "Show the whole spectrum"),
            ("PNG…", "Save the spectrum as an image"),
        ],
    );
    ui.label("Its views, the filter simulator and what to log are on the Tuning tools page.");
}

/// A "?" button for a pane's help page, named by the start of its title; a click asks for
/// it in `request` (`AppState::help_request`).
pub fn button(ui: &mut Ui, page: &'static str, request: &mut Option<&'static str>) {
    if ui.small_button("?").on_hover_text(format!("Help: {page}")).clicked() {
        *request = Some(page);
    }
}

fn tuning(ui: &mut Ui) {
    ui.label("Window → Panes has three tools for tuning from a log: Spectrum (with the gyro filter simulator), PID review and MAGFit. They do the WebTools' jobs on firmware.ardupilot.org, from the same formulas as the firmware. They show and measure; what to change stays your call.");
    heading(ui, "In what order");
    defs(
        ui,
        "help-tuning-order",
        &[
            ("1. Filters", "Set the harmonic notch and gyro low-pass first. They decide how much motor noise reaches the rate controllers, and their delay limits how high the gains can go."),
            ("2. Rate gains", "Then the rate controllers (by hand or with AutoTune), checked in PID review. Filter changes afterwards change what the gains do, so recheck them."),
            ("3. Compass", "MAGFit stands apart: run it on any flight that turns through many headings and attitudes."),
        ],
    );

    heading(ui, "Spectrum and the filter simulator");
    ui.label("What to log: gyro data at full rate, before and after the filters. Turn on only one of these (they record the same data, and a second only makes the log larger), and turn it off once the filters are tuned:");
    defs(
        ui,
        "help-what-to-log",
        &[
            ("1. Raw IMU logging (4.5 and later)", "INS_RAW_LOG_OPT = 9 for the primary gyro, or 10 for all: before and after the filters, continuous, without LOG_BITMASK bit 19."),
            ("2. Batch sampling (before 4.5)", "INS_LOG_BAT_MASK picks the IMUs; INS_LOG_BAT_OPT = 4 logs before and after the filters. Leave the sensor-rate bit (bit 0, value 1) off."),
            ("3. LOG_BITMASK bit 19 (last resort)", "Unfiltered only, and very large logs."),
        ],
    );
    ui.label("Then Presets → Notch tuning plots each IMU's gyro and brings Spectrum forward.");
    defs(
        ui,
        "help-filters",
        &[
            ("Filter sim", "Runs the vehicle's gyro filters, from its INS_* parameters, over the logged pre-filter gyro: the spectrum after filtering, without flying again. Dynamic notches follow what they followed on the vehicle (throttle, ESC or RPM telemetry, FFT), per motor where set, and move no faster than the firmware lets them. It needs gyro data logged before the filters; with only post-filter data it names the pre-filter samples the log has, or the option that logs them (INS_LOG_BAT_OPT bit 2, INS_RAW_LOG_OPT bit 3)."),
            ("Controls", "In groups: View (FFT, Spectrogram, Bode), Data (active plot or Auto gyro, Hold range), Analysis (segment length, aliasing, Filter sim) and Axes (dB, log frequency, RPM, Fit). The time range is the plots'; zoom them or right-drag a box to choose it, and tick Hold range to keep it."),
            ("Segment length", "Longer segments give finer frequency steps; shorter ones average more and look smoother. Batch samples come in bursts, and each burst is analyzed on its own."),
            ("Amplitude, dB", "Amplitude (the default) compares peak heights directly. dB (20·log10) shows small peaks beside large ones and reads filtering as a drop: 20 dB down is ten times smaller."),
            ("Frequency axis", "A linear axis spaces a motor's harmonics evenly; log frequency gives the low end more room. RPM reads frequencies as revolutions per minute (Hz × 60), to compare peaks with motor speed; filter parameters stay in Hz. Switching dB or log frequency fits the new axes, and a new time range refits the amplitudes but keeps a frequency zoom."),
            ("Gyro filters panel", "Edit the low-pass and both notches and watch the result. Every control names the parameter it sets. \"edited\" marks changes from the log; Reset to log undoes them; Load .param… tries a file's settings; Export .param… saves them to load on the vehicle."),
            ("FFT", "Amplitude against frequency over the plots' time range. Peaks before filtering are the noise to remove; the simulated line shows what is left. Dashed vertical lines mark where the notches sat, with faint dotted lines at the edges of each one's width (BW). Drag the lowest line of a fixed or throttle-tracked notch to move it onto a peak: it sets FREQ, and every harmonic follows. Notches that follow ESC, RPM or FFT data set their own center; FREQ only sets their minimum, so use the panel for those."),
            ("Spectrogram", "Frequency against time. White and blue lines are where the simulated notches tracked; dotted pink and green lines (Vehicle's notches) are where the vehicle logged its notch targets. Where the two part, the simulation is not following the vehicle: check the notch MODE, REF and source. Filter attenuation shows how deep the filters cut, over time."),
            ("Bode", "The filters' gain and phase. Edited filters are drawn beside the log's own (As logged), with the dynamic notches where they were at the plot cursor."),
            ("Phase lag", "The delay the filters add at 10 and 20 Hz. Every degree here is stability margin the rate controllers lose, which is why more filtering is not free."),
            ("Aliasing", "The FFT view can fold the spectrum at half the main loop rate (SCHED_LOOP_RATE, marked by a dotted line), as the controllers see it: noise above that line that survives the filters reappears below it, where no filter can reach it. Aliased only shows just that part. Read it on the after-filter series."),
            ("% usable", "How much of the time range the analysis covers. Gaps and stretches too short for a whole segment are lost; a shorter segment loses less."),
            ("Compare with", "In Auto gyro, with another log open: its gyro is drawn too, in muted colors, over the same stretch of the timeline (line the logs up with each log's time offset in Info). The simulator runs on the current log only."),
        ],
    );

    heading(ui, "PID review");
    ui.label("What to log: on Copter, LOG_BITMASK bit 0 (fast attitude) for RATE at loop rate, and bit 12 (PID) for the PID terms; on Plane, bit 20 (full-rate attitude), as bit 0 logs only 25 Hz. Then fly with plenty of stick input on each axis: sharp moves in both directions, in a stabilized mode.");
    defs(
        ui,
        "help-pid",
        &[
            ("Step", "The estimated response of each axis to a sudden rate command, worked out from all the flying in a segment as the WebTool does it (no special maneuver needed, but only stretches whose rate target goes above 20 deg/s count). A new segment starts wherever the gains changed in flight, so tunes can be compared in one log."),
            ("Compare with", "With another log open, such as the flight before a retune: its segments join the list, named after it, over its whole flight with the same Armed only and mode filters."),
            ("Rise, Overshoot, Settle", "How fast the response reaches its final level, how far past it, and when it stays within 5% of it. Measured over the first 400 ms against the level it settles at, as the WebTool does."),
            ("Bandwidth", "The frequency where the response falls 3 dB below the command; blank when it is already that low at the lowest frequency measured."),
            ("Confidence", "How much of the measured rate the commands explain (coherence, 1–10 Hz). Under 0.6, or a response that levels off far from 1, the estimate is unreliable and drawn dashed: fly with more stick input before reading it."),
            ("Input", "Seconds of stick input analyzed: more gives a steadier estimate."),
            ("Frequency", "How much of a command the axis follows at each frequency, and the coherence that says where to trust it."),
            ("PID terms", "Each term's contribution over time and its frequency content: a D term dominated by high-frequency noise shows up here."),
        ],
    );

    heading(ui, "MAGFit");
    ui.label("What to log: MAG with attitude (LOG_BITMASK bit 13 on Copter and Sub, 10 on Plane, 11 on Rover). Fly through as many headings and attitudes as you can; the coverage bar shows how many of 80 directions the flight pointed the field in (the WebTools suggest above 30%). Its controls come in labeled groups: Compass, Data (Armed only, Plot range only) and Model (motor compensation) above the table, and Apply (Export .param…, COMPASS_USE) below it.");
    defs(
        ui,
        "help-magfit",
        &[
            ("Earth field", "Each sample is compared with the field expected there (the WMM2025 model at the log's location), turned into the vehicle's frame by its attitude."),
            ("Fits", "Offsets only, offsets + scale, offsets + iron matrix. More terms fit better but need more coverage; a fit with values outside the firmware's limits is shown but cannot be selected or exported. As logged is the calibration flown."),
            ("Motor compensation", "Fits the field the motors add, against battery current or (Copter and Sub, the only vehicles that apply it) throttle, as COMPASS_MOT."),
            ("COMPASS_ORIENT", "For an external compass, every orientation is tried. When one fits clearly better than the logged one (2× lower error than the next), it is suggested; Use it refits with it. An orientation you choose applies to that log only."),
            ("Export", "Saves the selected fit's COMPASS_* parameters as a .param file. Beside it, COMPASS_USE can be kept as the vehicle has it, or set to use or not use this compass."),
        ],
    );
}

fn log_finder(ui: &mut Ui) {
    ui.label("Window → Panes → Log finder lists every log in a folder or on an SD card, to find a flight without opening each file. It reads only what the summary needs, so a card of logs is listed quickly. The folder is remembered, and read again in the background at startup, after the logs being opened.");
    defs(
        ui,
        "help-finder",
        &[
            ("Health", "Errors and warnings from the same checks as the Info pane (EKF, vibration, power, battery, GPS, compass, RC, motors and more). Hover for the list. These are hints on where to look, not verdicts."),
            ("Date, Vehicle, Modes", "From GPS time, the firmware banner, and the flight modes used."),
            ("Alt / Dist", "Highest altitude above home (or the barometer's zero), and distance flown."),
            ("Filter and sort", "Type to filter by file name, vehicle, firmware, mode or health. Armed only hides logs where the vehicle never armed; Health issues shows only logs with warnings or errors."),
            ("Open", "Click a file name to open the log."),
        ],
    );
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
            (
                "XKF4.SS & 4 != 0",
                "Bits: & | << >> and ~ (NOT: X & ~4 clears bit 2; ^ is a power, as in MAVExplorer); also bit(x, n)",
            ),
            ("sqrt(VIBE.VibeX**2 + VIBE.VibeY**2)", "Functions (below)"),
            ("BAT.Curr:2", "Draw against the right axis"),
            (
                "GPS.Alt{GPS.Status >= 3}",
                "Only where a condition holds, as in MAVExplorer (also where(x, cond)); and / or work too",
            ),
            ("abs(RollErr)", "A custom series, by name"),
        ],
    );
    ui.label(RichText::new("Fields from different messages are matched up by time. Several expressions separated by spaces add several series, as in MAVExplorer graphs.").weak());
    heading(ui, "Custom series");
    ui.label("A custom series is a named expression (such as RollErr for ATT.DesRoll - ATT.Roll) that works like a field, with any log that has its fields.");
    bullets(
        ui,
        &[
            "Create one with + beside the Fields filter, or right-click a series → Save as custom series… (plots showing that expression then show the name). It can have a unit, for legends and axes.",
            "It appears under Custom in Fields: click it or drag it onto a plot, right-click to edit or delete it. Its name works in any plot expression and in other custom series.",
            "Kept between sessions in custom_series.ron in the config folder; saved workspaces include the ones their plots use, and File → Custom series imports and exports them all.",
            "Rows filters and strake-convert read bare names as fields, not custom series.",
        ],
    );
    heading(ui, "Functions");
    ui.add(egui::TextEdit::singleline(filter).hint_text("Search functions").desired_width(200.0));
    let f = filter.to_ascii_lowercase();
    egui::Grid::new("help-functions").striped(true).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
        for func in expr::FUNCTIONS
            .iter()
            .copied()
            .chain(expr::message_functions())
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
    ui.label("• Plans (above the map, when there is more than one version) pins a version instead, and Export… saves them. One that isn't in effect at the cursor is drawn faded, with an amber label saying so.");
    ui.label("• Each new version is an event in the timeline.");
    ui.label("• The legend above the map says whether the fence from parameters is on or off; hover it for its radius, altitude limits and polygons.");
    heading(ui, "Map controls");
    ui.label("Color picks what colors the track (Expression… for any field or expression). Layers picks the base map and turns GPS traces and photos on or off. Fit frames the track; Follow keeps the vehicle in view as the cursor moves. Plans, shown when a log holds several versions of a mission, fence or rally points, picks the one to draw.");
    heading(ui, "What the shapes mean");
    table(
        ui,
        "help-shapes",
        &[
            ("vehicle", "At the cursor: its 3D model seen from above, with a caret ahead of one whose shape reads the same both ways"),
            ("bold track", "The vehicle over the time range shown in the plots (colored by mode, or as chosen)"),
            ("faint track", "The rest of the flight"),
            ("thin blue / pink lines", "GPS1 / GPS2's own positions over the plots' range (Layers → GPS traces)"),
            ("numbered circle", "Mission waypoint (navigation command)"),
            ("numbered square", "Command with a position the vehicle doesn't fly to (ROI, set home, …)"),
            ("red outline", "Fence inclusion area"),
            ("shaded orange", "Fence exclusion area"),
            ("red cross", "Fence return point"),
            ("dashed red circle", "Circle fence from parameters while the fence is off (solid when on)"),
            ("R1, R2 diamonds", "Rally points"),
        ],
    );
    heading(ui, "Parameter descriptions");
    ui.label("Download descriptions (Parameters pane) fetches ArduPilot's descriptions for the log's firmware release, or the latest when that release has none published (remembered, and asked again at the next download). Point at a name for its description; point at a bitmask's value for its bits, each set (■) or not (□), with what it means.");
    heading(ui, "Parameter changes");
    ui.label("Changes a person made are in teal; the firmware's own bookkeeping (flight statistics, ground pressure and airspeed offset set at boot, mission/fence/rally counts, learned values) in gray. They show as plot badges, timeline rows, and ↻ buttons in the Parameters pane (their times on the plots' clock).");
}

fn files(ui: &mut Ui) {
    heading(ui, "File → Export");
    table(
        ui,
        "help-export",
        &[
            ("KML / KMZ", "Flight path per mode, missions, fences, rally points, events"),
            ("Missions, fences & rally points", ".waypoints files, any versions"),
            ("Text log (.log)", "Exact text copy of a .bin; converts back to the same .bin, bit for bit"),
            ("Binary log from text", "A .bin from a text log"),
            ("Copy with notes (.bin)", "The whole log unchanged, with its notes written into it (your log is not changed)"),
            ("Anonymized .bin", "Positions moved to a random place; the manual's Anonymize section lists what it can't hide"),
            ("Plots' time range (.bin / .tlog)", "Smaller log covering only the plots' visible time range, with formats, parameters, plans and initial state; .bin can be anonymized too. With Include notes, the notes in the range go with it (a .notes.json file beside a .tlog)"),
            ("Plot data (CSV)", "The active plot's visible series (custom series included), in view or the whole log; one row per sample time, empty where a series has no sample"),
            ("Parameters", "Export .param from the Parameters pane"),
        ],
    );
    heading(ui, "Screenshot (top right of the plot)");
    ui.label("Copies the plot and its legend, as shown, to the clipboard, and saves it as a PNG (cancel the file dialog to only copy it).");
    heading(ui, "Command line");
    ui.label(
        RichText::new(
            "strake-convert [--dialect DIR] to-text | to-bin | anonymize | slice | kml | plans  IN  OUT [T0 T1 | --where EXPR]\n\
             strake-convert replay IN.tlog udp:HOST:PORT [--speed X]   (try File → Connect… without a vehicle)\n\
             strake-dump [--dialect DIR] LOG [MESSAGE [FIELD...]]",
        )
        .monospace(),
    );
    heading(ui, "Your files");
    if let Some(d) = crate::presets::config_dir() {
        let p = d.join("presets");
        ui.label(
            "Custom graph presets (MAVExplorer mavgraphs.xml format) go in the folder below: Presets → Import \
             graph file… copies one there (so does dropping an .xml file on the window), and Presets → Open \
             presets folder shows it.",
        );
        ui.horizontal(|ui| {
            ui.label(RichText::new(p.display().to_string()).monospace());
            if ui.small_button("Copy").clicked() {
                ui.ctx().copy_text(p.display().to_string());
            }
        });
    }
    heading(ui, "Preferences and notices");
    bullets(
        ui,
        &[
            "File → Preferences sets the theme (dark, light or the system's) and its colors (Catppuccin, GitHub, Gruvbox, Nord, Dracula or One Dark, each with its own plot palette), and the vehicle's color (by picker or hex code).",
            "Display units are for the HUD, Info and labels. Log fields stay as logged; convert them with feet(), knots(), kmh(), mph() or fahrenheit().",
            "Preferences also hold the MAVLink definitions for .tlog files, the names for discrete log values, the cache's limit (Storage: map and terrain tiles, parameter descriptions; the tiles used longest ago are deleted first), and the update check.",
            "Help → Notices this session lists the notices shown so far. Until you open it, the menu bar counts the new ones after the log's name; click the count to open the list.",
        ],
    );
    heading(ui, "Large logs");
    bullets(
        ui,
        &[
            "A .bin log's, a text .log's or a .tlog's fields are read the first time something shows them, in the background: a plot's legend row, the XY plot and the map's color legend say \"reading…\" meanwhile.",
            "On the computer's own drive, a log of 500 MB or more (any of the three) is mapped from the file rather than copied into memory.",
            "Opening a text .log or a .tlog keeps about 12 bytes per record or MAVLink message.",
            "CSV files are read whole when opened and keep every value in memory (about one to two times the file's size); from 16 MB up the file is mapped while it is read, rather than copied as well.",
            "On a removable drive (an SD card, a USB stick, a USB or Thunderbolt disk, or a disk image on one) or a network share, it is copied, so removing the card while it is open is safe. One that would take more than half the memory available is mapped too, and Strake says so: copy a log that large to the computer to open it safely.",
            "If a mapped log's file goes away while open (drive removed, file overwritten or cut short), Strake says so: values not yet read show as zeros until the log is opened again.",
        ],
    );
}

fn about(ui: &mut Ui) {
    ui.label(RichText::new(format!("Strake {}", env!("STRAKE_BUILD_VERSION"))).heading());
    ui.label("ArduPilot log viewer.");
    ui.hyperlink("https://github.com/yuri-rage/strake");
    ui.hyperlink_to("Manual", MANUAL);
    heading(ui, "License");
    ui.label("The app is GPL-3.0-or-later. Its log-reading libraries (logcore, dataflash, tlog, csvlog, expr) are MIT OR Apache-2.0.");
    heading(ui, "Uses");
    ui.label("• MAVLink message definitions (LGPL-3), bundled and updatable.");
    ui.label("• MAVExplorer's graphs (GPL-3), from MAVProxy, under Presets → MAVExplorer.");
    ui.label("• ArduPilot's log and parameter metadata (GPL-3), from autotest.ardupilot.org, and its motor layouts (motor_layouts.json, GPL-3).");
    ui.label("• egui, egui_plot, egui_dock and walkers; map tiles from OpenStreetMap, Esri and OpenTopoMap (credited on the map).");
    ui.label("• serialport (MPL-2.0) for serial links.");
    ui.label("• Terrain elevation from AWS Terrain Tiles (Terrarium) and ArduPilot's SRTM server.");
    ui.label("• NOAA World Magnetic Model 2025 (WMM2025, public domain).");
    ui.label("• Theme colors from Catppuccin (MIT), GitHub Primer (MIT), Gruvbox (MIT), Nord (MIT), Dracula and Alucard (MIT), and Atom's One Dark and One Light (MIT).");
}
