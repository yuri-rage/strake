//! What is drawn over the video: the HUD's symbology, the time, the battery, and the active
//! plot's values, each switched on in the pane's Overlay menu. The same drawing makes the
//! pane's overlay and an exported video's, so what the pane shows is what is exported.

use crate::hud::{self, HudData};
use egui::{pos2, vec2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};
use logcore::Log;
use std::sync::Arc;

/// What the overlay shows. Off by default: the video as recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hud: bool,
    pub time: bool,
    pub battery: bool,
    /// The active plot's series, at the time shown.
    pub values: bool,
}

impl Settings {
    pub fn any(self) -> bool {
        self.hud || self.time || self.battery || self.values
    }
}

/// The parts of the overlay, for menus and the command palette: (name, what it shows).
pub const PARTS: [(&str, &str); 4] = [
    ("HUD", "Attitude, heading, speed, altitude, mode and the HUD's other symbology"),
    ("Time", "The time, as the Time setting writes it"),
    ("Battery", "Voltage, current, used and remaining"),
    ("Values", "The active plot's series at the time shown, in their colors"),
];

impl Settings {
    pub fn part(&mut self, i: usize) -> &mut bool {
        match i {
            0 => &mut self.hud,
            1 => &mut self.time,
            2 => &mut self.battery,
            _ => &mut self.values,
        }
    }
}

/// A series shown in the overlay's values.
#[derive(Clone)]
pub struct Value {
    pub name: String,
    pub color: Color32,
    pub series: Arc<crate::state::CachedSeries>,
}

/// What the overlay needs to draw any time of one log: kept, so an export can draw frames
/// on a worker.
#[derive(Clone)]
pub struct Source {
    pub log: Arc<Log>,
    pub track: Arc<crate::util::Track>,
    /// Writes a log time (the clock's timeline is the log's own here).
    pub clock: crate::clock::Clock,
    pub units: crate::units::Units,
    pub hud: hud::Settings,
    pub show: Settings,
    pub values: Vec<Value>,
}

/// The overlay at one time.
pub struct Frame {
    pub hud: HudData,
    pub time: String,
    /// (name, color, value written out)
    pub values: Vec<(String, Color32, String)>,
}

impl Source {
    /// The current log's, as the pane shows it now. Series of the active plot not read yet
    /// are left out (asked for, so they come).
    pub fn of(st: &mut crate::state::AppState, ctx: &egui::Context) -> Option<Source> {
        let l = st.current_log()?;
        let (lid, log, track) = (l.id, l.log.clone(), l.track.clone());
        let clock = crate::clock::Clock::new(st.settings.clock, log.utc_offset, log.t_min, 0.0);
        let show = st.settings.video_overlay;
        let mut values = Vec::new();
        if show.values {
            let sources: Vec<_> = st
                .shared
                .active_plot
                .and_then(|id| st.plot_sources.get(&id))
                .map(|v| v.iter().filter(|s| s.log == lid).cloned().collect())
                .unwrap_or_default();
            let l = st.log_mut(lid)?;
            for s in sources {
                if l.ready(&s.expr, ctx) {
                    if let Ok(series) = l.series(&s.expr) {
                        values.push(Value { name: s.name, color: s.color, series });
                    }
                }
            }
        }
        Some(Source { log, track, clock, units: st.settings.units, hud: st.settings.hud, show, values })
    }

    /// The overlay at log time `t`.
    pub fn at(&self, t: f64) -> Frame {
        let pos = self.track.at(t).map(|(la, lo, _)| (la, lo));
        let values = self
            .values
            .iter()
            .map(|v| {
                let s = &v.series;
                let text = match crate::util::value_at(&s.time, &s.values, t).filter(|x| x.is_finite()) {
                    Some(x) => {
                        let style = crate::plot::NumStyle::for_magnitude(s.min.abs().max(s.max.abs()));
                        let (a, b) = style.split(x);
                        match &s.unit {
                            Some(u) if !u.is_empty() => format!("{a}{b} {u}"),
                            _ => format!("{a}{b}"),
                        }
                    }
                    None => "--".into(),
                };
                (v.name.clone(), v.color, text)
            })
            .collect();
        Frame { hud: hud::at(&self.log, t, pos), time: self.clock.fmt(t), values }
    }

    /// Draw the overlay for `f` in `rect`.
    pub fn draw(&self, p: &Painter, rect: Rect, f: &Frame) {
        draw(p, rect, f, self.show, self.hud, self.units);
    }
}

/// A dark edge under each line and each piece of text drawn on `p` by `paint`, so they read
/// over a bright picture (sky, snow) as well as a dark one.
fn with_halo(p: &Painter, paint: impl FnOnce(&Painter)) {
    let layer = p.layer_id();
    let start = p.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    paint(p);
    p.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let end = list.next_idx();
        // Taken out and put back after their halos, which go under them.
        let mut drawn = Vec::with_capacity(end.0 - start.0);
        for i in start.0..end.0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |c| {
                drawn.push(c.clone());
                c.shape = Shape::Noop;
            });
        }
        for c in &drawn {
            let mut halo = Vec::new();
            halo_of(&c.shape, &mut halo);
            list.extend(c.clip_rect, halo);
        }
        for c in drawn {
            list.add(c.clip_rect, c.shape);
        }
    });
}

