//! Box zoom (right-drag) for every plot, carried on when the pointer leaves the plot.
//!
//! egui_plot's own box zoom ends where the pointer is over the plot, so a box dragged up to
//! an edge and a little past it is dropped, and nothing happens on release. Here the box's
//! corners are held to the plot's edges instead: dragging past an edge zooms to that edge.

use egui::{Color32, CursorIcon, PointerButton, Rect, Stroke, StrokeKind, Ui};
use egui_plot::{Plot, PlotBounds, PlotPoint, PlotResponse, PlotUi};

const BUTTON: PointerButton = PointerButton::Secondary;

pub trait ShowZoomable<'a> {
    /// `Plot::show`, with a box zoom that reaches the plot's edges (in place of
    /// egui_plot's own).
    fn show_zoomable<R>(self, ui: &mut Ui, build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a) -> PlotResponse<R>;
}

impl<'a> ShowZoomable<'a> for Plot<'a> {
    fn show_zoomable<R>(self, ui: &mut Ui, build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a) -> PlotResponse<R> {
        let resp = self.allow_boxed_zoom(false).show(ui, move |pu| {
            let inner = build(pu);
            // After the caller's own changes to the bounds, so the box wins, as egui_plot's
            // (applied after the closure) did.
            let shown = box_zoom(pu);
            (inner, shown)
        });
        let (inner, shown) = resp.inner;
        if let Some(rect) = shown {
            // Over what the plot drew: a dark edge and a light one, seen on any data.
            let painter = ui.painter().with_clip_rect(*resp.transform.frame());
            painter.rect_stroke(rect, 0.0, Stroke::new(4.0, Color32::DARK_BLUE), StrokeKind::Middle);
            painter.rect_stroke(rect, 0.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Middle);
        }
        PlotResponse {
            inner,
            response: resp.response,
            transform: resp.transform,
            hovered_plot_item: resp.hovered_plot_item,
        }
    }
}

/// Whether the plot whose response is `id` was zoomed to a box this frame (answered once):
/// both axes were chosen, so a plot fitting its values itself (Auto Y) stops.
pub fn box_zoomed(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(id.with("box-zoomed"))).unwrap_or(false)
}

/// The smallest box, in points each way, that zooms.
const MIN_BOX: f32 = 4.0;

/// Follows a right-drag on the plot; on release, sets the bounds to the box. Returns the
/// box to draw while dragging.
fn box_zoom(pu: &mut PlotUi<'_>) -> Option<Rect> {
    let r = pu.response().clone();
    let id = r.id.with("box-zoom");
    let frame = *pu.transform().frame();
    let ctx = pu.ctx().clone();
    if r.drag_started_by(BUTTON) {
        // Where the button went down, not where the drag was first noticed a few pixels on.
        if let Some(p) = ctx.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()) {
            // Held in plot values, so the box keeps to the data if the view moves meanwhile.
            let v = pu.plot_from_screen(frame.clamp(p));
            ctx.data_mut(|d| d.insert_temp(id, [v.x, v.y]));
        }
    }
    let [x0, y0] = ctx.data(|d| d.get_temp::<[f64; 2]>(id))?;
    // The pointer, held to the plot's edges (it is still known outside the plot while the
    // drag lasts, and on the frame it ends).
    let end = r.interact_pointer_pos().map(|p| frame.clamp(p));
    if r.drag_stopped_by(BUTTON) || !r.dragged_by(BUTTON) {
        ctx.data_mut(|d| d.remove::<[f64; 2]>(id));
        if let (true, Some(end)) = (r.drag_stopped_by(BUTTON), end) {
            // A sliver (dragged along an axis, or along an edge past it) would zoom that axis
            // a hundredfold: ignored.
            let size = (pu.screen_from_plot(PlotPoint::new(x0, y0)) - end).abs();
            let e = pu.plot_from_screen(end);
            let b = PlotBounds::from_min_max([x0.min(e.x), y0.min(e.y)], [x0.max(e.x), y0.max(e.y)]);
            if size.min_elem() >= MIN_BOX && b.is_valid() {
                pu.set_plot_bounds(b);
                ctx.data_mut(|d| d.insert_temp(r.id.with("box-zoomed"), true));
            }
        }
        return None;
    }
    ctx.set_cursor_icon(CursorIcon::ZoomIn);
    let start = pu.screen_from_plot(PlotPoint::new(x0, y0));
    Some(Rect::from_two_pos(start, end?))
}

#[cfg(test)]
mod tests {
    use super::ShowZoomable;
    use egui::{Event, Modifiers, PointerButton, Pos2};
    use egui_kittest::Harness;
    use egui_plot::{Plot, PlotBounds};
    use std::cell::Cell;
    use std::rc::Rc;

