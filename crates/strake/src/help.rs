//! Help window (F1): short pages instead of text crammed into a menu.

use egui::{RichText, Ui};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Page {
    #[default]
    Start,
    Controls,
    Plots,
    Expressions,
    Map,
    Video,
    Panes,
    Live,
    Tuning,
    LogFinder,
    Files,
    About,
}

impl Page {
    pub const ALL: [Page; 12] = [
        Page::Start,
        Page::Controls,
        Page::Plots,
        Page::Expressions,
        Page::Map,
        Page::Video,
        Page::Panes,
        Page::Live,
        Page::Tuning,
        Page::LogFinder,
        Page::Files,
        Page::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Start => "Getting started",
            Page::Controls => "Keys & exact times",
            Page::Plots => "Plots",
            Page::Expressions => "Expressions",
            Page::Map => "Map, 3D view & HUD",
            Page::Video => "Video",
            Page::Panes => "Notes, parameters & rows",
            Page::Live => "Live telemetry",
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
        (Page::Plots, None),
        (Page::Expressions, None),
        (Page::Map, None),
        (Page::Video, None),
        (Page::Panes, None),
        (Page::Live, None),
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
                Page::Plots => plots(ui),
                Page::Expressions => expressions(ui, &mut h.filter),
                Page::Map => map(ui),
                Page::Video => video(ui),
                Page::Panes => panes(ui),
                Page::Live => live(ui),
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
    ui.label("Strake shows ArduPilot logs: DataFlash .bin and text .log files from the vehicle, and .tlog telemetry recorded by a ground station. It also opens CSV tables of numbers, such as data from a thrust stand or a script.");
    ui.horizontal_wrapped(|ui| {
        ui.label("This help is a quick reference. The full manual, with pictures, is online:");
        ui.hyperlink_to("Strake manual", MANUAL);
    });
    heading(ui, "1. Open a log");
    let open = ui.ctx().format_shortcut(&crate::app::OPEN);
    bullets(
        ui,
        &[
            &format!("Use File → Open ({open}), or drop files on the window. With no log open, the plot pane also lists recent logs, and opens the Log finder or a connection to a vehicle."),
            "You can open several logs. The log menu in the menu bar picks the one the panes show. A plot can show series from any open log.",
            "A log opens quickly at any size. Strake reads each field the first time something shows it, and shows \"reading…\" meanwhile. Files & exports → Large logs has the details.",
            "A log on an SD card or other removable drive is copied into memory when there is room, so you can safely remove the card.",
            "For a CSV file, Info shows how Strake read it (time column, delimiter, title lines, commas in numbers). You can change each of these. Plot time offset lines the file up with a flight.",
        ],
    );
    heading(ui, "2. Plot something");
    bullets(
        ui,
        &[
            "An empty plot has buttons for common graphs the log has the data for, such as Altitude or Battery. Its event and parameter markers appear once it has a series.",
            "Click a field in the Fields pane to add it to the active plot. Click it again to remove it. You can also drag a field onto any plot.",
            "The active plot has ● in its tab. It is the plot you last clicked in.",
            "Point at a message or field to read what it holds, in the strip under the list. Descriptions, under the filter, shows it beside each message's name too. Log format, at the end, holds the records about the log itself (FMT, FMTU, UNIT, MULT, FILE). A dot in a series' color marks the fields the active plot shows.",
            "Collapse all, under the Fields filter, closes every message. Only plotted opens the messages the active plot uses and closes the rest.",
            "Servo outputs show what they drive, such as C1 (Motor1), from SERVOn_FUNCTION. The filter finds them by that name too.",
            "+ Add series takes an expression, such as ATT.DesRoll - ATT.Roll. Presets has common graphs, including MAVExplorer's own.",
        ],
    );
    heading(ui, "3. Place the cursor");
    ui.label("Click a plot, the map track or an event row. Every pane follows the cursor: the map and 3D view show the vehicle there, Parameters shows the values in effect there, and the event list scrolls to it.");
    ui.label("Space or ▶ plays the log from the cursor, at the speed beside it; Shift+Space or ◀ plays it backward. Space pauses either way. Backward, a video's sound stays off.");
    heading(ui, "4. Look around");
    let palette = ui.ctx().format_shortcut(&crate::app::PALETTE);
    bullets(
        ui,
        &[
            "Events & messages lists text messages, events, errors, mode changes and parameter changes in one timeline.",
            "Info summarizes the log: vehicle, flight, health checks, faults (watchdog resets, internal errors, main loop stalls), hardware (with DroneCAN devices: name, firmware, unique ID, heartbeat and what each is used for; each CAN bus's frame rates and errors; and a thrust curve from MOT_THST_EXPO, MOT_SPIN_MIN/MAX, battery scaling and MOT_THST_HOVER; Show thrust curve in the command palette opens it), system performance (loop timing, CPU load, free memory and each thread's stack use), and the files ArduPilot logged (serial ports, threads, memory, the board's hwdef, Lua scripts), which you can read or save. Click a thread to plot its free stack. Check firmware releases looks the firmware commits up among ArduPilot's releases on GitHub (only the commits are sent, and only when you click it). A file that ends partway through its last record is common and does no harm; other bytes that couldn't be read are a warning. ArduPilot logs 16 characters of a file name: one ending in … may have lost its end.",
            "Notes mark a moment or a stretch of the flight with text. Press N in a plot to add one. The Notes, parameters & rows page has more.",
            "The Window menu switches workspaces (sets of panes arranged for a job), saves your own, and reopens closed panes and plots. Window → Panes groups the panes as Views, Log data and Analysis.",
            "The Tools menu opens a tuning or analysis tool (Spectrum / Filter Tool, PID review, Analytic Tune, SysID, MAGFit, Airspeed Fit) in the Tuning / Analysis workspace.",
            &format!("The command palette ({palette}) runs any action by name. Type part of the name, such as export kml or theme, and press Enter. A gray line can't run now: point at it to see why."),
        ],
    );
    heading(ui, "Tabs and windows");
    bullets(
        ui,
        &[
            "Click a tab's × to close it. The × shows on the active tab and on the tab under the pointer.",
            "+ at the right of a group's tabs adds a new plot to that group, in front of its other tabs.",
            "Drag a tab onto another pane to dock it there.",
            "Right-click a tab to open the pane in its own window, or to move it to an edge of the main window. Close that window to dock the pane again.",
            "Small gray how-to lines, such as \"Click a series to edit it\", go away once you use them. Help → Show hints again brings them back.",
        ],
    );
}

fn controls(ui: &mut Ui) {
    heading(ui, "Keys");
    // As the platform writes them: Ctrl+O, or ⌘O on a Mac.
    let key = |s| ui.ctx().format_shortcut(s);
    let (open, new_plot, fit_all, prefs) =
        (key(&crate::app::OPEN), key(&crate::app::NEW_PLOT), key(&crate::app::FIT_ALL), key(&crate::app::PREFS));
    let (close, reopen, quit) = (key(&crate::app::CLOSE_LOG), key(&crate::app::REOPEN_LOG), key(&crate::app::QUIT));
    let ws = format!(
        "{} … {}",
        key(&crate::app::WORKSPACE_KEYS[0]),
        key(&crate::app::WORKSPACE_KEYS[crate::app::WORKSPACE_KEYS.len() - 1])
    );
    let palette =
        format!("{}, {} or {}", key(&crate::app::PALETTE), key(&crate::app::PALETTE_ALT), crate::app::PALETTE_CHAR);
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
            (&palette, "Command palette: any action by name (/ when not typing in a text box)"),
            (&open, "Open logs"),
            (&close, "Close the log the panes show"),
            (&reopen, "Reopen the last closed log, or all that Close all logs closed, with their series"),
            (&new_plot, "New plot"),
            (&fit_all, "Fit all plots (undo zoom and pan)"),
            (&prefs, "Preferences"),
            (&ws, "Workspaces, in Window menu order"),
            (&quit, "Exit"),
            ("F1", "This help"),
            ("Space", "Play or pause (live: follow or stop following)"),
            ("shift + Space", "Play backward (also ◀, left of ▶), or pause"),
            ("← / →", "Cursor to the previous or next sample of the active plot"),
            (&shift_arrows, "Cursor back or forward 1 second"),
            (&alt_arrows, "Cursor back or forward 10 seconds"),
            ("Home / End", "Cursor to the start or end (also ⏮ and ⏭)"),
            ("N", "Add a note at the cursor, or across the A/B ruler"),
            ("M", "A/B ruler at the cursor: A, then B, then A again"),
            (
                "shift + M",
                "The same at the peak or trough nearest the pointer (off the plots, the cursor), on the series nearest it; the zoom sets what counts as a peak. Press again for the next one",
            ),
            ("Esc", "Clear the A/B ruler; close this help or Preferences"),
        ],
    );
    ui.label(RichText::new("Bare keys (Space, N, M, arrows) do nothing while a text box, menu, dialog or the command palette has the keyboard.").weak());
    heading(ui, "Exact times");
    ui.label("Type these in the command palette. Its first line shows where the cursor, ruler or view will go before you press Enter.");
    code_table(
        ui,
        "help-times",
        &[
            ("cursor 754.2", "Cursor at 754.2 s (goto does the same)"),
            ("cursor +1.5s", "Cursor 1.5 s after where it is"),
            ("goto 205 265", "Plots zoomed to exactly 205 to 265 s (goto 205 +60s does the same)"),
            ("measure 120 +500ms", "A/B ruler from 120 s to half a second later, plots zoomed to it"),
            ("measure +500ms", "Ruler from the cursor to half a second later"),
            ("cursor 14:32:10.25", "On the UTC or Local clock: that time of day"),
            ("cursor boot: 12:00", "12 minutes after boot, whatever the plots' clock"),
        ],
    );
    bullets(
        ui,
        &[
            "Strake reads a time on the clock the plots show: seconds or 12:34.5 on Boot or Log start, a time of day on UTC or Local.",
            "Units: s, ms, us, min and h. A + or - in front counts from the cursor, or from A for measure's second time.",
            "boot:, start:, utc: or local: in front reads the time on that clock instead.",
        ],
    );
    heading(ui, "MAVExplorer commands");
    ui.label("The command palette also takes MAVExplorer's commands with their arguments, such as graph ATT.Roll ATT.DesRoll, param RLL* or dump GPS. Its first line says what Enter will do. Strake's own add takes what graph does (add ATT.DesRoll), but adds it to the active plot. Both group fields onto axes by unit and scale, unless the text puts one on the right axis (BAT.Curr:2). A wildcard (* or ?) in the Events & messages filter matches whole rows, as in MAVExplorer.");
    let cmds: Vec<(String, &str)> = crate::app::MAVEXPLORER_COMMANDS
        .iter()
        .map(|(name, args, what)| (if args.is_empty() { name.to_string() } else { format!("{name} {args}") }, *what))
        .collect();
    let rows: Vec<(&str, &str)> = cmds.iter().map(|(c, w)| (c.as_str(), *w)).collect();
    table(ui, "help-mavexplorer", &rows);
}