const HALO: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 150);

/// The halo of a shape: lines widened under them, text a pixel down and right.
fn halo_of(s: &Shape, out: &mut Vec<Shape>) {
    let wider = |w: f32| w + 2.0;
    match s {
        Shape::Vec(v) => v.iter().for_each(|s| halo_of(s, out)),
        Shape::LineSegment { points, stroke } if stroke.width > 0.0 => {
            out.push(Shape::LineSegment { points: *points, stroke: Stroke::new(wider(stroke.width), HALO) });
        }
        Shape::Path(path) if path.stroke.width > 0.0 => {
            let mut h = path.clone();
            h.fill = Color32::TRANSPARENT;
            h.stroke = egui::epaint::PathStroke::new(wider(path.stroke.width), HALO);
            out.push(Shape::Path(h));
        }
        Shape::Circle(c) if c.stroke.width > 0.0 => {
            out.push(Shape::circle_stroke(c.center, c.radius, Stroke::new(wider(c.stroke.width), HALO)));
        }
        Shape::Text(t) => {
            let mut h = t.clone();
            h.pos += vec2(1.0, 1.0);
            h.override_text_color = Some(HALO);
            out.push(Shape::Text(h));
        }
        _ => {}
    }
}

/// The time, battery and values, as lines of text in a box at the top left (below the HUD's
/// load factor, when the HUD is shown).
fn draw(p: &Painter, rect: Rect, f: &Frame, show: Settings, hud_settings: hud::Settings, units: crate::units::Units) {
    let p = &p.with_clip_rect(rect.intersect(p.clip_rect()));
    if show.hud {
        with_halo(p, |p| hud::draw(p, rect, &f.hud, hud::Background::Clear, None, hud_settings, units));
    }
    let ts = (rect.width() / 520.0).min(rect.height() / 380.0).clamp(0.8, 1.3);
    let font = FontId::monospace(11.0 * ts);
    let mut lines: Vec<(String, Color32)> = Vec::new();
    let text = Color32::from_gray(235);
    if show.time {
        lines.push((f.time.clone(), text));
    }
    if show.battery {
        let d = &f.hud;
        let v = |x: Option<f64>, unit: &str, dec: usize| x.map(|x| format!("{x:.dec$} {unit}"));
        let bat: Vec<String> =
            [v(d.volt, "V", 2), v(d.curr, "A", 1), v(d.used_mah, "mAh", 0), d.remaining.map(|r| format!("{r:.0}%"))]
                .into_iter()
                .flatten()
                .collect();
        lines.push((if bat.is_empty() { "BAT --".into() } else { bat.join("  ") }, text));
    }
    if show.values {
        for (name, color, value) in &f.values {
            lines.push((format!("{name} {value}"), *color));
        }
    }
    if lines.is_empty() {
        return;
    }
    let galleys: Vec<_> = lines.into_iter().map(|(s, c)| p.layout_no_wrap(s, font.clone(), c)).collect();
    let pad = 6.0 * ts;
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max) + 2.0 * pad;
    let h: f32 = galleys.iter().map(|g| g.size().y).sum::<f32>() + 2.0 * pad;
    // Below the HUD's top-left readout (its load factor), as `hud::draw` places it.
    let top = if show.hud { rect.top() + 16.0 * ts + 10.0 * ts + 6.0 } else { rect.top() + 8.0 };
    let r = Rect::from_min_size(pos2(rect.left() + 10.0, top), vec2(w, h));
    p.rect_filled(r, 3.0, Color32::from_rgba_unmultiplied(0, 0, 0, 150));
    let mut y = r.top() + pad;
    for g in galleys {
        let gh = g.size().y;
        p.galley(Pos2::new(r.left() + pad, y), g, text);
        y += gh;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halos_go_under_lines_and_text() {
        let mut o = crate::raster::Offscreen::new(60, 30, 1.0);
        let white = Color32::WHITE;
        o.frame(|p| {
            with_halo(p, |p| {
                p.line_segment([pos2(5.0, 15.0), pos2(55.0, 15.0)], Stroke::new(2.0, white));
            })
        });
        let px = |x: usize, y: usize| {
            let i = (y * 60 + x) * 4;
            o.canvas.rgba[i..i + 4].to_vec()
        };
        // On the line: white, drawn over its halo; just off it: the dark halo.
        assert_eq!(px(30, 15), vec![255, 255, 255, 255]);
        let edge = px(30, 13);
        assert!(edge[3] > 60 && edge[0] < 40, "halo beside the line: {edge:?}");
        assert_eq!(px(30, 5), vec![0, 0, 0, 0], "nothing away from it");
    }
}
