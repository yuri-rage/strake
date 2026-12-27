//! The row of controls above a plot and the one under it, with their menus.

use super::*;

/// A pane toolbar's dropdown menu: a button with a caret, as the plot's Presets and Axes,
/// disabled when `enabled` is false. Like [`keep_open_menu`], it stays open while its
/// checkboxes, radio buttons and sliders are used; its buttons close it with `ui.close()`.
pub(crate) fn toolbar_menu(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    content: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let r = ui.add_enabled(enabled, egui::Button::new(menu_label(label)));
    paint_caret(ui, &r);
    egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(content);
    r
}

/// A menu (a submenu, inside a menu) that stays open while its checkboxes are ticked, so
/// several can be set, or one set and then an item chosen, without reopening it. A click
/// outside it closes it; its buttons close it themselves with `ui.close()`, as do the
/// buttons of its submenus, which inherit this.
pub(crate) fn keep_open_menu<'a, R>(
    ui: &mut egui::Ui,
    atoms: impl egui::IntoAtoms<'a>,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    use egui::containers::menu::{is_in_menu, MenuButton, MenuConfig, SubMenuButton};
    let config = MenuConfig::find(ui).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (response, inner) = if is_in_menu(ui) {
        SubMenuButton::new(atoms).config(config).ui(ui, content)
    } else {
        MenuButton::new(atoms).config(config).ui(ui, content)
    };
    egui::InnerResponse::new(inner.map(|i| i.inner), response)
}

/// A menu button's text, with room at the end for its caret.
pub(super) fn menu_label(label: &str) -> String {
    format!("{label}    ")
}

/// The small downward triangle at the right of a button that opens a menu, as on a
/// dropdown (egui's combo boxes draw the same).
pub(super) fn paint_caret(ui: &egui::Ui, r: &egui::Response) {
    let visuals = ui.style().interact(r);
    let pad = ui.spacing().button_padding.x;
    let size = egui::vec2(8.0, 5.0);
    let center = egui::pos2(r.rect.right() - pad - size.x / 2.0, r.rect.center().y);
    let color = if r.enabled() { visuals.fg_stroke.color } else { ui.visuals().weak_text_color() };
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            center + egui::vec2(-size.x / 2.0, -size.y / 2.0),
            center + egui::vec2(size.x / 2.0, -size.y / 2.0),
            center + egui::vec2(0.0, size.y / 2.0),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

/// Height of the row under the plot.
pub(super) const FOOTER_H: f32 = 28.0;

/// The row under the plot: the time setting and what the plots mark, settings shared by
/// every plot.
pub(super) fn footer(ui: &mut egui::Ui, st: &mut AppState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        clock_menu(ui, st);
        ui.separator();
        let set = &mut st.settings;
        ui.checkbox(&mut set.show_modes, "Modes").on_hover_text("Flight mode bands");
        filter_menu(ui, st);
        let set = &mut st.settings;
        ui.checkbox(&mut set.show_events, "Events").on_hover_text("Event and error markers");
        ui.checkbox(&mut set.show_text_markers, "Messages").on_hover_text("Text message markers");
        ui.checkbox(&mut set.show_param_markers, "Parameters").on_hover_text(
            "Parameter change markers. Changes a person made are in color; the firmware's own updates \
             (flight statistics, ground pressure and airspeed offset set at boot, mission / fence / rally \
             item counts) are gray",
        );
    });
}

