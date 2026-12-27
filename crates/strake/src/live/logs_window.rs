//! The Download logs dialog of a live log: the vehicle's DataFlash logs, to download as
//! .bin files over the link, or delete from it ([`super::download`]).

use super::download::{file_name, Auto, Job, LogEntry, Method, Speeds, Status, Via};
use crate::state::{AppState, LogId};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

/// The dialog's state: the log whose link it uses, the logs ticked, and a deletion waiting
/// to be confirmed.
pub struct DownloadDialog {
    log: LogId,
    picked: BTreeSet<u16>,
    /// The log ticked or cleared last: Shift+click does the same to those between.
    anchor: Option<u16>,
    confirm_delete: Option<Vec<u16>>,
    /// Erase all logs (a flash chip's) waits to be confirmed.
    confirm_erase: bool,
}

impl DownloadDialog {
    /// The live log whose link it uses.
    pub fn log(&self) -> LogId {
        self.log
    }

    /// For live log `log`; the list is asked for at once.
    pub fn new(st: &AppState, log: LogId) -> Self {
        if let Some(k) = st.logs.iter().find(|l| l.id == log).and_then(|l| l.live.as_ref()) {
            let mut d = super::download_lock(&k.downloads);
            if d.entries.is_none() && !d.busy() {
                d.want_list = true;
            }
            d.want_board = true;
        }
        DownloadDialog { log, picked: BTreeSet::new(), anchor: None, confirm_delete: None, confirm_erase: false }
    }
}

/// Where downloads go: the folder chosen last, or `downloads` in the data folder.
pub fn download_dir(st: &AppState) -> Option<PathBuf> {
    st.settings.download_dir.clone().or_else(|| crate::dirs::data_dir().map(|d| d.join("downloads")))
}

/// Where downloads go and what happens to them, in the Download logs dialog and in
/// Preferences: true when Choose… was clicked (see [`choose_download_dir`]).
pub fn download_options(ui: &mut egui::Ui, set: &mut crate::state::Settings, dir: Option<&std::path::Path>) -> bool {
    let mut choose = false;
    ui.horizontal(|ui| {
        ui.label("Save to:");
        match dir {
            Some(p) => ui.label(egui::RichText::new(p.display().to_string()).monospace()),
            None => ui.colored_label(ui.visuals().error_fg_color, "no folder"),
        };
        choose = ui.button("Choose…").clicked();
    });
    ui.checkbox(&mut set.open_downloads, "Open each log when it has downloaded")
        .on_hover_text("Opens it beside the live log, as File → Open would");
    ui.checkbox(&mut set.auto_download, "Download new logs when a vehicle connects").on_hover_text(
        "Each time a vehicle connects, and for those connected when you turn it on, download its logs that \
         the folder (and its folders) doesn't have yet. \
         A log counts as there if a file has its size and the name Strake gives it. A log still being written \
         is left out. These logs aren't opened: a notice says what is downloading",
    );
    ui.indent("auto-download", |ui| {
        ui.add_enabled(
            set.auto_download,
            egui::Checkbox::new(&mut set.auto_download_newer, "Only logs newer than the last one downloaded from that vehicle"),
        )
        .on_hover_text("The newest log in the vehicle's own folders (those ending in its ID's code, one for each firmware) marks the last one downloaded. Older logs on the vehicle are left alone");
    });
    choose
}

