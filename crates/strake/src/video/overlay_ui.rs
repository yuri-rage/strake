//! The overlay's controls: the Overlay menu (show it, each widget, add one, layouts), and
//! editing the layout on the video itself. Editing is a mode the user turns on: only then do
//! widgets show their boxes, move when dragged, resize by their corner and open their
//! options when clicked, so the video is never covered in controls otherwise.

use super::overlay::{self, Align, GraphSeries, Kind, Widget, KINDS};
use crate::state::AppState;
use egui::{vec2, Color32, CursorIcon, Rect, RichText, Sense, Stroke, Ui};

/// The smallest a widget can be made, as a fraction of the video.
const MIN_SIZE: f32 = 0.02;

/// The Overlay menu.
pub fn menu(ui: &mut Ui, st: &mut AppState) {
    let o = &mut st.settings.video_overlay;
    ui.checkbox(&mut o.on, "Show the overlay").on_hover_text("Draw the widgets below over the video, and in exports");
    ui.separator();
    ui.add_enabled_ui(o.on, |ui| {
        for w in &mut o.widgets {
            let (what, title) = (KINDS[w.kind.index()].1, w.title());
            ui.checkbox(&mut w.shown, title).on_hover_text(what);
        }
    });
    ui.menu_button("Add", |ui| add_items(ui, st));
    let editing = st.video.editing;
    if ui
        .selectable_label(editing, "Edit layout")
        .on_hover_text("Move and resize the widgets on the video, and set each one up")
        .clicked()
    {
        set_editing(st, !editing);
        ui.close();
    }
    ui.separator();
    if ui.button("Save layout…").on_hover_text("Save the widgets and where they are, as a file to load later").clicked()
    {
        save_layout(st);
        ui.close();
    }
    if ui.button("Load layout…").on_hover_text("Replace the widgets with a saved layout's").clicked() {
        load_layout(st);
        ui.close();
    }
    if ui.button("Reset layout").on_hover_text("Back to the HUD, time, battery and plot values").clicked() {
        st.settings.video_overlay.widgets = overlay::default_widgets();
        st.video.selected = None;
        ui.close();
    }
    ui.separator();
    ui.label(RichText::new("HUD symbology (as the HUD pane's)").weak());
    crate::hud::symbology_items(ui, &mut st.settings.hud);
}

/// One item per kind of widget; choosing one adds it, shows the overlay, and selects the
/// new widget for editing.
fn add_items(ui: &mut Ui, st: &mut AppState) {
    for (k, (name, what)) in KINDS.iter().enumerate() {
        if ui.button(*name).on_hover_text(*what).clicked() {
            add(st, k);
            ui.close();
        }
    }
}

/// Add a widget of kind `k`, and edit it.
pub fn add(st: &mut AppState, k: usize) {
    let o = &mut st.settings.video_overlay;
    o.widgets.push(overlay::new_widget(k));
    o.on = true;
    st.video.selected = Some(o.widgets.len() - 1);
    st.video.editing = true;
}

/// Start or stop editing the layout (editing shows the overlay).
pub fn set_editing(st: &mut AppState, on: bool) {
    st.video.editing = on;
    if on {
        st.settings.video_overlay.on = true;
    } else {
        st.video.selected = None;
    }
}

/// The row over the video while editing.
pub fn edit_bar(ui: &mut Ui, st: &mut AppState) {
    ui.horizontal_wrapped(|ui| {
        crate::plot::toolbar_menu(ui, true, "Add", |ui| add_items(ui, st)).on_hover_text("Add a widget to the overlay");
        if ui.button("Done").on_hover_text("Stop editing the layout (Esc)").clicked() {
            set_editing(st, false);
        }
        ui.label(RichText::new("Drag a widget to move it, its corner to resize it; click one for its options.").weak());
    });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ui.ctx().egui_wants_keyboard_input() {
        set_editing(st, false);
    }
}