/// What the plots are limited to (flight modes, a condition), and the current log's mode
/// segments to zoom to.
fn filter_menu(ui: &mut egui::Ui, st: &mut AppState) {
    use super::{fmt_duration, mode_segments};
    if st.logs.is_empty() && st.shared.filter.is_empty() {
        return;
    }
    // Every open log's modes, with their time in all and how many stretches.
    let mut modes: Vec<(String, f64, usize)> = Vec::new();
    for l in &st.logs {
        for g in mode_segments(&l.log) {
            match modes.iter_mut().find(|m| m.0 == g.name) {
                Some(m) => {
                    m.1 += g.end - g.start;
                    m.2 += 1;
                }
                None => modes.push((g.name.clone(), g.end - g.start, 1)),
            }
        }
    }
    let filter = &st.shared.filter;
    let label = filter_label(filter);
    let text = if filter.is_empty() { RichText::new(label) } else { RichText::new(label).strong() };
    keep_open_menu(ui, text, |ui| {
        // (with no flight modes open, the list stays while some are set, to clear them)
        if !modes.is_empty() || !st.shared.filter.modes.is_empty() {
            ui.label(RichText::new("Analyze only the time in").weak());
            let all: f64 = modes.iter().map(|m| m.1).sum();
            for (name, total, count) in &modes {
                let mut on = st.shared.filter.modes.contains(name);
                let what = mode_line(name, &fmt_duration(*total), *total / all, *count);
                if ui.checkbox(&mut on, what).changed() {
                    let mut f = st.shared.filter.modes.clone();
                    if on {
                        f.push(name.clone());
                    } else {
                        f.retain(|m| m != name);
                    }
                    crate::time_filter::set_modes(st, f);
                }
            }
            if ui.add_enabled(!st.shared.filter.modes.is_empty(), egui::Button::new("Clear (all modes)")).clicked() {
                crate::time_filter::set_modes(st, Vec::new());
                ui.close();
            }
            ui.separator();
        }
        condition_editor(ui, st);
        let Some(l) = st.current_log() else { return };
        let (segs, off) = (mode_segments(&l.log), l.offset());
        if segs.is_empty() {
            return;
        }
        ui.separator();
        ui.label(RichText::new(format!("Zoom to a segment of {}", l.name)).weak());
        let clock = st.clock();
        let mut zoom = None;
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for g in &segs {
                let (a, b) = (g.start + off, g.end + off);
                let text = format!("{}  {}  ({})", clock.fmt(a), g.name, fmt_duration(g.end - g.start));
                if ui.button(text).clicked() {
                    zoom = Some((a, b));
                }
            }
        });
        if let Some(z) = zoom {
            st.shared.zoom(Some(z));
            ui.close();
        }
    })
    .response
    .on_hover_text(
        "Limit the plots and the tools that use their time range (legend statistics, Fit, Spectrum, PID \
         review, MAGFit, XY, Rows, the map track, plot CSV) to some flight modes, or to where a condition \
         is true; or zoom to one stretch of a mode",
    );
}

/// The Filter menu's button: what it keeps, in short (`Filter: LOITER, GPS.Status >= 3`).
pub(crate) fn filter_label(f: &crate::time_filter::Filter) -> String {
    let mut parts: Vec<String> = Vec::new();
    match f.modes.len() {
        0 => {}
        1..=2 => parts.push(f.modes.join(", ")),
        n => parts.push(format!("{n} modes")),
    }
    let cond = f.condition.trim();
    if !cond.is_empty() {
        parts.push(if cond.chars().count() <= 24 { cond.to_string() } else { "condition".to_string() });
    }
    if parts.is_empty() {
        "Filter".to_string()
    } else {
        format!("Filter: {}", parts.join(", "))
    }
}

