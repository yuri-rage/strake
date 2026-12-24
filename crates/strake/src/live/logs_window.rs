//! The Download logs dialog of a live log: the vehicle's DataFlash logs, to download as
//! .bin files over the link ([`super::download`]).

use super::download::{file_name, part_paths, Job, LogEntry, Status};
use crate::state::{AppState, LogId};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

/// The dialog's state: the log whose link it uses, and the logs ticked.
pub struct DownloadDialog {
    log: LogId,
    picked: BTreeSet<u16>,
    /// Downloads already opened (Open when done).
    opened: BTreeSet<PathBuf>,
}

impl DownloadDialog {
    /// For live log `log`; the list is asked for at once.
    pub fn new(st: &AppState, log: LogId) -> Self {
        if let Some(k) = st.logs.iter().find(|l| l.id == log).and_then(|l| l.live.as_ref()) {
            let mut d = super::download_lock(&k.downloads);
            if d.entries.is_none() && !d.busy() {
                d.want_list = true;
            }
        }
        DownloadDialog { log, picked: BTreeSet::new(), opened: BTreeSet::new() }
    }
}

/// Where downloads go: the folder chosen last, or `downloads` in the data folder.
fn download_dir(st: &AppState) -> Option<PathBuf> {
    st.settings.download_dir.clone().or_else(|| crate::dirs::data_dir().map(|d| d.join("downloads")))
}

/// `n` bytes, as a size: `812 kB`, `41.3 MB`.
fn size(n: f64) -> String {
    if n < 1e6 {
        format!("{:.0} kB", n / 1e3)
    } else if n < 1e9 {
        format!("{:.1} MB", n / 1e6)
    } else {
        format!("{:.2} GB", n / 1e9)
    }
}

/// A log's start, local time (`2026-12-19 12:27:17`); blank when the vehicle had no time.
fn when(e: &LogEntry) -> String {
    let name = file_name(e);
    match name.strip_suffix(".bin") {
        Some(s) if e.time_utc != 0 => {
            let (date, time) = s.split_once(' ').unwrap_or((s, ""));
            format!("{date} {}", time.replace('-', ":"))
        }
        _ => "—".into(),
    }
}

