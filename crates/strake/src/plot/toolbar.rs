//! The row of controls above a plot and the one under it, with their menus.

use super::*;

/// A toolbar button that opens a menu, disabled when `enabled` is false.
pub(super) fn toolbar_menu(ui: &mut egui::Ui, enabled: bool, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    let r = ui.add_enabled(enabled, egui::Button::new(menu_label(label)));
    paint_caret(ui, &r);
    egui::Popup::menu(&r).show(content);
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

/// The row under the plot: fit every plot, and what the plots mark (settings shared by
/// every plot).
pub(super) fn footer(ui: &mut egui::Ui, st: &mut AppState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let shortcut = ui.ctx().format_shortcut(&crate::app::FIT_ALL);
        if ui
            .button("Fit all")
            .on_hover_text(format!("Undo zoom and pan: every plot shows the whole log ({shortcut})"))
            .clicked()
        {
            st.fit_all_plots();
        }
        ui.separator();
        let set = &mut st.settings;
        ui.checkbox(&mut set.show_modes, "Modes").on_hover_text("Flight mode bands");
        ui.checkbox(&mut set.show_events, "Events").on_hover_text("Event and error markers");
        ui.checkbox(&mut set.show_text_markers, "Messages").on_hover_text("Text message markers");
        ui.checkbox(&mut set.show_param_markers, "Parameters").on_hover_text(
            "Parameter change markers. Changes a person made are in color; the firmware's own updates \
             (flight statistics, ground pressure and airspeed offset set at boot, mission / fence / rally \
             item counts) are gray",
        );
    });
}

/// The plot's Export menu: its visible series as CSV, or the plot as a PNG.
pub(super) fn export_menu(ui: &mut egui::Ui, tab: &mut PlotTab, st: &mut AppState) {
    let save = crate::plot_export::save_dialog;
    let name: String =
        tab.title.chars().map(|c| if c.is_alphanumeric() || "-_ ".contains(c) { c } else { '_' }).collect();
    let view = st.shared.view_x;
    for (label, range) in [("CSV, time range in view…", view), ("CSV, whole log…", None)] {
        if ui.add_enabled(label.contains("whole") || view.is_some(), egui::Button::new(label)).clicked() {
            ui.close();
            let multi = st.logs.len() > 1;
            let mut cols = Vec::new();
            for s in tab.series.iter().filter(|s| s.visible) {
                let Some(l) = st.log_mut(s.log) else { continue };
                let name = if multi { format!("{} [{}]", s.expr, l.name) } else { s.expr.clone() };
                if let Ok(cs) = l.series(&s.expr) {
                    cols.push((name, cs));
                }
            }
            if let Some(out) = save(&name, "CSV", "csv") {
                st.spawn_job(move || {
                    std::fs::write(&out, crate::plot_export::csv(&cols, range))?;
                    Ok(format!("Wrote {}", out.display()))
                });
            }
        }
    }
    if ui.button("PNG image…").on_hover_text("The plot and its legend, as shown").clicked() {
        ui.close();
        if let Some(out) = save(&name, "PNG image", "png") {
            tab.png = Some((out, 2));
        }
    }
}

pub(super) fn presets_menu(ui: &mut egui::Ui, st: &mut AppState, tab: &mut PlotTab) {
    let Some(log) = st.current_log().map(|l| l.log.clone()) else {
        ui.label("No log loaded");
        return;
    };
    // Group by the part before the first '/'.
    // (group, [(name, spec, description, show spectrum)])
    type Group = (String, Vec<(String, String, String, bool)>);
    let mut groups: Vec<Group> = Vec::new();
    let notch = crate::presets::notch(&log);
    for p in st.presets.iter().chain(&notch) {
        let Some(spec) = p.resolve(&log) else {
            continue;
        };
        let (g, n) = p.name.split_once('/').unwrap_or(("Other", &p.name));
        let entry = match groups.iter_mut().find(|(gg, _)| gg == g) {
            Some(e) => e,
            None => {
                groups.push((g.to_string(), Vec::new()));
                groups.last_mut().unwrap()
            }
        };
        entry.1.push((n.to_string(), spec.to_string(), p.description.clone(), p.show_spectrum));
    }
    // DataFlash logs without IMU samples to analyze say how to get them.
    let no_samples = notch.is_empty() && log.format != logcore::LogFormat::Tlog;
    if groups.is_empty() && !no_samples {
        ui.label("No presets match this log");
    }
    let mut chosen = None;
    for (g, items) in &groups {
        ui.menu_button(g, |ui| {
            for (n, spec, desc, spectrum) in items {
                let r =
                    ui.button(n).on_hover_text(if desc.is_empty() { spec.clone() } else { format!("{desc}\n{spec}") });
                if r.clicked() {
                    chosen = Some((n.clone(), spec.clone(), *spectrum));
                    ui.close();
                }
            }
        });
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
        if spectrum {
            st.show_pane = Some("Spectrum");
        }
        // A preset replaces what the plot showed.
        tab.series.clear();
        tab.edit = None;
        tab.title = name;
        if let Some(e) = add_spec(st, tab, &spec) {
            st.notices.push((format!("Preset: {e}"), true));
        }
    }
}
