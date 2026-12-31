//! Log summary, health, hardware report, and message statistics.

use crate::state::AppState;
use crate::util::fmt_time;
use egui::RichText;

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    egui::ScrollArea::vertical().id_salt("info-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui_inner(ui, st);
    });
    // A part asked for but not drawn (another log shown now) isn't kept for later.
    st.info_reveal = None;
}

fn ui_inner(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        ui.label(RichText::new("No log loaded. Open a .bin, .log, .tlog or .csv file to inspect it.").weak());
        return;
    }
    // Cached diagnostics (hardware DEVIDs, clickable health checks, stream bandwidth).
    let log_key = st.logs[st.current].data_key();
    let log_format = st.logs[st.current].log.format;
    // A live log changes several times a second: its checks are redone every 2 s at most.
    let live = st.logs[st.current].is_live();
    // When, and for which log, they were last worked out.
    let at_id = egui::Id::unique("info-diagnostics-at");
    let id = st.logs[st.current].id;
    let recent = ui
        .data(|d| d.get_temp::<(crate::state::LogId, std::time::Instant)>(at_id))
        .is_some_and(|(l, t)| l == id && t.elapsed().as_secs_f64() < 2.0);
    let stale = st.diagnostics.as_ref().is_none_or(|(k, _)| *k != log_key);
    if stale && !(live && recent && st.diagnostics.is_some()) {
        ui.data_mut(|d| d.insert_temp(at_id, (id, std::time::Instant::now())));
        let log_arc = st.logs[st.current].log.clone();
        st.diagnostics = Some((log_key, std::sync::Arc::new(crate::diagnostics::analyze(&log_arc))));
    }
    let report = std::sync::Arc::clone(&st.diagnostics.as_ref().unwrap().1);
    st.releases.poll();

    // What the log is, then what the flight did, then its health, then what it holds.
    let log_arc = st.logs[st.current].log.clone();
    let log = &*log_arc;
    if st.logs[st.current].live.is_some() {
        live_section(ui, st);
    }
    let fw_hash = crate::releases::firmware_hash(log);
    let fw_release = fw_hash.as_deref().and_then(|h| st.releases.get(h)).cloned();
    let l = &st.logs[st.current];
    section(ui, "Log");
    kv_grid(ui, "info-log", |row| {
        // A CSV file is no vehicle's log.
        if log.format != logcore::LogFormat::Csv {
            row("Vehicle", log.vehicle.label().to_string());
            row("Firmware", log.firmware.clone().unwrap_or_else(|| "unknown".into()));
            if let Some(r) = &fw_release {
                // (the tags alone: the row says release)
                let text = match r {
                    crate::releases::Found::Release(tags) => tags.join(", "),
                    other => other.text(),
                };
                row("Release", text);
            }
            row("Board", log.board.clone().unwrap_or_else(|| "unknown".into()));
        }
        if let Some(ts) = log.utc_start {
            row("Date (UTC)", crate::util::fmt_utc(ts));
        }
        row("Time range", format!("{} – {} ({:.1} s)", fmt_time(log.t_min), fmt_time(log.t_max), log.duration()));
        row("File", log.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
        let format = match log.format {
            logcore::LogFormat::DataFlashBin => "DataFlash (.bin)",
            logcore::LogFormat::DataFlashText => "DataFlash text (.log)",
            logcore::LogFormat::Tlog => "MAVLink telemetry (.tlog)",
            logcore::LogFormat::Csv => "CSV table",
        };
        row("Format", format!("{format} · {:.2} MB", log.file_size as f64 / 1e6));
    });

    let fl = &report.flight;
    let units = st.settings.units;
    section(ui, "Flight");
    kv_grid(ui, "info-flight", |row| {
        let spans = crate::pid_review::armed_spans(log);
        row(
            "Armed",
            match spans.len() {
                0 => "not in this log".into(),
                1 => format!("{} ({} – {})", fmt_time(fl.armed_s), fmt_time(spans[0].0), fmt_time(spans[0].1)),
                n => format!("{} in {n} flights, first at {}", fmt_time(fl.armed_s), fmt_time(spans[0].0)),
            },
        );
        if fl.distance_m > 1.0 {
            row("Distance", units.fmt_dist(fl.distance_m));
        }
        if let Some(alt) = fl.max_alt_m {
            row("Max altitude", units.fmt_alt(alt, 1));
        }
        if let Some(spd) = fl.max_speed_ms {
            row("Max speed", units.fmt_speed(spd, 1));
        }
        if let (Some(lo), Some(hi)) = (fl.batt_min_v, fl.batt_max_v) {
            let mah = fl.batt_mah.map(|m| format!(" · {m:.0} mAh")).unwrap_or_default();
            row("Battery", format!("{lo:.2}–{hi:.2} V{mah}"));
        }
        if let Some((lo, hi)) = fl.gps_sats {
            let hdop = fl.gps_min_hdop.map(|h| format!(" · min HDOP {h:.2}")).unwrap_or_default();
            row("GPS", format!("{lo}–{hi} sats{hdop}"));
        }
        row(
            "Track",
            if l.track.is_empty() {
                "no positions".into()
            } else {
                format!("{} ({} points)", l.track.source, l.track.t.len())
            },
        );
    });
    release_check_ui(ui, st, log, &report.can_nodes);
    csv_ui(ui, st);
    offset_ui(ui, st);

    let mut jump_to = None;
    let mut open_tool: Option<&'static str> = None;
    let mut open_auto_gyro = false;
    let n_err = report.health.iter().filter(|i| i.severity == crate::diagnostics::Severity::Error).count();
    let n_warn = report.health.iter().filter(|i| i.severity == crate::diagnostics::Severity::Warn).count();
    let health_title = if n_err == 0 && n_warn == 0 {
        "Health: no issues found".to_string()
    } else {
        let mut parts = Vec::new();
        if n_err > 0 {
            parts.push(format!("{n_err} error{}", if n_err == 1 { "" } else { "s" }));
        }
        if n_warn > 0 {
            parts.push(format!("{n_warn} warning{}", if n_warn == 1 { "" } else { "s" }));
        }
        format!("Health: {}", parts.join(", "))
    };
    ui.add_space(6.0);
    egui::CollapsingHeader::new(RichText::new(health_title).strong()).id_salt("log-health").default_open(true).show(
        ui,
        |ui| {
            egui::Grid::new("health-grid").num_columns(3).striped(true).show(ui, |ui| {
                for item in &report.health {
                    let col = match item.severity {
                        crate::diagnostics::Severity::Error => ui.visuals().error_fg_color,
                        crate::diagnostics::Severity::Warn => ui.visuals().warn_fg_color,
                        crate::diagnostics::Severity::Ok if ui.visuals().dark_mode => {
                            egui::Color32::from_rgb(80, 200, 120)
                        }
                        crate::diagnostics::Severity::Ok => egui::Color32::from_rgb(25, 135, 60),
                    };
                    ui.label(RichText::new(format!("● {}", item.category)).color(col).strong());
                    ui.label(&item.summary);
                    ui.horizontal(|ui| {
                        if let Some(t) = item.time {
                            if ui.small_button(fmt_time(t)).on_hover_text("Jump cursor to this moment").clicked() {
                                jump_to = Some(t);
                            }
                        }
                        if item.severity != crate::diagnostics::Severity::Ok {
                            let link = match item.category {
                                "Vibration" | "Clipping" => Some(("Spectrum", "Open Spectrum in Auto gyro mode", true)),
                                "Compass" => Some(("MAGFit", "Open MAGFit compass calibration", false)),
                                "Motors" | "Thrust" => Some(("PID review", "Open PID review", false)),
                                "Error" => Some(("Events & messages", "Open Events & messages", false)),
                                _ => None,
                            };
                            if let Some((pane, tip, auto_gyro)) = link {
                                if ui.small_button(pane).on_hover_text(tip).clicked() {
                                    open_tool = Some(pane);
                                    open_auto_gyro = auto_gyro;
                                    if jump_to.is_none() {
                                        jump_to = item.time;
                                    }
                                }
                            }
                        }
                    });
                    ui.end_row();
                }
            });
        },
    );
    if !report.faults.is_empty() {
        faults_ui(ui, &report.faults, &mut jump_to);
    }
    if let Some(t) = jump_to {
        st.shared.center_on(st.to_timeline(t));
    }
    if open_auto_gyro {
        st.spectrum.open_auto_gyro();
    }
    if let Some(pane) = open_tool {
        st.show_pane = Some(pane);
    }

    let log = &*log_arc;
    if !report.sensors.is_empty()
        || !report.can_nodes.is_empty()
        || !report.can_buses.is_empty()
        || !report.serials.is_empty()
        || !report.servos.is_empty()
        || crate::motor_diagram::frame_for(log).is_some()
        || crate::motor_diagram::thrust_curve_for(log).is_some()
    {
        // Its own section, open from the start; each part folds on its own (ids apart from the
        // titles, whose counts differ per log: open stays open).
        section(ui, "Hardware");
        let mut can_jump = None;
        // A bus whose frame rates to add to the active plot.
        let mut can_plot: Option<String> = None;
        let part = |title: String, id: &str| {
            egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt(id).default_open(true)
        };
        {
            if !report.sensors.is_empty() {
                part(format!("Sensors ({})", report.sensors.len()), "info-hw-sensors").show(ui, |ui| {
                    let has_orient = report.sensors.iter().any(|s| !s.orientation.is_empty());
                    let has_off = report.sensors.iter().any(|s| s.offset_m.is_some());
                    let cols = 5 + usize::from(has_orient) + usize::from(has_off);
                    // The column count in the id: a grid keeps its column widths under its id.
                    egui::Grid::new(("hw-grid", cols)).num_columns(cols).striped(true).show(ui, |ui| {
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
                            // A DroneCAN sensor's bus is its driver (from 0 in the ID) and its
                            // address the node.
                            if s.bus_type == "DroneCAN" {
                                ui.label(format!("DroneCAN driver {}", s.bus + 1));
                                ui.label(format!("node {}", s.address));
                            } else {
                                ui.label(format!("{} {}", s.bus_type, s.bus));
                                ui.label(format!("0x{:02X}", s.address));
                            }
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
                });
            }
            if !report.can_nodes.is_empty() {
                part(format!("DroneCAN nodes ({})", report.can_nodes.len()), "info-hw-dronecan")
                    .show(ui, |ui| can_nodes_ui(ui, &report.can_nodes, &st.releases, &mut can_jump))
                    .header_response
                    .on_hover_text(
                        "Devices on the CAN buses: what each said it is (CAND, logged once per node) \
                         and its heartbeat (CANH), with what the parameters use it for.",
                    );
            }
            if !report.can_buses.is_empty() {
                part(format!("CAN buses ({})", report.can_buses.len()), "info-hw-canbus")
                    .show(ui, |ui| can_buses_ui(ui, &report.can_buses, &mut can_jump, &mut can_plot))
                    .header_response
                    .on_hover_text(
                        "Each bus's traffic, from its counters in CANS (logged once a second with \
                         CAN_Dn_UC_OPTION bit 8), as Hardware Report plots it",
                    );
            }
            if !report.serials.is_empty() {
                part(format!("Serial ports ({})", report.serials.len()), "info-hw-serial").show(ui, |ui| {
                    egui::Grid::new("serial-grid").num_columns(3).striped(true).show(ui, |ui| {
                        for h in ["Port", "Protocol", "Baud"] {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for sp in &report.serials {
                            ui.label(RichText::new(&sp.port).monospace());
                            ui.label(&sp.protocol);
                            ui.label(RichText::new(&sp.baud).monospace());
                            ui.end_row();
                        }
                    });
                });
            }
            if crate::motor_diagram::frame_for(log).is_some() {
                part("Motors".to_string(), "info-hw-motors").show(ui, |ui| crate::motor_diagram::ui(ui, st));
            }
            if let Some(tc) = crate::motor_diagram::thrust_curve_for(log) {
                const ID: &str = "info-hw-thrust-curve";
                // Asked for by name (the palette): unfolded, and scrolled to.
                let reveal = st.info_reveal == Some(ID);
                let header = part("Thrust curve".to_string(), ID);
                let header = if reveal { header.open(Some(true)) } else { header };
                let r = header.show(ui, |ui| crate::motor_diagram::thrust_curve_ui(ui, &tc));
                if reveal {
                    r.header_response.scroll_to_me(Some(egui::Align::TOP));
                    st.info_reveal = None;
                }
            }
            if !report.servos.is_empty() {
                part(format!("Servo / motor outputs ({})", report.servos.len()), "info-hw-outputs").show(ui, |ui| {
                    let has_can = report.servos.iter().any(|s| !s.can.is_empty());
                    let cols = 4 + usize::from(has_can);
                    egui::Grid::new(("servo-grid", cols)).num_columns(cols).striped(true).show(ui, |ui| {
                        for h in ["Ch", "Function", "Min / Trim / Max", "Rev"] {
                            ui.strong(h);
                        }
                        if has_can {
                            ui.strong("DroneCAN").on_hover_text(
                                "How the output also goes out over DroneCAN: the ESC index \
                                 (CAN_Dn_UC_ESC_BM, less CAN_Dn_UC_ESC_OF) or actuator ID \
                                 (CAN_Dn_UC_SRV_BM).",
                            );
                        }
                        ui.end_row();
                        for sv in &report.servos {
                            ui.label(RichText::new(format!("OUT{}", sv.channel)).monospace());
                            ui.label(&sv.function);
                            ui.label(
                                RichText::new(format!("{} / {} / {}", sv.min, sv.trim, sv.max)).monospace().small(),
                            );
                            ui.label(if sv.reversed { "Yes" } else { "—" });
                            if has_can {
                                ui.label(sv.can.join(", "));
                            }
                            ui.end_row();
                        }
                    });
                });
            }
        }
        if let Some(t) = can_jump {
            st.shared.center_on(st.to_timeline(t));
        }
        if let Some(table) = can_plot {
            let id = st.logs[st.current].id;
            for e in [format!("delta({table}.R)"), format!("delta({table}.T)"), format!("delta({table}.T + {table}.R)")]
            {
                let spec = st.spec(id, &e, false);
                st.add_requests.push(spec);
            }
        }
    }

    if !report.files.is_empty() {
        let copies: usize = report.files.iter().map(|f| f.copies.len()).sum();
        let title = if copies == report.files.len() {
            format!("Files in the log ({})", report.files.len())
        } else {
            format!("Files in the log ({}, {copies} copies)", report.files.len())
        };
        ui.add_space(6.0);
        egui::CollapsingHeader::new(RichText::new(title).strong())
            .id_salt("info-files")
            .default_open(true)
            .show(ui, |ui| crate::embedded_files::ui(ui, st, &report.files))
            .header_response
            .on_hover_text(
                "Files ArduPilot logged: system files on arming, and Lua scripts as they load. \
                 Names are cut to 16 characters.",
            );
    }

    if !report.system.is_empty() {
        system_ui(ui, st, &report.system);
    }

    section(ui, "Contents");
    kv_grid(ui, "info-contents", |row| {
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
    for r in &log.remarks {
        ui.weak(r);
    }

    if !report.streams.is_empty() {
        let total_bps: f64 = report.streams.iter().map(|s| s.bytes_per_sec).sum();
        egui::CollapsingHeader::new(format!("Stream stats ({:.1} kB/s est.)", total_bps / 1000.0))
            .id_salt("info-stream-stats")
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
    egui::CollapsingHeader::new(format!("Message statistics ({} types)", tables.len())).id_salt("info-msg-stats").show(
        ui,
        |ui| {
            egui::Grid::new("msg-stats-grid").num_columns(4).striped(true).show(ui, |ui| {
                for n in ["Message", "Rows", "Rate (Hz)", "Fields"] {
                    ui.strong(n);
                }
                ui.end_row();
                for t in tables {
                    ui.label(RichText::new(&t.name).monospace());
                    ui.label(t.len().to_string());
                    ui.label(crate::util::rate_hz(&t.time).map_or("—".into(), |r| format!("{r:.1}")));
                    ui.label(
                        RichText::new(t.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")).small(),
                    );
                    ui.end_row();
                }
            });
        },
    );
}

/// A live log's connection: its state, rate, recording, and Stop.
fn live_section(ui: &mut egui::Ui, st: &mut AppState) {
    let l = &st.logs[st.current];
    let Some(k) = &l.live else { return };
    section(ui, "Live connection");
    let mut stop = false;
    let mut open_rates = false;
    let mut open_downloads = false;
    kv_grid(ui, "info-live", |row| {
        row("Source", k.source.name());
        let reconnecting = k.control.reconnecting.lock().map(|g| g.clone()).unwrap_or(None);
        let state = match (&k.ended, k.stats.last_rx) {
            (Some(why), _) => format!("ended: {why}"),
            (None, _) if reconnecting.is_some() => {
                let (_, why) = reconnecting.as_ref().expect("some");
                format!("link lost ({why}); connecting again…")
            }
            (None, None) => "waiting for data…".into(),
            (None, Some(t)) if t.elapsed().as_secs_f64() > 2.0 => {
                format!("connected, no data for {:.0} s", t.elapsed().as_secs_f64())
            }
            (None, Some(_)) => format!("receiving, {:.0} messages/s", k.stats.rate),
        };
        row("State", state);
        if let Some(p) = k.stats.peer {
            row("From", p.to_string());
        }
        let mut n = format!("{} messages, {:.2} MB", k.stats.frames, k.stats.bytes as f64 / 1e6);
        if k.stats.bad_crc > 0 {
            n += &format!(", {} with bad checksums", k.stats.bad_crc);
        }
        if k.stats.reconnects > 0 {
            n += &format!(" ({} reconnect{})", k.stats.reconnects, if k.stats.reconnects == 1 { "" } else { "s" });
        }
        row("Received", n);
        if k.stats.duplicates > 0 {
            row("Duplicates", duplicates_note(k.stats.duplicates, k.stats.frames));
        }
        match &k.stats.rec_err {
            Some(e) => row(
                "Recording",
                format!("{}: writing it failed ({e}); what arrives now isn't saved", k.recording.display()),
            ),
            None => row("Recording", k.recording.display().to_string()),
        }
    });
    ui.horizontal(|ui| {
        if k.running() {
            stop = ui
                .button("Disconnect")
                .on_hover_text(
                    "End the live connection. The log stays open; its recording is a .tlog to open again later.",
                )
                .clicked();
        }
        if k.running() {
            let has_vehicle = crate::live::lock(&k.rates).vehicle.is_some();
            let b = ui
                .add_enabled(has_vehicle, egui::Button::new("Request rates…"))
                .on_hover_text(
                    "Ask the vehicle to send chosen messages faster or slower (sends SET_MESSAGE_INTERVAL commands)",
                )
                .on_disabled_hover_text("Waiting for the vehicle's HEARTBEAT, to know where to send");
            if b.clicked() {
                open_rates = true;
            }
            let b = ui
                .add_enabled(has_vehicle, egui::Button::new("Download logs…"))
                .on_hover_text("Download the vehicle's DataFlash logs (.bin) over this link")
                .on_disabled_hover_text("Waiting for the vehicle's HEARTBEAT, to know where to send");
            if b.clicked() {
                open_downloads = true;
            }
        }
        if ui.button("Copy recording path").clicked() {
            ui.ctx().copy_text(k.recording.display().to_string());
        }
    });
    if k.running() {
        ui.horizontal(|ui| {
            if ui
                .button("Clear")
                .on_hover_text("Start the plots afresh from now. The recording keeps everything.")
                .clicked()
            {
                k.control.clear.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            ui.label("Keep");
            let label = |m: u32| if m == 0 { "everything".to_string() } else { format!("last {m} min") };
            let mut m = st.settings.live_window_min;
            egui::ComboBox::from_id_salt("live-window")
                .selected_text(label(m))
                .show_ui(ui, |ui| {
                    for v in [0, 1, 2, 5, 10, 30, 60] {
                        ui.selectable_value(&mut m, v, label(v));
                    }
                })
                .response
                .on_hover_text(
                    "A rolling window: older data leaves the plots, so a long session stays quick. \
                 The recording keeps everything.",
                );
            if m != st.settings.live_window_min {
                st.settings.live_window_min = m;
                for l in &st.logs {
                    if let Some(k) = l.live.as_ref().filter(|k| k.running()) {
                        k.control.window_s.store(m * 60, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
        });
    }
    if stop {
        k.stop();
    }
    if open_rates {
        st.rates_dialog = Some(crate::live::RatesDialog::new(&st.logs[st.current]));
        return;
    }
    if open_downloads {
        let id = st.logs[st.current].id;
        st.download_dialog = Some(crate::live::DownloadDialog::new(st, id));
        return;
    }
    if k.running() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// Main loop timing, CPU load, free memory and each thread's stack use, as logged.
fn system_ui(ui: &mut egui::Ui, st: &mut AppState, s: &crate::system::System) {
    section(ui, "System");
    let Some(log_id) = st.current_id() else { return };
    let mut jump_to = None;
    let mut toggle: Option<String> = None;
    let part = |title: String, id: &str| {
        egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt(id).default_open(true)
    };
    let mut time_button = |ui: &mut egui::Ui, t: f64| {
        if ui.small_button(fmt_time(t)).on_hover_text("Jump cursor to this moment").clicked() {
            jump_to = Some(t);
        }
    };
    let has_perf = s.loop_rate.is_some()
        || s.slowest_loop.is_some()
        || s.long_loops.is_some()
        || s.load.is_some()
        || s.free_memory.is_some();
    if has_perf {
        let sched = st.logs[st.current].log.params.get("SCHED_LOOP_RATE").map(|p| p.value);
        part("Performance".into(), "info-sys-perf").show(ui, |ui| {
            egui::Grid::new("sys-perf-grid").num_columns(3).striped(true).show(ui, |ui| {
                let mut row = |ui: &mut egui::Ui, key: &str, tip: &str, value: String, at: Option<f64>| {
                    ui.label(key).on_hover_text(tip);
                    ui.label(value);
                    match at {
                        Some(t) => time_button(ui, t),
                        None => {
                            ui.label("");
                        }
                    }
                    ui.end_row();
                };
                if let Some((mean, low, low_at)) = s.loop_rate {
                    let target = sched.map_or(String::new(), |r| format!(" (SCHED_LOOP_RATE {r:.0})"));
                    row(
                        ui,
                        "Main loop rate",
                        "PM.LR: the main loop's rate, averaged over each PM record",
                        format!("{mean:.0} Hz average, {low:.0} Hz lowest{target}"),
                        Some(low_at),
                    );
                }
                if let Some((us, at)) = s.slowest_loop {
                    row(
                        ui,
                        "Slowest loop",
                        "PM.MaxT: the longest single pass of the main loop",
                        format!("{:.1} ms", us * 1e-3),
                        Some(at),
                    );
                }
                if let Some((long, all)) = s.long_loops {
                    row(
                        ui,
                        "Long loops",
                        "PM.NLon of PM.NL: passes that took over 1.2 times the loop period",
                        {
                            let pct = 100.0 * long as f64 / all as f64;
                            // (one long loop in a long flight still shows)
                            let pct =
                                if long > 0 && pct < 0.01 { "under 0.01%".to_string() } else { format!("{pct:.2}%") };
                            format!("{long} of {all} ({pct})")
                        },
                        None,
                    );
                }
                if let Some(l) = s.load {
                    row(
                        ui,
                        "CPU load",
                        "PM.Load (SYS_STATUS.load in a .tlog)",
                        format!("{:.1}% average, {:.1}% highest", l.mean, l.max),
                        Some(l.at),
                    );
                }
                if let Some(m) = s.free_memory {
                    row(
                        ui,
                        "Free memory",
                        "PM.Mem (MEMINFO in a .tlog): free heap memory, in bytes",
                        format!("{:.0} B lowest, {:.0} B in the first record", m.min, m.first),
                        Some(m.at),
                    );
                }
            });
        });
    }
    if !s.stacks.is_empty() {
        let shown: Vec<String> = st
            .shared
            .active_plot
            .and_then(|id| st.plot_sources.get(&id))
            .map(|ss| ss.iter().filter(|x| x.log == log_id).map(|x| x.expr.clone()).collect())
            .unwrap_or_default();
        part(format!("Thread stacks ({})", s.stacks.len()), "info-sys-stacks")
            .show(ui, |ui| {
                egui::Grid::new("sys-stack-grid").num_columns(6).striped(true).show(ui, |ui| {
                    for (h, tip) in [
                        ("Thread", "Click a thread to plot its free stack in the active plot"),
                        ("Priority", "STAK.Pri: higher runs first"),
                        ("Stack", "STAK.Total: the thread's stack size, in bytes"),
                        ("Least free", "STAK.Free at its lowest, in bytes"),
                        ("Most used", "The share of the stack used at that moment"),
                        ("When", "When the free stack was at its lowest"),
                    ] {
                        ui.strong(h).on_hover_text(tip);
                    }
                    ui.end_row();
                    for t in &s.stacks {
                        let expr = format!("{}.Free", t.table);
                        let on = shown.contains(&expr);
                        let name = if t.name.is_empty() { t.table.as_str() } else { t.name.as_str() };
                        if ui
                            .selectable_label(on, RichText::new(name).monospace())
                            .on_hover_text(format!("Plot {expr} in the active plot, or take it off"))
                            .clicked()
                        {
                            toggle = Some(expr);
                        }
                        ui.label(t.priority.to_string());
                        ui.label(t.total.to_string());
                        ui.label(t.least_free.to_string());
                        ui.label(format!("{:.0}%", t.most_used_pct()));
                        time_button(ui, t.at);
                        ui.end_row();
                    }
                });
            })
            .header_response
            .on_hover_text("STAK: ChibiOS boards log one thread every 0.1 s, in turn");
    }
    if let Some(t) = jump_to {
        st.shared.center_on(st.to_timeline(t));
    }
    if let Some(expr) = toggle {
        st.toggle_request = Some(st.spec(log_id, &expr, false));
    }
}

/// Watchdog resets, internal errors and main loop stalls, as the firmware logged them.
fn faults_ui(ui: &mut egui::Ui, f: &crate::faults::Faults, jump_to: &mut Option<f64>) {
    use crate::faults::{error_names, mav_cmd_text, mav_msg_text, task_text};
    section(ui, "Faults");
    let part = |title: String, id: &str| {
        egui::CollapsingHeader::new(RichText::new(title).strong()).id_salt(id).default_open(true)
    };
    let mut time_button = |ui: &mut egui::Ui, t: f64| {
        if ui.small_button(fmt_time(t)).on_hover_text("Jump cursor to this moment").clicked() {
            *jump_to = Some(t);
        }
    };
    for (n, w) in f.watchdogs.iter().enumerate() {
        let title =
            if f.watchdogs.len() == 1 { "Watchdog reset".to_string() } else { format!("Watchdog reset {}", n + 1) };
        part(title, &format!("info-faults-wdog-{n}"))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("The state the board saved just before the watchdog reset it. This boot logged it.")
                        .weak(),
                );
                egui::Grid::new(("wdog-grid", n)).num_columns(2).striped(true).show(ui, |ui| {
                    for (k, v) in w.rows() {
                        ui.label(k);
                        let r = ui.label(RichText::new(&v).monospace());
                        if k == "Fault ICSR" {
                            r.on_hover_text(crate::faults::decode_icsr(w.icsr.unwrap_or(0)).join("\n"));
                        }
                        ui.end_row();
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .button("Copy report")
                        .on_hover_text(
                            "Copy these fields as text, with the record as ArduPilot's decode_watchdog.py \
                             takes it, for a bug report",
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(w.text());
                    }
                    ui.hyperlink_to(
                        "About watchdog resets",
                        "https://ardupilot.org/copter/docs/common-watchdog.html#independent-watchdog-and-crash-dump",
                    );
                });
            })
            .header_response
            .on_hover_text("WDOG: logged once a second after the board restarted from a watchdog reset");
    }
    if !f.errors.is_empty() {
        part(format!("Internal errors ({})", f.errors.len()), "info-faults-errors")
            .show(ui, |ui| {
                egui::Grid::new("ierr-grid").num_columns(4).striped(true).show(ui, |ui| {
                    for h in ["Time", "Errors", "Count", "Line"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for e in &f.errors {
                        time_button(ui, e.time);
                        let names = if e.new != 0 {
                            error_names(e.new).join(", ")
                        } else {
                            format!("again: {}", error_names(e.mask).join(", "))
                        };
                        ui.label(RichText::new(names).monospace()).on_hover_text(format!(
                            "Every error since boot: 0x{:X} ({})",
                            e.mask,
                            error_names(e.mask).join(", ")
                        ));
                        ui.label(e.count.map_or("—".into(), |c| c.to_string()));
                        ui.label(e.line.map_or("—".into(), |l| l.to_string()));
                        ui.end_row();
                    }
                });
            })
            .header_response
            .on_hover_text(
                "Errors the firmware raised in its own code (AP_InternalError), from PM and MON, or \
                 SYS_STATUS in a telemetry log. Count: errors raised since the row before. Line: the \
                 source line that raised the last one.",
            );
    }
    if !f.stalls.is_empty() {
        part(format!("Main loop stalls ({})", f.stalls.len()), "info-faults-stalls")
            .show(ui, |ui| {
                egui::Grid::new("stall-grid").num_columns(6).striped(true).show(ui, |ui| {
                    for h in ["Time", "Longest", "Task", "MAVLink message", "Command", "Semaphore line"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for s in &f.stalls {
                        time_button(ui, s.start);
                        ui.label(format!("{:.0} ms", s.max_delay_ms));
                        ui.label(s.task.map_or("—".into(), task_text));
                        ui.label(s.mav_msg.map_or("—".into(), mav_msg_text));
                        ui.label(s.mav_cmd.map_or("—".into(), mav_cmd_text));
                        ui.label(s.sem_line.map_or("—".into(), |l| if l == 0 { "—".into() } else { l.to_string() }));
                        ui.end_row();
                    }
                });
            })
            .header_response
            .on_hover_text(
                "MON: logged every 100 ms while the main loop has been stuck for 200 ms or more. Each \
                 row is one stall, with what the loop was doing at its longest delay.",
            );
    }
}

/// Check the log's firmware commits among ArduPilot's releases: on request, as it asks GitHub.
fn release_check_ui(ui: &mut egui::Ui, st: &mut AppState, log: &logcore::Log, nodes: &[crate::dronecan::Node]) {
    let hashes = crate::releases::hashes(log, nodes);
    if hashes.is_empty() {
        return;
    }
    let busy = st.releases.busy();
    let done = hashes.iter().all(|h| st.releases.get(h).is_some());
    ui.horizontal(|ui| {
        let r = ui
            .add_enabled(!busy && !done, egui::Button::new("Check firmware releases").small())
            .on_hover_text(format!(
                "Look the firmware's git commit up among ArduPilot's release tags on GitHub, as \
                 Hardware Report does: the autopilot's and each DroneCAN node's. Sends GitHub the \
                 commits ({}) and nothing else.",
                hashes.join(", ")
            ))
            .on_disabled_hover_text(if busy {
                "Checking…"
            } else {
                "Checked: see Release, and Firmware under DroneCAN nodes"
            });
        if r.clicked() {
            st.releases.check(hashes.clone(), ui.ctx().clone());
        }
        if busy {
            ui.spinner();
        }
        // The autopilot's release or commit on GitHub (each node's links from its row).
        let url = crate::releases::firmware_hash(log).and_then(|h| st.releases.get(&h)?.url());
        if let Some(url) = url {
            ui.hyperlink_to(RichText::new("Autopilot firmware on GitHub").small(), url);
        }
        if let Some(e) = st.releases.error_for(&hashes) {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
    });
}

/// Each CAN bus: its speed, frame rates and the errors counted during the log.
fn can_buses_ui(
    ui: &mut egui::Ui,
    buses: &[crate::dronecan::Bus],
    jump_to: &mut Option<f64>,
    plot: &mut Option<String>,
) {
    egui::Grid::new("can-bus-grid").num_columns(7).striped(true).show(ui, |ui| {
        for (h, tip) in [
            ("Driver", "The CAN_Dn_ parameters that set it up"),
            ("Speed", "CAN_Pn_BITRATE, or CAN_Pn_FDBITRATE with CAN FD (CAN_Dn_UC_OPTION bit 2)"),
            ("Sent", "Frames sent per second (CANS.T): average, and highest with when"),
            ("Received", "Frames received per second (CANS.R): average, and highest with when"),
            ("Total", "Frames sent and received per second, highest with when"),
            (
                "Worst-case limit",
                "Frames per second the bus could carry if every frame were full length with the \
                 most bit stuffing, as Hardware Report works it out (classic CAN only). Most \
                 frames are shorter: the real limit is up to twice this.",
            ),
            ("Errors", "Error counters that rose during the log"),
        ] {
            ui.strong(h).on_hover_text(tip);
        }
        ui.end_row();
        for b in buses {
            ui.horizontal(|ui| {
                ui.label(b.driver.to_string());
                if ui
                    .small_button("Plot")
                    .on_hover_text(format!(
                        "Add frames received, sent and their total per second (delta({0}.R) and so on) \
                         to the active plot",
                        b.table
                    ))
                    .clicked()
                {
                    *plot = Some(b.table.clone());
                }
            });
            ui.label(match b.bitrate {
                Some(r) => format!("{} Mbit/s{}", r / 1e6, if b.fd { " FD" } else { "" }),
                None => "—".into(),
            });
            for r in [b.tx, b.rx, b.total] {
                ui.horizontal(|ui| {
                    ui.label(format!("{:.0} / {:.0}", r.mean, r.max));
                    if r.max > 0.0
                        && ui.small_button(fmt_time(r.max_time)).on_hover_text("Jump cursor to the highest").clicked()
                    {
                        *jump_to = Some(r.max_time);
                    }
                });
            }
            ui.label(match b.frame_limit() {
                Some(l) => format!("{l:.0} (peak {:.0}%)", 100.0 * b.total.max / l),
                None => "—".into(),
            });
            if b.errors.is_empty() {
                ui.label("none");
            } else {
                ui.label(b.errors.iter().map(|(f, _, n)| format!("{f} {n:.0}")).collect::<Vec<_>>().join(", "))
                    .on_hover_text(
                        b.errors
                            .iter()
                            .map(|(f, what, n)| format!("{f}: {n:.0} {what}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
            }
            ui.end_row();
        }
    });
}

/// The DroneCAN nodes: one row per device a node ID answered for.
fn can_nodes_ui(
    ui: &mut egui::Ui,
    nodes: &[crate::dronecan::Node],
    releases: &crate::releases::Releases,
    jump_to: &mut Option<f64>,
) {
    use crate::dronecan::{health_name, mode_name};
    let has_driver = nodes.iter().any(|n| n.driver.is_some());
    let cols = 6 + usize::from(has_driver);
    egui::Grid::new(("can-grid", cols)).num_columns(cols).striped(true).show(ui, |ui| {
        if has_driver {
            ui.strong("Driver").on_hover_text("The CAN_Dn_ parameters that set it up");
        }
        for h in ["Node", "Name", "Firmware", "Heartbeat", "Used for", "Unique ID"] {
            ui.strong(h);
        }
        ui.end_row();
        for n in nodes {
            // A node only heard from (no CAND) still gets its row.
            let rows = n.info.len().max(1);
            for r in 0..rows {
                let info = n.info.get(r);
                if has_driver {
                    ui.label(n.driver.map_or("—".into(), |d| d.to_string()));
                }
                ui.label(RichText::new(n.id.to_string()).monospace());
                match info {
                    Some(i) => ui.label(RichText::new(&i.name).strong()),
                    None => ui.label(RichText::new("not logged").weak()).on_hover_text(
                        "The node's heartbeat is in the log, but not its name (CAND is logged \
                         once per node, while logging)",
                    ),
                };
                match info {
                    Some(i) => {
                        let commit = i.commit.map(|c| format!(" ({c:08x})")).unwrap_or_default();
                        ui.vertical(|ui| {
                            // Unwrapped: the column takes the width it needs.
                            ui.add(
                                egui::Label::new(RichText::new(format!("{}{commit}", i.version)).monospace()).extend(),
                            )
                            .on_hover_text("Version, with the git commit of its firmware");
                            if let Some(f) = i.commit.and_then(|c| releases.get(&format!("{c:08x}"))) {
                                let text = egui::Label::new(RichText::new(f.text()).small()).extend();
                                match f.url() {
                                    Some(url) => {
                                        ui.add(egui::Link::new(RichText::new(f.text()).small()))
                                            .on_hover_text(&url)
                                            .clicked()
                                            .then(|| ui.ctx().open_url(egui::OpenUrl::new_tab(url)));
                                    }
                                    None => {
                                        ui.add(text);
                                    }
                                }
                            }
                        });
                    }
                    None => {
                        ui.label("—");
                    }
                }
                // The heartbeat and uses belong to the node: on its first row only.
                if r == 0 {
                    ui.horizontal_wrapped(|ui| match &n.status {
                        None => {
                            ui.label("—");
                        }
                        Some(s) => {
                            ui.label(health_name(s.health)).on_hover_text("The worst health it reported");
                            if s.health > 0
                                && ui
                                    .small_button(fmt_time(s.health_time))
                                    .on_hover_text("Jump cursor to the first time")
                                    .clicked()
                            {
                                *jump_to = Some(s.health_time);
                            }
                            for &(m, t) in &s.modes {
                                ui.label(mode_name(m));
                                if ui.small_button(fmt_time(t)).on_hover_text("Jump cursor to the first time").clicked()
                                {
                                    *jump_to = Some(t);
                                }
                            }
                            if let Some(&t) = s.restarts.first() {
                                let k = s.restarts.len();
                                ui.label(if k == 1 { "restarted".to_string() } else { format!("restarted {k} times") })
                                    .on_hover_text("Its uptime went back");
                                if ui
                                    .small_button(fmt_time(t))
                                    .on_hover_text("Jump cursor to the first restart")
                                    .clicked()
                                {
                                    *jump_to = Some(t);
                                }
                            }
                        }
                    });
                    ui.label(if n.uses.is_empty() { "—".into() } else { n.uses.join(", ") });
                } else {
                    ui.label("");
                    ui.label("");
                }
                // Last: the widest column, and the least often needed.
                match info.and_then(|i| i.uid.as_deref()) {
                    Some(uid) => {
                        if ui
                            .add(egui::Label::new(RichText::new(uid).monospace().small()).sense(egui::Sense::click()))
                            .on_hover_text("The node's 16-byte unique ID, in the order it sends it. Click to copy.")
                            .clicked()
                        {
                            ui.ctx().copy_text(uid.to_string());
                        }
                    }
                    None => {
                        ui.label("—");
                    }
                }
                ui.end_row();
            }
        }
    });
}

/// A section title in the Info pane.
fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).strong());
    ui.add_space(2.0);
}

/// Label / value rows: labels muted and aligned, values in the body color.
fn kv_grid(ui: &mut egui::Ui, id: &str, rows: impl FnOnce(&mut dyn FnMut(&str, String))) {
    egui::Grid::new(id).num_columns(2).striped(true).min_col_width(120.0).show(ui, |ui| {
        rows(&mut |k: &str, v: String| {
            ui.label(RichText::new(k).weak());
            ui.label(v);
            ui.end_row();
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

/// For a CSV file: how it was read (lines skipped, delimiter, the column its times come
/// from and their unit), to change a guess, with the file's first lines to check against.
fn csv_ui(ui: &mut egui::Ui, st: &mut AppState) {
    let log = st.logs[st.current].log.clone();
    let (Some(now), Some(path), Some(table)) = (&log.csv, &log.path, log.messages.get(csvlog::MESSAGE)) else {
        return;
    };
    let parsed = csvlog::parsed(&log);
    let mut pick = now.clone();
    let mut time = now.time.clone().unwrap_or(logcore::CsvTime { column: None, unit: logcore::CsvTimeUnit::Seconds });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let column_label = ui.label(RichText::new("Time column").weak()).on_hover_text("The column that holds this CSV file's times. Strake guesses it; change it if the guess is wrong. Time 0 is the earliest row, except time since boot (TimeUS, TimeMS, time_boot_ms), which keeps its values so a table exported from a log lines up with it; Unix times and dates also give the wall-clock time.");
        let shown = time.column.clone().unwrap_or_else(|| "Row number".into());
        egui::ComboBox::from_id_salt("csv-time-column")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut time.column, None, "Row number");
                for f in &table.fields {
                    if !log.enums.contains_key(&(csvlog::MESSAGE.to_string(), f.name.clone())) {
                        ui.selectable_value(&mut time.column, Some(f.name.clone()), &f.name);
                    }
                }
            })
            .response
            .labelled_by(column_label.id);
        // Another column: the unit it would be read in by itself (seconds stays from a
        // column of dates otherwise).
        if time.column != now.time.as_ref().and_then(|t| t.column.clone()) {
            if let (Some(c), Some(p)) = (&time.column, &parsed) {
                time.unit = p.unit_for(c);
            }
        }
        let clock = time.column.as_ref().is_some_and(|c| parsed.as_ref().is_some_and(|p| p.is_clock(c)));
        if clock {
            ui.label(RichText::new("dates / times").weak());
        } else if time.column.is_some() {
            egui::ComboBox::from_id_salt("csv-time-unit")
                .selected_text(time.unit.label())
                .width(48.0)
                .show_ui(ui, |ui| {
                    for u in logcore::CsvTimeUnit::ALL {
                        ui.selectable_value(&mut time.unit, u, u.label());
                    }
                })
                .response
                .on_hover_text("The time column's unit");
        }
    });
    ui.horizontal_wrapped(|ui| {
        let skip_label = ui
            .label(RichText::new("Skip lines").weak())
            .on_hover_text("Lines at the top to leave out before the header: a title, or a tool's notes");
        // Read again once the value is settled (drag let go, typing done), not at each step.
        let id = egui::Id::unique(("csv-skip", path));
        let mut skip = ui.data(|d| d.get_temp::<usize>(id)).unwrap_or(pick.skip.unwrap_or(0));
        let r = ui.add(egui::DragValue::new(&mut skip).range(0..=1000).speed(0.1)).labelled_by(skip_label.id);
        if r.dragged() || r.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, skip));
        } else {
            ui.data_mut(|d| d.remove::<usize>(id));
            if skip != pick.skip.unwrap_or(0) {
                pick.skip = Some(skip);
            }
        }
        let delimiter_label = ui.label(RichText::new("Delimiter").weak());
        let shown = pick.delimiter.map_or("Found", |d| d.label());
        egui::ComboBox::from_id_salt("csv-delimiter")
            .selected_text(shown)
            .width(80.0)
            .show_ui(ui, |ui| {
                for d in logcore::CsvDelimiter::ALL {
                    ui.selectable_value(&mut pick.delimiter, Some(d), d.label());
                }
            })
            .response
            .labelled_by(delimiter_label.id);
        // Numbers are read with `.` decimals; what a comma in one means is the user's call.
        if parsed.as_ref().is_some_and(|p| p.has_commas) || now.commas.is_some() {
            let commas_label = ui.label(RichText::new("Commas").weak()).on_hover_text(
                "What a comma inside a number means. Strake reads numbers with a decimal point \
                 and leaves cells with commas out until you say: a decimal mark (1,5 is 1.5), \
                 between thousands (1,500 is 1500), or not numbers (read as text).",
            );
            let shown = pick.commas.map_or("Not set", |c| c.label());
            egui::ComboBox::from_id_salt("csv-commas")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for c in logcore::CsvCommas::ALL {
                        ui.selectable_value(&mut pick.commas, Some(c), c.label());
                    }
                })
                .response
                .labelled_by(commas_label.id);
        }
    });
    if let Some(p) = &parsed {
        egui::CollapsingHeader::new(RichText::new("First lines of the file").weak()).id_salt("csv-head").show(
            ui,
            |ui| {
                for (i, line) in p.head.iter().enumerate() {
                    let text = RichText::new(if line.is_empty() { " " } else { line.as_str() }).monospace().small();
                    ui.label(if i < p.skip { text.weak().strikethrough() } else { text });
                }
            },
        );
    }
    if pick.skip != now.skip || pick.delimiter != now.delimiter || pick.commas != now.commas {
        // Another read of the file: its time is guessed again, unless one was chosen.
        st.set_csv_options(path.clone(), logcore::CsvOptions { time: None, ..pick });
    } else if Some(&time) != now.time.as_ref() {
        st.set_csv_options(path.clone(), logcore::CsvOptions { time: Some(time), ..pick });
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
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Plot time offset").weak()).on_hover_text(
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
        // Both logs know their wall-clock time (GPS time, or a CSV file's epoch times).
        let wall = st
            .logs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != cur)
            .find_map(|(i, l)| Some((i, l.log.utc_offset? - l.offset())));
        if let (Some((i, ref_utc)), Some(utc)) = (wall, st.logs[cur].log.utc_offset) {
            if ui
                .button(format!("Line up wall-clock time with #{}", i + 1))
                .on_hover_text("Aligns the logs so the same moment appears at the same place on the plots, using each log's clock (GPS time, or a CSV file's Unix times)")
                .clicked()
            {
                off = utc - ref_utc;
            }
        }
        if off != 0.0 && ui.button("Reset").clicked() {
            off = 0.0;
        }
    });
    st.logs[cur].set_offset(off);
}

/// Info's line for the frames dropped as exact copies, of `frames` kept. When about every
/// frame arrives twice, the same output is most likely set up twice (sim_vehicle.py's own
/// 14550 output plus an --out to the same port). When only some do, the network repeated
/// them (a repeater, a mesh or a bridge): the sender's IP packets arrive twice.
fn duplicates_note(duplicates: u64, frames: u64) -> String {
    let share = duplicates as f64 / (duplicates + frames).max(1) as f64;
    // A share under 1% says so, rather than rounding a real count down to "0%".
    let pct = match 100.0 * share {
        p if p > 0.0 && p < 1.0 => "under 1%".to_string(),
        p => format!("{p:.0}%"),
    };
    let counted = format!("{duplicates} of {} dropped ({pct}) as exact copies", duplicates + frames);
    if share >= 0.4 {
        format!(
            "{counted}: every message arrives twice. Is the same output set up twice (MAVProxy's --out or output add)?"
        )
    } else {
        format!("{counted}: some messages arrive twice, as when the network on the way repeats packets")
    }
}

#[cfg(test)]
mod tests {
    use super::duplicates_note;

    #[test]
    fn duplicates_are_counted_and_explained_by_their_share() {
        assert_eq!(
            duplicates_note(39, 325),
            "39 of 364 dropped (11%) as exact copies: some messages arrive twice, as when the network on the way repeats packets"
        );
        assert!(duplicates_note(1, 999).starts_with("1 of 1000 dropped (under 1%)"));
        let all = duplicates_note(500, 502);
        assert!(all.starts_with("500 of 1002 dropped (50%)") && all.contains("same output set up twice"), "{all}");
    }
}
