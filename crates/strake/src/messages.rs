//! Combined, filterable timeline of text messages, events, errors, mode changes and
//! parameter changes.

use crate::state::AppState;
use crate::util::{event_color, mode_color, param_change_color};
use egui::{Color32, RichText};
use egui_extras::{Column, TableBuilder};
use logcore::{fmt_num, EventKind};

type CacheKey = (Option<crate::state::LogKey>, String, [bool; 5], bool, SameEnums);

/// The value names the rows were built with, compared by identity. Holding the `Arc` keeps
/// its address from being reused by a later set, which a bare pointer would allow.
struct SameEnums(std::sync::Arc<crate::discrete::LogEnums>);

impl PartialEq for SameEnums {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

pub struct MessagesState {
    pub filter: String,
    pub text: bool,
    pub events: bool,
    pub errors: bool,
    pub modes: bool,
    pub params: bool,
    /// Last inputs to `build`, including the theme (row colors depend on it) and the value names.
    cache_key: Option<CacheKey>,
    rows: Vec<Row>,
    /// Entries the unchecked kinds hide (ones the filter text would show).
    hidden: usize,
    /// The cursor (timeline time) the list last scrolled to: it follows the cursor when
    /// another pane moves it.
    followed: Option<f64>,
}

impl Default for MessagesState {
    fn default() -> Self {
        MessagesState {
            filter: String::new(),
            text: true,
            events: true,
            errors: true,
            modes: true,
            params: true,
            cache_key: None,
            rows: Vec::new(),
            hidden: 0,
            followed: None,
        }
    }
}

#[derive(Clone)]
struct Row {
    t: f64,
    kind: &'static str,
    color: Color32,
    text: String,
}

/// The rows to list for `log`, filtered and in time order (the log's own time).
fn build(log: &logcore::Log, ms: &MessagesState, vis: &egui::Visuals, enums: &crate::discrete::LogEnums) -> Vec<Row> {
    // Plain text matches anywhere in a row; with * or ? it is a wildcard pattern over the
    // whole row (as MAVExplorer's messages command takes it).
    let f = ms.filter.to_ascii_lowercase();
    let glob = f.contains('*') || f.contains('?');
    let keep = |s: &str| {
        if glob {
            crate::util::wildcard_match(&f, s)
        } else {
            f.is_empty() || s.to_ascii_lowercase().contains(&f)
        }
    };
    let mut rows = Vec::new();
    if ms.text {
        for m in &log.text {
            if keep(&m.text) {
                let (kind, color) = match m.severity {
                    Some(0..=3) => ("MSG!", vis.error_fg_color),
                    Some(4) => ("MSG", vis.warn_fg_color),
                    _ => ("MSG", if vis.dark_mode { Color32::GRAY } else { Color32::from_gray(95) }),
                };
                rows.push(Row { t: m.time, kind, color, text: m.text.clone() });
            }
        }
    }
    for e in &log.events {
        let is_err = matches!(e.kind, EventKind::Error | EventKind::ErrorCleared);
        let desc = enums.event_desc(log, e);
        if ((is_err && ms.errors) || (!is_err && ms.events)) && keep(&desc) {
            let kind = match e.kind {
                EventKind::Error => "ERR",
                EventKind::ErrorCleared => "ERR ok",
                EventKind::Arm | EventKind::Disarm => "ARM",
                EventKind::Event => "EV",
            };
            rows.push(Row { t: e.time, kind, color: event_color(e.kind, vis.dark_mode), text: desc.into_owned() });
        }
    }
    if ms.modes {
        let mode_reasons = enums.field(log, "MODE", "Rsn");
        for m in &log.modes {
            let text = match m.reason {
                Some(r) => match mode_reasons.as_ref().and_then(|t| t.label(r as f64)) {
                    Some(name) => format!("{} ({name})", m.name),
                    None => format!("{} (reason {r})", m.name),
                },
                None => m.name.clone(),
            };
            if keep(&text) {
                rows.push(Row { t: m.time, kind: "MODE", color: mode_color(&m.name, vis.dark_mode), text });
            }
        }
    }
    if ms.params {
        for c in &log.param_changes {
            let auto = if c.automatic { "  (automatic)" } else { "" };
            let text = format!("{}: {} → {}{auto}", c.name, fmt_num(c.old), fmt_num(c.new));
            if keep(&text) {
                rows.push(Row { t: c.time, kind: "PARAM", color: param_change_color(c, vis.dark_mode), text });
            }
        }
    }
    // Stable sort: at equal times, kinds keep the order they were added in.
    rows.sort_by(|a, b| a.t.total_cmp(&b.t));
    rows
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    let mut ms = std::mem::take(&mut st.messages);
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut ms.filter).hint_text("Filter").desired_width(200.0));
        ui.checkbox(&mut ms.text, "Text");
        ui.checkbox(&mut ms.events, "Events");
        ui.checkbox(&mut ms.errors, "Errors");
        ui.checkbox(&mut ms.modes, "Modes");
        ui.checkbox(&mut ms.params, "Params")
            .on_hover_text("Parameter changes during the log; the firmware's own updates are gray");
    });
    let key = (
        st.current_log().map(|l| l.data_key()),
        ms.filter.clone(),
        [ms.text, ms.events, ms.errors, ms.modes, ms.params],
        ui.visuals().dark_mode,
        SameEnums(st.log_enums.clone()),
    );
    let rebuilt = ms.cache_key.as_ref() != Some(&key);
    // The same list of a live log, and newer rows: no reason to scroll.
    let grew = st.current_log().is_some_and(|l| l.is_live())
        && ms.cache_key.as_ref().is_some_and(|k| {
            k.0.map(|l| l.0) == key.0.map(|l| l.0) && (&k.1, &k.2, &k.3, &k.4) == (&key.1, &key.2, &key.3, &key.4)
        });
    if rebuilt {
        ms.rows = st.current_log().map_or_else(Vec::new, |l| build(&l.log, &ms, ui.visuals(), &st.log_enums));
        // The kinds are kept between sessions, so say when they hide anything.
        let all_kinds = MessagesState {
            filter: ms.filter.clone(),
            text: true,
            events: true,
            errors: true,
            modes: true,
            params: true,
            ..Default::default()
        };
        ms.hidden = if [ms.text, ms.events, ms.errors, ms.modes, ms.params].iter().all(|&k| k) {
            0
        } else {
            st.current_log()
                .map_or(0, |l| build(&l.log, &all_kinds, ui.visuals(), &st.log_enums).len())
                .saturating_sub(ms.rows.len())
        };
        ms.cache_key = Some(key);
    }
    if ms.hidden > 0 {
        let off: Vec<&str> = [
            (ms.text, "Text"),
            (ms.events, "Events"),
            (ms.errors, "Errors"),
            (ms.modes, "Modes"),
            (ms.params, "Params"),
        ]
        .into_iter()
        .filter_map(|(on, name)| (!on).then_some(name))
        .collect();
        ui.label(
            egui::RichText::new(format!(
                "Showing {} of {} · {} off",
                ms.rows.len(),
                ms.rows.len() + ms.hidden,
                off.join(", ")
            ))
            .color(ui.visuals().warn_fg_color)
            .small(),
        );
    }
    // In this log's own time.
    let cursor = st.shared.cursor_t.map(|t| st.to_log_time(t));
    // Row nearest the cursor (highlighted).
    let near = cursor
        .filter(|t| !t.is_nan() && !ms.rows.is_empty())
        .map(|t| ms.rows.partition_point(|r| logcore::at_or_before(r.t, t)).saturating_sub(1));
    let mut jump = None;
    let clock = st.clock();
    let offset = st.current_log().map_or(0.0, |l| l.offset());
    let mut table = TableBuilder::new(ui);
    // Compared in timeline time, as the cursor is kept: converting to the log's time and
    // back can differ in the last bit, which would scroll again after a click.
    // Also when the rows change (another log, other filters): the cursor's row moved. Not
    // when a live log only grew: whoever scrolled away is reading there.
    if st.shared.cursor_t != ms.followed || (rebuilt && !grew) {
        ms.followed = st.shared.cursor_t;
        if let Some(i) = near {
            table = table.scroll_to_row(i, Some(egui::Align::Center));
        }
    }
    table
        .striped(true)
        .sense(egui::Sense::click())
        .column(Column::exact(if clock.is_wall() { 105.0 } else { 90.0 }))
        .column(Column::exact(55.0))
        .column(Column::remainder().clip(true))
        .header(18.0, |mut h| {
            h.col(|ui| {
                ui.strong("Time");
            });
            h.col(|ui| {
                ui.strong("Type");
            });
            h.col(|ui| {
                ui.strong("Message");
            });
        })
        .body(|body| {
            body.rows(18.0, ms.rows.len(), |mut row| {
                let i = row.index();
                let r = &ms.rows[i];
                row.set_selected(Some(i) == near);
                row.col(|ui| {
                    ui.label(RichText::new(clock.fmt(r.t + offset)).monospace())
                        .on_hover_text(clock.fmt_full(r.t + offset));
                });
                row.col(|ui| {
                    ui.label(RichText::new(r.kind).color(r.color).monospace());
                });
                // One line per row: a long message is cut short, whole on hover.
                row.col(|ui| {
                    ui.add(egui::Label::new(&r.text).truncate());
                });
                if row.response().clicked() {
                    jump = Some(r.t);
                }
            });
        });
    if let Some(t) = jump {
        st.shared.center_on(st.to_timeline(t));
        ms.followed = st.shared.cursor_t; // clicked here: the row is already in view
    }
    st.messages = ms;
}