/// Ask for the folder downloads go to.
pub fn choose_download_dir(st: &mut AppState) {
    let mut pick = rfd::FileDialog::new();
    if let Some(d) = download_dir(st) {
        pick = pick.set_directory(d);
    }
    if let Some(d) = pick.pick_folder() {
        st.settings.download_dir = Some(d);
    }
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

/// A log's time, local (`2026-12-19 12:27:17`); a dash when the vehicle had none.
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

/// Every frame, whether the dialog is open or not: open the logs that have finished
/// downloading, once each, when the setting says to; and tell of each download's end in a
/// notice while its dialog is closed (open, its row shows it).
pub fn open_finished(st: &mut AppState) {
    let shown = st.download_dialog.as_ref().map(DownloadDialog::log);
    let mut open = Vec::new();
    let mut notices = Vec::new();
    for l in &st.logs {
        let Some(k) = &l.live else { continue };
        let mut d = super::download_lock(&k.downloads);
        for j in &mut d.jobs {
            if let Status::Done(p) = &j.status {
                if st.settings.open_downloads && !j.opened {
                    j.opened = true;
                    open.push(p.clone());
                }
            }
            if j.told {
                continue;
            }
            let notice = match &j.status {
                // (an automatic download's end is told only if it failed)
                Status::Done(_) if j.auto => {
                    j.told = true;
                    None
                }
                Status::Done(p) => Some((format!("Downloaded log {} as {}", j.entry.id, p.display()), false)),
                Status::Failed(e) => Some((format!("Log {} didn't download: {e}", j.entry.id), true)),
                _ => None,
            };
            if let Some(n) = notice {
                j.told = true;
                if shown != Some(l.id) {
                    notices.push(n);
                }
            }
        }
    }
    st.notices.extend(notices);
    for p in open {
        st.open(p);
    }
}

/// How long Download new logs on connecting waits between its two listings: a log still
/// being written grows in that time.
const AUTO_RELIST: Duration = Duration::from_secs(3);

/// Every frame: Download new logs on connecting (the preference), for each live connection
/// once: the vehicle's logs listed twice (see [`Auto`]), then those the download folder
/// doesn't have queued, newest first, and a notice says so.
pub fn auto_download(st: &mut AppState, ctx: &egui::Context) {
    if !st.settings.auto_download {
        // Turned on again, it starts over for the vehicles connected then.
        for k in st.logs.iter().filter_map(|l| l.live.as_ref().filter(|k| k.running())) {
            super::download_lock(&k.downloads).auto = Auto::Idle;
        }
        return;
    }
    let Some(dir) = download_dir(st) else { return };
    let newer_only = st.settings.auto_download_newer;
    let mut notices = Vec::new();
    for l in &st.logs {
        let Some(k) = l.live.as_ref().filter(|k| k.running()) else { continue };
        let mut d = super::download_lock(&k.downloads);
        // (the link thread moves it on: the next step is looked for shortly)
        if !matches!(d.auto, Auto::Done) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        // (nothing else under way: the link works out how to reach the logs as it lists)
        if d.busy() {
            continue;
        }
        d.auto = match std::mem::take(&mut d.auto) {
            Auto::Idle => {
                d.want_list = true;
                d.want_board = true;
                Auto::First
            }
            // (a listing that failed, left logs out or was stopped: nothing queued from it)
            Auto::First | Auto::Second(_) if d.list_note.is_some() || d.entries.is_none() => {
                if let Some(why) = &d.list_note {
                    notices.push((format!("New logs from {} weren't downloaded: {why}", l.name), true));
                }
                Auto::Done
            }
            Auto::First => Auto::Wait(std::time::Instant::now(), d.entries.clone().unwrap_or_default()),
            Auto::Wait(t, before) if t.elapsed() < AUTO_RELIST => {
                ctx.request_repaint_after(AUTO_RELIST.saturating_sub(t.elapsed()));
                Auto::Wait(t, before)
            }
            Auto::Wait(_, before) => {
                // (the first listing's logs cleared, so they can't pass for the second's)
                d.entries = None;
                d.want_list = true;
                Auto::Second(before)
            }
            // (each vehicle's logs go in its board's folder, once that is known)
            Auto::Second(before) if !d.board_settled() => Auto::Second(before),
            Auto::Second(before) => {
                let now = d.entries.clone().unwrap_or_default();
                let to = d.vehicle_dir(&dir);
                let all = super::download::present(&dir, 3);
                // (the vehicle's own folders: one for each firmware it had)
                let own = newer_only.then(|| {
                    d.vehicle_dirs(&dir).iter().flat_map(|v| super::download::present(v, 0)).collect::<Vec<_>>()
                });
                let (new, writing) = super::download::missing(&before, &now, &all, own.as_deref());
                for e in &new {
                    if !d.jobs.iter().any(|j| j.entry == *e && !matches!(j.status, Status::Failed(_))) {
                        d.jobs.push(Job::auto(e.clone(), to.join(file_name(e))));
                    }
                }
                let still =
                    writing.map(|w| format!(" (log {} is still being written: left out)", w.id)).unwrap_or_default();
                if !new.is_empty() {
                    let logs = if new.len() == 1 { "new log" } else { "new logs" };
                    notices.push((
                        format!("Downloading {} {logs} from {} into {}{still}", new.len(), l.name, to.display()),
                        false,
                    ));
                }
                Auto::Done
            }
            Auto::Done => Auto::Done,
        };
    }
    st.notices.extend(notices);
}

/// The status bar's line while logs download with their dialog closed: the one under way
/// and how far, the others waiting; and the live log to open the dialog of.
pub fn download_badge(st: &AppState) -> Option<(String, LogId)> {
    let shown = st.download_dialog.as_ref().map(DownloadDialog::log);
    for l in st.logs.iter().filter(|l| Some(l.id) != shown) {
        let Some(k) = &l.live else { continue };
        let d = super::download_lock(&k.downloads);
        let waiting = d.jobs.iter().filter(|j| j.status == Status::Queued).count();
        let more = if waiting > 0 { format!(" (and {waiting} waiting)") } else { String::new() };
        for j in &d.jobs {
            // (of the size now: a log still being written grows)
            if let Status::Running { done, size, .. } = j.status {
                let pct = 100.0 * done as f64 / size.max(1) as f64;
                return Some((format!("Downloading log {}: {pct:.0}%{more}", j.entry.id), l.id));
            }
        }
        if waiting > 0 {
            let logs = if waiting == 1 { "log" } else { "logs" };
            return Some((format!("{waiting} {logs} waiting to download"), l.id));
        }
    }
    None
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
    let closed = crate::dialog::modal(ctx, "live-download", &title, 640.0, |ui| {
        let mut d = super::download_lock(&shared);
        let chip = d.via == Some(Via::LogRequest);
        crate::dialog::note(
            ui,
            if d.via.is_none() {
                "Reading LOG_BACKEND_TYPE, which says whether the vehicle keeps its DataFlash logs on an SD card \
                 (downloaded by MAVLink FTP) or on a flash chip (by LOG_REQUEST messages)."
            } else if chip {
                "The vehicle's DataFlash logs on its flash chip (LOG_BACKEND_TYPE is Block), downloaded over this \
                 link as .bin files by LOG_REQUEST messages. A flash chip's logs can only be erased all at once. \
                 The vehicle answers only while disarmed, and logs nothing while Strake lists or downloads. \
                 Strake sends no heartbeat. A download stopped part way goes on from where it was when you \
                 download it again."
            } else {
                "The vehicle's DataFlash logs on its SD card, downloaded over this link as .bin files by MAVLink \
                 FTP, or deleted from it one by one. Strake downloads and deletes only while the vehicle is \
                 disarmed, and sends only FTP requests, no heartbeat. A download stopped part way goes on from \
                 where it was when you download it again."
            },
        );
        if d.armed {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                if chip {
                    "The vehicle is armed: listing, downloads and erasing wait until it is disarmed."
                } else {
                    "The vehicle is armed: downloads and deletions wait until it is disarmed."
                },
            );
        }
        let busy = d.busy();
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Refresh list")).clicked() {
                d.want_list = true;
            }
            if d.listing {
                ui.spinner();
                ui.label("Listing…");
            } else if d.deleting {
                ui.spinner();
                ui.label(if chip { "Erasing the flash chip…" } else { "Deleting…" });
            } else if let Some(n) = &d.list_note {
                ui.colored_label(ui.visuals().warn_fg_color, n);
            } else if let Some(folder) = &d.dir {
                ui.label(egui::RichText::new(format!("in {folder}")).weak());
            } else if chip && d.entries.is_some() {
                ui.label(egui::RichText::new("on the flash chip, numbered oldest first").weak());
            }
        });
        let entries = d.entries.clone().unwrap_or_default();
        if d.entries.is_some() && entries.is_empty() {
            crate::dialog::note(ui, "The vehicle has no logs.");
        }
        // Ticks of logs no longer there (deleted) go.
        dlg.picked.retain(|id| entries.iter().any(|e| e.id == *id));
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.45).max(160.0)).show(ui, |ui| {
            egui::Grid::new("live-download-grid").striped(true).num_columns(5).show(ui, |ui| {
                // Every log ticked, none, or some.
                let ids: Vec<u16> = entries.iter().map(|e| e.id).collect();
                let n = ids.iter().filter(|id| dlg.picked.contains(id)).count();
                let mut all = n > 0 && n == ids.len();
                let some = n > 0 && !all;
                let r = ui
                    .add_enabled(!ids.is_empty(), egui::Checkbox::without_text(&mut all).indeterminate(some))
                    .on_hover_text("Tick every log, or none");
                if r.changed() {
                    if all {
                        dlg.picked.extend(&ids);
                    } else {
                        dlg.picked.clear();
                    }
                    dlg.anchor = None;
                }
                ui.label(egui::RichText::new("Log").strong());
                ui.label(egui::RichText::new("Time").strong())
                    .on_hover_text("When the vehicle last wrote to it, local time");
                ui.label(egui::RichText::new("Size").strong());
                ui.label(egui::RichText::new("Download").strong());
                ui.end_row();
                // Newest first: the flight just flown is the one usually wanted.
                for e in entries.iter().rev() {
                    let mut on = dlg.picked.contains(&e.id);
                    let r = ui
                        .checkbox(&mut on, "")
                        .on_hover_text(format!("Log {} (Shift+click: those between too)", e.id));
                    if r.changed() {
                        let shift = ui.input(|i| i.modifiers.shift);
                        let span = dlg.anchor.filter(|_| shift).map_or(e.id..=e.id, |a| a.min(e.id)..=a.max(e.id));
                        for id in entries.iter().map(|x| x.id).filter(|id| span.contains(id)) {
                            if on {
                                dlg.picked.insert(id);
                            } else {
                                dlg.picked.remove(&id);
                            }
                        }
                        dlg.anchor = Some(e.id);
                    }
                    ui.label(e.id.to_string());
                    ui.label(when(e));
                    ui.label(size(e.size as f64));
                    // The same log, not only the same number: a flash chip's logs are numbered
                    // by place, which another log takes once the chip wraps or is erased.
                    match d.jobs.iter().rev().find(|j| j.entry == *e) {
                        Some(j) => status(ui, j, &mut open),
                        None => {
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
            });
        });
        choose_dir |= download_options(ui, &mut st.settings, dir.as_deref());
        if let Some(b) = &d.board {
            ui.label(egui::RichText::new(format!("This vehicle's logs go in the folder {}", b.path().display())).weak()).on_hover_text(
                "Board, firmware version, and a short code made from the board's unique ID, which tells vehicles of the same type apart",
            );
        }
        let queue = |d: &mut super::download::Downloads, ids: &[u16]| {
            let Some(dir) = &dir else { return };
            let dir = d.vehicle_dir(dir);
            for id in ids {
                let Some(e) = entries.iter().find(|e| e.id == *id) else { continue };
                let running =
                    d.jobs.iter().any(|j| j.entry == *e && matches!(j.status, Status::Queued | Status::Running { .. }));
                if !running {
                    d.jobs.push(Job::new(e.clone(), dir.join(file_name(e))));
                }
            }
        };
        let picked: Vec<u16> = dlg.picked.iter().copied().collect();
        // The newest log may be the one ArduPilot is writing: never deleted from here.
        let newest = entries.last().map(|e| e.id);
        let deletable: Vec<u16> = picked.iter().copied().filter(|id| Some(*id) != newest).collect();
        if dlg.confirm_erase {
            let mut answer = None;
            ui.separator();
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "Erase all {} logs from the vehicle's flash chip? This can't be undone. Logs not downloaded \
                     yet are lost.",
                    entries.len()
                ),
            );
            crate::dialog::buttons(ui, |ui| {
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
                let erase = ui
                    .add_enabled(!d.armed && !busy, egui::Button::new("Erase all"))
                    .on_disabled_hover_text("Wait until the vehicle is disarmed and nothing is under way");
                if erase.clicked() {
                    answer = Some(true);
                }
            });
            match answer {
                Some(true) => {
                    d.erase = true;
                    dlg.confirm_erase = false;
                }
                Some(false) => dlg.confirm_erase = false,
                None => {}
            }
        } else if let Some(ids) = &dlg.confirm_delete {
            let mut answer = None;
            ui.separator();
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "Delete {} from the vehicle? This can't be undone. Logs not downloaded yet are lost.",
                    list(ids)
                ),
            );
            crate::dialog::buttons(ui, |ui| {
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
                let del = ui
                    .add_enabled(!d.armed, egui::Button::new("Delete"))
                    .on_disabled_hover_text("The vehicle is armed: logs are deleted only while it is disarmed");
                if del.clicked() {
                    answer = Some(true);
                }
            });
            match answer {
                Some(true) => {
                    d.delete.extend(ids.iter().copied());
                    dlg.confirm_delete = None;
                }
                Some(false) => dlg.confirm_delete = None,
                None => {}
            }
        } else {
            crate::dialog::buttons(ui, |ui| {
                // (laid out right to left)
                if busy {
                    // Discarding is for downloads (not a listing or deletion under way).
                    let downloading =
                        d.jobs.iter().any(|j| matches!(j.status, Status::Queued | Status::Running { .. }));
                    if downloading
                        && ui
                            .button("Stop and discard")
                            .on_hover_text("Stop downloading, and delete the partial files (.part)")
                            .clicked()
                    {
                        d.cancel = Some(true);
                    }
                    let what = if downloading {
                        "Stop downloading; what came is kept to go on from"
                    } else if d.listing || d.want_list {
                        // (asked for, or under way: busy counts both)
                        "Stop listing the vehicle's logs"
                    } else if chip {
                        "Stop waiting for the erase to end (the vehicle finishes it)"
                    } else {
                        "Stop deleting; the logs deleted already stay deleted"
                    };
                    if ui.button("Stop").on_hover_text(what).clicked() {
                        d.cancel = Some(false);
                    }
                }
                // (the board names the vehicle's folder: a second or two after connecting)
                let can = dir.is_some() && !d.armed && d.board_settled();
                let why = if d.armed {
                    "The vehicle is armed: logs download only while it is disarmed"
                } else if !d.board_settled() {
                    "Waiting for the vehicle's board, which names its folder"
                } else {
                    "Choose a download folder"
                };
                let b = ui.add_enabled(can && newest.is_some(), egui::Button::new("Download newest"));
                if b.on_disabled_hover_text(why).clicked() {
                    queue(&mut d, &[newest.unwrap()]);
                }
                let label = format!("Download {} ticked", picked.len());
                let b = ui.add_enabled(can && !picked.is_empty(), egui::Button::new(label));
                if b.on_disabled_hover_text(why).clicked() {
                    queue(&mut d, &picked);
                }
                if chip {
                    let why = if d.armed {
                        "The vehicle is armed: logs are erased only while it is disarmed"
                    } else if busy {
                        "Wait for what is under way to end, or stop it"
                    } else {
                        "The vehicle has no logs"
                    };
                    let erase = ui
                        .add_enabled(!d.armed && !busy && !entries.is_empty(), egui::Button::new("Erase all logs…"))
                        .on_hover_text(
                            "Erase every log on the vehicle's flash chip (LOG_ERASE): a flash chip can't delete \
                             logs one by one",
                        )
                        .on_disabled_hover_text(why);
                    if erase.clicked() {
                        dlg.confirm_erase = true;
                    }
                    return;
                }
                let label = format!("Delete {} ticked…", deletable.len());
                let why = if d.armed {
                    "The vehicle is armed: logs are deleted only while it is disarmed"
                } else if busy {
                    "Wait for what is under way to end, or stop it"
                } else if picked.is_empty() {
                    "Tick the logs to delete"
                } else {
                    "The newest log isn't deleted from here: ArduPilot may still be writing it"
                };
                let del = ui
                    .add_enabled(!d.armed && !busy && !deletable.is_empty(), egui::Button::new(label))
                    .on_hover_text(
                        "Delete the ticked logs from the vehicle, each on its own (the newest is left: ArduPilot \
                         may still be writing it)",
                    )
                    .on_disabled_hover_text(why);
                if del.clicked() {
                    dlg.confirm_delete = Some(deletable.clone());
                }
            });
        }
        if busy {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    });
    if choose_dir {
        choose_download_dir(st);
    }
    for p in open {
        st.open(p);
    }
    if !closed {
        st.download_dialog = Some(dlg);
    }
}

