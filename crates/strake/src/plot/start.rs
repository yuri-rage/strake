//! What a plot shows before it has data: with no log open, the ways to open one; with a log,
//! common graphs to begin with.

use super::*;

/// A start screen choice that the app window carries out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StartAction {
    Open,
    Connect,
}

/// Recent logs listed (File → Open recent has the rest).
const RECENT: usize = 5;

/// The plot pane with no log open. Only the active plot offers the choices, so a window of
/// several plots doesn't repeat them.
pub(super) fn no_log(ui: &mut egui::Ui, tab: &PlotTab, st: &mut AppState) {
    if !st.loading.is_empty() {
        ui.centered_and_justified(|ui| ui.weak("Opening…"));
        return;
    }
    if st.shared.active_plot.is_some_and(|id| id != tab.id) {
        ui.centered_and_justified(|ui| ui.weak("No log loaded"));
        return;
    }
    let mut open = None;
    egui::ScrollArea::vertical().id_salt(("start", tab.id)).auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space((ui.available_height() * 0.25).min(200.0));
        ui.vertical_centered(|ui| {
            let shortcut = ui.ctx().format_shortcut(&crate::app::OPEN);
            let button = egui::Button::new(RichText::new("Open a log…").size(16.0)).min_size(egui::vec2(180.0, 36.0));
            if ui.add(button).on_hover_text(format!("DataFlash .bin or .log, .tlog, or CSV ({shortcut})")).clicked() {
                st.start_request = Some(StartAction::Open);
            }
            ui.weak("or drop files on this window");
            ui.add_space(16.0);
            if ui.button("Find logs in a folder…").on_hover_text("Open the Log finder pane").clicked() {
                st.show_pane = Some("Log finder");
                ui.ctx().request_repaint();
            }
            if ui
                .button("Connect to a vehicle…")
                .on_hover_text("Plot telemetry from a vehicle or SITL as it arrives")
                .clicked()
            {
                st.start_request = Some(StartAction::Connect);
            }
            if !st.settings.recent.is_empty() {
                ui.add_space(16.0);
                ui.weak("Recent logs");
                for p in st.settings.recent.iter().take(RECENT) {
                    let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                    let button = egui::Button::new(name).truncate();
                    if ui.add(button).on_hover_text(p.display().to_string()).clicked() {
                        open = Some(p.clone());
                    }
                }
            }
        });
    });
    if let Some(p) = open {
        st.open(p);
    }
}

/// In the middle of an empty plot: how to add a field, and common graphs this log has the
/// data for. Returns the one clicked, as its name and series.
pub(super) fn empty_plot(ui: &mut egui::Ui, frame: egui::Rect, st: &mut AppState) -> Option<(String, String)> {
    let l = st.current_log()?;
    // Resolved against the log once, not on every frame.
    let key = l.key();
    if st.common_for.as_ref().is_none_or(|(k, _)| *k != key) {
        let common = crate::presets::common(&l.log);
        st.common_for = Some((key, std::sync::Arc::new(common)));
    }
    let common = st.common_for.as_ref()?.1.clone();
    let gap = ui.spacing().item_spacing;
    let pad = ui.spacing().button_padding.x * 2.0;
    // Buttons in centered rows, as many to a row as fit.
    let room = (frame.width() - 24.0).max(0.0);
    let mut rows: Vec<(f32, Vec<&crate::presets::Common>)> = Vec::new();
    for c in common.iter() {
        let text = egui::WidgetText::from(c.label);
        let w = text.into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x + pad;
        match rows.last_mut() {
            Some((sum, row)) if *sum + gap.x + w <= room => {
                *sum += gap.x + w;
                row.push(c);
            }
            _ => rows.push((w, vec![c])),
        }
    }
    let row_h = ui.spacing().interact_size.y;
    let line = |ui: &egui::Ui, text: &str, y: f32| {
        ui.painter_at(frame).text(
            egui::pos2(frame.center().x, y),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(14.0),
            ui.visuals().weak_text_color(),
        );
    };
    let hint = "Click a field, drag one here, or + Add series";
    let rows_h = rows.len() as f32 * (row_h + gap.y);
    // Too short a plot for the buttons keeps the hint; Presets has the same graphs.
    if rows.is_empty() || rows_h + 90.0 > frame.height() {
        line(ui, hint, frame.center().y);
        return None;
    }
    let mut y = frame.center().y - rows_h / 2.0;
    line(ui, "Plot a common graph", y - 16.0);
    let mut chosen = None;
    for (w, row) in rows {
        let rect = egui::Rect::from_min_size(egui::pos2(frame.center().x - w / 2.0, y), egui::vec2(w + 1.0, row_h));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.horizontal(|ui| {
                for c in row {
                    if ui.button(c.label).on_hover_text(c.spec).clicked() {
                        chosen = Some((c.name.to_string(), c.spec.to_string()));
                    }
                }
            });
        });
        y += row_h + gap.y;
    }
    line(ui, hint, y + 16.0);
    chosen
}
