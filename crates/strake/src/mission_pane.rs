//! The mission as a table: every command stored on the vehicle, with its parameters named
//! as MAVLink defines them, and when each was started.

use crate::map::plan_views;
use crate::state::AppState;
use egui::{Align, RichText};
use egui_extras::{Column, TableBuilder};
use logcore::{fmt_num, Log, Mission, MissionItem, PlanKind};
use tlog::Dialect;

#[derive(Default)]
pub struct MissionState {
    /// The version shown, or `None` to follow the cursor (per list, as the map keeps them;
    /// only the mission's is used), for the log in `pinned_for` only.
    pin: [Option<usize>; 3],
    pinned_for: Option<crate::state::LogId>,
    /// The version and item the table last scrolled to: it follows the item being flown.
    followed: Option<(usize, u32)>,
    selected: Option<Selected>,
    /// The selection is new: the map moves to it if it is out of view.
    pub(crate) reveal: bool,
}

/// The command selected in the table, which the map marks.
struct Selected {
    item: MissionItem,
    /// Its params 5 to 7 are a position.
    placed: bool,
}

impl MissionState {
    /// A command of log `id` is selected.
    pub(crate) fn has_selection(&self, id: crate::state::LogId) -> bool {
        self.pinned_for == Some(id) && self.selected.is_some()
    }

    pub(crate) fn clear_selection(&mut self) {
        self.selected = None;
    }

    /// The selected command of log `id`, if it has a location.
    pub(crate) fn selected_place(&self, id: crate::state::LogId) -> Option<MissionItem> {
        let s = self.selected.as_ref().filter(|s| self.pinned_for == Some(id) && s.placed && s.item.has_position())?;
        Some(s.item.clone())
    }

    /// Keep the selection while the mission listed has exactly that command, and drop it
    /// otherwise: another version came up, or a live log's mission changed.
    fn check_selection(&mut self, mission: &Mission) {
        self.selected.take_if(|s| !mission.items.contains(&s.item));
    }

    /// Start afresh if the state is another log's.
    fn of_log(&mut self, id: crate::state::LogId) {
        if self.pinned_for != Some(id) {
            *self = MissionState { pinned_for: Some(id), ..Default::default() };
        }
    }

    /// Show version `k` of log `id`'s mission, or the one in effect at the cursor.
    pub(crate) fn show_version(&mut self, id: crate::state::LogId, k: Option<usize>) {
        self.of_log(id);
        self.pin[PlanKind::Mission as usize] = k;
    }
}

/// A command's seven parameters. Params 5 to 7 are the item's position; for a command that
/// has other numbers there, 5 and 6 are given back as they were sent.
fn params(m: &MissionItem, placed: bool) -> [f64; 7] {
    let raw = |v: f64| if placed || !m.scaled { v } else { (v * 1e7).round() };
    let [p1, p2, p3, p4] = m.params;
    [p1, p2, p3, p4, raw(m.lat), raw(m.lon), m.alt]
}

/// Whether `m`'s params 5 to 7 are a latitude, longitude and altitude.
fn is_placed(d: &Dialect, m: &MissionItem) -> bool {
    // The ROI commands' are, but the definitions label them X, Y and Z or not at all.
    const NAV_ROI: u32 = 80;
    const DO_SET_ROI: u32 = 201;
    match d.command_params(m.cmd) {
        Some(p) => p[4].label.starts_with("Latitude") || matches!(m.cmd, NAV_ROI | DO_SET_ROI),
        None => m.has_position(),
    }
}

/// The command's name without `MAV_CMD_`: `NAV_WAYPOINT`.
fn command_name(d: &Dialect, cmd: u32) -> String {
    d.enum_table("MAV_CMD")
        .and_then(|t| t.entry(cmd as f64))
        .map_or_else(|| logcore::vehicle::mav_cmd_name(cmd), |e| e.name.clone())
}