/// Log numbers, in words: `log 4`, `logs 4, 7 and 9`.
fn list(ids: &[u16]) -> String {
    let s: Vec<String> = ids.iter().map(u16::to_string).collect();
    match s.as_slice() {
        [one] => format!("log {one}"),
        [rest @ .., last] => format!("logs {} and {last}", rest.join(", ")),
        [] => "no logs".into(),
    }
}

/// What a download measured of the link, in words: each way's speed, and the one in use.
fn speeds(s: &Speeds) -> String {
    let speed = |v: Option<f64>| v.map_or("not measured yet".to_string(), |v| format!("{}/s", size(v)));
    let reads = match s.round_trip {
        Some(rt) => format!(" ({:.0} out at once, {:.0} ms round trip)", s.window.floor(), rt * 1000.0),
        None => String::new(),
    };
    let using = match s.using {
        Method::Bursts => "Using now: bursts\n",
        Method::Reads => "Using now: reads\n",
        Method::Other => "",
    };
    format!(
        "Bursts: {} ({} packets each)\nReads: {}{reads}\n{using}Arrived by bursts: {}, by reads: {}\n\n\
         Strake times both on the link and asks for the missing parts the quicker way.",
        speed(s.bursts),
        s.burst_len,
        speed(s.reads),
        size(s.by_bursts as f64),
        size(s.by_reads as f64),
    )
}

