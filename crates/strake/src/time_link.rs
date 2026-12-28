//! The analysis panes' plots over time (Spectrogram, PID terms, MAGFit, Airspeed Fit) share
//! the log plots' time range: they show it, and zooming or panning one moves them all.
//!
//! A plot passes its range on only when the user moved it this frame, never when it follows,
//! so the two can't chase each other.

use crate::plot_zoom::{box_zoomed, show_spanned, Scroll};
use crate::state::{Settings, Shared};
use egui::{PointerButton, Ui};
use egui_plot::{Plot, PlotResponse, PlotUi};

pub struct TimeLink {
    linked: bool,
    /// The log plots' range in the pane's own time, once a plot has been drawn.
    span: Option<(f64, f64)>,
    /// What takes the pane's time to the plots' timeline.
    offset: f64,
}

impl TimeLink {
    /// For a plot whose time is `offset` behind the plots' timeline (0 when it is on it).
    pub fn new(shared: &Shared, settings: &Settings, offset: f64) -> Self {
        let linked = settings.link_tool_time;
        // A range just asked for, before the plots have drawn it.
        let span = shared.zoom_to.or(shared.view_x).filter(|(a, b)| linked && b > a);
        TimeLink { linked, span: span.map(|(a, b)| (a - offset, b - offset)), offset }
    }

    /// Not linked, whatever the switch: a plot of a time range that is held.
    pub fn held() -> Self {
        TimeLink { linked: false, span: None, offset: 0.0 }
    }

    /// Draw `plot` over the shared range, with the analysis plots' mouse actions, and move
    /// the log plots by what the user did to it.
    pub fn show<'a, R>(
        &self,
        shared: &mut Shared,
        ui: &mut Ui,
        plot: Plot<'a>,
        build: impl FnOnce(&mut PlotUi<'a>) -> R + 'a,
    ) -> PlotResponse<R> {
        let (resp, scroll) = show_spanned(plot, ui, self.span, build);
        let r = &resp.response;
        // Asked even when not linked: the answer is kept until then, and would move the log
        // plots once they are linked again.
        let boxed = box_zoomed(ui.ctx(), r.id);
        if !self.linked {
            return resp;
        }
        let dragged = r.dragged_by(PointerButton::Primary) && r.drag_delta().x != 0.0;
        if r.double_clicked() {
            shared.fit_asked = true;
        } else if dragged || boxed || scroll != Scroll::None {
            // As on a log plot: looking elsewhere stops following a live log, a new width
            // (the wheel) doesn't.
            if dragged || boxed || scroll == Scroll::Pan {
                shared.following = false;
            }
            let x = resp.transform.bounds().range_x();
            shared.zoom(Some((x.start() + self.offset, x.end() + self.offset)));
            // The plots drawn before this one.
            ui.ctx().request_repaint();
        }
        resp
    }

    /// Put the cursor at `t`, a time clicked on the plot. The log plots go there too when
    /// they don't already show it.
    pub fn click(&self, shared: &mut Shared, t: f64) {
        let t = t + self.offset;
        if self.span.is_some() {
            shared.cursor_t = Some(t);
        } else {
            shared.center_on(t);
        }
    }
}

