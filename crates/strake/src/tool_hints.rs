//! For the tuning panes (Spectrum, PID review, MAGFit): which time range they analyze, shown
//! as a pill, and what to log when the data they need is missing. The `LOG_BITMASK` bits are
//! each vehicle's `MASK_LOG_*` in the firmware's `defines.h`.

use egui::RichText;
use logcore::{Log, VehicleType};

/// Where a tuning pane's time range comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RangeFrom {
    /// What the plots show.
    PlotView,
    /// Kept while the plots move on (Spectrum's Hold range).
    Held,
    WholeLog,
}

impl RangeFrom {
    fn label(self) -> &'static str {
        match self {
            RangeFrom::PlotView => "plot view",
            RangeFrom::Held => "held",
            RangeFrom::WholeLog => "whole log",
        }
    }
}

/// What PID review and MAGFit analyze, in timeline time: the plots' view when `use_plot` and
/// the plots show a range, else the current log's whole span.
pub fn pane_range(st: &crate::state::AppState, use_plot: bool) -> Option<(RangeFrom, (f64, f64))> {
    if let Some(v) = st.shared.view_x.filter(|_| use_plot) {
        return Some((RangeFrom::PlotView, v));
    }
    let l = st.current_log()?;
    Some((RangeFrom::WholeLog, (l.log.t_min + l.offset(), l.log.t_max + l.offset())))
}

/// A pane's Fit button: sets `fit` for its plots to show everything again. True when clicked.
pub fn fit_button(ui: &mut egui::Ui, fit: &mut bool) -> bool {
    let r = ui.button("Fit").on_hover_text("Show the whole curves, undoing zoom and pan (or double-click a plot)");
    *fit |= r.clicked();
    r.clicked()
}

/// The Axes group of a tool whose plots are over time: Fit, for the log plots too while they are
/// linked, and Link time. `fit` is set for the tool's own plots.
pub fn time_axes(ui: &mut egui::Ui, fit: &mut bool, shared: &mut crate::state::Shared, link: &mut bool) {
    crate::util::cluster(ui, "Axes", |ui| {
        let asked = fit_button(ui, fit);
        shared.fit_asked |= asked && *link;
        crate::time_link::switch(ui, link);
    });
}

/// The Data group every tuning tool has in its toolbar: what limits the data it analyzes, and
/// its Plot sources button. `more` adds what only that tool has.
pub fn data_group(
    ui: &mut egui::Ui,
    armed_only: &mut bool,
    plot_range_only: &mut bool,
    sources: &mut Option<crate::tool_sources::Tool>,
    tool: crate::tool_sources::Tool,
    more: impl FnOnce(&mut egui::Ui),
) {
    crate::util::cluster(ui, "Data", |ui| {
        ui.checkbox(armed_only, "Armed only").on_hover_text("Leave out the time disarmed");
        ui.checkbox(plot_range_only, "Plot range only").on_hover_text(
            "Use only the time range shown in the plots (zoom them to pick a stretch of flight), and only the \
             time their filter keeps (flight modes, condition)",
        );
        crate::tool_sources::button(ui, sources, tool);
        more(ui);
    });
}

/// The Analysis group's segment length, for a tool that averages FFT segments.
pub fn segment_length(ui: &mut egui::Ui, id: &str, segment: &mut usize, lengths: &[usize]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(segment.to_string())
        .width(64.0)
        .show_ui(ui, |ui| {
            for &n in lengths {
                ui.selectable_value(segment, n, n.to_string());
            }
        })
        .response
        .on_hover_text(
            "Segment length in samples: longer gives finer frequency steps, shorter averages more segments \
             (less noise)",
        );
}

/// [`segment_length`] with Auto (`None`), which fits the length to the data
/// ([`crate::frf::Runs::welch_h1`]). `used` is the length Auto chose for the result shown.
pub fn segment_length_or_auto(
    ui: &mut egui::Ui,
    id: &str,
    segment: &mut Option<usize>,
    used: Option<usize>,
    lengths: &[usize],
) {
    let text = match (*segment, used) {
        (Some(n), _) => n.to_string(),
        (None, Some(n)) => format!("Auto ({n})"),
        (None, None) => "Auto".into(),
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(text)
        .width(84.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(segment, None, "Auto");
            for &n in lengths {
                ui.selectable_value(segment, Some(n), n.to_string());
            }
        })
        .response
        .on_hover_text(format!(
            "Segment length in samples: longer gives finer frequency steps, shorter averages more segments \
             (less noise). Auto is the longest, up to 1024, that fits at least {} times.",
            crate::frf::MIN_SEGMENTS
        ));
}

