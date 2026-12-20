//! Log summary, message statistics and MAVLink dialect management.

use crate::state::{AppState, DialectStatus};
use crate::util::fmt_time;
use egui::RichText;
use egui_extras::{Column, TableBuilder};

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    egui::CollapsingHeader::new("MAVLink definitions (for .tlog)")
        .default_open(st.logs.is_empty())
        .show(ui, |ui| dialect_ui(ui, st));
    egui::CollapsingHeader::new("Names for discrete log values").show(ui, |ui| log_enums_ui(ui, st));
    egui::CollapsingHeader::new("App updates").show(ui, |ui| app_updates_ui(ui, st));
    egui::CollapsingHeader::new(format!("Notices this session ({})", st.notice_log.len()))
        .id_salt("notice-history")
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("notice-history-scroll")
                .max_height(160.0)
                .show(ui, |ui| crate::toasts::history_ui(ui, st));
        });
    if st.logs.is_empty() {
        return;
    }
    crate::browser::log_selector(ui, st);
    offset_ui(ui, st);
    let l = &st.logs[st.current];
    let log = &l.log;
    egui::Grid::new("info-grid").num_columns(2).striped(true).show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.label(RichText::new(k).strong());
            ui.label(v);
            ui.end_row();
        };
        row("File", log.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
        row("Format", format!("{:?}", log.format));
        row("Size", format!("{:.2} MB", log.file_size as f64 / 1e6));
        row("Vehicle", log.vehicle.label().to_string());
        row("Firmware", log.firmware.clone().unwrap_or_else(|| "unknown".into()));
        row("Board", log.board.clone().unwrap_or_else(|| "unknown".into()));
        if let Some(ts) = log.utc_start {
            row("Date (UTC)", crate::util::fmt_utc(ts));
        }
        row("Time range", format!("{} – {} ({:.1} s)", fmt_time(log.t_min), fmt_time(log.t_max), log.duration()));
        row(
            "Track source",
            if l.track.is_empty() { "none".into() } else { format!("{} ({} points)", l.track.source, l.track.t.len()) },
        );
        let armed: Vec<String> = log
            .events
            .iter()
            .filter(|e| matches!(e.kind, logcore::EventKind::Arm | logcore::EventKind::Disarm))
            .map(|e| format!("{} {}", fmt_time(e.time), e.desc))
            .collect();
        row("Arming", if armed.is_empty() { "—".into() } else { armed.join(", ") });
        let errs = log.events.iter().filter(|e| e.kind == logcore::EventKind::Error).count();
        row("Errors", errs.to_string());
        row(
            "Messages",
            format!("{} types, {} rows", log.messages.len(), log.messages.values().map(|t| t.len()).sum::<usize>()),
        );
        row("Parameters", log.params.len().to_string());
        let user = log.param_changes.iter().filter(|c| !c.automatic).count();
        let auto = log.param_changes.len() - user;
        row(
            "Parameter changes",
            if auto > 0 { format!("{user} (plus {auto} automatic updates)") } else { user.to_string() },
        );
        row("Missions", plan_summary(log, logcore::PlanKind::Mission));
        row("Fence", plan_summary(log, logcore::PlanKind::Fence));
        row("Rally points", plan_summary(log, logcore::PlanKind::Rally));
    });
    for w in &log.warnings {
        ui.colored_label(ui.visuals().warn_fg_color, format!("Warning: {w}"));
    }
    ui.separator();
    ui.strong("Message statistics");
    let tables: Vec<_> = log.messages.values().collect();
    TableBuilder::new(ui)
        .striped(true)
        .column(Column::initial(140.0).resizable(true))
        .column(Column::initial(80.0))
        .column(Column::initial(80.0))
        .column(Column::remainder())
        .header(18.0, |mut h| {
            for n in ["Message", "Rows", "Rate (Hz)", "Fields"] {
                h.col(|ui| {
                    ui.strong(n);
                });
            }
        })
        .body(|body| {
            body.rows(18.0, tables.len(), |mut row| {
                let t = tables[row.index()];
                let rate =
                    if t.len() > 1 { (t.len() - 1) as f64 / (t.time[t.len() - 1] - t.time[0]).max(1e-6) } else { 0.0 };
                row.col(|ui| {
                    ui.label(RichText::new(&t.name).monospace());
                });
                row.col(|ui| {
                    ui.label(t.len().to_string());
                });
                row.col(|ui| {
                    ui.label(format!("{rate:.1}"));
                });
                row.col(|ui| {
                    ui.label(
                        RichText::new(t.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")).small(),
                    );
                });
            });
        });
}