    /// What the plot showed in the last frame, and where.
    type Seen = Rc<Cell<Option<(PlotBounds, egui::Rect)>>>;

    /// A plot showing 0–10 on both axes, and what it shows after each frame.
    fn plot() -> (Harness<'static>, Seen) {
        let seen = Rc::new(Cell::new(None));
        let s = seen.clone();
        let h = Harness::builder().with_size(egui::vec2(400.0, 300.0)).build_ui(move |ui| {
            let r = Plot::new("t")
                .include_x(0.0)
                .include_x(10.0)
                .include_y(0.0)
                .include_y(10.0)
                .set_margin_fraction(egui::Vec2::ZERO)
                .show_axes(false)
                .show_zoomable(ui, |_| ());
            s.set(Some((*r.transform.bounds(), *r.transform.frame())));
        });
        (h, seen)
    }

    fn button(h: &mut Harness<'_>, pos: Pos2, pressed: bool) {
        h.event(Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }

    fn drag(h: &mut Harness<'_>, from: Pos2, to: Pos2) {
        h.hover_at(from);
        h.step();
        button(h, from, true);
        // A few steps on the way, so egui sees a drag rather than a click.
        for k in 1..=4 {
            h.hover_at(from + (to - from) * (k as f32 / 4.0));
            h.step();
        }
        button(h, to, false);
        h.step();
    }

    #[test]
    fn a_box_dragged_past_the_edges_zooms_to_them() {
        let (mut h, seen) = plot();
        h.step();
        let (b, f) = seen.get().unwrap();
        assert_eq!((b.min(), b.max()), ([0.0, 0.0], [10.0, 10.0]), "starts at 0–10");
        // From the middle to beyond the right and bottom edges.
        drag(&mut h, f.center(), f.right_bottom() + egui::vec2(40.0, 40.0));
        let (b, _) = seen.get().unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 0.05;
        assert!(near(b.min()[0], 5.0) && near(b.max()[0], 10.0), "time to the right edge: {:?}", b.range_x());
        assert!(near(b.min()[1], 0.0) && near(b.max()[1], 5.0), "values to the bottom edge: {:?}", b.range_y());
    }

    /// A box that zooms is reported once, for Auto Y to stop; a sliver that doesn't isn't.
    #[test]
    fn a_box_zoom_is_reported_once() {
        let zoomed = Rc::new(Cell::new(0));
        let (z, frame) = (zoomed.clone(), Rc::new(Cell::new(egui::Rect::NOTHING)));
        let fr = frame.clone();
        let mut h = Harness::builder().with_size(egui::vec2(400.0, 300.0)).build_ui(move |ui| {
            let r = Plot::new("t").include_x(0.0).include_x(10.0).show_axes(false).show_zoomable(ui, |_| ());
            fr.set(*r.transform.frame());
            if super::box_zoomed(ui.ctx(), r.response.id) {
                z.set(z.get() + 1);
            }
        });
        h.step();
        let f = frame.get();
        let at = |x: f32, y: f32| f.left_top() + egui::vec2(f.width() * x, f.height() * y);
        drag(&mut h, at(0.2, 0.5), at(0.6, 0.5) + egui::vec2(0.0, 2.0));
        assert_eq!(zoomed.get(), 0, "a sliver");
        drag(&mut h, at(0.2, 0.2), at(0.6, 0.7));
        h.step();
        assert_eq!(zoomed.get(), 1, "a box, once");
    }

    #[test]
    fn a_box_inside_zooms_to_itself() {
        let (mut h, seen) = plot();
        h.step();
        let (_, f) = seen.get().unwrap();
        let at = |x: f32, y: f32| f.left_top() + egui::vec2(f.width() * x, f.height() * y);
        drag(&mut h, at(0.2, 0.2), at(0.6, 0.7));
        let (b, _) = seen.get().unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 0.05;
        assert!(near(b.min()[0], 2.0) && near(b.max()[0], 6.0), "{:?}", b.range_x());
        assert!(near(b.min()[1], 3.0) && near(b.max()[1], 8.0), "{:?}", b.range_y());
    }

    #[test]
    fn a_sliver_does_not_zoom() {
        let (mut h, seen) = plot();
        h.step();
        let (_, f) = seen.get().unwrap();
        let at = |x: f32, y: f32| f.left_top() + egui::vec2(f.width() * x, f.height() * y);
        // Across, two points tall; and along the top edge, past it.
        drag(&mut h, at(0.2, 0.5), at(0.6, 0.5) + egui::vec2(0.0, 2.0));
        drag(&mut h, at(0.2, 0.0), at(0.6, 0.0) - egui::vec2(0.0, 40.0));
        let (b, _) = seen.get().unwrap();
        assert_eq!((b.min(), b.max()), ([0.0, 0.0], [10.0, 10.0]), "still 0–10");
    }
}
