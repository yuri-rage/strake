//! The Request rates dialog of a live log: a rate to ask for per message.

use super::{Rate, RateRow, RateState};
use crate::state::{AppState, LoadedLog, LogId};
use logcore::Log;
use std::time::Duration;

/// Messages worth offering even before any has arrived.
const USEFUL: [&str; 15] = [
    "ATTITUDE",
    "ATTITUDE_QUATERNION",
    "GLOBAL_POSITION_INT",
    "LOCAL_POSITION_NED",
    "VFR_HUD",
    "SERVO_OUTPUT_RAW",
    "RC_CHANNELS",
    "SYS_STATUS",
    "BATTERY_STATUS",
    "NAV_CONTROLLER_OUTPUT",
    "RAW_IMU",
    "SCALED_IMU2",
    "VIBRATION",
    "ESC_TELEMETRY_1_TO_4",
    "PID_TUNING",
];

/// Ready-made requests: name, what it sets, and the rates.
type Preset = (&'static str, &'static str, &'static [(&'static str, &'static str)]);
const PRESETS: [Preset; 2] = [
    (
        "Attitude tuning",
        "ATTITUDE at 50 Hz; PID_TUNING, RC_CHANNELS and SERVO_OUTPUT_RAW at 25 Hz (PID_TUNING needs GCS_PID_MASK set)",
        &[("ATTITUDE", "50"), ("PID_TUNING", "25"), ("RC_CHANNELS", "25"), ("SERVO_OUTPUT_RAW", "25")],
    ),
    (
        "Position",
        "GLOBAL_POSITION_INT and LOCAL_POSITION_NED at 10 Hz",
        &[("GLOBAL_POSITION_INT", "10"), ("LOCAL_POSITION_NED", "10")],
    ),
];

/// The dialog's state: the log, and each message with the rate typed for it.
pub struct RatesDialog {
    log: LogId,
    rows: Vec<(String, String)>,
    /// A message to add to the list, by name (any the MAVLink definitions have).
    add: String,
}

impl RatesDialog {
    /// Every message the vehicle has sent so far, and the useful ones.
    pub fn new(l: &LoadedLog) -> Self {
        let mut names: Vec<String> = l.log.messages.keys().filter(|k| !k.contains('[')).cloned().collect();
        names.extend(USEFUL.iter().map(|s| s.to_string()));
        names.sort();
        names.dedup();
        RatesDialog { log: l.id, rows: names.into_iter().map(|n| (n, String::new())).collect(), add: String::new() }
    }

    /// Fill in a preset's rates, by (start of) name.
    pub fn preset(&mut self, name: &str) {
        let n = name.trim().to_ascii_lowercase();
        let Some((_, _, set)) = PRESETS.iter().find(|p| p.0.to_ascii_lowercase().starts_with(&n)) else { return };
        for (row, text) in &mut self.rows {
            if let Some((_, v)) = set.iter().find(|(m, _)| m == row) {
                *text = v.to_string();
            }
        }
    }
}

/// Messages a second of `name` over the last five seconds of `log`.
fn measured(log: &Log, name: &str) -> Option<f64> {
    let t = &log.messages.get(name)?.time;
    let span = (log.t_max - log.t_min).min(5.0);
    if span <= 0.0 {
        return None;
    }
    let from = log.t_max - span;
    Some(t.iter().rev().take_while(|&&x| x > from).count() as f64 / span)
}

pub fn rates_window(ctx: &egui::Context, st: &mut AppState) {
    let Some(mut dlg) = st.rates_dialog.take() else { return };
    // Gone when the log closes or its connection ends.
    let Some(l) = st.logs.iter().find(|l| l.id == dlg.log) else { return };
    let Some(k) = l.live.as_ref().filter(|k| k.running()) else { return };
    let (log, rates) = (l.log.clone(), k.rates.clone());
    // Messages that started arriving since it opened join the list.
    for name in log.messages.keys().filter(|k| !k.contains('[')) {
        if let Err(i) = dlg.rows.binary_search_by(|(n, _)| n.as_str().cmp(name)) {
            dlg.rows.insert(i, (name.clone(), String::new()));
        }
    }
    let title = format!("Request rates · {}", l.name);
    let mut send = false;
    let closed = crate::dialog::modal(ctx, "live-rates", &title, 540.0, |ui| {
        crate::dialog::note(
            ui,
            "Asks the vehicle to send each message at the rate entered: Hz, default (its own rate) or \
             off. Blank rows aren't changed. Strake sends one SET_MESSAGE_INTERVAL command per row and \
             nothing else, so the vehicle never treats it as a ground station for failsafes.",
        );
        if let Some(sys) = super::lock(&rates).ours {
            crate::dialog::note(
                ui,
                format!(
                    "Sent as system {sys}, component 155 (a logging component), an id nothing else on this link uses."
                ),
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Presets:");
            for (name, tip, set) in PRESETS {
                if ui.button(name).on_hover_text(tip).clicked() {
                    for (row, text) in &mut dlg.rows {
                        if let Some((_, v)) = set.iter().find(|(n, _)| n == row) {
                            *text = v.to_string();
                        }
                    }
                }
            }
            if ui.button("All to default").on_hover_text("Every row: the vehicle's own rate").clicked() {
                for (_, text) in &mut dlg.rows {
                    *text = "default".into();
                }
            }
            if ui.button("Clear").clicked() {
                for (_, text) in &mut dlg.rows {
                    text.clear();
                }
            }
        });
        // Any message the definitions have, even one not sent yet (GPS_RAW_INT, RPM, …).
        ui.horizontal(|ui| {
            ui.label("Add message:");
            let r = ui.add(egui::TextEdit::singleline(&mut dlg.add).hint_text("GPS_RAW_INT").desired_width(200.0));
            let name = dlg.add.trim().to_ascii_uppercase();
            let known = st.dialect.message_id(&name).is_some();
            let go = ui.add_enabled(known, egui::Button::new("Add")).clicked()
                || (known && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if !name.is_empty() && !known {
                ui.colored_label(ui.visuals().error_fg_color, "not in the MAVLink definitions");
            }
            if go {
                if let Err(i) = dlg.rows.binary_search_by(|(n, _)| n.as_str().cmp(&name)) {
                    dlg.rows.insert(i, (name, String::new()));
                }
                dlg.add.clear();
            }
        });
        ui.add_space(4.0);
        let answers = super::lock(&rates).rows.clone();
        let mut bad = false;
        // The list scrolls; the presets above and Send below stay in view.
        egui::ScrollArea::vertical().max_height((ctx.content_rect().height() * 0.45).max(160.0)).show(ui, |ui| {
            egui::Grid::new("live-rates-grid").striped(true).num_columns(4).show(ui, |ui| {
                ui.label(egui::RichText::new("Message").strong());
                ui.label(egui::RichText::new("Now").strong()).on_hover_text("Messages a second, over the last 5 s");
                ui.label(egui::RichText::new("Ask for").strong());
                ui.label(egui::RichText::new("Answer").strong());
                ui.end_row();
                for (name, text) in &mut dlg.rows {
                    ui.label(egui::RichText::new(name.as_str()).monospace());
                    ui.label(measured(&log, name).map_or("—".into(), |r| format!("{r:.1} Hz")));
                    let parsed = Rate::parse(text);
                    let mut edit = egui::TextEdit::singleline(text).desired_width(80.0).hint_text("as is");
                    if parsed.is_err() {
                        bad = true;
                        edit = edit.text_color(ui.visuals().error_fg_color);
                    }
                    let r = ui.add(edit);
                    if let Err(e) = parsed {
                        r.on_hover_text(e);
                    }
                    match answers.iter().find(|a| &a.name == name) {
                        Some(a) => answer(ui, a),
                        None => {
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
            });
        });
        let busy = answers.iter().any(|a| matches!(a.state, RateState::Queued | RateState::Sent(_)));
        if busy {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        crate::dialog::note(
            ui,
            "Rates apply to the link the requests arrive on and last until the vehicle reboots, or until a \
             ground station sets stream rates. MAVProxy (and so sim_vehicle.py) does that every 15 s, \
             undoing these within seconds: type “set streamrate -1” in MAVProxy first.",
        );
        let any = dlg.rows.iter().any(|(_, t)| !t.trim().is_empty());
        crate::dialog::buttons(ui, |ui| {
            if ui.add_enabled(any && !bad && !busy, egui::Button::new("Send")).clicked() {
                send = true;
            }
        });
    });
    if send {
        let rows: Vec<RateRow> = dlg
            .rows
            .iter()
            .filter_map(|(name, text)| {
                let rate = Rate::parse(text).ok().flatten()?;
                let msgid = st.dialect.message_id(name)?;
                Some(RateRow { msgid, name: name.clone(), rate, state: RateState::Queued })
            })
            .collect();
        super::lock(&rates).rows = rows;
    }
    if !closed {
        st.rates_dialog = Some(dlg);
    }
}

/// A row's answer: what was asked and how it went.
fn answer(ui: &mut egui::Ui, a: &RateRow) {
    let fine = matches!(a.state, RateState::Answered(0) | RateState::Queued | RateState::Sent(_));
    let color = if fine { ui.visuals().text_color() } else { ui.visuals().error_fg_color };
    let tip = match a.state {
        RateState::Answered(2) => {
            "The vehicle doesn't have this message, or the rate is faster than its main loop (SCHED_LOOP_RATE)"
        }
        RateState::SendFailed => {
            "Not sent: Strake has no address for the vehicle yet, or the network refused the request"
        }
        RateState::NoReply => {
            "No COMMAND_ACK within 1.5 s. Usually MAV_OPTIONS bit 0 is set (accept commands only from the ground \
             station's system id, which Strake doesn't use), the link is one-way, or a router isn't forwarding commands"
        }
        _ => "",
    };
    let r = ui.colored_label(color, format!("{}: {}", a.rate.label(), a.state.label()));
    if !tip.is_empty() {
        r.on_hover_text(tip);
    }
}
