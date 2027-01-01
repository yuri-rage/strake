//! What every plot shares: a quiet grid, and a box zoom (right-drag) carried on when the pointer
//! leaves the plot. Also the wheel zoom and hover text of the analysis panes' plots.
//!
//! egui_plot's own box zoom ends where the pointer is over the plot, so a box dragged up to
//! an edge and a little past it is dropped, and nothing happens on release. Here the box's
//! corners are held to the plot's edges instead: dragging past an edge zooms to that edge.

use egui::{Color32, CursorIcon, PointerButton, Rect, Stroke, StrokeKind, Ui};
use egui_plot::{HoverPosition, Plot, PlotBounds, PlotPoint, PlotResponse, PlotUi};

const BUTTON: PointerButton = PointerButton::Secondary;

pub trait ShowZoomable<'a> {
    /// `Plot::show`, with the grid every plot has and a box zoom that reaches the plot's edges (in place of
    /// egui_plot's own).
    fn show_zoomable<R>(self, ui: &mut Ui, build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a) -> PlotResponse<R>;

    /// [`show_zoomable`](Self::show_zoomable), with the wheel as on the log plots: it zooms
    /// along the plot around the pointer, with Shift it zooms the values, and scrolling
    /// sideways pans. Over a scale beside the plot it zooms that axis.
    fn show_wheel_zoomable<R>(self, ui: &mut Ui, build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a) -> PlotResponse<R>;
}

impl<'a> ShowZoomable<'a> for Plot<'a> {
    fn show_zoomable<R>(self, ui: &mut Ui, build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a) -> PlotResponse<R> {
        // Quiet gridlines, so the data stands out: a faint base color, and finer levels
        // fading more.
        let plot = self.grid_color(ui.visuals().text_color().gamma_multiply(0.3)).grid_fade(1.0);
        let resp = plot.allow_boxed_zoom(false).show(ui, move |pu| {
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

    fn show_wheel_zoomable<R>(self, ui: &mut Ui, build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a) -> PlotResponse<R> {
        show_spanned(self, ui, None, build).0
    }
}

/// What this frame's scrolling did to a plot's x axis.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scroll {
    None,
    Zoom,
    Pan,
}

/// [`ShowZoomable::show_wheel_zoomable`], starting from `span` along the x axis when given,
/// and what the scrolling did.
pub fn show_spanned<'a, R>(
    plot: Plot<'a>,
    ui: &mut Ui,
    span: Option<(f64, f64)>,
    build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a,
) -> (PlotResponse<R>, Scroll) {
    // (in a scope, to learn the room the plot takes with its scales)
    let shown = ui.scope(|ui| {
        plot.allow_scroll(false).show_zoomable(ui, move |pu| {
            let inner = build(pu);
            // Before the user's own changes, so they win.
            if let Some((a, b)) = span {
                pu.set_plot_bounds_x(a..=b);
            }
            (inner, wheel(pu))
        })
    });
    let (outer, resp) = (shown.response.rect, shown.inner);
    ui.ctx().data_mut(|d| d.insert_temp(outer_id(resp.response.id), outer));
    let (inner, scroll) = resp.inner;
    let (response, transform) = (resp.response, resp.transform);
    (PlotResponse { inner, response, transform, hovered_plot_item: resp.hovered_plot_item }, scroll)
}

