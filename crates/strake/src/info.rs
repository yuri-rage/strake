//! Log summary, health, hardware report, and message statistics.

use crate::state::AppState;
use crate::util::fmt_time;
use egui::RichText;

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    egui::ScrollArea::vertical().id_salt("info-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui_inner(ui, st);
    });
}

fn ui_inner(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        ui.label(RichText::new("No log loaded. Open a .bin, .log, or .tlog file to inspect it.").weak());
        return;
    }
    crate::browser::log_selector(ui, st);
    offset_ui(ui, st);

    // Cached diagnostics (hardware DEVIDs, clickable health checks, stream bandwidth).
    let log_key = st.logs[st.current].key();
    let log_format = st.logs[st.current].log.format;
    if st.diagnostics.as_ref().is_none_or(|(k, _)| *k != log_key) {
        let log_arc = st.logs[st.current].log.clone();
        st.diagnostics = Some((log_key, std::sync::Arc::new(crate::diagnostics::analyze(&log_arc))));
    }
    let report = std::sync::Arc::clone(&st.diagnostics.as_ref().unwrap().1);
    let mut jump_to = None;
    let n_err = report.health.iter().filter(|i| i.severity == crate::diagnostics::Severity::Error).count();
    let n_warn = report.health.iter().filter(|i| i.severity == crate::diagnostics::Severity::Warn).count();
    let health_title = if n_err == 0 && n_warn == 0 {
        "Log health (OK)".to_string()
    } else {
        let mut parts = Vec::new();
        if n_err > 0 {
            parts.push(format!("{n_err} error{}", if n_err == 1 { "" } else { "s" }));
        }
        if n_warn > 0 {
            parts.push(format!("{n_warn} warning{}", if n_warn == 1 { "" } else { "s" }));
        }
        format!("Log health ({})", parts.join(", "))
    };
    egui::CollapsingHeader::new(health_title).id_salt("log-health").default_open(true).show(ui, |ui| {
        egui::Grid::new("health-grid").num_columns(3).striped(true).show(ui, |ui| {
            for item in &report.health {
                let (dot, col) = match item.severity {
                    crate::diagnostics::Severity::Error => ("●", ui.visuals().error_fg_color),
                    crate::diagnostics::Severity::Warn => ("●", ui.visuals().warn_fg_color),
                    crate::diagnostics::Severity::Ok => ("●", egui::Color32::from_rgb(80, 200, 120)),
                };
                ui.label(RichText::new(format!("{dot} {}", item.category)).color(col).strong());
                ui.label(&item.summary);
                if let Some(t) = item.time {
                    if ui.small_button(fmt_time(t)).on_hover_text("Jump cursor to this moment").clicked() {
                        jump_to = Some(t);
                    }
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    });
    if let Some(t) = jump_to {
        st.shared.center_on(st.to_timeline(t));
    }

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
        let fl = &report.flight;
        if fl.armed_s > 0.0 {
            row("Armed time", fmt_time(fl.armed_s));
        }
        if fl.distance_m > 1.0 {
            let d = if fl.distance_m >= 1000.0 {
                format!("{:.2} km", fl.distance_m / 1000.0)
            } else {
                format!("{:.0} m", fl.distance_m)
            };
            row("Distance", d);
        }
        if let Some(alt) = fl.max_alt_m {
            row("Max altitude", format!("{alt:.1} m"));
        }
        if let Some(spd) = fl.max_speed_ms {
            row("Max speed", format!("{spd:.1} m/s"));
        }
        if let (Some(lo), Some(hi)) = (fl.batt_min_v, fl.batt_max_v) {
            let mah = fl.batt_mah.map(|m| format!(" · {m:.0} mAh")).unwrap_or_default();
            row("Battery", format!("{lo:.2}–{hi:.2} V{mah}"));
        }
        if let Some((lo, hi)) = fl.gps_sats {
            let hdop = fl.gps_min_hdop.map(|h| format!(" · min HDOP {h:.2}")).unwrap_or_default();
            row("GPS", format!("{lo}–{hi} sats{hdop}"));
        }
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

    if !report.sensors.is_empty() || !report.serials.is_empty() || !report.servos.is_empty() {
        let title = format!(
            "Hardware ({} sensors, {} serial, {} outputs)",
            report.sensors.len(),
            report.serials.len(),
            report.servos.len()
        );
        egui::CollapsingHeader::new(title).show(ui, |ui| {
            if !report.sensors.is_empty() {
                ui.strong("Sensors");
                let has_orient = report.sensors.iter().any(|s| !s.orientation.is_empty());
                let has_off = report.sensors.iter().any(|s| s.offset_m.is_some());
                let cols = 5 + usize::from(has_orient) + usize::from(has_off);
                egui::Grid::new("hw-grid").num_columns(cols).striped(true).show(ui, |ui| {
                    for h in ["Role", "Chip", "Bus", "Addr", "Param"] {
                        ui.strong(h);
                    }
                    if has_orient {
                        ui.strong("Orientation");
                    }
                    if has_off {
                        ui.strong("Offset (m)");
                    }
                    ui.end_row();
                    for s in &report.sensors {
                        ui.label(s.role);
                        ui.label(RichText::new(&s.chip).strong());
                        ui.label(format!("{} {}", s.bus_type, s.bus));
                        ui.label(format!("0x{:02X}", s.address));
                        ui.label(RichText::new(&s.param).monospace().small());
                        if has_orient {
                            ui.label(&s.orientation);
                        }
                        if has_off {
                            let txt = s
                                .offset_m
                                .map(|o| format!("{:.2}, {:.2}, {:.2}", o[0], o[1], o[2]))
                                .unwrap_or_default();
                            ui.label(RichText::new(txt).monospace().small());
                        }
                        ui.end_row();
                    }
                });
            }
            if !report.serials.is_empty() {
                ui.add_space(4.0);
                ui.strong("Serial ports");
                egui::Grid::new("serial-grid").num_columns(3).striped(true).show(ui, |ui| {
                    for h in ["Port", "Protocol", "Baud"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for sp in &report.serials {
                        ui.label(RichText::new(format!("SERIAL{}", sp.port)).monospace());
                        ui.label(&sp.protocol);
                        ui.label(RichText::new(&sp.baud).monospace());
                        ui.end_row();
                    }
                });
            }
            if !report.servos.is_empty() {
                ui.add_space(4.0);
                ui.strong("Servo / Motor outputs");
                egui::Grid::new("servo-grid").num_columns(4).striped(true).show(ui, |ui| {
                    for h in ["Ch", "Function", "Min / Trim / Max", "Rev"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for sv in &report.servos {
                        ui.label(RichText::new(format!("OUT{}", sv.channel)).monospace());
                        ui.label(&sv.function);
                        ui.label(RichText::new(format!("{} / {} / {}", sv.min, sv.trim, sv.max)).monospace().small());
                        ui.label(if sv.reversed { "Yes" } else { "—" });
                        ui.end_row();
                    }
                });
            }
        });
    }

    if !report.streams.is_empty() {
        let total_bps: f64 = report.streams.iter().map(|s| s.bytes_per_sec).sum();
        egui::CollapsingHeader::new(format!("Stream stats ({:.1} kB/s est.)", total_bps / 1000.0))
            .default_open(log_format == logcore::LogFormat::Tlog)
            .show(ui, |ui| {
                egui::Grid::new("stream-grid").num_columns(5).striped(true).show(ui, |ui| {
                    for h in ["Message", "Rows", "Rate (Hz)", "Est. B/s", "%"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for s in report.streams.iter().take(25) {
                        ui.label(RichText::new(&s.name).monospace());
                        ui.label(s.count.to_string());
                        ui.label(format!("{:.1}", s.rate_hz));
                        ui.label(format!("{:.0}", s.bytes_per_sec));
                        ui.label(format!("{:.1}%", s.pct));
                        ui.end_row();
                    }
                });
            });
    }

    let tables: Vec<_> = log.messages.values().collect();
    egui::CollapsingHeader::new(format!("Message statistics ({} types)", tables.len())).show(ui, |ui| {
        egui::Grid::new("msg-stats-grid").num_columns(4).striped(true).show(ui, |ui| {
            for n in ["Message", "Rows", "Rate (Hz)", "Fields"] {
                ui.strong(n);
            }
            ui.end_row();
            for t in tables {
                let rate =
                    if t.len() > 1 { (t.len() - 1) as f64 / (t.time[t.len() - 1] - t.time[0]).max(1e-6) } else { 0.0 };
                ui.label(RichText::new(&t.name).monospace());
                ui.label(t.len().to_string());
                ui.label(format!("{rate:.1}"));
                ui.label(
                    RichText::new(t.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")).small(),
                );
                ui.end_row();
            }
        });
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