/// Says so when too few segments were averaged for the coherence to mean much.
pub fn few_segments_note(ui: &mut egui::Ui, segments: usize) {
    if segments >= crate::frf::MIN_SEGMENTS {
        return;
    }
    let text = if segments == 1 {
        "Only one segment fits, so γ² is 1 everywhere and says nothing: use a shorter one, or more time".to_string()
    } else {
        format!("Only {segments} segments fit, so γ² reads high: use a shorter one, or more time")
    };
    ui.label(RichText::new(text).small().color(ui.visuals().warn_fg_color));
}

/// Where a shown result's range came from: `plot_range` is the one it was computed over, `None`
/// for the whole log. (Not where the next result's will: the pane's setting may have changed
/// since, with the result for it still to come.)
pub fn result_from<T>(plot_range: Option<T>) -> RangeFrom {
    plot_range.map_or(RangeFrom::WholeLog, |_| RangeFrom::PlotView)
}

/// The open logs other than the current one, by id and name, for a pane's Compare menu.
pub fn other_logs(st: &crate::state::AppState) -> Vec<(crate::state::LogId, String)> {
    let cur = st.current_log().map(|l| l.id);
    st.logs.iter().filter(|l| Some(l.id) != cur).map(|l| (l.id, l.name.clone())).collect()
}

/// A pane's "Compare with" menu over `others` (see `other_logs`); drops a choice that is no
/// longer among them (closed, or now the current log). Nothing shows with one log open.
pub fn compare_menu(
    ui: &mut egui::Ui,
    id: &str,
    others: &[(crate::state::LogId, String)],
    sel: &mut Option<crate::state::LogId>,
) {
    if sel.is_some_and(|s| !others.iter().any(|(id, _)| *id == s)) {
        *sel = None;
    }
    if others.is_empty() {
        return;
    }
    let name = |s: Option<crate::state::LogId>| {
        s.and_then(|s| others.iter().find(|(id, _)| *id == s)).map_or("no other log", |(_, n)| n.as_str())
    };
    ui.label("Compare with");
    egui::ComboBox::from_id_salt(id)
        .selected_text(name(*sel))
        .width(140.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(sel, None, "no other log");
            for (lid, n) in others {
                ui.selectable_value(sel, Some(*lid), n);
            }
        })
        .response
        .on_hover_text("Overlay another open log's results, such as the flight before a retune");
}

/// A duration: `41.7 s`, `12:05` or `1:02:03`.
fn fmt_span(s: f64) -> String {
    if !s.is_finite() || s < 0.0 {
        return "—".into();
    }
    if s < 120.0 {
        return format!("{s:.1} s");
    }
    let whole = s.round() as u64;
    let (h, m, sec) = (whole / 3600, whole / 60 % 60, whole % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

/// The pill's text: `Range: plot view · 05:00.000 – 05:41.700 (41.7 s) · armed only`.
pub fn range_text(from: RangeFrom, (t0, t1): (f64, f64), clock: &crate::clock::Clock, notes: &[&str]) -> String {
    let mut s = format!("Range: {} · {} – {} ({})", from.label(), clock.fmt(t0), clock.fmt(t1), fmt_span(t1 - t0));
    for n in notes.iter().filter(|n| !n.is_empty()) {
        s.push_str(" · ");
        s.push_str(n);
    }
    s
}

/// The time range a tuning pane analyzes, in timeline time, as a small rounded pill;
/// `notes` adds what else limits the data (armed only, a flight mode).
pub fn range_pill(ui: &mut egui::Ui, from: RangeFrom, range: (f64, f64), clock: &crate::clock::Clock, notes: &[&str]) {
    let tip = match from {
        RangeFrom::PlotView => "The time range the plots show: zoom or pan them to change it",
        RangeFrom::Held => "Kept while the plots move on: untick Hold range to follow the plots again",
        RangeFrom::WholeLog => "The whole log: tick the plot range option to analyze only what the plots show",
    };
    let v = ui.visuals();
    let fill = v.widgets.inactive.weak_bg_fill;
    let stroke = egui::Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color);
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(RichText::new(range_text(from, range, clock, notes)).small()))
        .response
        .on_hover_text(tip);
}

/// The plots' filter as it is now, for a range pill ([`Filter::note`](crate::time_filter::Filter::note)).
pub fn filter_note(st: &crate::state::AppState) -> Option<String> {
    st.shared.filter.note()
}

/// Why a tool that reads DataFlash logs has nothing while the log shown is live.
pub const LIVE_NO_DATAFLASH: &str = "reads DataFlash logs (.bin, from the SD card or MAVFTP). \
A live MAVLink link doesn't carry what it needs: open the flight's .bin afterward.";

