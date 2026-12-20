//! Dialogs: centered over a dimmed window, a fixed width, a title row with a close button.
//! One look for every dialog, so none opens against an edge or stretched across the window.

use egui::{Align, Layout, RichText, Ui};

/// A modal dialog of `width` points: content taller than most of the window scrolls.
/// Returns whether it was closed this frame: the close button, Escape, or a click outside it.
pub fn modal(ctx: &egui::Context, id: &str, title: &str, width: f32, content: impl FnOnce(&mut Ui)) -> bool {
    let screen = ctx.content_rect();
    // Never wider or taller than the window leaves room for.
    let width = width.min(screen.width() - 48.0).max(200.0);
    let max_h = (screen.height() * 0.8).max(160.0);
    let mut close_clicked = false;
    let frame = egui::Frame::window(&ctx.global_style()).inner_margin(egui::Margin::same(16));
    let r = egui::Modal::new(egui::Id::unique(id))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(120))
        .show(ctx, |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            title_row(ui, title, &mut close_clicked);
            ui.add_space(4.0);
            // An area offers its content only the size it had last frame, so a scroll area
            // in it would never grow: give the body its own room, up to `max_h`.
            let room = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, max_h));
            ui.scope_builder(egui::UiBuilder::new().max_rect(room), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt((id, "scroll"))
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_min_width(width);
                        ui.set_max_width(width);
                        content(ui);
                    });
            });
        });
    close_clicked || r.should_close()
}

/// A dialog's title, left, with a close button at the right, over a separator.
pub fn title_row(ui: &mut Ui, title: &str, close: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).heading().strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("×").size(18.0)).frame(false))
                .on_hover_text("Close (Esc)")
                .clicked()
            {
                *close = true;
            }
        });
    });
    ui.separator();
}

/// A note under a dialog's controls: secondary, but readable.
pub fn note(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).weak());
}

/// A row of buttons at the bottom right of a dialog, the main action last (rightmost).
pub fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.add_space(8.0);
    // One row high: a right-to-left layout alone takes all the height left, which would
    // stretch a short dialog to its tallest.
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), add);
}