/// The Filter menu's condition: typed, set with Enter or Apply. A log it can't be worked
/// out for (a field that log lacks) isn't filtered by it, and is listed with the reason.
fn condition_editor(ui: &mut egui::Ui, st: &mut AppState) {
    ui.label(RichText::new("Analyze only where this is true").weak());
    // Field names and functions complete as in the legend, from the log the panes show
    // (the condition applies to every log). Only Enter or Apply sets it: a click elsewhere
    // or Esc (which closes the menu) keeps the text as typed, unapplied.
    let log = st.current_log().map(|l| l.log.clone());
    let id = egui::Id::unique("filter-condition");
    let color = ui.visuals().text_color();
    let outcome = crate::series_editor::editor(ui, id, &mut st.shared.condition_draft.0, log.as_deref(), 220.0, color);
    let mut apply = matches!(outcome, crate::series_editor::EditOutcome::Apply { explicit: true, .. });
    let changed = st.shared.condition_draft.0.text.trim() != st.shared.filter.condition;
    let mut clear = false;
    ui.horizontal(|ui| {
        apply |= ui.add_enabled(changed, egui::Button::new("Apply")).clicked();
        clear = ui.add_enabled(!st.shared.filter.condition.is_empty(), egui::Button::new("Clear condition")).clicked();
    });
    if apply {
        let draft = st.shared.condition_draft.0.text.clone();
        crate::time_filter::set_condition(st, &draft);
    }
    if clear {
        crate::time_filter::set_condition(st, "");
        ui.close();
    }
    for l in &st.logs {
        if let Some(e) = crate::time_filter::condition_error(&st.shared.filter, &l.log) {
            let what = if st.logs.len() > 1 {
                format!("{}: {e} (not filtered)", l.name)
            } else {
                format!("{e} (not filtered)")
            };
            ui.label(RichText::new(what).small().color(ui.visuals().warn_fg_color));
        }
    }
}

/// A mode's line in the filter's list: its time in all, its share of the time in any
/// mode, and how many stretches when more than one: `LOITER  1:10 (20%, 3×)`. A share under
/// 1% reads `<1%`, never 0% for a mode the vehicle was in.
fn mode_line(name: &str, time: &str, share: f64, count: usize) -> String {
    let pct = if share < 0.005 { "<1%".to_string() } else { format!("{:.0}%", share * 100.0) };
    if count == 1 {
        format!("{name}  {time} ({pct})")
    } else {
        format!("{name}  {time} ({pct}, {count}×)")
    }
}

/// Time since boot or the log's start, or wall-clock time from the log's GPS time.
fn clock_menu(ui: &mut egui::Ui, st: &mut AppState) {
    use crate::clock::ClockMode;
    let has_gps_time = st.current_log().is_some_and(|l| l.log.utc_offset.is_some());
    let mode = st.settings.clock;
    let wall = matches!(mode, ClockMode::Utc | ClockMode::Local);
    let shown = if has_gps_time || !wall { mode.label() } else { "Boot (no GPS time)" };
    let r = egui::ComboBox::from_id_salt("clock-mode").selected_text(format!("Time: {shown}")).show_ui(ui, |ui| {
        for m in ClockMode::ALL {
            let tip = match m {
                ClockMode::Boot => "Seconds since the autopilot booted, as logged".to_string(),
                ClockMode::LogStart => "Seconds since the log's first row".to_string(),
                ClockMode::Utc => "Wall-clock time in UTC, from the log's GPS time".to_string(),
                ClockMode::Local => {
                    let zone = jiff::tz::TimeZone::try_system()
                        .ok()
                        .and_then(|z| z.iana_name().map(str::to_string))
                        .unwrap_or_else(|| "this computer's time zone".into());
                    format!("Wall-clock time in {zone}, with daylight saving time as it was at each moment")
                }
            };
            ui.selectable_value(&mut st.settings.clock, m, m.label()).on_hover_text(tip);
        }
    });
    // The tooltip names the box too, for screen readers.
    r.response.on_hover_text(if !has_gps_time && wall {
        "Time axis: this log has no GPS time, so its times are since boot"
    } else {
        "Time axis: what the plots' times count from"
    });
}

/// Change the saved presets (remove one by name, add or replace one) and reload them all.
fn save_presets(st: &mut AppState, remove: Option<&str>, add: Option<crate::presets::Preset>) {
    let Some(dir) = crate::presets::presets_dir() else {
        st.notices.push(("No configuration folder to save presets in".into(), true));
        return;
    };
    let what = match (&add, remove) {
        (Some(p), _) => format!("Saved preset {}", p.name),
        (None, Some(n)) => format!("Deleted preset {n}"),
        (None, None) => return,
    };
    match crate::presets::edit_saved(&dir.join(crate::presets::SAVED_FILE), remove, add) {
        Ok(path) => st.notices.push((format!("{what} ({})", path.display()), false)),
        Err(e) => st.notices.push((format!("Presets: {e:#}"), true)),
    }
    st.presets = crate::presets::load_all();
    st.presets_for = None;
}

