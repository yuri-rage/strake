//! The app's actions as values, so the menus and the command palette run the same code.

use super::*;

/// File → Export's items.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum ExportKind {
    CsvView,
    CsvAll,
    Kml,
    Kmz,
    Plans,
    Files,
    MinimalParams,
    Text,
    BinFromText,
    ConvertText,
    Mat,
    Slice,
    SliceAnon,
    SliceTlog,
    WithNotes,
    Anon,
}

impl ExportKind {
    pub(super) const ALL: [ExportKind; 16] = [
        ExportKind::CsvView,
        ExportKind::CsvAll,
        ExportKind::Kml,
        ExportKind::Kmz,
        ExportKind::Plans,
        ExportKind::Files,
        ExportKind::MinimalParams,
        ExportKind::Text,
        ExportKind::BinFromText,
        ExportKind::ConvertText,
        ExportKind::Mat,
        ExportKind::Slice,
        ExportKind::SliceAnon,
        ExportKind::SliceTlog,
        ExportKind::WithNotes,
        ExportKind::Anon,
    ];

    /// As in the menu.
    pub(super) fn label(self) -> &'static str {
        match self {
            ExportKind::CsvView => "Active plot, time range in view…",
            ExportKind::CsvAll => "Active plot, whole log…",
            ExportKind::Kml => "Flight path as KML…",
            ExportKind::Kmz => "Flight path as KMZ…",
            ExportKind::Plans => "Missions, fences & rally points…",
            ExportKind::Files => "Files in the log…",
            ExportKind::MinimalParams => "Minimal parameters (.param)…",
            ExportKind::Text => "Text log (.log)…",
            ExportKind::BinFromText => "Binary log (.bin) from this text log…",
            ExportKind::ConvertText => "Convert a text log file to .bin…",
            ExportKind::Mat => "MATLAB file (.mat)…",
            ExportKind::Slice => "Plots' time range as .bin…",
            ExportKind::SliceAnon => "Plots' time range as anonymized .bin…",
            ExportKind::SliceTlog => "Plots' time range as .tlog…",
            ExportKind::WithNotes => "Copy with notes (.bin)…",
            ExportKind::Anon => "Anonymized .bin…",
        }
    }

    /// As in the palette, where the menu's context (Plot data (CSV)) is missing.
    pub(super) fn palette_label(self) -> String {
        match self {
            ExportKind::CsvView | ExportKind::CsvAll => format!("Plot data (CSV): {}", self.label().to_lowercase()),
            _ => self.label().to_string(),
        }
    }

    pub(super) fn tip(self) -> Option<&'static str> {
        Some(match self {
            ExportKind::CsvView | ExportKind::CsvAll => {
                "The visible series of the plot marked ● in its tab, one row per sample time"
            }
            ExportKind::Plans => "Choose which versions to save as .waypoints files",
            ExportKind::Files => {
                "Save the files ArduPilot logged (system files on arming, Lua scripts as they load) \
                 into a folder. The Info pane lists them"
            }
            ExportKind::MinimalParams => {
                "The parameters without what belongs to this vehicle alone (calibrations, sensor IDs, \
                 RC setup and the like), to set up another airframe like it. Choose what to keep back in"
            }
            ExportKind::Text => "Exact text copy of the binary log; converts back losslessly",
            ExportKind::Mat => {
                "Every message as a matrix, in the layout Mission Planner writes, for MATLAB, Octave or \
                 SciPy. From a .bin or a .tlog"
            }
            ExportKind::Slice | ExportKind::SliceAnon => {
                "A smaller log for sharing one incident: the records in the time range the plots show, \
                 with the formats, parameters, mission/fence/rally items and the mode and arming \
                 state at its start"
            }
            ExportKind::SliceTlog => {
                "A smaller .tlog for sharing one incident: the frames in the time range the plots show, \
                 with parameters, mission/fence/rally items, boot text and the latest state at its start. \
                 For a live session, once it is disconnected"
            }
            ExportKind::WithNotes => {
                "The whole log as it is, with its notes written into it, so they go wherever the file goes. \
                 Your log is not changed"
            }
            ExportKind::Anon => {
                "Moves every position to a random place on Earth (distances and shapes preserved), \
                 shifts absolute altitudes by a random amount, rewrites location parameters, clears \
                 serial numbers and other IDs, and removes raw GNSS, ADS-B and AIS data and the copies \
                 of the vehicle's files. The random offsets are not saved anywhere. Barometric pressure \
                 and what text messages say are not hidden (see Anonymize in docs/exports.md)."
            }
            ExportKind::Kml | ExportKind::Kmz | ExportKind::BinFromText | ExportKind::ConvertText => return None,
        })
    }
}