/// Editing on the video shown in `video`: each shown widget's box, moved by dragging it and
/// resized by dragging its corner; a click selects it, a click elsewhere on the video none.
pub fn edit(ui: &mut Ui, video: Rect, st: &mut AppState) {
    let id = ui.scope_id().with("overlay edit");
    let bg = ui.interact(video, id.with("video"), Sense::click());
    if bg.clicked() {
        st.video.selected = None;
    }
    let size = video.size().max(vec2(1.0, 1.0));
    let accent = ui.visuals().selection.stroke.color;
    let painter = ui.painter_at(video);
    let widgets = &mut st.settings.video_overlay.widgets;
    for (i, w) in widgets.iter_mut().enumerate() {
        if !w.shown {
            continue;
        }
        let r = w.rect_in(video);
        let title = w.title();
        let body = ui.interact(r, id.with(("widget", i)), Sense::click_and_drag());
        body.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Overlay {title}")));
        let corner = Rect::from_min_max(r.max - vec2(12.0, 12.0), r.max);
        let handle = ui.interact(corner, id.with(("resize", i)), Sense::drag());
        handle.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Resize {title}")));
        if body.dragged() {
            let d = body.drag_delta() / size;
            w.rect[0] = (w.rect[0] + d.x).clamp(0.0, 1.0 - w.rect[2]);
            w.rect[1] = (w.rect[1] + d.y).clamp(0.0, 1.0 - w.rect[3]);
        }
        if handle.dragged() {
            let d = handle.drag_delta() / size;
            w.rect[2] = (w.rect[2] + d.x).clamp(MIN_SIZE, 1.0 - w.rect[0]);
            w.rect[3] = (w.rect[3] + d.y).clamp(MIN_SIZE, 1.0 - w.rect[1]);
        }
        if body.clicked() || body.drag_started() || handle.drag_started() {
            st.video.selected = Some(i);
        }
        if handle.hovered() || handle.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
        } else if body.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if body.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        let selected = st.video.selected == Some(i);
        let stroke = if selected { Stroke::new(2.0, accent) } else { Stroke::new(1.0, Color32::from_white_alpha(150)) };
        painter.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Inside);
        painter.rect_filled(corner.shrink(2.0), 1.0, stroke.color);
        // Its name, so a widget with nothing to show yet can still be found.
        let font = egui::FontId::proportional(11.0);
        let g = painter.layout_no_wrap(title, font, Color32::WHITE);
        let tag = Rect::from_min_size(r.min, g.size() + vec2(6.0, 2.0));
        painter.rect_filled(tag, 0.0, if selected { accent } else { Color32::from_black_alpha(170) });
        painter.galley(tag.min + vec2(3.0, 1.0), g, Color32::WHITE);
    }
}