/// The switch for it, among a pane's controls.
pub fn switch(ui: &mut Ui, on: &mut bool) -> egui::Response {
    ui.checkbox(on, "Link time").on_hover_text("Zoom and pan this plot and the log plots together")
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, Pos2, Rect};
    use egui_kittest::Harness;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct App {
        shared: Shared,
        settings: Settings,
        /// What the analysis plot showed last, and where.
        x: (f64, f64),
        frame: Rect,
        /// How often the log plots were asked for a range.
        asked: usize,
    }

    /// An analysis plot of a log 100 s behind the timeline, holding 0 to 50 s, over log plots
    /// showing 110 to 130 s, which take a range asked for at the end of the frame.
    fn linked() -> (Harness<'static>, Rc<RefCell<App>>) {
        let mut shared = Shared::default();
        shared.view_x = Some((110.0, 130.0));
        shared.following = true;
        let app = App { shared, settings: Settings::default(), x: (0.0, 0.0), frame: Rect::NOTHING, asked: 0 };
        let app = Rc::new(RefCell::new(app));
        let a = app.clone();
        let mut h =
            Harness::builder().with_size(egui::vec2(400.0, 300.0)).with_step_dt(1.0 / 60.0).build_ui(move |ui| {
                let a = &mut *a.borrow_mut();
                let plot = Plot::new("t").show_axes(false);
                let line = || egui_plot::Line::new("l", vec![[0.0, 0.0], [50.0, 10.0]]);
                let link = TimeLink::new(&a.shared, &a.settings, 100.0);
                let r = link.show(&mut a.shared, ui, plot, move |pu| pu.line(line()));
                let x = r.transform.bounds().range_x();
                (a.x, a.frame) = ((*x.start(), *x.end()), *r.transform.frame());
                if let Some(z) = a.shared.zoom_to.take() {
                    a.shared.view_x = Some(z);
                    a.asked += 1;
                }
            });
        h.run_steps(2);
        (h, app)
    }

    fn near(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 0.02 && (a.1 - b.1).abs() < 0.02
    }

    fn button(h: &mut Harness<'_>, pos: Pos2, button: PointerButton, pressed: bool) {
        h.event(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        h.step();
    }

    fn drag(h: &mut Harness<'_>, with: PointerButton, from: Pos2, to: Pos2) {
        h.hover_at(from);
        h.step();
        button(h, from, with, true);
        for k in 1..=4 {
            h.hover_at(from + (to - from) * (k as f32 / 4.0));
            h.step();
        }
        button(h, to, with, false);
        h.run_steps(2);
    }

    /// Both show one range, the log plots' in timeline time.
    fn agree(app: &App) -> bool {
        let v = app.shared.view_x.unwrap();
        near(app.x, (v.0 - 100.0, v.1 - 100.0))
    }

    #[test]
    fn it_follows_the_log_plots_without_echo() {
        let (mut h, app) = linked();
        assert!(near(app.borrow().x, (10.0, 30.0)), "{:?}", app.borrow().x);
        app.borrow_mut().shared.view_x = Some((115.0, 120.0));
        h.run_steps(3);
        assert!(near(app.borrow().x, (15.0, 20.0)), "{:?}", app.borrow().x);
        assert_eq!(app.borrow().asked, 0, "following asks for nothing");
        // A range asked for is shown before the log plots draw it.
        app.borrow_mut().shared.view_x = None;
        app.borrow_mut().shared.zoom_to = Some((101.0, 102.0));
        h.step();
        assert!(near(app.borrow().x, (1.0, 2.0)), "{:?}", app.borrow().x);
    }

    #[test]
    fn moving_it_moves_the_log_plots() {
        let (mut h, app) = linked();
        let f = app.borrow().frame;
        let at = |x: f32, y: f32| f.left_top() + egui::vec2(f.width() * x, f.height() * y);
        let wheel = |h: &mut Harness<'_>, modifiers| {
            h.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 100.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers,
            });
            h.run_steps(30);
        };
        h.hover_at(at(0.5, 0.5));
        h.step();
        wheel(&mut h, Modifiers::NONE);
        let v = app.borrow().shared.view_x.unwrap();
        assert!(v.0 > 111.0 && v.1 < 129.0 && agree(&app.borrow()), "zoomed: {v:?}");
        assert!((v.0 + v.1 - 240.0).abs() < 0.1, "around the pointer: {v:?}");
        assert!(app.borrow().shared.following, "a new width keeps following");
        // The values only.
        h.event(Event::ModifiersChanged(Modifiers::SHIFT));
        wheel(&mut h, Modifiers::SHIFT);
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        assert_eq!(app.borrow().shared.view_x, Some(v));

        drag(&mut h, PointerButton::Primary, at(0.5, 0.5), at(0.25, 0.5));
        let p = app.borrow().shared.view_x.unwrap();
        let w = v.1 - v.0;
        assert!(near(p, (v.0 + w / 4.0, v.1 + w / 4.0)) && agree(&app.borrow()), "panned: {v:?} to {p:?}");
        assert!(!app.borrow().shared.following, "a pan stops it");

        app.borrow_mut().shared.following = true;
        drag(&mut h, PointerButton::Secondary, at(0.25, 0.2), at(0.75, 0.8));
        let b = app.borrow().shared.view_x.unwrap();
        assert!(near(b, (p.0 + w / 4.0, p.1 - w / 4.0)) && agree(&app.borrow()), "a box: {p:?} to {b:?}");
        assert!(!app.borrow().shared.following);
    }

    #[test]
    fn a_double_click_fits_the_log_plots_too() {
        let (mut h, app) = linked();
        let c = app.borrow().frame.center();
        h.hover_at(c);
        h.step();
        for pressed in [true, false, true, false] {
            button(&mut h, c, PointerButton::Primary, pressed);
        }
        assert!(app.borrow().shared.fit_asked);
        assert_eq!(app.borrow().asked, 0);
    }

    #[test]
    fn a_click_keeps_the_range_when_linked() {
        let mut shared = Shared::default();
        shared.view_x = Some((110.0, 130.0));
        let mut settings = Settings::default();
        TimeLink::new(&shared, &settings, 100.0).click(&mut shared, 12.0);
        assert_eq!((shared.cursor_t, shared.zoom_to), (Some(112.0), None));
        settings.link_tool_time = false;
        TimeLink::new(&shared, &settings, 100.0).click(&mut shared, 50.0);
        assert_eq!((shared.cursor_t, shared.zoom_to), (Some(150.0), Some((140.0, 160.0))), "the plots go there");
    }

    #[test]
    fn unlinked_each_keeps_its_own_range() {
        let (mut h, app) = linked();
        app.borrow_mut().settings.link_tool_time = false;
        let f = app.borrow().frame;
        let before = app.borrow().x;
        drag(&mut h, PointerButton::Primary, f.center(), f.center() - egui::vec2(f.width() / 4.0, 0.0));
        assert!(app.borrow().x.0 > before.0 + 1.0, "it moved");
        assert_eq!(app.borrow().shared.view_x, Some((110.0, 130.0)), "the log plots didn't");
        assert!(app.borrow().shared.following);

        // A box zoom made while unlinked isn't passed on once linked again.
        let quarter = egui::vec2(f.width() / 4.0, f.height() / 4.0);
        drag(&mut h, PointerButton::Secondary, f.center() - quarter, f.center() + quarter);
        app.borrow_mut().settings.link_tool_time = true;
        h.run_steps(3);
        assert_eq!((app.borrow().asked, app.borrow().shared.following), (0, true));
        assert!(agree(&app.borrow()), "back to the log plots' range");
    }
}