fn plots(ui: &mut Ui) {
    ui.label("All plots share one time axis and one cursor. Zooming or panning one plot moves them all.");
    heading(ui, "Mouse");
    table(
        ui,
        "help-plot",
        &[
            ("click", "Place the cursor"),
            (
                "shift + click",
                "A/B ruler: set A, then B (a third click starts over); M does the same at the cursor, Shift+M at the nearest peak or trough; Esc clears it",
            ),
            ("wheel", "Zoom time around the pointer"),
            ("shift + wheel", "Zoom values (turns Auto Y off)"),
            ("drag", "Pan"),
            ("horizontal scroll", "Pan in time (trackpad)"),
            ("right-drag", "Zoom to a box (turns Auto Y off). Drag past an edge to zoom to that edge."),
            ("double-click", "Fit the time to this plot's data only"),
            ("Fit", "Fit every plot to all its data, in time and value (the whole log when nothing is plotted)"),
            ("click a P badge", "Cursor to that parameter change (point at it to list the changes)"),
            ("click a note's label", "Cursor to the note, and select it in Notes (point at it to read it)"),
            ("click a series name", "Edit its expression"),
            (
                "right-click a series",
                "Transforms (derivative, low-pass, unit conversions…), combine, color, axis, remove",
            ),
            ("drag a field in", "Add it to this plot"),
        ],
    );
    heading(ui, "Mouse on a scale: that axis alone");
    table(
        ui,
        "help-plot-scales",
        &[
            ("wheel on a value axis", "Scale it around the pointer"),
            ("drag a value axis", "Shift it"),
            ("double-click a value axis", "Fit it to the data in view"),
            ("right-click a value axis", "Combine it with another axis, split it into one axis per series, or fit it"),
            ("wheel on the time scale", "Zoom time around the pointer"),
            ("drag the time scale", "Pan in time"),
            ("double-click the time scale", "Fit the time to this plot's data, leaving the values"),
        ],
    );
    heading(ui, "Above and below each plot");
    bullets(
        ui,
        &[
            "Auto Y keeps fitting the value axes to the data in view as you zoom and pan in time, except an axis you scaled or shifted: that one keeps its range until you double-click it, press Fit or turn Auto Y on again.",
            "Axes groups series by unit and scale, puts them all on one axis, or gives each its own. The badge before a series' name shows the number of its axis, which is also at the top of the axis, and its side: click it to move the series to the next axis.",
            "Clear removes all of a plot's series, and a title it was given (a preset's name, say). Undo clear puts both back.",
            "Presets has ready-made graphs, MAVExplorer's graphs, and your own. Save this plot as a preset… adds the plot's series to the menu.",
            "Presets → RC → Motors plots the motors on whichever outputs SERVOn_FUNCTION puts them; Outputs 1-4, 5-8 and 9-12 plot those outputs whatever they drive.",
            "Screenshot (top right) copies the plot and its legend to the clipboard, and offers to save a PNG.",
            "Time, below the plots, sets the clock: time since boot, time since the log's start, UTC, or local time.",
            "The switches below each plot show or hide flight modes, events, messages and parameter changes.",
        ],
    );
    heading(ui, "Legend and colors");
    bullets(
        ui,
        &[
            "The legend gives each series' minimum, maximum and mean over the time in view, and its value at the cursor. Point at the mean to see the standard deviation.",
            "Point at a bitmask's value at the cursor (XKF4.SS, EKF_STATUS_REPORT.flags) to see every flag it names: set (■) or clear (□). Presets → EKF and Telemetry (tlog) plot the EKF's status flags.",
            "A new series takes the least-used of eight colors. These colors stay distinct on both themes and for color-blind readers. With all eight in use, a color repeats, drawn dashed.",
            "Flight modes shade the plot, with a strip of the mode's color and its name along the top: AUTO green, RTL red, LAND orange, GUIDED purple, LOITER and holds teal, manual modes gray.",
            "Click a mode's strip to zoom every plot to that stretch. The map, Spectrum and HUD follow the plots' time.",
        ],
    );
    heading(ui, "Filter");
    ui.label(
        "Filter, beside Time under the plots, limits every summary of the data to the flight modes you tick, to where a condition is true, or to both, in every open log. Use it for the mean current in AUTO, the current with a good GPS fix, or to compare two logs mode for mode. It lists each mode's time, share and count, then a condition box, then the active log's mode changes to zoom to.",
    );
    bullets(
        ui,
        &[
            "Type a condition, such as GPS.Status >= 3, and press Enter. Field names and functions complete as you type, as in the legend. It works as MAVExplorer's condition: at each row of the messages it names, each field has its last value, and the result holds until the next of those rows. The palette's condition command sets it too.",
            "A log that lacks a field the condition names isn't filtered by it; the menu says which and why.",
            "Setting a mode or the condition zooms the plots to span all the kept stretches. Clearing the filter goes back to the view before it.",
            "The plots show the other time as shaded gaps. The legend's min, max and mean, Auto Y and Fit use only the kept time.",
            "Spectrum analyzes each kept stretch on its own. PID review, Analytic Tune, SysID, MAGFit, Airspeed Fit, XY and Rows (with their plot range options), the map's bold track and Plot data (CSV) follow the filter too.",
            "Playback skips hidden time. You can still click there: the legend then shows its values dimmed.",
            "The A/B ruler's values at A and B, the change and its rate are as logged. Only its min, max and mean leave hidden time out.",
            "Strake computes everything on the whole log first (filters, delta(), the filter simulator), then the filter picks the results. Log slices and KML exports aren't filtered.",
            "In an expression, mode(\"AUTO\") is 1 while in AUTO: where(BAT.Curr, mode(\"AUTO\")).",
        ],
    );
}