/// A plot's hover text, as the log plots': near a line, its name and that point's position
/// and value; elsewhere, only the position. `quantity` ("Gain") goes before a name that
/// doesn't say it, where the same lines are on several plots; `x` and `y` write the values.
pub fn hover_values<'a>(
    quantity: &'a str,
    x: impl Fn(f64) -> String + 'a,
    y: impl Fn(f64) -> String + 'a,
) -> impl Fn(&HoverPosition<'_>) -> Option<String> + 'a {
    move |pos| {
        Some(match pos {
            HoverPosition::NearDataPoint { plot_name, position, .. } => {
                let named = quantity.is_empty() || plot_name.to_lowercase().contains(&quantity.to_lowercase());
                let name = if named { plot_name.to_string() } else { format!("{quantity}: {plot_name}") };
                format!("{name}\n{}  {}", x(position.x), y(position.y))
            }
            HoverPosition::Elsewhere { position } => x(position.x),
        })
    }
}

/// Writes a value with `n` decimals and its unit.
pub fn decimals(n: usize, unit: &'static str) -> impl Fn(f64) -> String {
    move |v| format!("{v:.n$}{unit}")
}

/// Where a plot's outer rect, scales included, is kept for the next frame.
fn outer_id(plot: egui::Id) -> egui::Id {
    plot.with("outer")
}

/// What the wheel is over.
#[derive(Clone, Copy, PartialEq)]
enum Over {
    Plot,
    XScale,
    YScale,
}

/// The part of a plot the pointer is on, by the outer rect of the last frame. A plot without
/// a scale on a side has no room there, so stacked plots don't reach into each other.
fn over(pu: &PlotUi<'_>) -> Option<Over> {
    let r = pu.response();
    if r.hovered() {
        return Some(Over::Plot);
    }
    let (ctx, f) = (pu.ctx(), r.rect);
    let outer = ctx.data(|d| d.get_temp::<Rect>(outer_id(r.id)))?;
    let on = |rect: Rect| ctx.rect_contains_pointer(r.layer_id, rect);
    if on(Rect::from_x_y_ranges(f.x_range(), f.bottom()..=outer.bottom())) {
        Some(Over::XScale)
    } else if on(Rect::from_x_y_ranges(outer.left()..=f.left(), f.y_range()))
        || on(Rect::from_x_y_ranges(f.right()..=outer.right(), f.y_range()))
    {
        Some(Over::YScale)
    } else {
        None
    }
}

/// Zooms or pans by this frame's scrolling. Only the axis zoomed is set, so the other goes on
/// fitting the data.
fn wheel(pu: &mut PlotUi<'_>) -> Scroll {
    let Some(over) = over(pu) else { return Scroll::None };
    let (scroll, shift) = pu.ctx().input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
    let Some(at) = pu.pointer_coordinate().filter(|_| scroll != egui::Vec2::ZERO) else {
        return Scroll::None;
    };
    let b = pu.plot_bounds();
    let zoomed = |(lo, hi): (f64, f64), at: f64, points: f32| {
        let k = (-points as f64 * 0.003).exp();
        (at - (at - lo) * k)..=(at + (hi - at) * k)
    };
    let (x, y) = ((b.min()[0], b.max()[0]), (b.min()[1], b.max()[1]));
    // Shift+wheel arrives as sideways scrolling on some systems.
    let either = scroll.x + scroll.y;
    let did = if over == Over::YScale || (shift && over == Over::Plot) {
        pu.set_plot_bounds_y(zoomed(y, at.y, either));
        Scroll::None
    } else if shift {
        pu.set_plot_bounds_x(zoomed(x, at.x, either));
        Scroll::Zoom
    } else if scroll.y.abs() >= scroll.x.abs() {
        // (a sideways swipe on a trackpad drifts up or down a little: the larger part counts)
        pu.set_plot_bounds_x(zoomed(x, at.x, scroll.y));
        Scroll::Zoom
    } else {
        let d = scroll.x as f64 * pu.transform().dvalue_dpos()[0];
        pu.set_plot_bounds_x((x.0 - d)..=(x.1 - d));
        Scroll::Pan
    };
    // Plots linked to this one and drawn before it follow next frame.
    pu.ctx().request_repaint();
    did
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
    use egui_plot::{HoverPosition, Plot, PlotBounds, PlotPoint};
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

    #[test]
    fn hover_text_names_the_line_and_reads_a_log_axis() {
        let hz = |x: f64| format!("{} Hz", logcore::fmt_sig(10f64.powf(x), 4));
        let label = super::hover_values("Phase", hz, super::decimals(1, "°"));
        let near = |plot_name, x: f64, y| {
            label(&HoverPosition::NearDataPoint { plot_name, position: PlotPoint::new(x, y), index: 0 }).unwrap()
        };
        assert_eq!(near("As logged", 24.2f64.log10(), -230.04), "Phase: As logged\n24.2 Hz  -230.0°");
        assert_eq!(near("Phase (edited)", 1.0, -90.0), "Phase (edited)\n10 Hz  -90.0°", "not said twice");
        let off = label(&HoverPosition::Elsewhere { position: PlotPoint::new(2.0, 5.0) });
        assert_eq!(off.as_deref(), Some("100 Hz"));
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

    /// The wheel zooms the axis along the plot in and out around the pointer, with Shift the
    /// values, and a double-click shows everything again.
    #[test]
    fn the_wheel_zooms_and_a_double_click_undoes_it() {
        let seen: Seen = Rc::new(Cell::new(None));
        let s = seen.clone();
        let mut h =
            Harness::builder().with_size(egui::vec2(400.0, 300.0)).with_step_dt(1.0 / 60.0).build_ui(move |ui| {
                let r = Plot::new("t")
                    .set_margin_fraction(egui::Vec2::ZERO)
                    .show_axes(false)
                    .show_wheel_zoomable(ui, |pu| pu.line(egui_plot::Line::new("l", vec![[0.0, 0.0], [10.0, 10.0]])));
                s.set(Some((*r.transform.bounds(), *r.transform.frame())));
            });
        h.run_steps(2);
        let (_, f) = seen.get().unwrap();
        let quarter = f.left_top() + egui::vec2(f.width() * 0.25, f.height() * 0.5);
        h.hover_at(quarter);
        h.step();
        let scroll = |h: &mut Harness<'_>, delta: egui::Vec2, modifiers: Modifiers| {
            h.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers,
            });
            // (scrolling is spread over some frames)
            h.run_steps(30);
        };
        let turn = |h: &mut Harness<'_>, points: f32, modifiers| scroll(h, egui::vec2(0.0, points), modifiers);
        let x = || seen.get().unwrap().0.range_x();
        let y = || seen.get().unwrap().0.range_y();
        let near = |a: f64, b: f64| (a - b).abs() < 0.05;
        turn(&mut h, 100.0, Modifiers::NONE);
        let w = x().end() - x().start();
        assert!(w < 8.0, "zoomed in: {:?}", x());
        assert!(near((2.5 - x().start()) / w, 0.25), "around the pointer: {:?}", x());
        assert_eq!(y(), 0.0..=10.0, "the values stay");
        turn(&mut h, -100.0, Modifiers::NONE);
        assert!(near(*x().start(), 0.0) && near(*x().end(), 10.0), "back out: {:?}", x());
        // A swipe sideways that drifts up a little pans, without zooming.
        scroll(&mut h, egui::vec2(-60.0, 6.0), Modifiers::NONE);
        assert!(*x().start() > 1.0 && near(x().end() - x().start(), 10.0), "panned: {:?}", x());
        scroll(&mut h, egui::vec2(60.0, -6.0), Modifiers::NONE);
        h.event(Event::ModifiersChanged(Modifiers::SHIFT));
        turn(&mut h, 100.0, Modifiers::SHIFT);
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        assert!(y().end() - y().start() < 8.0, "values: {:?}", y());
        assert!(near(*x().start(), 0.0) && near(*x().end(), 10.0), "{:?}", x());
        let double_click = |h: &mut Harness<'_>| {
            h.hover_at(quarter);
            for pressed in [true, false, true, false] {
                let button = PointerButton::Primary;
                h.event(Event::PointerButton { pos: quarter, button, pressed, modifiers: Modifiers::NONE });
                h.step();
            }
            h.step();
        };
        double_click(&mut h);
        assert_eq!((x(), y()), (0.0..=10.0, 0.0..=10.0), "double-click");
        // The same after a box zoom.
        drag(&mut h, f.center(), f.center() + egui::vec2(60.0, 60.0));
        assert!(x().end() - x().start() < 5.0, "box: {:?}", x());
        h.run_steps(60);
        double_click(&mut h);
        assert_eq!((x(), y()), (0.0..=10.0, 0.0..=10.0), "double-click after a box");
    }

    /// Over a scale the wheel zooms that axis alone; a plot stacked above, its x scale hidden,
    /// doesn't answer for the one below.
    #[test]
    fn the_wheel_zooms_the_scale_it_is_over() {
        type Shown = Rc<Cell<[Option<(PlotBounds, egui::Rect)>; 2]>>;
        let seen: Shown = Rc::new(Cell::new([None; 2]));
        let s = seen.clone();
        let mut h =
            Harness::builder().with_size(egui::vec2(400.0, 400.0)).with_step_dt(1.0 / 60.0).build_ui(move |ui| {
                s.set([0, 1].map(|i| {
                    let r = Plot::new(("t", i))
                        .height(150.0)
                        .set_margin_fraction(egui::Vec2::ZERO)
                        .show_axes([i == 1, true])
                        .show_wheel_zoomable(ui, |pu| {
                            pu.line(egui_plot::Line::new("l", vec![[0.0, 0.0], [10.0, 10.0]]))
                        });
                    Some((*r.transform.bounds(), *r.transform.frame()))
                }));
            });
        h.run_steps(3);
        let spans = || seen.get().map(|p| p.unwrap().0).map(|b| (b.width(), b.height()));
        let [upper, lower] = seen.get().map(|p| p.unwrap().1);
        let scroll = |h: &mut Harness<'_>, at: egui::Pos2| {
            h.hover_at(at);
            h.step();
            h.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 100.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            });
            h.run_steps(30);
        };
        let whole = |v: f64| (v - 10.0).abs() < 1e-6;
        scroll(&mut h, egui::pos2(lower.center().x, lower.bottom() + 6.0));
        let [u, l] = spans();
        assert!(whole(u.0) && whole(u.1), "the upper plot stays: {u:?}");
        assert!(l.0 < 8.0 && whole(l.1), "time alone: {l:?}");
        scroll(&mut h, egui::pos2(upper.left() - 6.0, upper.center().y));
        let [u, l2] = spans();
        assert!(whole(u.0) && u.1 < 8.0, "values alone: {u:?}");
        assert_eq!(l2, l, "the lower plot stays");
        // In the gap between them egui takes the pointer as on the nearer plot: the lower one,
        // just above it. The upper one, with no scale there, stays.
        assert!(lower.top() - upper.bottom() < 10.0, "stacked close");
        scroll(&mut h, egui::pos2(upper.center().x, lower.top() - 1.0));
        let [u2, l3] = spans();
        assert_eq!(u2, u, "the upper plot stays");
        assert!(l3.0 < l2.0 && l3.1 == l2.1, "{l3:?}");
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