/// The dialog naming a preset saved from this plot.
pub(super) fn save_preset_dialog(ctx: &egui::Context, st: &mut AppState, tab: &mut PlotTab) {
    let Some((group, name, desc)) = tab.save_preset.as_mut() else { return };
    let mut groups: Vec<String> =
        st.presets.iter().filter_map(|p| p.name.split_once('/').map(|(g, _)| g.to_string())).collect();
    groups.push(crate::presets::USER_GROUP.into());
    groups.sort();
    groups.dedup();
    let mut save = false;
    let closed = crate::dialog::modal(ctx, &format!("save-preset-{}", tab.id), "Save as preset", 420.0, |ui| {
        ui.label("Group (submenu under Presets)");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(group).desired_width(220.0));
            egui::ComboBox::from_id_salt(("preset-group", tab.id)).selected_text("Pick…").width(120.0).show_ui(
                ui,
                |ui| {
                    for g in &groups {
                        ui.selectable_value(group, g.clone(), g);
                    }
                },
            );
        });
        ui.label("Name");
        let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            save = true;
        }
        ui.label("Description (optional)");
        ui.add(egui::TextEdit::singleline(desc).desired_width(f32::INFINITY));
        let full_name =
            if group.trim().is_empty() { name.trim().to_string() } else { format!("{}/{}", group.trim(), name.trim()) };
        let exists = st.presets.iter().any(|p| p.saved && p.name == full_name);
        let builtin = st.presets.iter().any(|p| !p.saved && p.name == full_name);
        if exists {
            crate::dialog::note(ui, "A saved preset has this name: saving replaces it.");
        } else if builtin {
            crate::dialog::note(ui, "A built-in preset has this name: both will be listed.");
        }
        crate::dialog::note(
            ui,
            "Saved in mavgraphs.xml format, so MAVExplorer reads it too. Series on the right axis stay \
             there; other axes are regrouped when the preset is used.",
        );
        crate::dialog::buttons(ui, |ui| {
            let ok = !name.trim().is_empty() && !name.contains('/');
            if ui.add_enabled(ok, egui::Button::new("Save")).clicked() {
                save = true;
            }
        });
    });
    if save && !name.trim().is_empty() && !name.contains('/') {
        let full_name =
            if group.trim().is_empty() { name.trim().to_string() } else { format!("{}/{}", group.trim(), name.trim()) };
        let spec =
            crate::presets::spec_of(tab.series.iter().map(|s| (s.expr.clone(), super::axes::axis_is_right(s.axis))));
        let p = crate::presets::Preset {
            name: full_name,
            spec,
            description: desc.trim().to_string(),
            show_spectrum: false,
            saved: true,
        };
        save_presets(st, None, Some(p));
        tab.save_preset = None;
    } else if closed {
        tab.save_preset = None;
    }
}

/// A file-name stem from a plot's title.
fn file_stem(tab: &PlotTab) -> String {
    tab.title.chars().map(|c| if c.is_alphanumeric() || "-_ ".contains(c) { c } else { '_' }).collect()
}

/// File → Export → Plot data: the plot's visible series as CSV, over `range` (the time
/// range in view) or the whole log.
pub(crate) fn export_csv(tab: &PlotTab, st: &mut AppState, range: Option<(f64, f64)>) {
    let multi = st.logs.len() > 1;
    let mut cols = Vec::new();
    let mut kept = Vec::new();
    let mut logs = Vec::new();
    for s in tab.series.iter().filter(|s| s.visible) {
        // The plots' range is filtered by modes too (the whole log isn't).
        let k = range.and_then(|_| crate::time_filter::spans(st, s.log));
        let Some(l) = st.log_mut(s.log) else { continue };
        let name = if multi { format!("{} [{}]", s.expr, l.name) } else { s.expr.clone() };
        if let Ok(cs) = l.series(&s.expr) {
            cols.push((name, cs));
            kept.push(k);
            logs.extend(l.log.path.clone());
        }
    }
    if let Some(out) = crate::plot_export::save_dialog(&file_stem(tab), "CSV", "csv") {
        st.spawn_job(move || {
            // (a CSV file open as a log)
            logs.iter().try_for_each(|l| crate::export::not_over_input(l, &out))?;
            crate::util::write_atomic(&out, crate::plot_export::csv(&cols, range, &kept).as_bytes())?;
            Ok(format!("Wrote {}", out.display()))
        });
    }
}

