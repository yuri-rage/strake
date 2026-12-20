//! Log Finder pane: parallel folder / SD-card triage showing firmware, vehicle, date,
//! duration, arming, and errors across many logs before opening one.

use crate::state::AppState;
use crate::util::{fmt_time, fmt_utc, format_firmware_title, Fuzzy};
use egui::RichText;
use egui_extras::{Column, TableBuilder};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SortBy {
    #[default]
    Date,
    Health,
    Duration,
    MaxAlt,
    Size,
}

impl SortBy {
    const ALL: [SortBy; 5] = [SortBy::Date, SortBy::Health, SortBy::Duration, SortBy::MaxAlt, SortBy::Size];

    fn label(self) -> &'static str {
        match self {
            SortBy::Date => "Date",
            SortBy::Health => "Health",
            SortBy::Duration => "Duration",
            SortBy::MaxAlt => "Max alt",
            SortBy::Size => "Size",
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub vehicle: String,
    pub firmware: String,
    pub utc_start: Option<i64>,
    pub duration_s: f64,
    pub armed: bool,
    pub errors: usize,
    pub health_errs: usize,
    pub health_warns: usize,
    pub health_summary: String,
    pub modes: String,
    pub max_alt_m: Option<f64>,
    pub distance_m: f64,
    pub parse_err: Option<String>,
}

#[derive(Default)]
pub struct LogFinderState {
    folder: Option<PathBuf>,
    initialized: bool,
    entries: Vec<LogEntry>,
    /// A scan running: its logs, or why it failed.
    job: Option<Receiver<Result<Vec<LogEntry>, String>>>,
    filter: String,
    only_armed: bool,
    only_errors: bool,
    sort_by: SortBy,
    /// The rows shown (indices into `entries`), for the view they were filtered and sorted for.
    rows: Option<(RowsKey, Vec<usize>)>,
}

/// What the shown rows depend on: the filter, its switches, the order, and the scan.
#[derive(PartialEq)]
struct RowsKey {
    filter: String,
    only_armed: bool,
    only_errors: bool,
    sort_by: SortBy,
    scan: usize,
}

/// The entries `key` shows, as indices into `entries`, in its order.
fn filtered_rows(entries: &[LogEntry], key: &RowsKey) -> Vec<usize> {
    let fuzzy = Fuzzy::new(&key.filter);
    let mut rows: Vec<(usize, &LogEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !key.only_armed || e.armed)
        .filter(|(_, e)| !key.only_errors || e.health_errs > 0 || e.health_warns > 0 || e.errors > 0)
        .filter(|(_, e)| {
            fuzzy.is_empty()
                || [&e.name, &e.vehicle, &e.firmware, &e.modes, &e.health_summary].iter().any(|s| fuzzy.matches(s))
        })
        .collect();
    match key.sort_by {
        SortBy::Date => rows.sort_by(|(_, a), (_, b)| b.utc_start.cmp(&a.utc_start).then_with(|| a.name.cmp(&b.name))),
        SortBy::Health => rows.sort_by(|(_, a), (_, b)| {
            (b.health_errs, b.health_warns, b.errors)
                .cmp(&(a.health_errs, a.health_warns, a.errors))
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortBy::Duration => rows.sort_by(|(_, a), (_, b)| b.duration_s.total_cmp(&a.duration_s)),
        SortBy::MaxAlt => {
            rows.sort_by(|(_, a), (_, b)| b.max_alt_m.unwrap_or(-1e9).total_cmp(&a.max_alt_m.unwrap_or(-1e9)))
        }
        SortBy::Size => rows.sort_by_key(|(_, a)| std::cmp::Reverse(a.size_bytes)),
    }
    rows.into_iter().map(|(i, _)| i).collect()
}

/// The log files under `dir`, three folders deep, through symlinks (a linked log folder):
/// each folder and file once, however many links lead to it.
fn collect_log_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    walk_log_files(dir, 0, &mut seen, &mut out);
    out
}

fn walk_log_files(dir: &Path, depth: usize, seen: &mut std::collections::HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
    if depth > 3 || !seen.insert(std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.is_dir() {
                walk_log_files(&path, depth + 1, seen, out);
            } else if meta.is_file() {
                let ext = path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase());
                if matches!(ext.as_deref(), Some("bin" | "log" | "tlog"))
                    && seen.insert(std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone()))
                {
                    out.push(path);
                }
            }
        }
    }
}