fn map(ui: &mut Ui) {
    heading(ui, "Map");
    table(
        ui,
        "help-map",
        &[
            ("wheel", "Zoom"),
            ("drag", "Pan"),
            ("click the track", "Cursor to that moment"),
            ("click a mode in the legend", "Zoom the plots to it (click again for its next stretch)"),
            ("click a note's pin", "Cursor to the note (point at it to read it)"),
            ("click a photo's square", "Cursor to that photo (point at it for its details)"),
        ],
    );
    bullets(
        ui,
        &[
            "Color picks what colors the track: flight mode, altitude, speed, or any field or expression (Expression…).",
            "Layers picks the base map, and shows or hides GPS traces, camera photos and note pins.",
            "Layers → Vertical profile shows the track's altitude over the ground, against the distance flown, under the map. It has the plots' cursor: point at it to see that moment everywhere, click to move the cursor there. It shows the distance flown in the plots' time range: zoom or pan either and the other follows (Link time, on its right-click menu, switches that off). Right-click it to plot the terrain and altitude against time. Drag its top edge to resize it. Logged altitudes and elevation data can differ by several meters.",
            "Fit frames the track. Follow keeps the vehicle in view as the cursor moves.",
            "The legend above the map says whether the fence from parameters is on or off. Point at it for the fence's radius, altitude limits and polygons.",
        ],
    );
    heading(ui, "What the shapes mean");
    table(
        ui,
        "help-shapes",
        &[
            (
                "vehicle",
                "At the cursor: its 3D model seen from above. Symmetric vehicles have a caret to show their heading.",
            ),
            ("bold track", "The vehicle over the plots' time range (colored by mode, or as chosen)"),
            ("faint track", "The rest of the flight"),
            ("thin blue / pink lines", "GPS1 / GPS2's own positions over the plots' range"),
            ("small square", "A camera photo (CAM, TRIG or CAMERA_FEEDBACK)"),
            ("pin", "A note, where the vehicle was at its start"),
            ("numbered circle", "Mission waypoint (navigation command)"),
            ("blue mark with a ring", "The command selected in the Mission pane"),
            ("numbered square", "Command with a position the vehicle doesn't fly to (ROI, set home, …)"),
            ("red outline", "Fence inclusion area"),
            ("shaded orange", "Fence exclusion area"),
            ("red cross", "Fence return point"),
            ("dashed red circle", "Circle fence from parameters while the fence is off (solid when on)"),
            ("R1, R2 diamonds", "Rally points"),
        ],
    );
    heading(ui, "Missions, fences and rally points");
    bullets(
        ui,
        &[
            "A log can hold several versions of each: uploaded before flight, replaced in flight, or with single items changed. Strake keeps them all.",
            "The map shows the version in effect at the cursor, and rings the waypoint being flown.",
            "Plans, above the map, picks a version to show instead. A version not in effect at the cursor is drawn faded, with an amber label. Plans → Export… saves versions as .waypoints files.",
            "Each new version is an event in Events & messages.",
        ],
    );
    heading(ui, "3D view");
    table(ui, "help-3d", &[("drag", "Orbit"), ("shift + drag, right-drag", "Pan"), ("wheel", "Zoom")]);
    bullets(
        ui,
        &[
            "Layers sets the terrain (on or off, elevation, imagery, wireframe, Plot terrain) and the track (vertical scale, curtain, start on ground), and shows the vertical profile under the view: the Map pane's, colored by flight mode, with altitudes as logged even with Start on ground on.",
            "Reset view puts the camera back. Chase follows the vehicle at the cursor.",
            "The vehicle is a model of its type, at its real size but never too small to see. A multirotor's arms follow FRAME_CLASS and FRAME_TYPE.",
            "Props turn with their motor's output at the cursor (RCOU): teal at low output, through amber, to red at full. Props stop at zero output, and are gray when RCOU isn't logged.",
            "A plane's exhaust glows with the throttle. Navigation lights are red on the left and green on the right.",
        ],
    );
    heading(ui, "HUD");
    ui.label("The HUD pane shows the vehicle's state at the cursor. Its Terrain menu shows the ground behind the symbols, and Symbology sets their color and brightness. The line under the symbols shows the time and the battery.");
    ui.label("Sticks shows the pilot's RC sticks under the HUD, in your transmitter's mode (Mode 2 at first). They come from RCIN (.bin) or RC_CHANNELS (.tlog), on the channels RCMAP_* names, scaled by each channel's RCn_MIN, RCn_TRIM, RCn_MAX and RCn_REVERSED at the cursor, as ArduPilot reads them. A high pitch input (nose up) draws the stick back. A channel without a value is drawn centered, hollow.");
}