/// The plot as shown, with its legend: copied to the clipboard, and saved as a PNG when a
/// file is chosen (cancel the dialog to only copy it).
pub(crate) fn screenshot(tab: &mut PlotTab) {
    let out = crate::plot_export::save_dialog(&file_stem(tab), "PNG image", "png");
    // Two frames on, once the dialog is gone from the window.
    tab.png = Some((out, 2));
}

pub(super) fn presets_menu(ui: &mut egui::Ui, st: &mut AppState, tab: &mut PlotTab) {
    let Some(l) = st.current_log() else {
        ui.label("No log loaded");
        ui.separator();
        preset_file_items(ui, st);
        return;
    };
    // Resolved against the log once, not on every frame the menu is open.
    let key = l.key();
    if st.presets_for.as_ref().is_none_or(|(k, _)| *k != key) {
        let a = crate::presets::applicable(&st.presets, &l.log);
        st.presets_for = Some((key, std::sync::Arc::new(a)));
    }
    let applicable = st.presets_for.as_ref().unwrap().1.clone();
    let (groups, no_samples) = (&applicable.groups, applicable.no_samples);
    // DataFlash logs without IMU samples to analyze say how to get them.
    if groups.is_empty() && !no_samples {
        ui.label("No presets match this log");
    }
    let mut chosen = None;
    let mut delete = None;
    for (g, items) in groups {
        ui.menu_button(g, |ui| {
            let items: Vec<&crate::presets::MenuItem> = items.iter().collect();
            preset_tree(ui, &items, 0, &mut chosen, &mut delete);
        });
    }
    ui.separator();
    let r = ui
        .add_enabled(!tab.series.is_empty(), egui::Button::new("Save this plot as a preset…"))
        .on_hover_text("Its series (and which are on the right axis), under a name of your choosing");
    if r.clicked() {
        tab.open_save_preset();
        ui.close();
    }
    preset_file_items(ui, st);
    if let Some(name) = delete {
        save_presets(st, Some(&name), None);
    }
    if no_samples {
        ui.menu_button(crate::presets::NOTCH_GROUP, |ui| {
            ui.label(
                "This log has no IMU samples for frequency analysis. Log them with the batch sampler \
                 (INS_LOG_BAT_MASK = 1 for the first IMU, INS_LOG_BAT_OPT = 4 for before and after \
                 filtering) or, on 4.5 and later, raw IMU logging (INS_RAW_LOG_OPT = 9).",
            );
        });
    }
    if let Some((name, spec, spectrum)) = chosen {
        apply_preset(st, tab, name, &spec, spectrum);
    }
}

/// Import graph files, and the folder presets are kept in.
fn preset_file_items(ui: &mut egui::Ui, st: &mut AppState) {
    if ui
        .button("Import graph file…")
        .on_hover_text("Add the graphs in a MAVExplorer graph file (mavgraphs.xml format) to Presets")
        .clicked()
    {
        ui.close();
        crate::presets::import_dialog(st);
    }
    if ui
        .button("Open presets folder")
        .on_hover_text("Where imported graph files and the presets saved from plots are kept")
        .clicked()
    {
        ui.close();
        crate::presets::open_folder(st);
    }
}