/// The selected widget's options, in a window of their own.
pub fn options(ctx: &egui::Context, st: &mut AppState, src: Option<&overlay::Source>) {
    let Some(i) = st.video.selected else { return };
    let widgets = &mut st.settings.video_overlay.widgets;
    if i >= widgets.len() {
        st.video.selected = None;
        return;
    }
    let mut open = true;
    let (mut delete, mut copy, mut front) = (false, false, false);
    egui::Window::new("Overlay widget")
        .id(egui::Id::unique("video overlay widget options"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(300.0)
        .show(ctx, |ui| {
            let w = &mut widgets[i];
            ui.label(RichText::new(KINDS[w.kind.index()].1).weak());
            ui.separator();
            kind_options(ui, w, src);
            ui.separator();
            style_options(ui, w);
            ui.separator();
            place_options(ui, w);
            ui.separator();
            ui.horizontal(|ui| {
                front = ui.button("Bring to front").on_hover_text("Draw it over the others").clicked();
                copy = ui.button("Duplicate").clicked();
                delete = ui.button("Delete").clicked();
            });
        });
    if copy {
        let mut w = widgets[i].clone();
        w.rect[0] = (w.rect[0] + 0.03).min(1.0 - w.rect[2]);
        w.rect[1] = (w.rect[1] + 0.03).min(1.0 - w.rect[3]);
        widgets.push(w);
        st.video.selected = Some(widgets.len() - 1);
    } else if front {
        let w = widgets.remove(i);
        widgets.push(w);
        st.video.selected = Some(widgets.len() - 1);
    } else if delete {
        widgets.remove(i);
        st.video.selected = None;
    } else if !open {
        st.video.selected = None;
    }
}

/// An expression's field, with why it can't be shown under it.
fn expr_field(ui: &mut Ui, label: &str, expr: &mut String, src: Option<&overlay::Source>) {
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.add(egui::TextEdit::singleline(expr).hint_text("GPS.Spd, or an expression").desired_width(200.0))
            .labelled_by(l.id)
            .on_hover_text("A field (MESSAGE.Field) or any expression the plots take");
    });
    if let Some(e) = src.and_then(|s| s.error(expr)) {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
}

fn kind_options(ui: &mut Ui, w: &mut Widget, src: Option<&overlay::Source>) {
    match &mut w.kind {
        Kind::Hud => {
            ui.label("Its color and brightness are in the Overlay menu, shared with the HUD pane.");
        }
        Kind::Time => {
            ui.label("Written as the Time setting chooses (Preferences, or the status bar).");
        }
        Kind::Battery | Kind::Map => {}
        Kind::PlotValues => {
            ui.label("The active plot's series of this log, in their colors.");
        }
        Kind::Value { label, expr, decimals } => {
            ui.horizontal(|ui| {
                let l = ui.label("Label");
                ui.add(egui::TextEdit::singleline(label).desired_width(200.0)).labelled_by(l.id);
            });
            expr_field(ui, "Value", expr, src);
            ui.horizontal(|ui| {
                let mut auto = decimals.is_none();
                if ui.checkbox(&mut auto, "Decimals as the plots").changed() {
                    *decimals = if auto { None } else { Some(1) };
                }
                if let Some(d) = decimals {
                    ui.add(egui::DragValue::new(d).range(0..=6)).on_hover_text("Decimal places");
                }
            });
        }
        Kind::Graph { title, series, seconds } => {
            ui.horizontal(|ui| {
                let l = ui.label("Title");
                ui.add(egui::TextEdit::singleline(title).desired_width(200.0)).labelled_by(l.id);
            });
            ui.horizontal(|ui| {
                ui.label("Shows the last");
                ui.add(egui::DragValue::new(seconds).range(1.0..=3600.0).speed(0.5).suffix(" s"));
            });
            let mut remove = None;
            for (k, s) in series.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let l = ui.label(format!("Line {}", k + 1));
                    ui.color_edit_button_srgb(&mut s.color).on_hover_text("The line's color");
                    ui.add(egui::TextEdit::singleline(&mut s.expr).hint_text("GPS.Spd").desired_width(150.0))
                        .labelled_by(l.id)
                        .on_hover_text("A field (MESSAGE.Field) or any expression the plots take");
                    if ui.small_button("×").on_hover_text("Remove this line").clicked() {
                        remove = Some(k);
                    }
                });
                if let Some(e) = src.and_then(|src| src.error(&s.expr)) {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
            }
            if let Some(k) = remove {
                series.remove(k);
            }
            if ui.button("Add a line").clicked() {
                let color = overlay::GRAPH_COLORS[series.len() % overlay::GRAPH_COLORS.len()];
                series.push(GraphSeries { expr: String::new(), color });
            }
        }
        Kind::Messages { lines, seconds } => {
            ui.horizontal(|ui| {
                ui.label("Up to");
                ui.add(egui::DragValue::new(lines).range(1..=20).suffix(" lines"));
                ui.label("from the last");
                ui.add(egui::DragValue::new(seconds).range(1.0..=600.0).suffix(" s"));
            });
        }
        Kind::Text { text } => {
            let l = ui.label("Text");
            ui.add(egui::TextEdit::multiline(text).desired_rows(2).desired_width(260.0)).labelled_by(l.id);
        }
    }
}