/// Save dialog; the expected extension is added if the name was typed without one.
fn save_as(name: String, filter: (&str, &[&str])) -> Option<std::path::PathBuf> {
    crate::dialogs::dialog(crate::dialogs::Dir::Save)
        .set_file_name(name)
        .add_filter(filter.0, filter.1)
        .save_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
        .map(|p| crate::dialogs::with_extension(p, filter.1[0]))
}

impl App {
    /// The selected note, among those of the log shown.
    pub(crate) fn selected_note(&self) -> Option<crate::notes::Shown> {
        let log = self.st.current_log()?.id;
        let id = self.st.notes.selected?;
        self.st.notes.shown(log).into_iter().find(|s| s.note.id == id)
    }

    /// Save a note's view from the active plot, or show one in it (or in the first plot,
    /// or a new one).
    pub(crate) fn note_view(&mut self, r: crate::notes::ViewRequest) {
        use crate::notes::{View, ViewRequest};
        match r {
            ViewRequest::Save { log, id } => {
                let Some(off) = self.st.log(log).map(|l| l.offset()) else { return };
                let plot = self
                    .st
                    .shared
                    .active_plot
                    .and_then(|p| self.plot_mut(p))
                    .map(|t| (t.title.clone(), t.graph_spec()));
                let Some((title, plot)) = plot.filter(|(_, spec)| !spec.trim().is_empty()) else {
                    self.st.notices.push(("No plot with series to keep: click the plot to save first".into(), true));
                    return;
                };
                let x = self.st.shared.view_x.map(|(a, b)| (a - off, b - off));
                if let Some(n) = self.st.notes.get_mut(log, id) {
                    n.view = Some(View { title, plot, x });
                    self.st.notes.edited(log);
                }
            }
            ViewRequest::Show { log, view } => {
                let Some(off) = self.st.log(log).map(|l| l.offset()) else { return };
                let target = self.st.shared.active_plot.filter(|id| self.plot_mut(*id).is_some()).or_else(|| {
                    self.tabs().find_map(|t| match t {
                        Tab::Plot(p) => Some(p.id),
                        _ => None,
                    })
                });
                let id = match target {
                    Some(id) => id,
                    None => self.new_plot().id,
                };
                let x = view.x.map(|(a, b)| (a + off, b + off));
                if let Some(tab) = plot_in(&mut self.dock, &mut self.popped, id) {
                    crate::plot::apply_view(&mut self.st, tab, &view, x);
                }
                self.focus_plot(id);
                self.st.shared.active_plot = Some(id);
            }
        }
    }

    /// The current log's notes to write into an export of `range` (all with None), when
    /// File → Export says to include them (`anon`: in an anonymized log).
    fn export_notes(&self, range: Option<(f64, f64)>, anon: bool) -> crate::export::ExportNotes {
        let n = &self.st.notes;
        let on = if anon { n.in_anonymized } else { n.in_exports };
        match self.st.current_log() {
            Some(l) if on => {
                crate::export::ExportNotes { key: n.key(l.id), notes: crate::notes::in_range(&n.shown(l.id), range) }
            }
            _ => Default::default(),
        }
    }