/// A group's presets, with a submenu for each further level of their names
/// (`Sensors/Compass/Field`), in the order they come.
fn preset_tree(
    ui: &mut egui::Ui,
    items: &[&crate::presets::MenuItem],
    depth: usize,
    chosen: &mut Option<(String, String, bool)>,
    delete: &mut Option<String>,
) {
    let mut done: Vec<&str> = Vec::new();
    for it in items {
        let parts: Vec<&str> = it.name.split('/').collect();
        if parts.len() > depth + 1 {
            let sub = parts[depth];
            if done.contains(&sub) {
                continue;
            }
            done.push(sub);
            let inner: Vec<&crate::presets::MenuItem> = items
                .iter()
                .copied()
                .filter(|i| {
                    let p: Vec<&str> = i.name.split('/').collect();
                    p.len() > depth + 1 && p[depth] == sub
                })
                .collect();
            ui.menu_button(sub, |ui| preset_tree(ui, &inner, depth + 1, chosen, delete));
        } else {
            preset_button(ui, it, parts.last().copied().unwrap_or(&it.name), chosen, delete);
        }
    }
}

/// One preset: click to show it; a saved one can be deleted.
fn preset_button(
    ui: &mut egui::Ui,
    it: &crate::presets::MenuItem,
    label: &str,
    chosen: &mut Option<(String, String, bool)>,
    delete: &mut Option<String>,
) {
    let (spec, desc) = (&it.spec, &it.description);
    let mut tip = if desc.is_empty() { spec.clone() } else { format!("{desc}\n{spec}") };
    let mut pick = |ui: &mut egui::Ui| {
        *chosen = Some((label.to_string(), spec.clone(), it.show_spectrum));
        ui.close();
    };
    if it.saved {
        tip.push_str("\nSaved from a plot: click × or right-click to delete");
        ui.horizontal(|ui| {
            let r = ui.button(label).on_hover_text(tip);
            if r.clicked() {
                pick(ui);
            }
            r.context_menu(|ui| {
                if ui.button("Delete preset").clicked() {
                    *delete = Some(it.full_name.clone());
                    ui.close();
                }
            });
            if ui.small_button("×").on_hover_text("Delete saved preset").clicked() {
                *delete = Some(it.full_name.clone());
                ui.close();
            }
        });
    } else if ui.button(label).on_hover_text(tip).clicked() {
        pick(ui);
    }
}

/// Show a preset in `tab`, bringing Spectrum forward for one that asks for it.
/// Show a note's saved view in `tab`: its series replace the plot's, as a preset's do, at
/// the time range saved (shared time) with values fitted, or fitted as a preset without one.
pub(crate) fn apply_view(st: &mut AppState, tab: &mut PlotTab, view: &crate::notes::View, x: Option<(f64, f64)>) {
    apply_preset(st, tab, view.title.clone(), &view.plot, false);
    if let Some(x) = x.filter(|(a, b)| a.is_finite() && b.is_finite() && b > a) {
        tab.fit = false;
        tab.fit_values = true;
        st.shared.zoom(Some(x));
    }
}

pub(crate) fn apply_preset(st: &mut AppState, tab: &mut PlotTab, name: String, spec: &str, spectrum: bool) {
    if spectrum {
        st.show_pane = Some("Spectrum");
    }
    // A preset replaces what the plot showed, and is fitted to its series as a double-click
    // does (time too): it is new content even where it shares a series with what was there.
    tab.series.clear();
    tab.seen.clear();
    tab.fit = true;
    tab.edit = None;
    tab.title = name;
    if let Some(e) = add_spec(st, tab, spec) {
        st.notices.push((format!("Preset: {e}"), true));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mode_lines_give_time_share_and_count() {
        assert_eq!(super::mode_line("AUTO", "4:12", 0.72, 1), "AUTO  4:12 (72%)");
        assert_eq!(super::mode_line("LOITER", "1:10", 0.2, 3), "LOITER  1:10 (20%, 3×)");
        assert_eq!(super::mode_line("LAND", "0:01", 0.003, 1), "LAND  0:01 (<1%)");
    }
}