/// A download's state in its row: a progress bar while running, then where it went.
fn status(ui: &mut egui::Ui, j: &Job, open: &mut Vec<PathBuf>) {
    match &j.status {
        Status::Queued => {
            ui.label("waiting");
        }
        Status::Running { done, size: whole, rate } => {
            let total = (*whole).max(1) as f64;
            let left = if *rate > 0.0 { (total - *done as f64).max(0.0) / rate } else { f64::NAN };
            let left = if left.is_finite() { format!(", {} left", crate::util::fmt_time(left)) } else { String::new() };
            let text = format!("{} at {}/s{left}", size(*done as f64), size(*rate));
            let r = ui.add(egui::ProgressBar::new((*done as f64 / total) as f32).desired_width(240.0).text(text));
            if let Some(s) = &j.speeds {
                r.on_hover_text(speeds(s));
            }
        }
        Status::Done(p) => {
            ui.horizontal(|ui| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let mut tip = p.display().to_string();
                if let Some(s) = &j.speeds {
                    tip = format!("{tip}\n\n{}", speeds(s));
                }
                ui.label(format!("saved as {name}")).on_hover_text(tip);
                if ui.small_button("Open").clicked() {
                    open.push(p.clone());
                }
            });
        }
        Status::Failed(e) => {
            ui.colored_label(ui.visuals().error_fg_color, "failed").on_hover_text(e);
        }
        Status::Stopped { kept } => {
            ui.label(if *kept { "stopped (download again to go on)" } else { "stopped" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the dialog closed, the status bar shows a download under way, and a notice
    /// tells of each one's end, once; with the dialog open, its row does instead.
    #[test]
    fn downloads_are_told_with_the_dialog_closed() {
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        st.settings.open_downloads = false;
        let mut l = crate::state::LoadedLog::new(logcore::Log::new(logcore::LogFormat::Tlog), 7);
        l.live = Some(crate::live::Link::idle());
        let shared = l.live.as_ref().unwrap().downloads.clone();
        st.logs.push(l);
        let entry = |id| LogEntry { id, time_utc: 0, size: 1000, path: format!("/APM/LOGS/{id}.BIN") };
        {
            let mut d = super::super::download_lock(&shared);
            let mut a = Job::new(entry(3), "3.bin".into());
            // (log 3 has grown to 1250 bytes since it was listed)
            a.status = Status::Running { done: 250, size: 1250, rate: 100.0 };
            d.jobs = vec![a, Job::new(entry(4), "4.bin".into())];
        }
        assert_eq!(download_badge(&st), Some(("Downloading log 3: 20% (and 1 waiting)".into(), 7)));
        st.download_dialog = Some(DownloadDialog {
            log: 7,
            picked: BTreeSet::new(),
            anchor: None,
            confirm_delete: None,
            confirm_erase: false,
        });
        assert_eq!(download_badge(&st), None, "the dialog shows it");
        st.download_dialog = None;
        {
            let mut d = super::super::download_lock(&shared);
            d.jobs[0].status = Status::Done("3.bin".into());
            d.jobs[1].status = Status::Failed("the link dropped".into());
        }
        open_finished(&mut st);
        open_finished(&mut st);
        let told: Vec<&str> = st.notices.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(told, ["Downloaded log 3 as 3.bin", "Log 4 didn't download: the link dropped"], "once each");
        assert_eq!(download_badge(&st), None);
    }

    /// A second listing that fails queues nothing (the first's logs can't pass for it, so
    /// the log being written isn't taken), and says why. Turning the preference on starts
    /// it for the vehicles already connected.
    #[test]
    fn a_failed_second_listing_queues_nothing() {
        let dir = std::env::temp_dir().join(format!("strake-auto-fail-{}", std::process::id()));
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        st.settings.download_dir = Some(dir.clone());
        let link = || {
            let mut l = crate::state::LoadedLog::new(logcore::Log::new(logcore::LogFormat::Tlog), 7);
            l.live = Some(crate::live::Link::idle());
            l
        };
        let ctx = egui::Context::default();
        // Connected with it off, then turned on: listed at once. Turned off and on after it
        // finished: listed again.
        st.logs.push(link());
        let before_on = st.logs[0].live.as_ref().unwrap().downloads.clone();
        auto_download(&mut st, &ctx);
        assert!(!super::super::download_lock(&before_on).want_list, "not while off");
        st.settings.auto_download = true;
        auto_download(&mut st, &ctx);
        assert!(super::super::download_lock(&before_on).want_list, "listed on turning it on");
        super::super::download_lock(&before_on).want_list = false;
        super::super::download_lock(&before_on).auto = Auto::Done;
        st.settings.auto_download = false;
        auto_download(&mut st, &ctx);
        st.settings.auto_download = true;
        auto_download(&mut st, &ctx);
        assert!(super::super::download_lock(&before_on).want_list, "again after off and on");
        st.logs.clear();
        // A vehicle that connects with it on.
        st.logs.push(link());
        let shared = st.logs[0].live.as_ref().unwrap().downloads.clone();
        let entry = |id, size| LogEntry { id, time_utc: 0, size, path: format!("/APM/LOGS/{id}.BIN") };
        auto_download(&mut st, &ctx);
        {
            let mut d = super::super::download_lock(&shared);
            assert!(d.want_list);
            d.want_list = false;
            d.entries = Some(vec![entry(1, 1000), entry(2, 500)]);
        }
        auto_download(&mut st, &ctx);
        {
            let mut d = super::super::download_lock(&shared);
            let Auto::Wait(_, before) = std::mem::take(&mut d.auto) else { panic!("waiting") };
            d.auto = Auto::Wait(std::time::Instant::now() - AUTO_RELIST, before);
        }
        auto_download(&mut st, &ctx);
        {
            let mut d = super::super::download_lock(&shared);
            assert!(d.want_list && d.entries.is_none(), "listed again, the first's logs cleared");
            d.want_list = false;
            d.list_note = Some("The vehicle didn't answer".into());
            d.board_unknown = true;
        }
        auto_download(&mut st, &ctx);
        let d = super::super::download_lock(&shared);
        assert!(d.jobs.is_empty());
        assert_eq!(d.auto, Auto::Done);
        drop(d);
        assert_eq!(
            st.notices.last().map(|n| n.0.as_str()),
            Some("New logs from log weren't downloaded: The vehicle didn't answer")
        );
    }

    /// Download new logs when a vehicle connects: listed twice, then the logs the folder
    /// lacks queued, newest first, but the one still being written; once a connection.
    #[test]
    fn new_logs_download_once_on_connecting() {
        let dir = std::env::temp_dir().join(format!("strake-auto-download-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("older")).unwrap();
        // Log 1 is there (in a folder below); log 2's file is short of its size.
        std::fs::write(dir.join("older").join("log 1.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("log 2.bin"), vec![0u8; 999]).unwrap();
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        st.settings.auto_download = true;
        st.settings.download_dir = Some(dir.clone());
        let mut l = crate::state::LoadedLog::new(logcore::Log::new(logcore::LogFormat::Tlog), 7);
        l.live = Some(crate::live::Link::idle());
        let shared = l.live.as_ref().unwrap().downloads.clone();
        st.logs.push(l);
        let ctx = egui::Context::default();
        let entry = |id, size| LogEntry { id, time_utc: 0, size, path: format!("/APM/LOGS/{id}.BIN") };
        let listed = |logs: Vec<LogEntry>| {
            let mut d = super::super::download_lock(&shared);
            assert!(d.want_list, "a listing asked for");
            d.want_list = false;
            d.entries = Some(logs);
        };
        // A fresh link: how the logs are reached isn't known until a listing asks.
        assert_eq!(super::super::download_lock(&shared).via, None);
        auto_download(&mut st, &ctx);
        // (the vehicle's board, asked for, isn't known yet: its logs wait for it)
        listed(vec![entry(1, 1000), entry(2, 1000), entry(3, 1000), entry(4, 500)]);
        auto_download(&mut st, &ctx);
        // Waiting a few seconds for the second listing.
        auto_download(&mut st, &ctx);
        {
            let mut d = super::super::download_lock(&shared);
            assert!(!d.want_list);
            let Auto::Wait(_, before) = std::mem::take(&mut d.auto) else { panic!("waiting") };
            d.auto = Auto::Wait(std::time::Instant::now() - AUTO_RELIST, before);
        }
        auto_download(&mut st, &ctx);
        // Log 4 grew meanwhile: ArduPilot is writing it.
        listed(vec![entry(1, 1000), entry(2, 1000), entry(3, 1000), entry(4, 800)]);
        auto_download(&mut st, &ctx);
        assert!(super::super::download_lock(&shared).jobs.is_empty(), "waiting for the board's ID");
        {
            let mut d = super::super::download_lock(&shared);
            assert!(d.want_board);
            d.board = Some(super::super::download::Board {
                uid: vec![1; 12],
                version: 0x0407_03FF,
                apj: 140,
                name: Some("CubeOrange".into()),
                kind: logcore::VehicleType::Plane,
            });
        }
        auto_download(&mut st, &ctx);
        auto_download(&mut st, &ctx);
        let d = super::super::download_lock(&shared);
        let queued: Vec<(u16, bool, bool, PathBuf)> =
            d.jobs.iter().map(|j| (j.entry.id, j.auto, j.opened, j.path.clone())).collect();
        let folder = d.board.as_ref().unwrap().path();
        assert!(folder.starts_with("Plane"));
        let at = |n: &str| dir.join(&folder).join(n);
        assert_eq!(queued, [(3, true, true, at("log 3.bin")), (2, true, true, at("log 2.bin"))]);
        assert_eq!(d.auto, Auto::Done);
        drop(d);
        assert_eq!(
            st.notices.last().map(|n| n.0.clone()),
            Some(format!(
                "Downloading 2 new logs from log into {} (log 4 is still being written: left out)",
                dir.join(&folder).display()
            ))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn log_numbers_in_words() {
        assert_eq!(super::list(&[4]), "log 4");
        assert_eq!(super::list(&[4, 7, 9]), "logs 4, 7 and 9");
    }
}