pub fn download_window(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut dlg) = st.download_dialog.take() else { return };
    // Gone when the log closes or its connection ends.
    let Some(l) = st.logs.iter().find(|l| l.id == dlg.log) else { return };
    let Some(k) = l.live.as_ref().filter(|k| k.running()) else { return };
    let shared = k.downloads.clone();
    let title = format!("Download logs · {}", l.name);
    let dir = download_dir(st);
    let mut choose_dir = false;
    let mut open: Vec<PathBuf> = Vec::new();
    let closed = crate::dialog::modal(ctx, "live-download", &title, 620.0, |ui| {
        crate::dialog::note(
            ui,
            "The vehicle's DataFlash logs, downloaded over this link as .bin files. ArduPilot sends them only \
             while disarmed. Strake sends only the log requests (LOG_REQUEST_LIST, _DATA, _END), no heartbeat. \
             A download stopped part way goes on from where it was when you download it again.",
        );
        let mut d = super::download_lock(&shared);
        if d.armed {
            ui.colored_label(ui.visuals().error_fg_color, "The vehicle is armed: it sends no logs until disarmed.");
        }
        let busy = d.busy();
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Refresh list")).clicked() {
                d.want_list = true;
            }
            if d.listing {
                ui.spinner();
                ui.label("Listing…");
            } else if let Some(n) = &d.list_note {
                ui.colored_label(ui.visuals().warn_fg_color, n);
            }
        });
        let entries = d.entries.clone().unwrap_or_default();
        if d.entries.is_some() && entries.is_empty() {
            crate::dialog::note(ui, "The vehicle has no logs.");
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.45).max(160.0)).show(ui, |ui| {
            egui::Grid::new("live-download-grid").striped(true).num_columns(5).show(ui, |ui| {
                ui.label("");
                ui.label(egui::RichText::new("Log").strong());
                ui.label(egui::RichText::new("Started").strong());
                ui.label(egui::RichText::new("Size").strong());
                ui.label(egui::RichText::new("Download").strong());
                ui.end_row();
                // Newest first: the flight just flown is the one usually wanted.
                for e in entries.iter().rev() {
                    let mut on = dlg.picked.contains(&e.id);
                    if ui.checkbox(&mut on, "").on_hover_text(format!("Log {}", e.id)).changed() {
                        if on {
                            dlg.picked.insert(e.id);
                        } else {
                            dlg.picked.remove(&e.id);
                        }
                    }
                    ui.label(e.id.to_string());
                    ui.label(when(e));
                    ui.label(size(e.size as f64));
                    match d.jobs.iter().rev().find(|j| j.entry.id == e.id) {
                        Some(j) => status(ui, j, &mut open),
                        None => {
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label("Save to:");
            match &dir {
                Some(p) => ui.label(egui::RichText::new(p.display().to_string()).monospace()),
                None => ui.colored_label(ui.visuals().error_fg_color, "no folder"),
            };
            if ui.button("Choose…").clicked() {
                choose_dir = true;
            }
        });
        let mut open_when_done = st.settings.open_downloads;
        if ui
            .checkbox(&mut open_when_done, "Open each log when it has downloaded")
            .on_hover_text("Opens it beside the live log, as File → Open would")
            .changed()
        {
            st.settings.open_downloads = open_when_done;
        }
        let queue = |d: &mut super::download::Downloads, ids: &[u16]| {
            let Some(dir) = &dir else { return };
            for id in ids {
                let Some(e) = entries.iter().find(|e| e.id == *id) else { continue };
                let running = d
                    .jobs
                    .iter()
                    .any(|j| j.entry.id == *id && matches!(j.status, Status::Queued | Status::Running { .. }));
                if !running {
                    d.jobs.push(Job { entry: *e, path: dir.join(file_name(e)), status: Status::Queued });
                }
            }
        };
        let picked: Vec<u16> = dlg.picked.iter().copied().collect();
        crate::dialog::buttons(ui, |ui| {
            // (laid out right to left)
            if busy && ui.button("Stop").on_hover_text("Stop downloading; what came is kept to go on from").clicked() {
                d.cancel = true;
            }
            let newest = entries.last().map(|e| e.id);
            let can = dir.is_some() && !d.armed;
            if ui.add_enabled(can && newest.is_some(), egui::Button::new("Download newest")).clicked() {
                queue(&mut d, &[newest.unwrap()]);
            }
            let label = format!("Download {} ticked", picked.len());
            if ui.add_enabled(can && !picked.is_empty(), egui::Button::new(label)).clicked() {
                queue(&mut d, &picked);
            }
        });
        if busy {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        // Finished downloads to open.
        if st.settings.open_downloads {
            for j in &d.jobs {
                if let Status::Done(p) = &j.status {
                    if dlg.opened.insert(p.clone()) {
                        open.push(p.clone());
                    }
                }
            }
        }
    });
    if choose_dir {
        let mut pick = rfd::FileDialog::new();
        if let Some(d) = &dir {
            pick = pick.set_directory(d);
        }
        if let Some(d) = pick.pick_folder() {
            st.settings.download_dir = Some(d);
        }
    }
    for p in open {
        st.open(p);
    }
    if !closed {
        st.download_dialog = Some(dlg);
    }
}

/// A download's state in its row: a progress bar while running, then where it went.
fn status(ui: &mut egui::Ui, j: &Job, open: &mut Vec<PathBuf>) {
    match &j.status {
        Status::Queued => {
            ui.label("waiting");
        }
        Status::Running { done, rate } => {
            let total = j.entry.size.max(1) as f64;
            let left = if *rate > 0.0 { (total - *done as f64).max(0.0) / rate } else { f64::NAN };
            let left = if left.is_finite() { format!(", {} left", crate::util::fmt_time(left)) } else { String::new() };
            let text = format!("{} at {}/s{left}", size(*done as f64), size(*rate));
            ui.add(egui::ProgressBar::new((*done as f64 / total) as f32).desired_width(240.0).text(text));
        }
        Status::Done(p) => {
            ui.horizontal(|ui| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.label(format!("saved as {name}")).on_hover_text(p.display().to_string());
                if ui.small_button("Open").clicked() {
                    open.push(p.clone());
                }
            });
        }
        Status::Failed(e) => {
            ui.colored_label(ui.visuals().error_fg_color, "failed").on_hover_text(e);
        }
        Status::Stopped => {
            let kept = part_paths(&j.path).0.exists();
            ui.label(if kept { "stopped (download again to go on)" } else { "stopped" });
        }
    }
}