fn video(ui: &mut Ui) {
    ui.label("The Video pane plays a camera's recording (FPV, a gimbal camera, a phone on the ground) with the log. It follows the cursor and playback. Strake reads videos with FFmpeg's ffmpeg and ffprobe programs, which must be installed.");
    heading(ui, "Open and line up");
    bullets(
        ui,
        &[
            "Open a video with File → Open video…, or drop it on the window. Each flight remembers its video, so a slice or a copy of the log shows it too.",
            "Strake guesses the video's start from the file's creation time. Camera clocks are rarely exact, so check it.",
            "To line it up: press Sync…, step the video to a moment you can find in the log (takeoff, a quick roll), click that moment on a plot, then press Sync: this frame is at the cursor.",
            "Or drag or type the log time the video starts at. The video shows the frame at the cursor as you change it. Press Enter to sync.",
        ],
    );
    heading(ui, "Sound");
    bullets(
        ui,
        &[
            "The video's sound plays with playback, from the cursor, at 2× or slower. Strake keeps its pitch. Backward, playback is silent.",
            "Playback keeps time by the sound. Each start holds the cursor until the sound begins.",
            "If the sound device fails, Strake tries it again at the next ▶. Five seconds after the sound stops, Strake lets the device go until the next ▶.",
            "The pane's Sound menu has the volume, with a speaker to its left: click the speaker to mute or unmute (at no volume it shows muted, and unmutes at full volume). Sound plays only while the Video pane is shown.",
        ],
    );
    heading(ui, "Overlay");
    bullets(
        ui,
        &[
            "The Overlay menu draws the log over the video. The HUD covers the whole picture and is always at the back.",
            "Widgets sit above the HUD: flight data (speed, altitude, mode and more), time, battery, a value, a scrolling graph, the active plot's values, the track as a map, messages, text with values in it ({BARO.Alt:1}), the RC sticks, groups of these, and scripts.",
            "A Script widget is drawn by a script of your own, in JavaScript with a canvas's calls. Start from, in its editor, has a dial, an attitude indicator, a bar and the time in a format of your own.",
            "A script that comes with a layout file doesn't run until you review and allow it. Scripts can read the log and draw in their box; they can't reach files, the network or other programs.",
            "Start from sets up a ready-made layout: HUD, OSD, HUD and telemetry, or Data.",
            "Drag a field from Fields onto the video to show its value, or onto a graph to add it to the graph.",
            "The HUD interpolates between log samples, so it moves smoothly at the video's frame rate.",
        ],
    );
    heading(ui, "Edit the layout");
    ui.label("Edit layout opens a panel beside the video, with Add, Undo, Redo, the list of layers, and the selected widget's options. On the video:");
    let key = |s| ui.ctx().format_shortcut(s);
    use crate::video::overlay_ui as o;
    let (undo, redo, dup) = (key(&o::UNDO), key(&o::REDO), key(&o::DUPLICATE));
    let redo = format!("{redo}, {}", key(&o::REDO_Y));
    let grp = format!("{} / {}", key(&o::GROUP), key(&o::UNGROUP));
    let (fwd, back) = (
        format!("{} / {}", key(&o::FORWARD), key(&o::BACKWARD)),
        format!("{} / {}", key(&o::TO_FRONT), key(&o::TO_BACK)),
    );
    table(
        ui,
        "help-overlay-keys",
        &[
            ("drag", "Move the widget (it snaps to edges, the center, safe areas and other widgets)"),
            ("drag a handle", "Resize it"),
            ("Snap to grid", "Widgets land on a grid of so many columns and rows instead"),
            ("alt + drag", "Move or resize without snapping"),
            ("shift + click", "Select several, to move or group together"),
            ("double-click a group", "Edit the widgets in it (Esc leaves it)"),
            ("right-click", "Order, Duplicate, Group, Ungroup, Hide, Delete"),
            ("arrows", "Nudge 1 pixel"),
            ("shift + arrows", "Nudge 10 pixels"),
            (&undo, "Undo"),
            (&redo, "Redo"),
            (&dup, "Duplicate"),
            (&grp, "Group / ungroup"),
            ("Delete", "Delete"),
            (&fwd, "Forward / backward one layer"),
            (&back, "To the front / back"),
            ("Esc", "Clear the selection; with nothing selected, leave the group, then stop editing"),
        ],
    );
    ui.label("Save layout… and Load layout… keep layouts as files, to reuse or share. Load layout… also opens the files ArduPilot's Video Overlay WebTool saves. Its value, graph, attitude and time widgets become Strake's; one with a script of its own is marked in place. Save for WebTools… writes a layout the web tool opens, with the widgets it has a match for.");
    heading(ui, "Export");
    bullets(
        ui,
        &[
            "Export… saves the video with the overlay drawn in, as an MP4.",
            "Choose the range (the whole video or the plots' time), the size (as recorded, 1080p or 720p), the quality (High, Medium or Smaller file), and whether to keep the sound.",
            "With the overlay off, the export is the video alone, cut to the range.",
            "The status bar shows the progress while the pane is hidden. The export goes on if you close the video.",
        ],
    );
}

fn panes(ui: &mut Ui) {
    heading(ui, "Notes");
    bullets(
        ui,
        &[
            "Press N in a plot to add a note at the cursor, or across the A/B ruler. Type it in the Notes pane.",
            "Delete removes the selected note. Undo puts it back, until you select or add another note.",
            "A note shows as a label along the bottom of the plots, and as a pin on the map. Click either to go to it.",
            "A field named in the text (ATT.Roll), or an expression in backticks, becomes a link that plots it.",
            "A time in the text, as the plots' clock writes it (05:00.250, 12:34), becomes a link that puts the cursor there. boot:, start:, utc: or local: before a time reads it on that clock.",
            "Keep the active plot, under a note, saves that plot and its time range with the note. Click the view's name to show it again.",
            "Pause at notes, in the playback speed menu, stops playback at each note.",
            "Notes stay with the flight, also in a renamed file, a slice or an anonymized copy. Strake keeps yours in notes.json in the data folder, and never changes the log.",
            "File → Export → Copy with notes (.bin) writes them into a copy of the log to share. Notes that came in a log are violet and read-only: Copy to my notes makes them yours.",
            "Export… and Import… in the pane share notes as a .notes.json file, without the log.",
        ],
    );
    heading(ui, "Mission");
    bullets(
        ui,
        &[
            "Lists every mission command stored on the vehicle: its altitude and position, when it was started, and its parameters by name. Item 0 is home.",
            "An arrow (▶) marks the command being flown at the cursor.",
            "Click a command to select it: if it has a location, the map marks it in blue, and moves to it if it is out of view (unless Follow is on). Clear selection takes the mark off.",
            "The click also moves the cursor to when the command was started; click again for the next time, if it was started more than once.",
            "In a .tlog, an empty Started doesn't mean the command was skipped: MISSION_CURRENT, where the times come from, doesn't report DO_ commands and can miss short ones.",
            "Point at a command for what it does and what each parameter means. A navigation command's parameters that are 0 (not set) are only listed there.",
            "With several versions of the mission in the log, the table shows the one in effect at the cursor. Mission version picks another.",
            "Export… saves the mission as a .waypoints file.",
        ],
    );
    heading(ui, "Parameters");
    bullets(
        ui,
        &[
            "Lists every parameter with its value at the end of the log, at the cursor, its default, and a description. The names of parameters that differ from the default are highlighted in blue.",
            "While connected to a vehicle, the list holds only the parameters it has sent, mostly those that changed. Download parameters reads them all from the vehicle, with their defaults (MAVLink FTP, which ArduPilot has in its standard builds).",
            "Non-default only and Changed in log narrow the list.",
            "Compare checks the parameters against another open log, or a .param file or QGroundControl's .params. Differences only lists what differs.",
            "Export saves the parameters as a .param file: all at the end of the log, all at the cursor, only the non-default ones, or only those you edited. Minimal configuration leaves out what belongs to this vehicle alone, to set up another airframe like it.",
            "Download descriptions (Refresh descriptions once the log's own set is shown) gets ArduPilot's descriptions for the log's firmware release. If that release has none published, Strake gets the latest and remembers that. Strake contacts the server only when you click.",
            "Point at a name for its description. Point at a bitmask's value for its bits, each set (■) or not (□), with what each means.",
        ],
    );
    heading(ui, "Edit parameters");
    bullets(
        ui,
        &[
            "Tick Edit, then click in the New value column to note a new value. The log isn't changed.",
            "The editor lists every documented value, or every bit of a bitmask with a checkbox. You can also type a number: for a bitmask, the sum of its bits. ArduPilot stores a mask as a signed number, so one with its highest bit set is saved as a negative number. The lists come from the descriptions, so download those first.",
            "Export → Edited only… saves the new values as a .param file. Strake never changes a vehicle's parameters, even while connected to it: load the file with your ground station.",
            "Edited only lists the parameters with a new value. Undo change (in the editor) takes one back, and Discard all of them. Closing the log or Strake loses them, so export them first.",
        ],
    );
    heading(ui, "Parameter changes");
    bullets(
        ui,
        &[
            "Changes made in flight show as P badges on the plots, rows in Events & messages, and ↻ buttons in Parameters (with times on the plots' clock).",
            "Changes a person made are teal. The firmware's own bookkeeping is gray: flight statistics, values set at boot, mission, fence and rally counts, and learned values.",
        ],
    );
    heading(ui, "Rows");
    bullets(
        ui,
        &[
            "Shows one message's rows, with every field, as logged. Right-click a message in Fields to show it here.",
            "Filter the rows with a condition, such as Status < 3. Bare names are fields of the message shown; other messages' fields need their name (BAT.Volt < 11).",
            "Plot range only limits the rows to the time in the plots. Click a row to move the cursor there. Export CSV… saves the rows.",
        ],
    );
    heading(ui, "XY plot");
    bullets(
        ui,
        &[
            "Plots one or more expressions against another, such as current against throttle, or MAG.MagX against MAG.MagY.",
            "It covers the plots' time range (Plot range only) or the whole log. Color by time colors the points by time; Lines joins them.",
            "From plot takes the active plot's first series as X and the rest as Y, so it needs two or more of this log's series there. Swap exchanges the axes. Click a point to move the cursor there.",
        ],
    );
}

