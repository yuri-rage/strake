//! For tests: a pane drawn off screen, to see what it shows.

use crate::state::{AppState, LoadedLog, Settings};
use egui::{pos2, vec2, Event, Modifiers, MouseWheelUnit, Rect, Shape, TouchPhase};

/// One pane, 600 × 300 points, and its app state.
pub struct Pane {
    ctx: egui::Context,
    pub st: AppState,
    ui: fn(&mut egui::Ui, &mut AppState),
    time: f64,
}

impl Pane {
    /// With `log` open, live if `live` (no link behind it).
    pub fn new(log: logcore::Log, live: bool, ui: fn(&mut egui::Ui, &mut AppState)) -> Self {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), Settings::default());
        let mut l = LoadedLog::new(log, 1);
        l.live = live.then(crate::live::Link::idle);
        st.logs.push(l);
        Pane { ctx, st, ui, time: 0.0 }
    }

    /// Draw for a second (scrolling settled) with `events` in the first frame: the texts
    /// shown in the last.
    pub fn show(&mut self, events: Vec<Event>) -> Vec<String> {
        fn texts(s: &Shape, clip: Rect, out: &mut Vec<String>) {
            match s {
                Shape::Vec(v) => v.iter().for_each(|s| texts(s, clip, out)),
                Shape::Text(t) if clip.intersects(t.visual_bounding_rect()) => out.push(t.galley.text().to_string()),
                _ => {}
            }
        }
        let mut events = Some(events);
        let mut out = Vec::new();
        for _ in 0..20 {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 300.0))),
                time: Some(self.time),
                events: events.take().unwrap_or_default(),
                ..Default::default()
            };
            let (ui_fn, st) = (self.ui, &mut self.st);
            let mut o = self.ctx.run_ui(input, |ui| ui_fn(ui, st));
            o.textures_delta.clear();
            out.clear();
            o.shapes.iter().for_each(|s| texts(&s.shape, s.clip_rect, &mut out));
        }
        out
    }

    /// Turn the mouse wheel over the left of the pane, where a narrow table is: up by `points`.
    pub fn wheel(&mut self, points: f32) -> Vec<String> {
        self.wheel_at(60.0, points)
    }

    /// [`wheel`](Self::wheel), `x` points from the pane's left.
    pub fn wheel_at(&mut self, x: f32, points: f32) -> Vec<String> {
        self.show(vec![
            Event::PointerMoved(pos2(x, 200.0)),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, points),
                phase: TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            },
        ])
    }
}