/// Param `i` (from 0) as `Hold 5 s`, or `P3 5` when the definitions don't name it.
fn param_text(d: &Dialect, cmd: u32, i: usize, v: f64) -> String {
    let p = d.command_params(cmd).map(|p| &p[i]).filter(|p| !p.label.is_empty());
    let Some(p) = p else { return format!("P{} {}", i + 1, fmt_num(v)) };
    let units = p.units.as_ref().map(|u| format!(" {u}")).unwrap_or_default();
    // A bitmask's 0 has no name: it can mean all of them (DO_FENCE_ENABLE's Types), not none.
    let table = p.enum_name.as_ref().and_then(|e| d.enum_table(e)).filter(|t| !(t.bitmask && v == 0.0));
    let name = table.and_then(|t| t.label(v));
    let name = name.map(|n| format!(" ({n})")).unwrap_or_default();
    format!("{} {}{units}{name}", p.label, fmt_num(v))
}

/// The parameters to list in a row, other than a position. A zero is left out where it
/// means "not set": for a navigation command, and for a parameter without a name.
fn params_text(d: &Dialect, m: &MissionItem) -> String {
    let placed = is_placed(d, m);
    let labeled = |i: usize| d.command_params(m.cmd).is_some_and(|p| !p[i].label.is_empty());
    params(m, placed)
        .into_iter()
        .enumerate()
        .take(if placed { 4 } else { 7 })
        .filter(|&(i, v)| !v.is_nan() && (v != 0.0 || (labeled(i) && !m.is_nav())))
        .map(|(i, v)| param_text(d, m.cmd, i, v))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `100 m above home`, in the chosen unit.
fn altitude_text(m: &MissionItem, units: &crate::units::Units) -> String {
    // MAV_FRAME: the _INT frames are the same heights.
    let above = match m.frame {
        0 | 5 => " AMSL".into(),
        3 | 6 => " above home".into(),
        10 | 11 => " above terrain".into(),
        f => format!(" (frame {f})"),
    };
    format!("{} {}{above}", fmt_num((units.alt(m.alt) * 100.0).round() / 100.0), units.alt_unit())
}

/// When item `seq` of version `k` was started (the log's own time): while that version was in
/// effect, and before it if the item was already under way when the version came and is the
/// same in every version since its start. Never for home (item 0), which isn't flown.
fn starts(log: &Log, k: usize, seq: u32) -> Vec<f64> {
    if seq == 0 {
        return Vec::new();
    }
    let versions = log.plans.get(PlanKind::Mission);
    let begin = versions[k].time;
    let end = versions.get(k + 1).map_or(f64::INFINITY, |m| m.time);
    let item = |v: &Mission| v.items.iter().find(|m| m.seq == seq).cloned();
    let before = log.mission_seq.partition_point(|s| s.0 < begin).checked_sub(1).map(|i| log.mission_seq[i]);
    let under_way = before.filter(|&(t, s)| {
        let since = log.plans.at(PlanKind::Mission, t);
        s == seq && since.is_some_and(|v| versions[v..k].iter().all(|v| item(v) == item(&versions[k])))
    });
    let during = log.mission_seq.iter().filter(|&&(t, s)| s == seq && t >= begin && t < end);
    under_way.iter().chain(during).map(|s| s.0).collect()
}

/// The start a click on a command goes to, of its `times` ([`starts`]): the next one after
/// the cursor, then the first again. That is the first since the version took effect at
/// `begin`, if there is one: the earlier start is in the version before, which the table
/// then changes to.
fn next_start(times: &[f64], begin: f64, cursor: Option<f64>) -> Option<f64> {
    let next = times.iter().find(|&&t| cursor.is_some_and(|c| t > c + 1e-6));
    next.or(times.iter().find(|&&t| t >= begin)).or(times.first()).copied()
}

/// The version shown with the cursor at `cursor`, and the item being flown if that version
/// is the one in effect.
fn shown_and_flown(log: &Log, pin: &mut [Option<usize>; 3], cursor: Option<f64>) -> Option<(usize, u32)> {
    let view = plan_views(log, pin, cursor).swap_remove(PlanKind::Mission as usize);
    Some((view.shown?, view.seq.filter(|_| view.is_active())?))
}

/// Everything the log and the definitions say about an item, for its tooltip.
fn details(ui: &mut egui::Ui, d: &Dialect, m: &MissionItem) {
    ui.set_max_width(460.0);
    ui.strong(format!("{} (MAV_CMD {})", command_name(d, m.cmd), m.cmd));
    let about = d.enum_table("MAV_CMD").and_then(|t| t.entry(m.cmd as f64)).map_or("", |e| &e.description);
    if !about.is_empty() {
        ui.label(about);
    }
    for (i, v) in params(m, is_placed(d, m)).into_iter().enumerate() {
        let about = d.command_params(m.cmd).map(|p| &p[i]);
        let used = about.is_some_and(|p| !p.label.is_empty());
        if !used && (v == 0.0 || v.is_nan()) {
            continue;
        }
        ui.label(param_text(d, m.cmd, i, v));
        if let Some(p) = about.filter(|p| !p.description.is_empty()) {
            ui.label(RichText::new(&p.description).weak().small());
        }
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(l) = st.current_log() else {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    };
    let (id, log, offset) = (l.id, l.log.clone(), l.offset());
    if log.plans.get(PlanKind::Mission).is_empty() {
        crate::util::empty_pane(ui, "This log has no mission");
        return;
    }
    let mut ms = std::mem::take(&mut st.mission);
    ms.of_log(id);
    let cursor = st.shared.cursor_t.map(|t| st.to_log_time(t));
    let views = plan_views(&log, &mut ms.pin, cursor);
    let view = &views[PlanKind::Mission as usize];
    let k = view.shown.unwrap_or(0);
    let mission: &Mission = &log.plans.get(PlanKind::Mission)[k];

    ms.check_selection(mission);

    ui.horizontal_wrapped(|ui| {
        if view.n > 1 {
            crate::plot::toolbar_menu(ui, true, "Mission version", |ui| {
                view.version_choices(ui, &log, &mut ms.pin[PlanKind::Mission as usize]);
            })
            .on_hover_text("Which version of the mission to list");
        }
        if ui
            .button("Export…")
            .on_hover_text("Save the mission as a .waypoints file, or other versions, fences and rally points")
            .clicked()
        {
            st.export_plans = Some(crate::state::PlanExport::new(id, &log, &[(PlanKind::Mission, k)]));
        }
        let n = mission.items.len();
        let clear = ui.add_enabled(ms.selected.is_some(), egui::Button::new("Clear selection"));
        if clear.on_hover_text("Select no command, and take its mark off the map").clicked() {
            ms.clear_selection();
        }
        ui.label(format!("{n} item{}", if n == 1 { "" } else { "s" }));
        if let Some((text, warn)) = view.status(&log) {
            let color = if warn { ui.visuals().warn_fg_color } else { ui.visuals().weak_text_color() };
            ui.colored_label(color, text);
        }
    });

    // Of the version listed: one just chosen in the menu is listed from the next frame.
    let at = view.shown.zip(view.seq.filter(|_| view.is_active()));
    let flown = at.map(|a| a.1);
    let clock = st.clock();
    let units = st.settings.units;
    let d = st.dialect.clone();
    let mut jump = None;
    let mut select = None;
    egui::ScrollArea::horizontal().id_salt("mission-table").show(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        // Text that can be selected would take the row's clicks.
        ui.style_mut().interaction.selectable_labels = false;
        let mut table = TableBuilder::new(ui);
        if at != ms.followed {
            ms.followed = at;
            if let Some(i) = flown.and_then(|s| mission.items.iter().position(|m| m.seq == s)) {
                table = table.scroll_to_row(i, Some(Align::Center));
            }
        }
        table
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::exact(44.0))
            .column(Column::initial(190.0).resizable(true).clip(true))
            .column(Column::initial(140.0).resizable(true).clip(true))
            .column(Column::initial(175.0).resizable(true).clip(true))
            .column(Column::initial(if clock.is_wall() { 135.0 } else { 120.0 }).resizable(true).clip(true))
            .column(Column::remainder().at_least(220.0).clip(true))
            .header(18.0, |mut h| {
                for name in ["#", "Command", "Altitude", "Position", "Started", "Parameters"] {
                    h.col(|ui| {
                        ui.strong(name);
                    });
                }
            })
            .body(|body| {
                body.rows(18.0, mission.items.len(), |mut row| {
                    let m = &mission.items[row.index()];
                    let placed = is_placed(&d, m);
                    row.set_selected(ms.selected.as_ref().is_some_and(|s| s.item.seq == m.seq));
                    // The command being flown: an arrow and strong text, apart from the selection.
                    let flying = flown == Some(m.seq);
                    row.col(|ui| {
                        if flying {
                            ui.strong(format!("▶ {}", m.seq));
                        } else {
                            ui.label(m.seq.to_string());
                        }
                    });
                    row.col(|ui| {
                        // ArduPilot keeps home as item 0.
                        let home = if m.seq == 0 { " (home)" } else { "" };
                        let name = RichText::new(format!("{}{home}", command_name(&d, m.cmd)));
                        ui.label(if flying { name.strong() } else { name });
                    });
                    row.col(|ui| {
                        if placed && (m.alt != 0.0 || m.has_position()) {
                            ui.label(altitude_text(m, &units));
                        }
                    });
                    row.col(|ui| {
                        if placed && m.has_position() {
                            ui.label(format!("{:.7}, {:.7}", m.lat, m.lon));
                        }
                    });
                    let times = starts(&log, k, m.seq);
                    row.col(|ui| {
                        if let Some(&t) = times.first() {
                            let more = if times.len() > 1 { format!(" ({}×)", times.len()) } else { String::new() };
                            ui.label(format!("{}{more}", clock.fmt(t + offset)));
                        }
                    });
                    row.col(|ui| {
                        ui.label(params_text(&d, m));
                    });
                    let r = row.response();
                    if r.clicked() {
                        select = Some(Selected { item: m.clone(), placed });
                        jump = next_start(&times, mission.time, cursor);
                    }
                    r.on_hover_ui(|ui| details(ui, &d, m));
                });
            });
    });
    if select.is_some() {
        ms.selected = select;
        ms.reveal = true;
    }
    if let Some(t) = jump {
        st.shared.center_on(st.to_timeline(t));
        // Clicked here: the row is in view, and has to stay there for a second click.
        let cursor = st.shared.cursor_t.map(|t| st.to_log_time(t));
        ms.followed = shown_and_flown(&log, &mut ms.pin, cursor);
    }
    st.mission = ms;
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::LogFormat;

    fn item(seq: u32, cmd: u32, params: [f64; 4], lat: f64, lon: f64, alt: f64) -> MissionItem {
        MissionItem { seq, cmd, params, lat, lon, alt, frame: 3, scaled: true }
    }

    fn text(m: &MissionItem) -> String {
        params_text(Dialect::bundled(), m)
    }

    #[test]
    fn parameters_are_named_with_units_and_values() {
        assert_eq!(text(&item(1, 16, [5.0, 0.0, 0.0, 0.0], -35.0, 149.0, 20.0)), "Hold 5 s");
        assert_eq!(text(&item(1, 16, [f64::NAN; 4], -35.0, 149.0, 20.0)), "", "NaN: not set");
        assert_eq!(
            text(&item(2, 178, [1.0, 7.5, 0.0, 0.0], 0.0, 0.0, 0.0)),
            "Speed Type 1 (GROUNDSPEED) · Speed 7.5 m/s · Throttle 0 %"
        );
        assert_eq!(text(&item(3, 181, [2.0, 0.0, 0.0, 0.0], 0.0, 0.0, 0.0)), "Instance 2 · Setting 0", "0 is off");
        // Without a label, by number.
        assert_eq!(text(&item(4, 205, [-90.0, 0.0, 0.0, 0.0], 0.0, 0.0, 2.0)), "P1 -90 · Mode 2 (MAVLINK_TARGETING)");
        assert_eq!(text(&item(5, 60000, [0.0, 3.0, 0.0, 0.0], 0.0, 0.0, 0.0)), "P2 3", "an unknown command");
    }

    /// The ROI commands hold a position, though the definitions don't call it a latitude.
    #[test]
    fn a_region_of_interest_has_a_position() {
        for cmd in [80, 201] {
            let m = item(1, cmd, [0.0; 4], -35.0, 149.0, 5.0);
            assert!(is_placed(Dialect::bundled(), &m), "{cmd}");
            assert!(!text(&m).contains("149"), "{}", text(&m));
        }
    }

    #[test]
    fn altitudes_are_in_the_chosen_unit() {
        let m = item(1, 16, [0.0; 4], -35.0, 149.0, 30.48);
        let shown = |name| {
            let (_, units) = crate::units::Units::PRESETS.iter().find(|p| p.0 == name).unwrap();
            altitude_text(&m, units)
        };
        assert_eq!(shown("Metric"), "30.48 m above home");
        assert_eq!(shown("Imperial"), "100 ft above home");
    }

    /// Params 5 and 6 of a command without a position, which CMD logs as Lat and Lng.
    #[test]
    fn numbers_logged_as_a_position_read_as_sent() {
        let m = item(1, 42702, [1.0, 10.0, 0.5, 0.0], 3e-7, -4e-7, 0.0);
        assert!(!is_placed(Dialect::bundled(), &m));
        assert_eq!(text(&m), "command 1 · timeout 10 s · arg1 0.5 · arg2 0 · arg3 3 · arg4 -4");
        // MISSION_ITEM's are plain numbers.
        let m = MissionItem { lat: 3.0, lon: -4.0, scaled: false, ..m };
        assert!(text(&m).ends_with("arg3 3 · arg4 -4"));
        assert!(is_placed(Dialect::bundled(), &item(1, 201, [0.0; 4], -35.0, 149.0, 0.0)), "DO_SET_ROI");
    }

    #[test]
    fn starts_belong_to_the_version_in_effect() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        let v = |time| Mission { time, items: vec![item(1, 16, [0.0; 4], -35.0, 149.0, 20.0)] };
        log.plans.set(PlanKind::Mission, vec![v(10.0), v(50.0)]);
        log.mission_seq = vec![(12.0, 1), (20.0, 2), (30.0, 1), (50.0, 1)];
        assert_eq!(starts(&log, 0, 1), [12.0, 30.0]);
        assert_eq!(starts(&log, 1, 1), [30.0, 50.0], "under way when the second came");
        assert!(starts(&log, 1, 2).is_empty());
    }

    /// A bitmask's 0 isn't called "none": here it means all fences.
    #[test]
    fn a_bitmask_of_zero_has_no_name() {
        let fence = |types| text(&item(1, 207, [1.0, types, 0.0, 0.0], 0.0, 0.0, 0.0));
        assert_eq!(fence(0.0), "Enable 1 · Types 0");
        assert!(fence(2.0).starts_with("Enable 1 · Types 2 ("), "{}", fence(2.0));
    }

    #[test]
    fn a_command_under_way_when_a_version_appears_keeps_its_start() {
        let wp = |seq, alt| item(seq, 16, [0.0; 4], -35.0, 149.0, alt);
        let v = |time, alt2| Mission { time, items: vec![wp(0, 0.0), wp(1, 20.0), wp(2, alt2)] };
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.plans.set(PlanKind::Mission, vec![v(10.0, 20.0), v(50.0, 30.0), v(60.0, 30.0)]);
        log.mission_seq = vec![(12.0, 2), (40.0, 1), (70.0, 2)];
        assert_eq!(starts(&log, 1, 1), [40.0], "under way, and the same");
        assert_eq!(starts(&log, 2, 1), [40.0], "since two versions ago");
        assert_eq!((starts(&log, 1, 2), starts(&log, 2, 2)), (vec![], vec![70.0]), "not under way");
        log.mission_seq = vec![(40.0, 2), (55.0, 2)];
        assert_eq!(starts(&log, 1, 2), [55.0], "another command by that number");
        assert_eq!(starts(&log, 2, 2), [55.0]);
        // Before any version, what was flown isn't known.
        log.mission_seq = vec![(5.0, 1)];
        assert!(starts(&log, 0, 1).is_empty());
    }

    #[test]
    fn a_click_prefers_starts_in_the_version_shown() {
        let times = [40.0, 55.0, 58.0];
        assert_eq!(next_start(&times, 50.0, Some(55.0)), Some(58.0));
        assert_eq!(next_start(&times, 50.0, Some(58.0)), Some(55.0), "not back to the version before");
        assert_eq!(next_start(&times, 50.0, Some(20.0)), Some(40.0));
        assert_eq!(next_start(&times[..1], 50.0, Some(58.0)), Some(40.0), "its only start");
        assert_eq!(next_start(&[], 50.0, Some(58.0)), None);
    }

    /// Click in a pane at `(x, y)`; the texts shown after.
    fn click(p: &mut crate::ui_test::Pane, x: f32, y: f32) -> Vec<String> {
        let pos = egui::pos2(x, y);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        p.show(vec![egui::Event::PointerMoved(pos)]);
        p.show(vec![button(true), button(false)]);
        p.show(vec![egui::Event::PointerGone])
    }

    /// The item numbers listed, without the arrow on the one being flown.
    fn listed(shown: &[String]) -> Vec<u32> {
        shown.iter().filter_map(|t| t.trim_start_matches("▶ ").parse().ok()).collect()
    }

    fn long_mission(time: f64) -> Mission {
        let items = (0..60).map(|k| item(k, 16, [0.0; 4], -35.0, 149.0 + k as f64 * 0.001, 20.0)).collect();
        Mission { time, items }
    }

    /// A click leaves the table where it is, so a second one lands on the same row.
    #[test]
    fn a_click_does_not_scroll_the_table() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        log.plans.set(PlanKind::Mission, vec![long_mission(1.0)]);
        log.mission_seq = (1..60).map(|k| (k as f64 * 10.0, k)).collect();
        let mut p = crate::ui_test::Pane::new(log, false, ui);
        p.st.shared.cursor_t = Some(300.0);
        let before = listed(&p.show(vec![]));
        assert!(before.contains(&30) && !before.contains(&1), "scrolled to the item flown: {before:?}");
        let after = listed(&click(&mut p, 60.0, 250.0));
        let t = p.st.shared.cursor_t.unwrap();
        assert!(t > 300.0, "the click landed: {t}");
        assert_eq!(after, before);
        assert_eq!(listed(&click(&mut p, 60.0, 250.0)), before);
        assert_eq!(p.st.shared.cursor_t, Some(t), "the same row");
        // Moved elsewhere, the cursor is followed again.
        p.st.shared.cursor_t = Some(20.0);
        assert!(listed(&p.show(vec![])).contains(&2));
    }

    /// A start in the version before: the table changes to that version, with the same
    /// command selected in the same place, and clicking again stays there.
    #[test]
    fn a_click_into_the_version_before_keeps_the_command() {
        let mut log = Log::new(LogFormat::DataFlashBin);
        let mut second = long_mission(100.0);
        second.items[50].alt = 99.0;
        log.plans.set(PlanKind::Mission, vec![long_mission(1.0), second]);
        log.mission_seq = vec![(50.0, 4)];
        let mut p = crate::ui_test::Pane::new(log, false, ui);
        p.st.shared.cursor_t = Some(200.0);
        let before = p.show(vec![]);
        assert!(before.iter().any(|t| t.contains("Mission 2 of 2")), "{before:?}");
        // The row of item 4: found by its y, which the texts don't give.
        let hit = (60..250).step_by(9).find(|&y| {
            click(&mut p, 60.0, y as f32);
            p.st.shared.cursor_t != Some(200.0)
        });
        let y = hit.expect("item 4's row") as f32;
        for _ in 0..2 {
            let shown = click(&mut p, 60.0, y);
            assert_eq!(p.st.shared.cursor_t, Some(50.0));
            assert!(shown.iter().any(|t| t.contains("Mission 1 of 2 · active at cursor · flying item 4")), "{shown:?}");
            assert_eq!(listed(&shown), listed(&before), "not scrolled");
            assert_eq!(p.st.mission.selected.as_ref().map(|s| s.item.seq), Some(4));
        }
    }

    /// Item 3 starts at 17.9 s in the SITL copter tlog, and the second version appears at 20 s.
    #[test]
    fn a_tlogs_second_version_keeps_the_start_under_way() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.tlog");
        let log = tlog::parse_file(&path, Dialect::bundled()).unwrap();
        let t = starts(&log, 1, 3);
        assert!(t.len() == 1 && (t[0] - 17.86).abs() < 0.01, "{t:?}");
    }

    /// MISSION_CURRENT gives 0 before and after a mission: home isn't being flown.
    #[test]
    fn home_is_never_flown() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.tlog");
        let log = tlog::parse_file(&path, Dialect::bundled()).unwrap();
        assert_eq!(log.mission_seq_at(36.0), Some(0), "as logged");
        assert!((0..log.plans.get(PlanKind::Mission).len()).all(|k| starts(&log, k, 0).is_empty()));
        let mut p = crate::ui_test::Pane::new(log, false, ui);
        let mut flying = |t| {
            p.st.shared.cursor_t = Some(t);
            p.show(vec![]).iter().any(|t| t.contains("flying") || t.contains('▶'))
        };
        assert!(flying(21.0), "item 4");
        assert!(!flying(36.0));
    }

    #[test]
    fn a_selection_lasts_while_the_mission_has_its_command() {
        let (wp, moved) = (item(1, 16, [0.0; 4], -35.0, 149.0, 20.0), item(1, 16, [0.0; 4], -36.0, 149.0, 20.0));
        let of = |m: &MissionItem| Mission { time: 0.0, items: vec![m.clone()] };
        let id = crate::ui_test::Pane::new(Log::new(LogFormat::DataFlashBin), false, |_, _| ()).st.logs[0].id;
        let mut ms = MissionState { pinned_for: Some(id), ..Default::default() };
        ms.selected = Some(Selected { item: wp.clone(), placed: true });
        ms.check_selection(&of(&wp));
        assert_eq!(ms.selected_place(id), Some(wp.clone()));
        ms.check_selection(&of(&moved));
        assert!(ms.selected.is_none());
        // Numbers that aren't a position have no place on the map.
        ms.selected = Some(Selected { item: wp, placed: false });
        assert_eq!(ms.selected_place(id), None);
    }

    /// The same version, changed under the selection (a live log's mission edited).
    #[test]
    fn a_selection_goes_when_its_version_changes() {
        let with = |alt| {
            let mut log = Log::new(LogFormat::Tlog);
            log.plans.set(
                PlanKind::Mission,
                vec![Mission { time: 1.0, items: vec![item(1, 16, [0.0; 4], -35.0, 149.0, alt)] }],
            );
            log
        };
        let mut p = crate::ui_test::Pane::new(with(20.0), true, ui);
        p.show(vec![]);
        p.st.mission.selected = Some(Selected { item: item(1, 16, [0.0; 4], -35.0, 149.0, 20.0), placed: true });
        p.show(vec![]);
        assert!(p.st.mission.selected.is_some());
        p.st.logs[0].set_log(with(30.0));
        p.show(vec![]);
        assert!(p.st.mission.selected.is_none());
    }

    /// The SITL copter log: every stored command is listed, the version follows the cursor.
    #[test]
    fn lists_every_command_of_a_log() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.bin");
        let log = dataflash::parse_file(&path).unwrap();
        let n = log.plans.get(PlanKind::Mission)[0].items.len();
        let mut p = crate::ui_test::Pane::new(log, false, ui);
        let shown = p.show(vec![]);
        for seq in 0..n {
            assert!(shown.contains(&seq.to_string()), "item {seq}: {shown:?}");
        }
        assert!(shown.iter().any(|t| t == "NAV_TAKEOFF"), "{shown:?}");
        p.st.shared.cursor_t = Some(75.0);
        let has = |shown: &[String], s: &str| shown.iter().any(|t| t.contains(s));
        assert!(has(&p.show(vec![]), "Mission 1 of 2 · active at cursor · flying item 3"));
        p.st.shared.cursor_t = Some(100.0);
        assert!(has(&p.show(vec![]), "Mission 2 of 2 · active at cursor · flying item 6"));
    }
}