    /// Why export `k` can't run now (the log's format, a track, a time range in view, …), if
    /// it can't: for the menu's and the palette's hover.
    pub(super) fn export_why(&self, k: ExportKind) -> Option<&'static str> {
        use logcore::LogFormat;
        if k == ExportKind::ConvertText {
            return None;
        }
        let Some(l) = self.st.current_log() else { return Some("Open a log first") };
        let fmt = l.log.format;
        let range = self.st.shared.view_x.is_some();
        let plotted = || {
            self.st
                .shared
                .active_plot
                .is_some_and(|id| self.tabs().any(|t| matches!(t, Tab::Plot(p) if p.id == id && !p.series.is_empty())))
        };
        const NO_SERIES: &str = "The active plot has no series";
        const BIN: &str = "Needs a DataFlash .bin log";
        const RANGE: &str = "Show a plot first: the slice is the time range it shows";
        let why = match k {
            ExportKind::CsvView | ExportKind::CsvAll if !plotted() => NO_SERIES,
            ExportKind::CsvView if !range => "The plot hasn't been drawn yet",
            ExportKind::Kml | ExportKind::Kmz if l.track.is_empty() => "This log has no GPS track",
            ExportKind::Plans if logcore::PlanKind::ALL.iter().all(|&k| l.log.plans.get(k).is_empty()) => {
                "This log has no mission, fence or rally points"
            }
            ExportKind::Files if l.log.table("FILE").is_none_or(|t| t.is_empty()) => "This log holds no files",
            ExportKind::MinimalParams if l.log.params.is_empty() => "This log has no parameters",
            ExportKind::Text | ExportKind::Anon | ExportKind::WithNotes | ExportKind::Slice | ExportKind::SliceAnon
                if fmt != LogFormat::DataFlashBin =>
            {
                BIN
            }
            ExportKind::WithNotes if crate::notes::in_range(&self.st.notes.shown(l.id), None).is_empty() => {
                "This log has no notes"
            }
            ExportKind::BinFromText if fmt != LogFormat::DataFlashText => "Needs a DataFlash text .log",
            ExportKind::SliceTlog if fmt != LogFormat::Tlog => "Needs a .tlog",
            ExportKind::Mat if !matches!(fmt, LogFormat::DataFlashBin | LogFormat::Tlog) => "Needs a .bin or .tlog log",
            ExportKind::Mat if l.is_live() => "Not while the connection is live: its recording is being written",
            // (not while the recording is still being written)
            ExportKind::SliceTlog if l.is_live() => "Not while the connection is live: its recording is being written",
            ExportKind::Slice | ExportKind::SliceAnon | ExportKind::SliceTlog if !range => RANGE,
            _ => return None,
        };
        Some(why)
    }

    /// Run an export: ask where to save, then write in the background.
    pub(super) fn export(&mut self, k: ExportKind) {
        use crate::export;
        let cur = self.st.current_log().map(|l| (l.log.clone(), l.track.clone(), l.name.clone()));
        let src = cur.as_ref().and_then(|c| c.0.path.clone());
        let stem = cur
            .as_ref()
            .map(|c| c.2.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or(c.2.clone()))
            .unwrap_or_default();
        // The plots' time range, in this log's own time.
        let range = self.st.shared.view_x.map(|(a, b)| (self.st.to_log_time(a), self.st.to_log_time(b)));
        match k {
            ExportKind::CsvView | ExportKind::CsvAll => {
                let active = self.st.shared.active_plot;
                let tab = active.and_then(|id| {
                    self.tabs().find_map(|t| match t {
                        Tab::Plot(p) if p.id == id => Some(p.clone()),
                        _ => None,
                    })
                });
                let view = if k == ExportKind::CsvView { self.st.shared.view_x } else { None };
                if let Some(tab) = tab {
                    crate::plot::export_csv(&tab, &mut self.st, view);
                }
            }
            ExportKind::Kml | ExportKind::Kmz => {
                let (zipped, ext) = if k == ExportKind::Kmz { (true, "kmz") } else { (false, "kml") };
                if let (Some((log, track, _)), Some(out)) =
                    (cur, save_as(format!("{stem}.{ext}"), (&ext.to_ascii_uppercase(), &[ext])))
                {
                    let names = self.st.log_enums.clone();
                    self.st.spawn_job(move || {
                        export::write_kml_as(&log, &track, &out, zipped, &names)
                            .map(|_| format!("Wrote {}", out.display()))
                    });
                }
            }
            ExportKind::Plans => {
                if let Some(l) = self.st.current_log() {
                    // Preselect the last version of each.
                    let last: Vec<(logcore::PlanKind, usize)> = logcore::PlanKind::ALL
                        .iter()
                        .filter_map(|&k| Some((k, l.log.plans.get(k).len().checked_sub(1)?)))
                        .collect();
                    self.st.export_plans = Some(crate::state::PlanExport::new(l.id, &l.log, &last));
                }
            }
            ExportKind::Files => crate::embedded_files::save_all_dialog(&mut self.st),
            ExportKind::MinimalParams => {
                if let Some(l) = self.st.current_log() {
                    self.st.export_minimal = Some(crate::minimal_params::Dialog::new(l.id, &l.log));
                }
            }
            ExportKind::Text => {
                if let (Some(src), Some(out)) = (src, save_as(format!("{stem}.log"), ("Text log", &["log"]))) {
                    self.st.spawn_job(move || {
                        export::bin_to_text_file(&src, &out).map(|_| format!("Wrote {}", out.display()))
                    });
                }
            }
            ExportKind::BinFromText => {
                if let (Some(src), Some(out)) = (src, save_as(format!("{stem}.bin"), ("DataFlash log", &["bin"]))) {
                    self.st.spawn_job(move || {
                        export::text_to_bin_file(&src, &out)
                            .map(|bad| format!("Wrote {} ({bad} lines skipped)", out.display()))
                    });
                }
            }
            ExportKind::ConvertText => {
                if let Some(src) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
                    .add_filter("Text log", &["log", "txt"])
                    .pick_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
                {
                    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    if let Some(out) = save_as(format!("{stem}.bin"), ("DataFlash log", &["bin"])) {
                        self.st.spawn_job(move || {
                            export::text_to_bin_file(&src, &out)
                                .map(|bad| format!("Wrote {} ({bad} lines skipped)", out.display()))
                        });
                    }
                }
            }
            ExportKind::Mat => {
                if let (Some(src), Some(out)) = (src, save_as(format!("{stem}.mat"), ("MATLAB file", &["mat"]))) {
                    let dialect = self.st.dialect.clone();
                    self.st.spawn_job(move || {
                        export::mat_file(&src, &out, &dialect).map(|s| format!("Wrote {} ({s})", out.display()))
                    });
                }
            }
            ExportKind::Slice | ExportKind::SliceAnon => {
                let anon = k == ExportKind::SliceAnon;
                let suffix = if anon { "-slice-anon" } else { "-slice" };
                if let (Some(src), Some((t0, t1)), Some(out)) =
                    (src, range, save_as(format!("{stem}{suffix}.bin"), ("DataFlash log", &["bin"])))
                {
                    let notes = self.export_notes(Some((t0, t1)), anon);
                    self.st.spawn_job(move || {
                        export::slice_file(&src, &out, t0, t1, anon, &notes)
                            .map(|s| format!("Wrote {}: {s}", out.display()))
                    });
                }
            }
            ExportKind::SliceTlog => {
                if let (Some(src), Some((t0, t1)), Some(out)) =
                    (src, range, save_as(format!("{stem}-slice.tlog"), ("MAVLink tlog", &["tlog"])))
                {
                    let dialect = self.st.dialect.clone();
                    let notes = self.export_notes(Some((t0, t1)), false);
                    self.st.spawn_job(move || {
                        export::slice_tlog_file(&src, &out, &dialect, t0, t1, &notes)
                            .map(|s| format!("Wrote {}: {s}", out.display()))
                    });
                }
            }
            ExportKind::WithNotes => {
                if let (Some(src), Some(out)) = (src, save_as(format!("{stem}-notes.bin"), ("DataFlash log", &["bin"])))
                {
                    let notes = match self.st.current_log() {
                        Some(l) => crate::export::ExportNotes {
                            key: self.st.notes.key(l.id),
                            notes: crate::notes::in_range(&self.st.notes.shown(l.id), None),
                        },
                        None => Default::default(),
                    };
                    self.st.spawn_job(move || {
                        export::notes_copy_file(&src, &out, &notes).map(|s| format!("Wrote {}: {s}", out.display()))
                    });
                }
            }
            ExportKind::Anon => {
                if let (Some(src), Some(out)) = (src, save_as(format!("{stem}-anon.bin"), ("DataFlash log", &["bin"])))
                {
                    let notes = self.export_notes(None, true);
                    self.st.spawn_job(move || {
                        export::anonymize_file(&src, Some(&out), &notes)
                            .map(|(r, n)| format!("Wrote {}: {}{n}", out.display(), export::describe_report(&r)))
                    });
                }
            }
        }
    }

    /// File → Export: whether slices and anonymized logs get the current log's notes,
    /// shown when it has any.
    fn notes_choice(&mut self, ui: &mut egui::Ui) {
        let Some(l) = self.st.current_log() else { return };
        let n = crate::notes::in_range(&self.st.notes.shown(l.id), None).len();
        if n == 0 {
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        ui.checkbox(&mut self.st.notes.in_exports, format!("Include notes ({n}) in slices")).on_hover_text(
            "Write this log's notes in the time range into a sliced .bin (a .notes.json file beside a \
                 .tlog). Off: the slice holds nothing of Strake's, as ArduPilot wrote it",
        );
        ui.checkbox(&mut self.st.notes.in_anonymized, format!("Include note{s} when anonymizing")).on_hover_text(
            "Notes can name places, people and the author: read them before sharing an anonymized \
                 log with them",
        );
    }

    /// File → Export: its items, grouped.
    pub(super) fn export_menu(&mut self, ui: &mut egui::Ui) {
        let item = |app: &mut App, ui: &mut egui::Ui, k: ExportKind| {
            let why = app.export_why(k);
            let mut r = ui.add_enabled(why.is_none(), egui::Button::new(k.label()));
            if let Some(t) = k.tip() {
                r = r.on_hover_text(t);
            }
            if let Some(w) = why {
                r = r.on_disabled_hover_text(w);
            }
            if r.clicked() {
                ui.close();
                app.export(k);
            }
        };
        use ExportKind::*;
        // The active plot's series as CSV (the plot's toolbar has the screenshot).
        ui.menu_button("Plot data (CSV)", |ui| {
            item(self, ui, CsvView);
            item(self, ui, CsvAll);
        });
        let groups = [
            &[Kml, Kmz, Plans, Files, MinimalParams][..],
            &[Text, BinFromText, ConvertText, Mat, Slice, SliceAnon, SliceTlog, WithNotes],
            &[Anon],
        ];
        for group in groups {
            ui.separator();
            if group[0] == Text {
                self.notes_choice(ui);
            }
            for &k in group {
                item(self, ui, k);
            }
        }
    }
}
