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
    Text,
    BinFromText,
    ConvertText,
    Slice,
    SliceAnon,
    SliceTlog,
    Anon,
}

impl ExportKind {
    pub(super) const ALL: [ExportKind; 12] = [
        ExportKind::CsvView,
        ExportKind::CsvAll,
        ExportKind::Kml,
        ExportKind::Kmz,
        ExportKind::Plans,
        ExportKind::Text,
        ExportKind::BinFromText,
        ExportKind::ConvertText,
        ExportKind::Slice,
        ExportKind::SliceAnon,
        ExportKind::SliceTlog,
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
            ExportKind::Text => "Text log (.log)…",
            ExportKind::BinFromText => "Binary log (.bin) from this text log…",
            ExportKind::ConvertText => "Convert a text log file to .bin…",
            ExportKind::Slice => "Plots' time range as .bin…",
            ExportKind::SliceAnon => "Plots' time range as anonymized .bin…",
            ExportKind::SliceTlog => "Plots' time range as .tlog…",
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
            ExportKind::Text => "Exact text copy of the binary log; converts back losslessly",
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
            ExportKind::Anon => {
                "Moves every position to a random place on Earth (distances and shapes preserved), \
                 shifts absolute altitudes by a random amount, rewrites location parameters and \
                 removes raw GNSS, ADS-B and AIS data. The random offsets are not saved anywhere. \
                 Barometric pressure and coordinates in text messages are not hidden (see Anonymize in docs/exports.md)."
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
        .map(|mut p| {
            if p.extension().is_none() {
                p.set_extension(filter.1[0]);
            }
            p
        })
}

impl App {
    /// Whether an export can run now (the log's format, a track, a time range in view, …).
    pub(super) fn export_ok(&self, k: ExportKind) -> bool {
        use logcore::LogFormat;
        let cur = self.st.current_log();
        let fmt = cur.map(|l| l.log.format);
        let (is_bin, is_text, is_tlog) =
            (fmt == Some(LogFormat::DataFlashBin), fmt == Some(LogFormat::DataFlashText), fmt == Some(LogFormat::Tlog));
        let range = self.st.shared.view_x.is_some();
        let plotted = || {
            self.st
                .shared
                .active_plot
                .is_some_and(|id| self.tabs().any(|t| matches!(t, Tab::Plot(p) if p.id == id && !p.series.is_empty())))
        };
        match k {
            ExportKind::CsvView => range && plotted(),
            ExportKind::CsvAll => plotted(),
            ExportKind::Kml | ExportKind::Kmz => cur.is_some_and(|l| !l.track.is_empty()),
            ExportKind::Plans => {
                cur.is_some_and(|l| logcore::PlanKind::ALL.iter().any(|&k| !l.log.plans.get(k).is_empty()))
            }
            ExportKind::Text | ExportKind::Anon => is_bin,
            ExportKind::BinFromText => is_text,
            ExportKind::ConvertText => true,
            ExportKind::Slice | ExportKind::SliceAnon => is_bin && range,
            // (not while the recording is still being written)
            ExportKind::SliceTlog => is_tlog && range && !cur.is_some_and(|l| l.is_live()),
        }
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
            ExportKind::Slice | ExportKind::SliceAnon => {
                let anon = k == ExportKind::SliceAnon;
                let suffix = if anon { "-slice-anon" } else { "-slice" };
                if let (Some(src), Some((t0, t1)), Some(out)) =
                    (src, range, save_as(format!("{stem}{suffix}.bin"), ("DataFlash log", &["bin"])))
                {
                    self.st.spawn_job(move || {
                        export::slice_file(&src, &out, t0, t1, anon).map(|s| format!("Wrote {}: {s}", out.display()))
                    });
                }
            }
            ExportKind::SliceTlog => {
                if let (Some(src), Some((t0, t1)), Some(out)) =
                    (src, range, save_as(format!("{stem}-slice.tlog"), ("MAVLink tlog", &["tlog"])))
                {
                    let dialect = self.st.dialect.clone();
                    self.st.spawn_job(move || {
                        export::slice_tlog_file(&src, &out, &dialect, t0, t1)
                            .map(|s| format!("Wrote {}: {s}", out.display()))
                    });
                }
            }
            ExportKind::Anon => {
                if let (Some(src), Some(out)) = (src, save_as(format!("{stem}-anon.bin"), ("DataFlash log", &["bin"])))
                {
                    self.st.spawn_job(move || {
                        export::anonymize_file(&src, Some(&out))
                            .map(|r| format!("Wrote {}: {}", out.display(), export::describe_report(&r)))
                    });
                }
            }
        }
    }

    /// File → Export: its items, grouped.
    pub(super) fn export_menu(&mut self, ui: &mut egui::Ui) {
        let item = |app: &mut App, ui: &mut egui::Ui, k: ExportKind| {
            let mut r = ui.add_enabled(app.export_ok(k), egui::Button::new(k.label()));
            if let Some(t) = k.tip() {
                r = r.on_hover_text(t);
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
        for group in [&[Kml, Kmz, Plans][..], &[Text, BinFromText, ConvertText, Slice, SliceAnon, SliceTlog], &[Anon]] {
            ui.separator();
            for &k in group {
                item(self, ui, k);
            }
        }
    }
}