pub fn dialect_ui(ui: &mut egui::Ui, st: &mut AppState) {
    ui.label(format!("In use: {} — {} messages", st.dialect_source.describe(), st.dialect.message_count()));
    ui.horizontal(|ui| {
        match &st.dialect_status {
            DialectStatus::Idle | DialectStatus::UpToDate | DialectStatus::Error(_) => {
                if st.dialect_source.version().is_some() && ui.button("Check for updates").clicked() {
                    st.check_dialect_updates();
                }
            }
            DialectStatus::Checking => {
                ui.spinner();
                ui.label("Checking ArduPilot/mavlink…");
            }
            DialectStatus::Installing => {
                ui.spinner();
                ui.label("Downloading…");
            }
            DialectStatus::Available(v) => {
                let v = v.clone();
                ui.label(format!("Update available: {} ({})", v.short(), v.date));
                if ui.button("Update").clicked() {
                    st.install_dialect(v);
                }
            }
        }
        if ui
            .button("Use custom folder…")
            .on_hover_text("A folder containing ardupilotmega.xml and its includes")
            .clicked()
        {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                st.set_custom_dialect_dir(Some(d));
            }
        }
        if st.settings.custom_dialect_dir.is_some() && ui.button("Stop using custom folder").clicked() {
            st.set_custom_dialect_dir(None);
        }
    });
    match &st.dialect_status {
        DialectStatus::UpToDate => {
            ui.label(RichText::new("Up to date").weak());
        }
        DialectStatus::Error(e) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("Update check failed: {e}"));
        }
        _ => {}
    }
    ui.checkbox(&mut st.settings.check_dialect_updates, "Check for new definitions at startup");
}

fn log_enums_ui(ui: &mut egui::Ui, st: &mut AppState) {
    ui.label(
        "Fields like GPS.Status, MODE.Rsn or XKF4.SS show names (RTK_FIXED, RC_COMMAND, …) at the \
         cursor, in tooltips and on the value axis. DataFlash names come from ArduPilot's log \
         metadata; telemetry logs use the MAVLink definitions above.",
    );
    let source = match &st.log_enums.source {
        crate::discrete::TableSource::Bundled => "bundled with Strake".to_string(),
        crate::discrete::TableSource::Downloaded(d) => format!("downloaded {d}"),
    };
    ui.label(format!("{} named DataFlash fields, {source}.", st.log_enums.field_count()));
    ui.horizontal(|ui| {
        let busy = st.log_enums_busy;
        if ui
            .add_enabled(!busy, egui::Button::new("Update from ardupilot.org"))
            .on_hover_text("Download the current tables from autotest.ardupilot.org (all vehicles)")
            .clicked()
        {
            st.update_log_enums();
        }
        if busy {
            ui.spinner();
        }
    });
}

/// "none", "12 items", or "3 versions: 21 items from 00:12.0, …".
fn plan_summary(log: &logcore::Log, kind: logcore::PlanKind) -> String {
    let v = log.plans.get(kind);
    match v.len() {
        0 => "none".into(),
        1 => format!("{} items", v[0].items.len()),
        n => format!(
            "{n} versions: {}",
            v.iter()
                .map(|m| format!("{} items from {}", m.items.len(), fmt_time(m.time)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The current log's offset on the plots' timeline, for overlaying logs on one plot.
/// Shown when several logs are open, or the log has an offset.
fn offset_ui(ui: &mut egui::Ui, st: &mut AppState) {
    let cur = st.current;
    let first_arm = |l: &logcore::Log| l.events.iter().find(|e| e.kind == logcore::EventKind::Arm).map(|e| e.time);
    let mut off = st.logs[cur].offset();
    if st.logs.len() < 2 && off == 0.0 {
        return;
    }
    // Another log to line up with: the first other one that was armed.
    let reference = st
        .logs
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != cur)
        .find_map(|(i, l)| Some((i, first_arm(&l.log)? + l.offset())));
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Plot time offset").strong()).on_hover_text(
            "Seconds added to this log's times on the plots, to line it up with other logs \
             plotted together. The map, 3D view, parameters and messages keep the log's own time.",
        );
        ui.add(egui::DragValue::new(&mut off).speed(0.05).suffix(" s").max_decimals(3));
        if let (Some((i, t_ref)), Some(t_arm)) = (reference, first_arm(&st.logs[cur].log)) {
            if ui
                .button(format!("Line up first arming with #{}", i + 1))
                .on_hover_text(format!("Arming at {} on the plots", fmt_time(t_ref)))
                .clicked()
            {
                off = t_ref - t_arm;
            }
        }
        if off != 0.0 && ui.button("Reset").clicked() {
            off = 0.0;
        }
    });
    st.logs[cur].set_offset(off);
}

fn app_updates_ui(ui: &mut egui::Ui, st: &mut AppState) {
    use crate::updates::UpdateStatus;
    ui.label(format!("Current version: {}", env!("STRAKE_BUILD_VERSION")));
    ui.checkbox(&mut st.settings.check_app_updates, "Check for new releases on startup");
    let checking = matches!(st.app_update, UpdateStatus::Checking);
    ui.horizontal(|ui| {
        if ui.add_enabled(!checking, egui::Button::new("Check now")).clicked() {
            st.check_app_updates(true);
        }
        match &st.app_update {
            UpdateStatus::Idle => {}
            UpdateStatus::Checking => {
                ui.spinner();
                ui.label("Checking…");
            }
            UpdateStatus::UpToDate => {
                ui.label("Up to date");
            }
            UpdateStatus::Available(rel) => {
                ui.label(RichText::new(format!("{} available", rel.tag)).color(ui.visuals().warn_fg_color));
                if ui.hyperlink_to("Open release page", &rel.url).clicked() {
                    st.settings.dismissed_app_release = None;
                }
            }
            UpdateStatus::Error(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    });
}