/// Events & messages' kinds shown, kept between sessions (the filter text is not).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub text: bool,
    pub events: bool,
    pub errors: bool,
    pub modes: bool,
    pub params: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        MessagesState::default().prefs()
    }
}

impl MessagesState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs { text: self.text, events: self.events, errors: self.errors, modes: self.modes, params: self.params }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.text = p.text;
        self.events = p.events;
        self.errors = p.errors;
        self.modes = p.modes;
        self.params = p.params;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Event, Log, LogFormat, ModeChange, ParamChange, TextMsg};

    fn log() -> Log {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.text = vec![
            TextMsg { time: 3.0, severity: Some(6), text: "EKF3 IMU0 is using GPS".into() },
            TextMsg { time: 1.0, severity: Some(2), text: "PreArm: Bad GPS".into() },
        ];
        log.events = vec![
            Event { time: 2.0, kind: EventKind::Arm, desc: "ARMED".into() },
            Event { time: 5.0, kind: EventKind::Error, desc: "GPS: glitch".into() },
        ];
        log.modes = vec![ModeChange { time: 2.0, num: 10, name: "AUTO".into(), reason: Some(2) }];
        log.param_changes =
            vec![ParamChange { time: 4.0, name: "WP_SPEED".into(), old: 2.0, new: 3.5, automatic: false }];
        log
    }

    fn rows(ms: &MessagesState) -> Vec<(f64, &'static str, String)> {
        let enums = crate::discrete::LogEnums::load();
        build(&log(), ms, &egui::Visuals::dark(), &enums).into_iter().map(|r| (r.t, r.kind, r.text)).collect()
    }

    /// Scrolled away from the cursor, the list stays there while a live log grows; another
    /// filter, or the cursor moved, shows the cursor's row again.
    #[test]
    fn a_live_log_growing_leaves_the_scroll() {
        let log = |n: usize| {
            let mut l = Log::new(LogFormat::Tlog);
            l.text =
                (0..n).map(|i| TextMsg { time: i as f64, severity: Some(6), text: format!("message {i}.") }).collect();
            l
        };
        let mut p = crate::ui_test::Pane::new(log(1000), true, ui);
        let has = |shown: &[String], i: usize| shown.contains(&format!("message {i}."));
        p.st.shared.cursor_t = Some(500.0);
        assert!(has(&p.show(vec![]), 500), "at the cursor");
        let away = p.wheel(3000.0);
        assert!(!has(&away, 500), "scrolled away: {away:?}");
        p.st.logs[0].set_log(log(1010));
        assert_eq!(p.show(vec![]), away, "left there");
        p.st.messages.filter = "message".into();
        assert!(has(&p.show(vec![]), 500), "another filter");
        p.wheel(3000.0);
        p.st.shared.cursor_t = Some(700.0);
        assert!(has(&p.show(vec![]), 700), "the cursor moved");
    }

    #[test]
    fn every_kind_in_time_order() {
        let r = rows(&MessagesState::default());
        let kinds: Vec<_> = r.iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(kinds, [(1.0, "MSG!"), (2.0, "ARM"), (2.0, "MODE"), (3.0, "MSG"), (4.0, "PARAM"), (5.0, "ERR")]);
        assert!(
            r[2].2.starts_with("AUTO (") && !r[2].2.contains("reason 2"),
            "expected named mode reason, got {:?}",
            r[2].2
        );
        assert_eq!(r[4].2, "WP_SPEED: 2 → 3.5");
    }

    #[test]
    fn filters_by_kind_and_text() {
        let only_errors =
            MessagesState { text: false, events: false, modes: false, params: false, ..Default::default() };
        assert_eq!(rows(&only_errors).iter().map(|r| r.1).collect::<Vec<_>>(), ["ERR"]);
        // Text matches any kind's wording, case ignored.
        let gps = MessagesState { filter: "gps".into(), ..Default::default() };
        let r = rows(&gps);
        assert_eq!(r.iter().map(|r| r.0).collect::<Vec<_>>(), [1.0, 3.0, 5.0]);
        let speed = MessagesState { filter: "WP_".into(), ..Default::default() };
        assert_eq!(rows(&speed).len(), 1);
    }
}