fn live(ui: &mut Ui) {
    ui.label("Strake plots MAVLink telemetry as it arrives, from SITL or a vehicle on the bench, and saves everything it receives to a .tlog file.");
    heading(ui, "Connect");
    bullets(
        ui,
        &[
            "File → Connect… offers four kinds of link. UDP listens on 0.0.0.0:14550, where sim_vehicle.py's MAVProxy sends. TCP connects to 127.0.0.1:5760, SITL's first serial port. USB/Serial is for a USB cable or a telemetry radio: pick its port from the list. WebSocket connects to a ws:// or wss:// address, such as Mission Planner's server (ws://localhost:56781) or a bridge.",
            "A bridge's pairing token goes in the address (…/?token=…). A wss:// server with a self-signed certificate is refused until you trust that certificate by its SHA-256 fingerprint. Preferences → Connections lists the trusted ones. A bridge that comes back with another certificate after a cut ends the session, and Strake asks again.",
            "For another UDP port, add one in MAVProxy (--out, or output add).",
            "If a TCP, serial or WebSocket link is cut, Strake connects again automatically and keeps the same log. Meanwhile the ● LIVE badge reads reconnecting.",
            "To listen on several links, connect again. The badge then shows ● LIVE ×2, and each click shows the next live log.",
            "Strake sends nothing to the vehicle unless you request message rates (Info → Request rates…), or download its logs or parameters. It never sends a heartbeat, so the vehicle never treats it as a ground station for failsafes.",
        ],
    );
    heading(ui, "Follow the data");
    bullets(
        ui,
        &[
            "The plots follow the newest data of the live log shown, a fraction of a second behind it.",
            "Dragging, scrolling sideways, a box zoom or a typed time (cursor, goto, measure) stops following. The mouse wheel, Fit and double-click keep following at the new width.",
            "▶ (Space) turns following back on.",
            "Click ● LIVE to show the live log; click again for its Info. Right-click it for Info or to disconnect.",
            "PID review, Analytic Tune, SysID, MAGFit and Airspeed Fit need DataFlash logs, so they are gray while the log shown is live. Spectrum works on plotted series, and follows them up to twice a second.",
        ],
    );
    heading(ui, "Recording and Info");
    bullets(
        ui,
        &[
            "Info shows the connection and the recording. Strake saves everything received as a .tlog in the recordings folder inside the data folder.",
            "Clear starts the plots again from now. Keep limits the plots to the last few minutes, so a long session stays quick. The recording keeps everything either way.",
            "File → Disconnect (or Disconnect in Info) ends the connection and keeps the log open.",
        ],
    );
    heading(ui, "Download parameters");
    bullets(
        ui,
        &[
            "Download parameters, above the list in the Parameters pane, reads them all from the vehicle with their defaults. Until then, the list holds only those the vehicle has sent. Refresh parameters reads them again.",
            "It works while the vehicle is armed, and takes turns with log downloads. Stop downloading parameters, in the command palette, stops it.",
            "Strake only reads parameters. It never changes one on the vehicle.",
        ],
    );
    heading(ui, "Download logs");
    bullets(
        ui,
        &[
            "File → Download logs… lists the logs on the vehicle's SD card or flash chip, newest first. Tick some and download them, or choose Download newest. The header's box ticks all or none; Shift+click ticks a range.",
            "Strake saves them as .bin files named for their time, in a folder for each vehicle, inside the downloads folder in the data folder (Choose… for another folder). It opens each when done, unless you untick that.",
            "A vehicle's folder sits in a folder for its type (Copter, Plane, Rover…) and is named for its board, its firmware version and a code made from the board's unique ID, for example Copter/CubeOrangePlus-bdshot-4.7.3-3A00F12C. The code tells apart vehicles with the same board; it isn't the firmware's git hash. After a firmware update, logs go in a new folder with the same code.",
            "Stop keeps what has arrived. Downloading the same log again resumes from there, even after reconnecting. Stop and discard stops active downloads and deletes their partial files.",
            "Download new logs when a vehicle connects (off by default; also in Preferences → Connections) downloads the vehicle's logs that the download folder doesn't have, each time one connects. A log counts as there if a file in the folder (or a folder inside it) has its size and the name Strake gives it (in any time zone). A log still being written (it grows between two listings, three seconds apart) is left out. Only logs newer than the last one downloaded from that vehicle (the newest in its folders, those ending in its code) leaves older ones alone. These logs aren't opened. It runs once for each vehicle that connects, and at once for those connected when it is turned on; if a listing fails, nothing is downloaded and a notice says why.",
            "Closing the dialog doesn't stop downloads. The status bar shows the one in progress (click it for the dialog), and a notice says when each ends.",
            "Delete ticked… deletes logs from the vehicle after you confirm. Strake never deletes the newest log, which the vehicle may still be writing.",
            "Strake downloads and deletes only while the vehicle is disarmed, so it doesn't use the link's bandwidth during a flight.",
            "Over a telemetry radio, downloads are slow (under 5 kB/s at 57600 baud). For big logs, take out the SD card.",
            "This needs ArduPilot 4.3 or later. Releases up to 4.6 list no times, so Strake names their logs by number.",
            "A board whose LOG_BACKEND_TYPE is Block (no File) logs in raw blocks to a flash chip. Strake reads that parameter first and then uses LOG_REQUEST messages instead of MAVLink FTP (if it isn't answered, FTP, and Refresh list asks again). Those logs are numbered by their place in the list (oldest first). Erase all logs… replaces Delete, because a flash chip erases every log at once. The vehicle doesn't log while Strake lists or downloads.",
        ],
    );
}

/// A "?" button for a pane's help page, named by the start of its title; a click asks for
/// it in `request` (`AppState::help_request`).
pub fn button(ui: &mut Ui, page: &'static str, request: &mut Option<&'static str>) {
    if ui.small_button("?").on_hover_text(format!("Help: {page}")).clicked() {
        *request = Some(page);
    }
}