fn style_options(ui: &mut Ui, w: &mut Widget) {
    let hud = w.kind == Kind::Hud;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!hud, |ui| {
            let mut own = w.color.is_some();
            if ui.checkbox(&mut own, "Color").on_hover_text("Off: near white").changed() {
                w.color = own.then_some([255, 214, 10]);
            }
            if let Some(c) = &mut w.color {
                ui.color_edit_button_srgb(c);
            }
        });
        ui.checkbox(&mut w.background, "Dark box").on_hover_text("A dark box behind it, so it reads over any picture");
    });
    if !matches!(w.kind, Kind::Hud | Kind::Map) {
        ui.horizontal(|ui| {
            ui.label("Text");
            for a in Align::ALL {
                ui.radio_value(&mut w.align, a, a.label());
            }
        });
    }
}

/// Its place and size, in percent of the video, for exact placement.
fn place_options(ui: &mut Ui, w: &mut Widget) {
    let mut pct = w.rect.map(|v| v * 100.0);
    ui.horizontal(|ui| {
        for (k, name) in ["Left", "Top", "Width", "Height"].iter().enumerate() {
            let l = ui.label(*name);
            let lo = if k >= 2 { MIN_SIZE * 100.0 } else { 0.0 };
            ui.add(egui::DragValue::new(&mut pct[k]).range(lo..=100.0).speed(0.2).max_decimals(1).suffix("%"))
                .labelled_by(l.id);
        }
    });
    let r = pct.map(|v| v / 100.0);
    if r != w.rect {
        let (wd, ht) = (r[2].clamp(MIN_SIZE, 1.0), r[3].clamp(MIN_SIZE, 1.0));
        w.rect = [r[0].clamp(0.0, 1.0 - wd), r[1].clamp(0.0, 1.0 - ht), wd, ht];
    }
}

/// A layout file: the widgets, and what wrote them.
#[derive(serde::Serialize, serde::Deserialize)]
struct LayoutFile {
    strake_video_overlay: u32,
    widgets: Vec<Widget>,
}

pub fn save_layout(st: &mut AppState) {
    let Some(path) = crate::plot_export::save_dialog("video overlay", "Overlay layout", "json") else { return };
    let file = LayoutFile { strake_video_overlay: 1, widgets: st.settings.video_overlay.widgets.clone() };
    let r = serde_json::to_string_pretty(&file)
        .map_err(|e| e.to_string())
        .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
    match r {
        Ok(()) => st.notices.push((format!("Overlay layout saved: {}", path.display()), false)),
        Err(e) => st.notices.push((format!("Couldn't save the overlay layout: {e}"), true)),
    }
}

pub fn load_layout(st: &mut AppState) {
    let Some(path) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
        .add_filter("Overlay layout", &["json"])
        .pick_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
    else {
        return;
    };
    match read_layout(&path) {
        Ok(widgets) => {
            let o = &mut st.settings.video_overlay;
            o.widgets = widgets;
            o.on = true;
            st.video.selected = None;
        }
        Err(e) => st.notices.push((format!("Couldn't load {}: {e}", path.display()), true)),
    }
}

fn read_layout(path: &std::path::Path) -> Result<Vec<Widget>, String> {
    let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let f: LayoutFile = serde_json::from_str(&s).map_err(|e| format!("not an overlay layout ({e})"))?;
    Ok(f.widgets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_layout_loads() {
        let dir = std::env::temp_dir().join(format!("strake-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.json");
        let widgets: Vec<Widget> = (0..KINDS.len()).map(overlay::new_widget).collect();
        let file = LayoutFile { strake_video_overlay: 1, widgets: widgets.clone() };
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        assert_eq!(read_layout(&path).unwrap(), widgets);
        std::fs::write(&path, "{\"something\": 1}").unwrap();
        assert!(read_layout(&path).unwrap_err().starts_with("not an overlay layout"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