/// For a tool that reads DataFlash logs (PID review, MAGFit): while the log the panes show
/// is live, a note in place of the tool (true: draw nothing else).
pub fn live_notice(ui: &mut egui::Ui, st: &crate::state::AppState, tool: &str) -> bool {
    if !st.current_log().is_some_and(|l| l.is_live()) {
        return false;
    }
    ui.add_enabled_ui(false, |ui| ui.label(format!("{tool} {LIVE_NO_DATAFLASH}")));
    true
}

/// Guidance in the panes' warning color, for data the log lacks.
pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(ui.visuals().warn_fg_color));
}

/// Advice longer than a line on data the log lacks, folded behind a one-line summary (closed
/// at first) in the panes' warning color. In a pane with nothing else to show, use [`hint`].
pub fn advice(ui: &mut egui::Ui, id: &str, summary: &str, text: &str) {
    egui::CollapsingHeader::new(RichText::new(summary).small().color(ui.visuals().warn_fg_color))
        .id_salt(id)
        .show(ui, |ui| ui.label(RichText::new(text).small()));
}

/// `LOG_BITMASK`'s compass bit (`MASK_LOG_COMPASS`), which differs between vehicles.
fn compass_bit(v: VehicleType) -> Option<u8> {
    match v {
        VehicleType::Copter | VehicleType::Sub => Some(13),
        VehicleType::Plane => Some(10),
        VehicleType::Rover => Some(11),
        _ => None,
    }
}

/// What to log for MAGFit: the compass (`MAG`).
pub fn compass_logging(log: &Log) -> String {
    match compass_bit(log.vehicle) {
        Some(b) => format!("To log the compass, set LOG_BITMASK bit {b} (COMPASS) and fly again."),
        None => "To log the compass, turn on its bit in LOG_BITMASK and fly again.".into(),
    }
}

/// What to log for the Spectrum's gyro analysis when the log has no high-rate gyro data
/// (`ISBG` batch samples or `GYR` raw samples), only `IMU` at the logging rate or nothing.
pub fn gyro_logging(log: &Log) -> String {
    let mut s = String::from(
        "For vibration and notch tuning, log the gyro at a high rate: INS_LOG_BAT_MASK = 1 logs bursts of the \
         first IMU's samples (INS_LOG_BAT_OPT bit 2 samples before and after the filters), or LOG_BITMASK bit 19 \
         (IMU_RAW) logs every gyro sample, which makes large logs.",
    );
    // INS_RAW_LOG_OPT is in 4.5 and later: only named when this firmware has it.
    if log.params.contains_key("INS_RAW_LOG_OPT") {
        s.push_str(" INS_RAW_LOG_OPT picks the gyros and logs before and after the filters without bit 19.");
    }
    s.push_str(" Then fly again.");
    s
}

/// What to log for PID review when the log has no `RATE` or `PIDR`/`PIDP`/`PIDY`.
pub fn pid_logging(log: &Log) -> &'static str {
    match log.vehicle {
        VehicleType::Copter => {
            "Set LOG_BITMASK bit 0 (ATTITUDE_FAST) to log RATE at the loop rate, and bit 12 (PID) for \
             PIDR/PIDP/PIDY too, then fly again."
        }
        VehicleType::Plane => {
            "Set LOG_BITMASK bit 20 (ATTITUDE_FULLRATE) to log PIDR/PIDP/PIDY at the loop rate, then fly again."
        }
        _ => "Turn on fast attitude logging in LOG_BITMASK, then fly again.",
    }
}

/// How to log the rate loop fast enough for a step response, for an error that says it was
/// logged too slowly.
pub fn fast_rate_logging(log: &Log) -> &'static str {
    match log.vehicle {
        // Plane's ATTITUDE_FAST is 25 Hz (`update_logging25`); FULLRATE is the loop rate.
        VehicleType::Plane => {
            "Set LOG_BITMASK bit 20 (ATTITUDE_FULLRATE); bit 0 (ATTITUDE_FAST) gives only 25 Hz. Then fly again."
        }
        _ => "Set LOG_BITMASK bit 0 (ATTITUDE_FAST) and fly again.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_text_reads_well() {
        let c = crate::clock::Clock::boot();
        let s = range_text(RangeFrom::PlotView, (300.0, 341.7), &c, &["armed only", ""]);
        assert!(s.starts_with("Range: plot view · "), "{s}");
        assert!(s.ends_with("(41.7 s) · armed only"), "{s}");
        assert_eq!(fmt_span(725.0), "12:05");
        assert_eq!(fmt_span(3723.0), "1:02:03");
    }

    #[test]
    fn compass_bit_follows_the_vehicle() {
        assert_eq!(compass_bit(VehicleType::Copter), Some(13));
        assert_eq!(compass_bit(VehicleType::Plane), Some(10));
        assert_eq!(compass_bit(VehicleType::Rover), Some(11));
        assert_eq!(compass_bit(VehicleType::Unknown), None);
    }
}