fn tuning(ui: &mut Ui) {
    ui.label("The Tools menu opens the tuning and analysis tools in the tall Tuning / Analysis workspace: Spectrum (with the gyro filter simulator), PID review, Analytic Tune, SysID, MAGFit, and Airspeed Fit. They do the WebTools' jobs on firmware.ardupilot.org, from the same formulas as the firmware. They show and measure; what to change stays your call.");
    heading(ui, "Plot sources");
    ui.label("Each tool's Plot sources button (or Plot sources: in the command palette) plots the log fields the tool reads, to zoom the plots to a clean stretch of flight: the gyro before and after filtering (with the throttle in Auto gyro) for Spectrum, RATE target, rate and output for PID review and Analytic Tune (SIDP for fixed wing), the input and output for SysID, the compass and battery current for MAGFit, and airspeed, GPS speed and baro altitude for Airspeed Fit. They go in the active plot if it is empty, else in a new plot. Opening a tool other than Spectrum from the Tools menu or Window → Panes does the same when the active plot is empty; it never changes a plot with series in it. (Spectrum reads the gyro itself while the active plot is empty, and analyzes the plot otherwise.)");
    heading(ui, "Zoom and pan");
    ui.label("The tools' plots zoom as the log plots do: the wheel zooms along the plot (frequency or time) around the pointer, Shift+wheel zooms the values, the wheel over a scale zooms that axis alone, dragging pans, and a right-drag zooms to a box. Double-click undoes the zoom in one plot; Fit, where the pane has it, in all of the pane's plots. On a plot over frequency this changes only what the pane shows, not the time it analyzes.");
    ui.label("The tools keep the same controls in the same labeled groups: View picks what is drawn, Data what is analyzed, Analysis how (the FFT segment length) and Axes how it is drawn (Log frequency, Fit, and Link time for plots over time). In Data, Armed only leaves out the time disarmed, and Plot range only uses just the time the plots show and their filter keeps. Spectrum always follows the plots' time range.");
    ui.label("Plots over time (the Spectrogram, PID review's terms, MAGFit and Airspeed Fit) share the log plots' time range: zoom or pan any of them, or a log plot, and the others follow. Double-click or Fit shows all the plotted data again, in the log plots too. With Plot range only on (and always in Spectrum), the range shown is also the range analyzed. Untick Link time, in Axes, to zoom these plots, and the vertical profile under the map and 3D view, apart from the log plots. A Spectrogram with Hold range on is never linked.");
    ui.label("Point at a line to read its name and the value there: a peak's frequency and height, say. Plots stacked over one axis share the vertical line under the pointer, so a frequency found on the gain plot is marked on the phase and coherence too.");
    heading(ui, "In what order");
    defs(
        ui,
        "help-tuning-order",
        &[
            ("1. Filters", "Set the harmonic notch and gyro low-pass first. They decide how much motor noise reaches the rate controllers, and their delay limits how high the gains can go."),
            ("2. Rate gains", "Then the rate controllers (by hand or with AutoTune), checked in PID review. Analytic Tune and SysID measure the loops' frequency response, best from a system identification (chirp) flight. Filter changes afterwards change what the gains do, so recheck them."),
            ("3. Compass and airspeed", "MAGFit and Airspeed Fit stand apart: run MAGFit on any flight that turns through many headings and attitudes, and Airspeed Fit on a flight with turns or loiters."),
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
    table(
        ui,
        "help-spectrum-keys",
        &[
            ("zoom or right-drag in a plot", "Choose the time range analyzed (Hold range keeps it)"),
            ("point at the spectrum", "Read the frequency and amplitude"),
            ("drag a notch's lowest line", "Move a fixed or throttle-tracked notch onto a peak (sets FREQ)"),
            ("Fit, double-click", "Show the whole spectrum"),
            ("PNG…", "Save the spectrum as an image"),
        ],
    );
    defs(
        ui,
        "help-filters",
        &[
            ("Filter sim", "Runs the vehicle's gyro filters (INS_*) and optional per-axis rate-controller error notches (NEF, FILTn_NOTCH_*) over the logged pre-filter gyro: the spectrum after filtering, without flying again. Dynamic notches follow what they followed on the vehicle (throttle, ESC or RPM telemetry, FFT), per motor where set, and move no faster than the firmware lets them. NEF runs at the rate controller's rate (SCHED_LOOP_RATE or the fast rate thread) and targets Roll/Pitch/Yaw (GyrX/GyrY/GyrZ) separately; in All axes or Active plot each axis gets its own NEF row. It needs gyro data logged before the filters; with only post-filter data it names the pre-filter samples the log has, or the option that logs them (INS_LOG_BAT_OPT bit 2, INS_RAW_LOG_OPT bit 3)."),
            ("Controls", "In groups: View (FFT, Spectrogram, Campbell, Bode, Rate PID), Data (active plot or Auto gyro, Hold range), Analysis (segment length, aliasing, Filter sim) and Axes (dB, log frequency, RPM, Fit). Each view shows only the controls it uses: Rate PID, for one, is drawn from parameters alone, so it has no Data group. While the active plot is empty, the gyro is analyzed. The time range is the plots'; zoom them or right-drag a box to choose it, and tick Hold range to keep it."),
            ("Segment length", "Longer segments give finer frequency steps; shorter ones average more and look smoother. Batch samples come in bursts, and each burst is analyzed on its own."),
            ("Amplitude, dB", "Amplitude (the default) compares peak heights directly. dB (20·log10) shows small peaks beside large ones and reads filtering as a drop: 20 dB down is ten times smaller."),
            ("Frequency axis", "A linear axis spaces a motor's harmonics evenly; log frequency gives the low end more room. RPM reads frequencies as revolutions per minute (Hz × 60), to compare peaks with motor speed; filter parameters stay in Hz. Switching dB or log frequency fits the new axes, and a new time range refits the amplitudes but keeps a frequency zoom."),
            ("Gyro filters panel", "Edit the low-pass and the notches and watch the result. Notches 3 and 4 (INS_HNTC3_*, INS_HNTC4_*) are listed when the log or a loaded .param file has them. Notches that are off share one row; tick one to get its controls. Every control names the parameter it sets. A blue \"edited\" badge marks changes from the log; Reset to log undoes them; Load .param… tries a file's settings; Export .param… saves them to load on the vehicle."),
            ("FFT", "Amplitude against frequency over the plots' time range. Peaks before filtering are the noise to remove; the simulated line shows what is left. Dashed vertical lines mark where the notches sat, with faint dotted lines at the edges of each one's width (BW). Drag the lowest line of a fixed or throttle-tracked notch to move it onto a peak: it sets FREQ, and every harmonic follows. Notches that follow ESC, RPM or FFT data set their own center; FREQ only sets their minimum, so use the panel for those."),
            ("Spectrogram", "Frequency against time. Solid lines are where the simulated notches tracked (1 to 4: white, blue, orange, violet); dotted lines (Vehicle's notches: pink, green, olive, purple) are where the vehicle logged its notch targets. Where the two part, the simulation is not following the vehicle: check the notch MODE, REF and source. Filter attenuation shows how deep the filters cut, over time."),
            ("Campbell", "The average spectrum at each motor speed (the ESC average, one ESC, an RPM sensor, or the throttle). Noise from the motors and props climbs with speed; a resonance stays at one frequency. Lines mark each notch's center at each of its harmonics, so a noise line with no notch on it stands out. Point at the plot to read the frequency as a multiple of the speed: 3.00× is the 3rd harmonic. A yellow line marks the speed at the plot cursor. Filter sim adds the estimate after the filters, on the same colors, and the filter attenuation; without it, the notches are those of the log's parameters. Speeds not flown stay blank, and segments with the motors stopped or no speed logged are left out and counted."),
            ("Bode", "The filters' gain and phase. Edited filters are drawn beside the log's own (As logged), with the dynamic notches where they were at the plot cursor. dB switches between decibels and linear gain; Unwrap phase switches between continuous and ±180° phase; Components shows or hides the low-pass and individual notch curves. Bode also works without a log open (Filter tool in the command palette): set the sample rate, filter parameters, and test throttle or RPM inputs for dynamic notches, or use Load .param… and Export .param… (a file with only INS_GYRO_RATE sets the rate and keeps the filters). With a log open but no gyro data to show, Bode draws that log's filters at its gyro rate."),
            ("Rate PID", "The gain and phase of the Roll, Pitch, or Yaw rate controller from its parameters (SCHED_LOOP_RATE or the fast rate thread's rate, P, I, D, FLTE, FLTD, and an optional toggleable NEF error notch). Tick Include gyro filters to cascade the current gyro low-pass and harmonic notches onto the response, with dynamic notches at the test inputs shown under the gains. Components draws the P, I and D terms (a term with gain 0, such as Copter's yaw D, has no curve). Works with or without a log open (Filter tool: Rate-PID response in the command palette), with Load .param… and Export .param…."),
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
            ("Step", "All axes shows Roll, Pitch and Yaw side by side. The estimated response of each axis to a sudden rate command, worked out from all the flying in a segment as the WebTool does it (no special maneuver needed, but only stretches whose rate target goes above 20 deg/s count). A new segment starts wherever the gains changed in flight, so tunes can be compared in one log."),
            ("Compare with", "With another log open, such as the flight before a retune: its segments join the list, named after it, over its whole flight with the same Armed only and filter."),
            ("Rise, Overshoot, Settle", "How fast the response reaches its final level, how far past it, and when it stays within 5% of it. Measured over the first 400 ms against the level it settles at, as the WebTool does."),
            ("Bandwidth", "The frequency where the response falls 3 dB below the command; blank when it is already that low at the lowest frequency measured."),
            ("Confidence", "How much of the measured rate the commands explain (coherence, 1–10 Hz). Under 0.6, or a response that levels off far from 1, the estimate is unreliable and drawn dashed: fly with more stick input before reading it."),
            ("Input", "Seconds of stick input analyzed: more gives a steadier estimate."),
            ("Frequency", "How much of a command the axis follows at each frequency, and the coherence that says where to trust it."),
            ("PID terms", "Each term's contribution over time and its frequency content: a D term dominated by high-frequency noise shows up here."),
        ],
    );

    heading(ui, "MAGFit");
    ui.label("What to log: MAG with attitude (LOG_BITMASK bit 13 on Copter and Sub, 10 on Plane, 11 on Rover). Fly through as many headings and attitudes as you can; the coverage bar shows how many of 80 directions the flight pointed the field in (the WebTools suggest above 30%). Its controls come in labeled groups: View, Compass, Data (Armed only, Plot range only), Model (motor compensation) and Axes above the table, and Apply (Export .param…, COMPASS_USE) below it.");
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

    heading(ui, "Airspeed Fit");
    ui.label("Open Tools → Airspeed Fit to calibrate ARSPD*_RATIO from a DataFlash log with ARSP, XKF1/NKF1 (or GPS), BARO, and POS messages. It matches ArduPilot WebTools AirspeedFit offline (no network requests).");
    defs(
        ui,
        "help-airspeed-fit",
        &[
            ("Wind-triangle fit", "Fits the horizontal wind vector and each sensor's ARSPD*_RATIO together, starting from a constant-wind Gauss-Newton fit and refining with a time-varying-wind EKF/RTS smoother. Turns and loiters separate wind from ratio. The ± beside each ratio is the larger of the two fits' standard errors."),
            ("Sensors", "Each ARSP instance is fitted. One with differential pressure for under half as much of the time as the best (unplugged, or a disabled backup) is left out and listed."),
            ("Data", "Armed only skips time disarmed. Plot range only fits just the time the plots show, and only the time their filter keeps."),
            ("Temperature", "Choose ISA at field elevation, BARO.GndTemp (if logged), or a custom ground temperature for the EAS2TAS density correction."),
            ("Wind process noise", "Controls how quickly the smoothed wind may drift over time (m/s per √s), so across a gap the wind may change by as much as that time allows. The Wind view draws the EKF's own wind (XKF2/NKF2), dashed, beside the fitted wind."),
            ("Export", "Saves the fitted ARSPD*_RATIO values (positive ones) as a .param file."),
        ],
    );

    heading(ui, "SysID");
    ui.label("Open Tools → SysID to estimate the frequency response (Welch H1 and coherence γ²) between any input and output log fields, and optionally fit a parametric transfer function.");
    defs(
        ui,
        "help-sysid",
        &[
            ("Signals", "Pick a preset (plant: RATE.ROut → RATE.R, or → SIDD.Gx for the gyro before its filters, for a mixer chirp; closed loop: RATE.RDes → RATE.R, for a rate chirp), or type any MSG.Field pair. When SIDD is present and Plot range only is off, the SIDD stretch is analyzed automatically."),
            ("Data", "Armed only skips time disarmed. Plot range only analyzes just the time the plots show, and only the time their filter keeps. Each stretch without a gap (time skipped, or a dropout in either signal) is analyzed apart. Phase is unwrapped from the first frequency with γ² ≥ 0.5."),
            ("Model fit", "Fits a 1st-order, 1st-order + integrator, or 2nd-order model with pure time delay over high-coherence bins, reporting the equation, delay in ms, and CIFER-style cost J."),
            ("Custom model", "Pick Custom and type a numerator and a denominator, such as b1*s + b0 over s^2 + a1*s + a0. Use s, numbers, names of your own, + - * / ^ and parentheses, and write products with * (2*s, not 2s). Every name is a value to fit, up to 10, except pi, which is the number, and a delay is always fitted too. J is on the same scale as the built-in models'. Values that can change together without changing the response are named: replace one with a number. Values can come out negative, so a pole can be unstable, which the built-in models don't allow; write a^2 to hold a value positive."),
        ],
    );

    heading(ui, "Analytic Tune");
    ui.label("Open Tools → Analytic Tune to estimate the aircraft plant from RATE (using the SIDD stretch when present) and predict how changes to rate-PID gains, feedforward (FF, D_FF), FLTE/FLTD/FLTT, the controller's notches (tick NEF or NTF to edit one, or to try one the log doesn't have), ANG_P, and INS_GYRO_FILTER affect closed-loop response and stability margins.");
    ui.label("For fixed-wing Plane it reads SIDP, which Plane logs while a fixed-wing system identification runs (SID_AXIS 20 to 23): roll over the roll chirps and pitch over the pitch chirps, from the surface output to the rate. The gains (RLL_RATE_ and PTCH_RATE_) are scaled for the airspeed flown, as the controller does. SIDP has no rudder, so there is no yaw. A QuadPlane's log can hold both controllers: choose Fixed wing or VTOL. To fly one, the firmware needs PLANE_SYSTEMID, which ArduPilot leaves out of its standard builds (choose it on the custom build server). Set SID_AXIS, and give a switch the System ID function (RCx_OPTION 184).");
    ui.label("In SysID and Analytic Tune, Auto segment length takes the longest of 256, 512 and 1024 samples that fits at least 8 times in the time analyzed. With only a few segments, coherence (γ²) reads high whatever was flown; the pane says when fewer than 8 fit.");
    defs(
        ui,
        "help-analytic-tune",
        &[
            ("Views", "Rate CL (closed-loop), Rate OL (open/broken-loop), Attitude CL (with the target rate fed forward when ATC_RATE_FF_ENAB is on), and the Plant. The plant is measured from the selected axis's output to its rate (RATE.ROut to RATE.R for roll, POut to P for pitch, YOut to Y for yaw), so it holds the logged gyro filters; an INS_GYRO_FILTER change is applied as the new low-pass over the logged one."),
            ("Margins", "Phase margin, gain margin, gain crossover, rate −3 dB bandwidth, and peak over high-coherence bins (γ² ≥ 0.5). PM and GM are at the first gain crossover falling through 0 dB and the first phase crossover falling through −180° there; an unstable loop's PM is negative. Hover \"N more crossovers\" for every crossover with its margin and coherence (crossings a few bins apart merged). Rate OL marks each, the first solid; Hide crossover markers in the command palette turns them off."),
            ("Data", "Armed only skips time disarmed. Plot range only uses just the time the plots show, and only the time their filter keeps. Each stretch without a gap (time skipped, or a dropout in RATE) is analyzed apart."),
            ("Where to trust it", "Only at frequencies the flight excited, such as a chirp's (SID_F_START_HZ to SID_F_STOP_HZ). Beyond them the motors only answer the gyro's noise, and the logged open loop sits near 0 dB and ±180° whatever the aircraft does. γ² can be close to 1 there too, so crossovers and peaks there mean nothing."),
            ("Controller notches", "NEF or NTF set to the last filter (FILT8, or FILT4 on boards with 1 MB of flash) shows no notch in logs from ArduPilot 4.7 and earlier, which didn't run it. The Filter sim's error notches follow the same rule."),
            ("Export", "Saves the edited axis parameters as a .param file, with everything a controller notch needs. ArduPilot hides a filter's NOTCH parameters until its TYPE is set: after loading a file that adds a notch, refresh the parameters, load it again, and check the values."),
        ],
    );
}

fn log_finder(ui: &mut Ui) {
    ui.label("Window → Panes → Log finder lists every log in a folder or on an SD card, to find a flight without opening each file. It reads only what the summary needs, so a card of logs is listed quickly. Strake remembers the folder, and reads it again in the background at startup, after opening any logs.");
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
                "Bits: & | << >> and ~ (X & ~4 clears bit 2); also bit(x, n). ^ is a power, as in MAVExplorer.",
            ),
            ("GPS.Status >= 3 && BAT.Volt < 11", "Logic: && (and), || (or), ! (not); true is 1, false is 0"),
            ("sqrt(VIBE.VibeX**2 + VIBE.VibeY**2)", "Functions (below)"),
            ("BAT.Curr:2", "Draw against the right axis"),
            (
                "GPS.Alt{GPS.Status >= 3}",
                "Keeps points only where the condition is true, as where(x, cond) does. The condition applies to the whole expression before {…}.",
            ),
            ("abs(RollErr)", "A custom series, by name"),
        ],
    );
    ui.label(RichText::new("Strake matches fields from different messages by time. Several expressions separated by spaces add several series, as in MAVExplorer graphs.").weak());
    heading(ui, "Custom series");
    ui.label("A custom series is a named expression (such as RollErr for ATT.DesRoll - ATT.Roll) that works like a field, with any log that has its fields.");
    bullets(
        ui,
        &[
            "Create one with + beside the Fields filter, or right-click a series → Save as custom series… (plots showing that expression then show the name). It can have a unit, for legends and axes.",
            "It appears under Custom in Fields: click it or drag it onto a plot, right-click to edit or delete it. Its name works in any plot expression and in other custom series.",
            "Strake keeps them in custom_series.ron in the config folder. A saved workspace includes the ones its plots use. File → Custom series imports and exports them all.",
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

fn files(ui: &mut Ui) {
    heading(ui, "File → Export");
    table(
        ui,
        "help-export",
        &[
            ("KML / KMZ", "Flight path per mode, missions, fences, rally points, camera photos, events"),
            ("Missions, fences & rally points", ".waypoints files, any versions"),
            ("Files in the log", "The files ArduPilot logged (system files on arming, Lua scripts), each copy, into a folder; never replaces a file there"),
            ("Minimal parameters (.param)", "The parameters without what belongs to this vehicle alone (IMU, compass, baro and airspeed calibration and IDs, AHRS trim, RC setup, stream rates, OSD), to set up another airframe like it. Tick a group to keep it. Starts from all parameters or those changed from defaults. The IMUs' temperature calibration is never saved"),
            ("Text log (.log)", "Exact text copy of a .bin; converts back to the same .bin, bit for bit"),
            ("Binary log from text", "A .bin from a text log"),
            ("MATLAB file (.mat)", "Every message of a .bin or .tlog as matrices, in the layout Mission Planner writes, for MATLAB, Octave or SciPy. A matrix can't be over 4 GiB: export a slice of a very large log first"),
            ("Copy with notes (.bin)", "The whole log unchanged, with its notes written into it (your log is not changed)"),
            ("Anonymized .bin", "Positions moved to a random place, and altitudes shifted; the geoid height and ground pressure, which would give them away, zeroed; serial numbers, other IDs and the copies of the vehicle's files removed. The manual's Anonymize section lists what it can't hide"),
            ("Plots' time range (.bin / .tlog)", "Smaller log covering only the plots' visible time range, with formats, parameters, plans and initial state; .bin can be anonymized too. With Include notes, the notes in the range go with it (a .notes.json file beside a .tlog)"),
            ("Plot data (CSV)", "The active plot's visible series (custom series included), in view or the whole log; one row per sample time, empty where a series has no sample"),
            ("Parameters", "Export .param from the Parameters pane"),
        ],
    );
    heading(ui, "Notes in exports");
    bullets(
        ui,
        &[
            "Include notes in slices (on by default) puts the notes in a slice's time range into the slice. A .tlog slice gets a .notes.json file beside it.",
            "Include notes when anonymizing (off by default) does the same for anonymized logs. Read the notes first: they can name places and people, and carry their author's name.",
            "With a switch off, the output holds nothing of Strake's.",
        ],
    );
    heading(ui, "Screenshot (top right of the plot)");
    ui.label("Copies the plot and its legend, as shown, to the clipboard, and saves it as a PNG (cancel the file dialog to only copy it).");
    heading(ui, "Command line");
    ui.label(
        RichText::new(
            "strake-convert [--dialect DIR] to-text | to-bin | mat | anonymize | slice | notes | kml | plans  IN  OUT [T0 T1 | --where EXPR]\n\
             strake-convert anonymize --dry-run IN   (list what it would change; write nothing)\n\
             strake-convert slice --notes ...        (put the log's notes in the output; also anonymize)\n\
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
            "Preferences also hold the MAVLink definitions for .tlog files, the names for discrete log values, the cache's size limit (Storage: map and terrain tiles, parameter descriptions; the least recently used tiles go first), the certificates trusted for wss:// links (Connections), and the update check.",
            "Help → Notices this session lists the notices shown so far. Until you open the list, the menu bar counts new notices after the log's name; click the count to open it.",
        ],
    );
    heading(ui, "Large logs");
    bullets(
        ui,
        &[
            "For .bin, text .log and .tlog files, Strake reads each field the first time something shows it, in the background. A plot's legend row, the XY plot and the map's color legend show \"reading…\" meanwhile.",
            "On the computer's own drive, Strake maps a log of 500 MB or more from the file instead of copying it into memory.",
            "An open text .log or .tlog uses about 12 bytes of memory per record or MAVLink message.",
            "Strake reads a CSV file whole and keeps every value in memory (about one to two times the file's size).",
            "Strake copies a log on a removable drive (SD card, USB stick or disk) or a network share into memory, so you can safely remove the drive. If the log would take more than half the free memory, Strake maps it instead and says so: copy a log that large to the computer first.",
            "If a mapped log's file goes away while open (drive removed, file overwritten), Strake says so. Values not yet read show as zeros until you open the log again.",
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
    heading(ui, "Credits");
    ui.label(
        "Many of Strake's features do jobs that other ArduPilot tools did first, and follow their ideas and methods:",
    );
    ui.label("• ArduPilot's WebTools (GPL-3), by Peter Hall and other ArduPilot developers: Filter Review, Filter Tool, PID Review, MAGFit, Airspeed Fit, SysID, Analytic Tune, Video Overlay, Log Finder, Hardware Report and Stream Stats.");
    ui.hyperlink("https://firmware.ardupilot.org/Tools/WebTools/");
    ui.label("• MAVExplorer (MAVProxy): the expression syntax, its commands, and its graphs.");
    ui.label("• Mission Planner, the UAV Log Viewer (plot.ardupilot.org) and PlotJuggler: log review, playback and plotting ideas.");
    heading(ui, "Uses");
    ui.label("• MAVLink message definitions (LGPL-3), bundled and updatable.");
    ui.label("• MAVExplorer's graphs (GPL-3), from MAVProxy, under Presets → MAVExplorer.");
    ui.label("• ArduPilot's log and parameter metadata (GPL-3), from autotest.ardupilot.org, and its motor layouts (motor_layouts.json, GPL-3).");
    ui.label("• egui, egui_plot, egui_dock and walkers; map tiles from OpenStreetMap, Esri and OpenTopoMap (credited on the map).");
    ui.label("• serialport (MPL-2.0) for serial links; tungstenite (MIT or Apache-2.0) and rustls (MIT or Apache-2.0) for WebSocket links.");
    ui.label("• Terrain elevation from AWS Terrain Tiles (Terrarium) and ArduPilot's SRTM server.");
    ui.label("• NOAA World Magnetic Model 2025 (WMM2025, public domain).");
    ui.label("• Theme colors from Catppuccin (MIT), GitHub Primer (MIT), Gruvbox (MIT), Nord (MIT), Dracula and Alucard (MIT), and Atom's One Dark and One Light (MIT).");
}