fn is_triage_msg(name: &str) -> bool {
    crate::diagnostics::SUMMARY_MESSAGES.contains(&name)
}

/// Logs read at once. Each is read whole into memory, so a card of large logs must not be
/// read on every core at the same time.
const SCAN_THREADS: usize = 3;

/// Scan `dir` (up to 3 subdirectories deep) in parallel for `.bin`, `.log`, and `.tlog` files.
pub fn scan_folder(dir: &Path, dialect: &tlog::Dialect) -> Vec<LogEntry> {
    let paths = collect_log_files(dir);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(SCAN_THREADS).build();
    let scan = || paths.into_par_iter().map(|p| scan_one(p, dialect)).collect::<Vec<_>>();
    let mut entries: Vec<LogEntry> = match pool {
        Ok(pool) => pool.install(scan),
        Err(_) => scan(),
    };
    entries.sort_by(|a, b| b.utc_start.cmp(&a.utc_start).then_with(|| a.name.cmp(&b.name)));
    entries
}

fn scan_one(path: PathBuf, dialect: &tlog::Dialect) -> LogEntry {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let size_bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
    let is_bin = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("bin"));
    let loaded = if is_bin {
        dataflash::parse_file_filtered(&path, is_triage_msg).map_err(anyhow::Error::from)
    } else {
        crate::load::load(&path, dialect)
    };
    match loaded {
        Ok(log) => {
            let vehicle = log.vehicle.label().to_string();
            let firmware = log.firmware.as_deref().map(format_firmware_title).unwrap_or_else(|| "—".into());
            let armed = log.events.iter().any(|e| e.kind == logcore::EventKind::Arm);
            let errors = log.events.iter().filter(|e| e.kind == logcore::EventKind::Error).count();
            let checks = crate::diagnostics::health_checks(&log);
            let health_errs = checks.iter().filter(|i| i.severity == crate::diagnostics::Severity::Error).count();
            let health_warns = checks.iter().filter(|i| i.severity == crate::diagnostics::Severity::Warn).count();
            let mut sum_lines: Vec<String> = checks
                .iter()
                .filter(|i| i.severity != crate::diagnostics::Severity::Ok)
                .map(|i| format!("{}: {}", i.category, i.summary))
                .collect();
            if sum_lines.is_empty() {
                sum_lines.push("No issues detected".into());
            }
            let health_summary = sum_lines.join("\n");
            let fl = crate::diagnostics::flight_summary(&log);
            let mut uniq_modes: Vec<String> = Vec::new();
            for m in &log.modes {
                if !uniq_modes.contains(&m.name) {
                    uniq_modes.push(m.name.clone());
                }
            }
            let modes = if uniq_modes.is_empty() {
                "—".into()
            } else if uniq_modes.len() > 5 {
                format!("{}…", uniq_modes[..5].join(", "))
            } else {
                uniq_modes.join(", ")
            };
            LogEntry {
                path,
                name,
                size_bytes,
                vehicle,
                firmware,
                utc_start: log.utc_start,
                duration_s: log.duration(),
                armed,
                errors,
                health_errs,
                health_warns,
                health_summary,
                modes,
                max_alt_m: fl.max_alt_m,
                distance_m: fl.distance_m,
                parse_err: None,
            }
        }
        Err(e) => {
            let msg = format!("{e:#}");
            LogEntry {
                path,
                name,
                size_bytes,
                vehicle: "—".into(),
                firmware: "—".into(),
                utc_start: None,
                duration_s: 0.0,
                armed: false,
                errors: 0,
                health_errs: 1,
                health_warns: 0,
                health_summary: msg.clone(),
                modes: "—".into(),
                max_alt_m: None,
                distance_m: 0.0,
                parse_err: Some(msg),
            }
        }
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let mut start_scan = None;
    let mut open_path = None;
    let lf = &mut st.log_finder;
    if !lf.initialized {
        lf.initialized = true;
        if lf.folder.is_none() {
            if let Some(dir) = st.settings.log_finder_dir.as_ref().filter(|p| p.is_dir()) {
                lf.folder = Some(dir.clone());
                start_scan = Some(dir.clone());
            }
        }
    }

    if let Some(rx) = &lf.job {
        match rx.try_recv() {
            Ok(Ok(entries)) => {
                lf.entries = entries;
                lf.rows = None;
                lf.job = None;
            }
            // A failed scan keeps the list it had, and says why.
            Ok(Err(e)) => {
                lf.job = None;
                st.notices.push((e, true));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => lf.job = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
    let busy = lf.job.is_some();

    let help = &mut st.help_request;
    ui.horizontal_wrapped(|ui| {
        crate::help::button(ui, "Log finder", help);
        // One scan at a time: a second would run alongside the first, not replace it.
        if ui.add_enabled(!busy, egui::Button::new("Choose folder…")).clicked() {
            let mut dlg = rfd::FileDialog::new();
            if let Some(dir) = lf.folder.as_ref().filter(|p| p.is_dir()) {
                dlg = dlg.set_directory(dir);
            }
            if let Some(dir) = dlg.pick_folder() {
                lf.folder = Some(dir.clone());
                st.settings.log_finder_dir = Some(dir.clone());
                start_scan = Some(dir);
            }
        }
        if ui.add_enabled(lf.folder.is_some() && !busy, egui::Button::new("Rescan")).clicked() {
            start_scan = lf.folder.clone();
        }
        if busy {
            ui.spinner();
            ui.label("Scanning…");
        }
        ui.separator();
        ui.add(egui::TextEdit::singleline(&mut lf.filter).hint_text("Filter (fuzzy, *, ?)").desired_width(160.0));
        ui.checkbox(&mut lf.only_armed, "Armed only");
        ui.checkbox(&mut lf.only_errors, "Health issues");
        ui.label("Sort:");
        egui::ComboBox::from_id_salt("logfinder-sort").width(82.0).selected_text(lf.sort_by.label()).show_ui(
            ui,
            |ui| {
                for s in SortBy::ALL {
                    ui.selectable_value(&mut lf.sort_by, s, s.label());
                }
            },
        );
    });

    if let Some(dir) = start_scan {
        let dialect = st.dialect.clone();
        let ctx = ui.ctx().clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let entries = crate::util::guarded("Log scan", || Ok(scan_folder(&dir, &dialect)));
            let _ = tx.send(entries);
            ctx.request_repaint();
        });
        lf.job = Some(rx);
    }

    let Some(folder) = &lf.folder else {
        ui.label(RichText::new("Choose a folder or SD card containing .bin, .log, or .tlog files.").weak());
        return;
    };

    // Filtered and sorted when something they depend on changes, not every frame.
    let key = RowsKey {
        filter: lf.filter.trim().to_string(),
        only_armed: lf.only_armed,
        only_errors: lf.only_errors,
        sort_by: lf.sort_by,
        scan: lf.entries.len(),
    };
    if lf.rows.as_ref().is_none_or(|(k, _)| *k != key) {
        let idx = filtered_rows(&lf.entries, &key);
        lf.rows = Some((key, idx));
    }
    let rows: Vec<&LogEntry> = lf.rows.as_ref().map_or(&[][..], |r| &r.1).iter().map(|&i| &lf.entries[i]).collect();

    ui.label(
        RichText::new(format!("{} — {} of {} logs", folder.display(), rows.len(), lf.entries.len())).small().weak(),
    );

    TableBuilder::new(ui)
        .striped(true)
        .column(Column::initial(160.0).resizable(true))
        .column(Column::initial(80.0).resizable(true))
        .column(Column::initial(140.0).resizable(true))
        .column(Column::initial(70.0))
        .column(Column::initial(150.0).resizable(true))
        .column(Column::initial(78.0))
        .column(Column::initial(110.0).resizable(true))
        .column(Column::remainder())
        .header(18.0, |mut h| {
            for col in ["File", "Health", "Date (UTC)", "Vehicle", "Modes", "Duration", "Alt / Dist", "Size"] {
                h.col(|ui| {
                    ui.strong(col);
                });
            }
        })
        .body(|body| {
            body.rows(18.0, rows.len(), |mut row| {
                let e = rows[row.index()];
                row.col(|ui| {
                    let hover = e.parse_err.as_deref().unwrap_or(e.firmware.as_str());
                    let r = ui.small_button(RichText::new(&e.name).monospace()).on_hover_text(hover);
                    if r.clicked() {
                        open_path = Some(e.path.clone());
                    }
                });
                row.col(|ui| {
                    let (label, col) = if e.health_errs > 0 {
                        let s = if e.health_warns > 0 {
                            format!("● {}E {}W", e.health_errs, e.health_warns)
                        } else {
                            format!("● {}E", e.health_errs)
                        };
                        (s, ui.visuals().error_fg_color)
                    } else if e.health_warns > 0 {
                        (format!("● {}W", e.health_warns), ui.visuals().warn_fg_color)
                    } else {
                        ("● OK".to_string(), egui::Color32::from_rgb(80, 200, 120))
                    };
                    ui.label(RichText::new(label).color(col).small().strong()).on_hover_text(&e.health_summary);
                });
                row.col(|ui| {
                    let s = e.utc_start.map(fmt_utc).unwrap_or_else(|| "—".into());
                    ui.label(RichText::new(s).monospace().small());
                });
                row.col(|ui| {
                    ui.label(&e.vehicle);
                });
                row.col(|ui| {
                    ui.label(RichText::new(&e.modes).small());
                });
                row.col(|ui| {
                    ui.label(RichText::new(fmt_time(e.duration_s)).monospace().small());
                });
                row.col(|ui| {
                    let mut parts = Vec::new();
                    if let Some(alt) = e.max_alt_m {
                        parts.push(format!("{alt:.0} m"));
                    }
                    if e.distance_m > 1.0 {
                        if e.distance_m >= 1000.0 {
                            parts.push(format!("{:.1} km", e.distance_m / 1000.0));
                        } else {
                            parts.push(format!("{:.0} m", e.distance_m));
                        }
                    }
                    let txt = if parts.is_empty() { "—".into() } else { parts.join(" · ") };
                    ui.label(RichText::new(txt).monospace().small());
                });
                row.col(|ui| {
                    ui.label(format!("{:.2} MB", e.size_bytes as f64 / 1e6));
                });
            });
        });

    if let Some(p) = open_path {
        st.open(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn symlinked_folders_are_walked_once() {
        let dir = std::env::temp_dir().join(format!("strake-log-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("2026-12")).unwrap();
        std::fs::write(dir.join("2026-12/a.bin"), b"x").unwrap();
        // A loop back to the top, and a second name for a folder.
        std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
        std::os::unix::fs::symlink(dir.join("2026-12"), dir.join("latest")).unwrap();
        let found = collect_log_files(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn scans_logs_and_ignores_other_files() {
        let dir = std::env::temp_dir().join(format!("strake-log-finder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_text = "\
FMT, 128, 89, FMT, BBnNZ, Type,Length,Name,Format,Columns
FMT, 129, 71, MSG, QZ, TimeUS,Message
FMT, 130, 12, EV, QB, TimeUS,Id
FMT, 131, 13, ERR, QBB, TimeUS,Subsys,ECode
MSG, 1000000, ArduCopter V4.5.7 (deadbeef)
EV, 5000000, 10
ERR, 8000000, 11, 2
";
        std::fs::write(dir.join("flight1.log"), log_text).unwrap();
        std::fs::write(dir.join("notes.txt"), "not a log").unwrap();
        let dialect = tlog::Dialect::bundled();
        let entries = scan_folder(&dir, dialect);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.name, "flight1.log");
        assert!(e.parse_err.is_none(), "{:?}", e.parse_err);
        assert_eq!(e.vehicle, "Copter");
        assert!(e.firmware.contains("4.5.7"));
        assert!(e.armed);
        assert_eq!(e.errors, 1);
        assert!(e.health_errs >= 1, "health_errs={}", e.health_errs);
        assert!(!e.health_summary.is_empty());
    }
}
