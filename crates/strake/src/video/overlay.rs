//! What is drawn over the video: widgets the user places on it. The HUD, the time, the
//! battery, the active plot's values, the value or a scrolling graph of any expression, the
//! track, the log's messages, and captions. The same drawing makes the pane's overlay and an
//! exported video's.
//!
//! Widgets are laid out on the video, not on the pane: each one's place is a fraction of the
//! video's width and height. Everything is drawn as if the video were [`REF_H`] units tall,
//! then scaled to the size it is shown or exported at, its text laid out again at that size
//! so it stays sharp. The pane, however large, and an export of any size look the same.

use crate::hud::{self, HudData};
use egui::emath::TSTransform;
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};
use logcore::Log;
use std::collections::HashMap;
use std::sync::Arc;

/// The height the overlay is laid out at, in its own units.
pub const REF_H: f32 = 540.0;

/// The overlay: whether it is shown, and its widgets, drawn in order (the last on top).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    pub widgets: Vec<Widget>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { on: false, widgets: default_widgets() }
    }
}

/// The layout to start from: the HUD, and the time, battery and plot values ready to switch on.
pub fn default_widgets() -> Vec<Widget> {
    let at = |kind: usize, shown: bool| Widget { shown, ..new_widget(kind) };
    vec![at(0, true), at(1, false), at(2, false), at(3, false)]
}

/// How a widget's text lines up in its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    pub const ALL: [Align; 3] = [Align::Left, Align::Center, Align::Right];
    pub fn label(self) -> &'static str {
        match self {
            Align::Left => "Left",
            Align::Center => "Center",
            Align::Right => "Right",
        }
    }
}

/// One thing drawn over the video.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Widget {
    pub kind: Kind,
    /// Left, top, width and height, as fractions of the video's width and height. The text
    /// is sized to fit: a bigger box, bigger text.
    pub rect: [f32; 4],
    pub shown: bool,
    /// The text and line color; None for the default (near white). The HUD uses its own
    /// symbology color, and a graph its lines' colors.
    pub color: Option<[u8; 3]>,
    /// A dark box behind it.
    pub background: bool,
    pub align: Align,
}

impl Default for Widget {
    fn default() -> Self {
        Widget {
            kind: Kind::Hud,
            rect: [0.0, 0.0, 1.0, 1.0],
            shown: true,
            color: None,
            background: true,
            align: Align::Left,
        }
    }
}

/// What a widget shows.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum Kind {
    Hud,
    Time,
    Battery,
    /// The active plot's series of this log, at the time shown, in their colors.
    PlotValues,
    /// An expression's value (a field, or anything the plots take). Decimals None: as the
    /// plots write it.
    Value {
        label: String,
        expr: String,
        decimals: Option<u8>,
    },
    /// Expressions over the last `seconds`, scrolling.
    Graph {
        title: String,
        series: Vec<GraphSeries>,
        seconds: f32,
    },
    /// The track, north up, with the vehicle on it.
    Map,
    /// The log's text messages of the last `seconds`, at most `lines` of them.
    Messages {
        lines: u8,
        seconds: f32,
    },
    /// A caption.
    Text {
        text: String,
    },
}

/// A line of a graph.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GraphSeries {
    pub expr: String,
    pub color: [u8; 3],
}

/// The kinds of widget, for the Add menu and the command palette: (name, what it shows).
pub const KINDS: [(&str, &str); 9] = [
    ("HUD", "Attitude, heading, speed, altitude, mode and the HUD's other symbology"),
    ("Time", "The time, as the Time setting writes it"),
    ("Battery", "Voltage, current, used and remaining"),
    ("Plot values", "The active plot's series at the time shown, in their colors"),
    ("Value", "Any field or expression, labeled"),
    ("Graph", "Fields or expressions over the last seconds, scrolling"),
    ("Map", "The track, north up, with the vehicle on it"),
    ("Messages", "The log's text messages as they come"),
    ("Text", "A caption of your own"),
];

/// Colors for a graph's lines, in the order they are added.
pub const GRAPH_COLORS: [[u8; 3]; 4] = [[96, 165, 250], [251, 146, 60], [74, 222, 128], [244, 114, 182]];

/// A new widget of kind `k` (an index into [`KINDS`]), placed out of the way of the HUD's
/// readouts.
pub fn new_widget(k: usize) -> Widget {
    let (kind, rect) = match k {
        0 => (Kind::Hud, [0.0, 0.0, 1.0, 1.0]),
        1 => (Kind::Time, [0.02, 0.1, 0.27, 0.05]),
        2 => (Kind::Battery, [0.02, 0.16, 0.36, 0.05]),
        3 => (Kind::PlotValues, [0.02, 0.22, 0.3, 0.2]),
        4 => (Kind::Value { label: "Speed".into(), expr: "GPS.Spd".into(), decimals: Some(1) }, [0.7, 0.1, 0.28, 0.06]),
        5 => (
            Kind::Graph {
                title: "Altitude".into(),
                series: vec![GraphSeries { expr: "BARO.Alt".into(), color: GRAPH_COLORS[0] }],
                seconds: 30.0,
            },
            [0.66, 0.6, 0.32, 0.22],
        ),
        6 => (Kind::Map, [0.77, 0.17, 0.21, 0.25]),
        7 => (Kind::Messages { lines: 4, seconds: 10.0 }, [0.02, 0.62, 0.45, 0.16]),
        _ => (Kind::Text { text: "Caption".into() }, [0.35, 0.83, 0.3, 0.06]),
    };
    let background = !matches!(kind, Kind::Hud);
    let align = if matches!(kind, Kind::Text { .. }) { Align::Center } else { Align::Left };
    Widget { kind, rect, background, align, ..Widget::default() }
}

impl Kind {
    /// Its index in [`KINDS`].
    pub fn index(&self) -> usize {
        match self {
            Kind::Hud => 0,
            Kind::Time => 1,
            Kind::Battery => 2,
            Kind::PlotValues => 3,
            Kind::Value { .. } => 4,
            Kind::Graph { .. } => 5,
            Kind::Map => 6,
            Kind::Messages { .. } => 7,
            Kind::Text { .. } => 8,
        }
    }

    pub fn name(&self) -> &'static str {
        KINDS[self.index()].0
    }

    /// The expressions it reads.
    pub fn exprs(&self) -> Vec<&str> {
        match self {
            Kind::Value { expr, .. } => vec![expr.as_str()],
            Kind::Graph { series, .. } => series.iter().map(|s| s.expr.as_str()).collect(),
            _ => Vec::new(),
        }
    }
}

impl Widget {
    /// Its name in menus: the kind, and what tells it from others of the kind.
    pub fn title(&self) -> String {
        let what = match &self.kind {
            Kind::Value { label, expr, .. } if label.is_empty() => expr.clone(),
            Kind::Value { label, .. } => label.clone(),
            Kind::Graph { title, series, .. } if title.is_empty() => {
                series.iter().map(|s| s.expr.as_str()).collect::<Vec<_>>().join(", ")
            }
            Kind::Graph { title, .. } => title.clone(),
            Kind::Text { text } => text.lines().next().unwrap_or("").to_string(),
            _ => String::new(),
        };
        if what.is_empty() {
            return self.kind.name().to_string();
        }
        let short: String = what.chars().take(24).collect();
        let more = if short.len() < what.len() { "…" } else { "" };
        format!("{}: {short}{more}", self.kind.name())
    }

    /// Where it is drawn, in `video` (the video's rectangle).
    pub fn rect_in(&self, video: Rect) -> Rect {
        let [x, y, w, h] = self.rect;
        Rect::from_min_size(video.min + vec2(x, y) * video.size(), vec2(w, h) * video.size())
    }

    fn text_color(&self) -> Color32 {
        self.color.map_or(TEXT, |[r, g, b]| Color32::from_rgb(r, g, b))
    }
}

const TEXT: Color32 = Color32::from_gray(235);
const BOX: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 140);

/// A series shown in the overlay's plot values.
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
    /// The widgets shown.
    pub widgets: Vec<Widget>,
    /// The widgets' expressions read so far, or why they can't be. Their times are on the
    /// plots' timeline: the log's plus `offset`.
    series: HashMap<String, Result<Arc<crate::state::CachedSeries>, String>>,
    offset: f64,
    /// Names for the values of the expressions that are a discrete field (a mode, a status).
    enums: HashMap<String, Arc<logcore::EnumTable>>,
    plot_values: Vec<Value>,
}

/// The overlay at one time.
pub struct Frame {
    /// The log time.
    pub t: f64,
    pub hud: HudData,
    pub time: String,
}

impl Source {
    /// The current log's, as the pane shows it now. Expressions not read yet are left out
    /// (asked for, so they come).
    pub fn of(st: &mut crate::state::AppState, ctx: &egui::Context) -> Option<Source> {
        let l = st.current_log()?;
        let (lid, log, track, offset) = (l.id, l.log.clone(), l.track.clone(), l.offset());
        let clock = crate::clock::Clock::new(st.settings.clock, log.utc_offset, log.t_min, 0.0);
        let widgets: Vec<Widget> = st.settings.video_overlay.widgets.iter().filter(|w| w.shown).cloned().collect();
        let mut exprs: Vec<String> = widgets.iter().flat_map(|w| w.kind.exprs()).map(str::to_string).collect();
        exprs.retain(|e| !e.trim().is_empty());
        exprs.sort();
        exprs.dedup();
        let enums = exprs.iter().filter_map(|e| st.log_enums.for_expr(&log, e).map(|t| (e.clone(), t))).collect();
        let plot_sources: Vec<_> = if widgets.iter().any(|w| w.kind == Kind::PlotValues) {
            st.shared
                .active_plot
                .and_then(|id| st.plot_sources.get(&id))
                .map(|v| v.iter().filter(|s| s.log == lid).cloned().collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let l = st.log_mut(lid)?;
        let mut series = HashMap::new();
        for e in exprs {
            if l.ready(&e, ctx) {
                let r = l.series(&e);
                series.insert(e, r);
            }
        }
        let mut plot_values = Vec::new();
        for s in plot_sources {
            if l.ready(&s.expr, ctx) {
                if let Ok(series) = l.series(&s.expr) {
                    plot_values.push(Value { name: s.name, color: s.color, series });
                }
            }
        }
        Some(Source {
            log,
            track,
            clock,
            units: st.settings.units,
            hud: st.settings.hud,
            widgets,
            series,
            offset,
            enums,
            plot_values,
        })
    }

    /// `log`'s, with `widgets` and no expressions read: for tests.
    #[cfg(test)]
    pub fn of_log(log: Arc<Log>, widgets: Vec<Widget>) -> Source {
        Source {
            track: Arc::new(crate::util::Track::from_log(&log)),
            clock: crate::clock::Clock::boot(),
            units: Default::default(),
            hud: Default::default(),
            widgets,
            series: HashMap::new(),
            offset: 0.0,
            enums: HashMap::new(),
            plot_values: Vec::new(),
            log,
        }
    }

    /// Why `expr` can't be shown, if it can't.
    pub fn error(&self, expr: &str) -> Option<&str> {
        self.series.get(expr).and_then(|r| r.as_ref().err()).map(String::as_str)
    }

    /// The overlay at log time `t`.
    pub fn at(&self, t: f64) -> Frame {
        let pos = self.track.at(t).map(|(la, lo, _)| (la, lo));
        Frame { t, hud: hud::at(&self.log, t, pos), time: self.clock.fmt(t) }
    }

    /// Draw the overlay for `f` over the video shown in `video`.
    pub fn draw(&self, p: &Painter, video: Rect, f: &Frame) {
        scaled(p, video, |p, r| {
            for w in &self.widgets {
                self.widget(p, w.rect_in(r), w, f);
            }
        });
    }

    fn widget(&self, p: &Painter, r: Rect, w: &Widget, f: &Frame) {
        if r.width() < 1.0 || r.height() < 1.0 {
            return;
        }
        let p = &{
            let mut c = p.clone();
            c.set_clip_rect(r.intersect(p.clip_rect()));
            c
        };
        let color = w.text_color();
        // Text gets a box fitted to it (`text_box`); the others fill theirs.
        if w.background && matches!(w.kind, Kind::Hud | Kind::Graph { .. } | Kind::Map) {
            p.rect_filled(r, 3.0, BOX);
        }
        // The series' times are on the plots' timeline.
        let pt = f.t + self.offset;
        match &w.kind {
            Kind::Hud => hud::draw(p, r, &f.hud, hud::Background::Clear, None, self.hud, self.units),
            Kind::Time => text_box(p, r, w, &[(f.time.clone(), color)], 1),
            Kind::Battery => {
                let d = &f.hud;
                let v = |x: Option<f64>, unit: &str, dec: usize| x.map(|x| format!("{x:.dec$} {unit}"));
                let bat: Vec<String> = [
                    v(d.volt, "V", 2),
                    v(d.curr, "A", 1),
                    v(d.used_mah, "mAh", 0),
                    d.remaining.map(|r| format!("{r:.0}%")),
                ]
                .into_iter()
                .flatten()
                .collect();
                let s = if bat.is_empty() { "BAT --".into() } else { bat.join("  ") };
                text_box(p, r, w, &[(s, color)], 1);
            }
            Kind::PlotValues => {
                let lines: Vec<(String, Color32)> = self
                    .plot_values
                    .iter()
                    .map(|v| (format!("{} {}", v.name, write_value(&v.series, pt, None, None)), v.color))
                    .collect();
                text_box(p, r, w, &lines, 4);
            }
            Kind::Value { label, expr, decimals } => {
                let v = match self.series.get(expr) {
                    Some(Ok(s)) => write_value(s, pt, *decimals, self.enums.get(expr).map(|e| &**e)),
                    _ => "--".into(),
                };
                let s = if label.is_empty() { v } else { format!("{label} {v}") };
                text_box(p, r, w, &[(s, color)], 1);
            }
            Kind::Graph { title, series, seconds } => self.graph(p, r, w, title, series, *seconds, pt),
            Kind::Map => self.map(p, r, color, f),
            Kind::Messages { lines, seconds } => {
                let text = &self.log.text;
                let end = text.partition_point(|m| m.time <= f.t);
                let start = text.partition_point(|m| m.time < f.t - *seconds as f64);
                let first = end.saturating_sub(*lines as usize).max(start);
                let shown: Vec<(String, Color32)> = text[first..end.max(first)]
                    .iter()
                    .map(|m| {
                        let c = match m.severity {
                            Some(s) if s <= 3 => Color32::from_rgb(248, 113, 113),
                            Some(4) => Color32::from_rgb(251, 191, 36),
                            _ => color,
                        };
                        (m.text.clone(), c)
                    })
                    .collect();
                text_box(p, r, w, &shown, (*lines as usize).max(1));
            }
            Kind::Text { text } => {
                let lines: Vec<(String, Color32)> = text.lines().map(|l| (l.to_string(), color)).collect();
                text_box(p, r, w, &lines, 1);
            }
        }
    }

    /// The graph: its title, its lines over the last `seconds` up to `t` (the plots'
    /// timeline), the range of the values at the left, and each line's value now at the right.
    #[allow(clippy::too_many_arguments)]
    fn graph(&self, p: &Painter, r: Rect, w: &Widget, title: &str, series: &[GraphSeries], seconds: f32, t: f64) {
        let pad = (r.height() * 0.05).clamp(2.0, 8.0);
        let inner = r.shrink(pad);
        let label = FontId::monospace((r.height() * 0.08).clamp(6.0, 16.0));
        let mut top = inner.top();
        if !title.is_empty() {
            let g = p.layout_no_wrap(title.to_string(), label.clone(), w.text_color());
            let x = match w.align {
                Align::Left => inner.left(),
                Align::Center => inner.center().x - g.size().x / 2.0,
                Align::Right => inner.right() - g.size().x,
            };
            top += g.size().y;
            p.galley(pos2(x, inner.top()), g, TEXT);
        }
        let seconds = (seconds as f64).max(0.5);
        let t0 = t - seconds;
        let plot = Rect::from_min_max(pos2(inner.left(), top + pad * 0.5), inner.max);
        let lines: Vec<(Vec<[f64; 2]>, Color32, String)> = series
            .iter()
            .filter_map(|g| {
                let s = self.series.get(&g.expr)?.as_ref().ok()?;
                let pts: Vec<[f64; 2]> = crate::util::decimate(&s.time, &s.values, t0, t, plot.width() as usize)
                    .into_iter()
                    .filter(|q| q[0] >= t0 && q[0] <= t && q[1].is_finite())
                    .collect();
                let [r, gr, b] = g.color;
                let now = write_value(s, t, None, self.enums.get(&g.expr).map(|e| &**e));
                Some((pts, Color32::from_rgb(r, gr, b), now))
            })
            .collect();
        let (lo, hi) = lines
            .iter()
            .flat_map(|l| l.0.iter().map(|q| q[1]))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
        if lo > hi || !lo.is_finite() {
            p.text(plot.center(), Align2::CENTER_CENTER, "--", label, TEXT);
            return;
        }
        let (lo, hi) =
            if hi - lo < 1e-9 { (lo - 1.0, hi + 1.0) } else { (lo - (hi - lo) * 0.08, hi + (hi - lo) * 0.08) };
        let x = |tt: f64| plot.left() + ((tt - t0) / seconds) as f32 * plot.width();
        let y = |v: f64| plot.bottom() - ((v - lo) / (hi - lo)) as f32 * plot.height();
        let dim = Color32::from_white_alpha(170);
        p.line_segment([plot.left_bottom(), plot.right_bottom()], Stroke::new(1.0, Color32::from_white_alpha(70)));
        // Enough decimals to tell the two apart, and no more.
        let decimals = (2.0 - (hi - lo).log10().floor()).clamp(0.0, 4.0) as usize;
        let num = |v: f64| format!("{v:.decimals$}");
        p.text(plot.left_top(), Align2::LEFT_TOP, num(hi), label.clone(), dim);
        p.text(plot.left_bottom(), Align2::LEFT_BOTTOM, num(lo), label.clone(), dim);
        let mut vy = plot.top();
        for (pts, c, now) in &lines {
            let line: Vec<Pos2> = pts.iter().map(|q| pos2(x(q[0]), y(q[1]))).collect();
            if line.len() >= 2 {
                p.add(Shape::line(line, Stroke::new(1.6, *c)));
            }
            let g = p.layout_no_wrap(now.clone(), label.clone(), *c);
            let gh = g.size().y;
            p.galley(pos2(plot.right() - g.size().x, vy), g, *c);
            vy += gh;
        }
    }

    /// The track, north up, fitted to the box: dim ahead of the vehicle, bright behind, and
    /// the vehicle pointing where it heads.
    fn map(&self, p: &Painter, r: Rect, color: Color32, f: &Frame) {
        let tr = &self.track;
        let n = tr.t.len();
        if n < 2 {
            p.text(r.center(), Align2::CENTER_CENTER, "No track", FontId::monospace(10.0), TEXT);
            return;
        }
        // At most a few thousand points: a long track drawn this small loses nothing.
        let step = (n / 3000).max(1);
        let ok = |i: &usize| {
            let (la, lo) = (tr.lat[*i], tr.lon[*i]);
            la.is_finite() && lo.is_finite() && (la, lo) != (0.0, 0.0)
        };
        let idx: Vec<usize> = (0..n).step_by(step).chain(std::iter::once(n - 1)).filter(ok).collect();
        let Some(&first) = idx.first() else { return };
        let kx = tr.lat[first].to_radians().cos().max(0.01);
        let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for &i in &idx {
            let (x, y) = (tr.lon[i] * kx, tr.lat[i]);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
        let pad = (r.width().min(r.height()) * 0.1).max(4.0);
        let inner = r.shrink(pad);
        let span = (x1 - x0).max(y1 - y0).max(1e-7);
        let s = (inner.width().min(inner.height()) as f64) / span;
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let to = |la: f64, lo: f64| {
            pos2(inner.center().x + ((lo * kx - cx) * s) as f32, inner.center().y - ((la - cy) * s) as f32)
        };
        let now = tr.t.partition_point(|&t| t <= f.t);
        let split = idx.partition_point(|&i| i < now);
        let behind: Vec<Pos2> = idx[..split].iter().map(|&i| to(tr.lat[i], tr.lon[i])).collect();
        // Ahead starts where behind ends, so the two join.
        let ahead: Vec<Pos2> = idx[split.saturating_sub(1)..].iter().map(|&i| to(tr.lat[i], tr.lon[i])).collect();
        p.add(Shape::line(ahead, Stroke::new(1.2, color.gamma_multiply(0.35))));
        p.add(Shape::line(behind, Stroke::new(1.6, color)));
        p.circle_stroke(to(tr.lat[first], tr.lon[first]), 3.0, Stroke::new(1.2, color));
        if let Some((la, lo, _)) = tr.at(f.t) {
            let c = to(la, lo);
            let yaw = f.hud.att.map(|a| a.2).or(f.hud.track).unwrap_or(0.0) as f32;
            let (sn, cs) = yaw.to_radians().sin_cos();
            let rot = |x: f32, y: f32| c + vec2(x * cs - y * sn, x * sn + y * cs);
            let (nose, right, tail, left) = (rot(0.0, -8.0), rot(5.0, 6.0), rot(0.0, 3.0), rot(-5.0, 6.0));
            let edge = Stroke::new(1.0, Color32::BLACK);
            p.add(Shape::convex_polygon(vec![nose, right, tail], color, Stroke::NONE));
            p.add(Shape::convex_polygon(vec![nose, tail, left], color, Stroke::NONE));
            p.add(Shape::closed_line(vec![nose, right, tail, left], edge));
        }
    }
}

/// `s` at `t` (the plots' timeline), written as the plots write it (or with `decimals`),
/// with its unit; a discrete field's value by name.
fn write_value(
    s: &crate::state::CachedSeries,
    t: f64,
    decimals: Option<u8>,
    names: Option<&logcore::EnumTable>,
) -> String {
    let Some(x) = crate::util::value_at(&s.time, &s.values, t).filter(|x| x.is_finite()) else {
        return "--".into();
    };
    if let Some(name) = names.and_then(|e| e.label(x)) {
        return name;
    }
    let num = match decimals {
        Some(d) => format!("{x:.*}", d as usize),
        None => {
            let (a, b) = crate::plot::NumStyle::for_magnitude(s.min.abs().max(s.max.abs())).split(x);
            format!("{a}{b}")
        }
    };
    match &s.unit {
        Some(u) if !u.is_empty() => format!("{num} {u}"),
        _ => num,
    }
}

/// Lines of text in the box `r`, sized to fit it: room for at least `rows` lines, and no
/// line wider than the box. Their dark box, if they have one, fits the text.
fn text_box(p: &Painter, r: Rect, w: &Widget, lines: &[(String, Color32)], rows: usize) {
    if lines.is_empty() {
        return;
    }
    let pad = (r.height().min(r.width()) * 0.12).clamp(1.0, 8.0);
    let inner = r.shrink(pad);
    let rows = lines.len().max(rows).max(1) as f32;
    // Measured at one size, then laid out at the size that fits.
    let probe = 20.0;
    let (mut widest, mut tall) = (1.0f32, 1.0f32);
    for (s, _) in lines {
        let g = p.layout_no_wrap(s.clone(), FontId::monospace(probe), TEXT);
        widest = widest.max(g.size().x);
        tall = tall.max(g.size().y);
    }
    let size = (probe * (inner.height() / (rows * tall)).min(inner.width() / widest)).clamp(2.0, 400.0);
    let galleys: Vec<_> =
        lines.iter().map(|(s, c)| (p.layout_no_wrap(s.clone(), FontId::monospace(size), *c), *c)).collect();
    if w.background {
        let gw = galleys.iter().map(|(g, _)| g.size().x).fold(0.0, f32::max);
        let gh: f32 = galleys.iter().map(|(g, _)| g.size().y).sum();
        let x = match w.align {
            Align::Left => inner.left(),
            Align::Center => inner.center().x - gw / 2.0,
            Align::Right => inner.right() - gw,
        };
        let fit = Rect::from_min_size(pos2(x, inner.top()), vec2(gw, gh)).expand(pad);
        p.rect_filled(fit, 3.0, BOX);
    }
    let mut y = inner.top();
    for (g, c) in galleys {
        let x = match w.align {
            Align::Left => inner.left(),
            Align::Center => inner.center().x - g.size().x / 2.0,
            Align::Right => inner.right() - g.size().x,
        };
        let gh = g.size().y;
        p.galley(pos2(x, y), g, c);
        y += gh;
    }
}

/// Paint in a frame [`REF_H`] units tall laid over `target`, then scale what was painted to
/// `target`: lines and shapes scaled, text laid out again at the scaled size (scaling a
/// galley would stretch its glyphs and blur them).
pub fn scaled(p: &Painter, target: Rect, paint: impl FnOnce(&Painter, Rect)) {
    let k = target.height() / REF_H;
    if !(k.is_finite() && k > 0.0) {
        return;
    }
    let r = Rect::from_min_size(target.min, target.size() / k);
    let t = TSTransform::new(target.min.to_vec2() * (1.0 - k), k);
    let clip = target.intersect(p.clip_rect());
    let layer = p.layer_id();
    let start = p.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    let mut inner = p.clone();
    inner.set_clip_rect(r);
    paint(&inner, r);
    // Taken out, scaled (laying text out needs the fonts, so not while the shapes are held),
    // and put back in their places.
    let mut drawn = Vec::new();
    p.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for i in start.0..list.next_idx().0 {
            list.mutate_shape(egui::layers::ShapeIdx(i), |c| {
                drawn.push((i, c.clip_rect, std::mem::replace(&mut c.shape, Shape::Noop)));
            });
        }
    });
    let drawn: Vec<_> = drawn.into_iter().map(|(i, c, s)| (i, (t * c).intersect(clip), scale_shape(p, s, t))).collect();
    p.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for (i, c, s) in drawn {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| {
                cs.clip_rect = c;
                cs.shape = s;
            });
        }
    });
}

fn scale_shape(p: &Painter, s: Shape, t: TSTransform) -> Shape {
    let k = t.scaling;
    match s {
        Shape::Vec(v) => Shape::Vec(v.into_iter().map(|s| scale_shape(p, s, t)).collect()),
        Shape::Text(mut ts) => {
            let mut job = (*ts.galley.job).clone();
            for sec in &mut job.sections {
                sec.format.font_id.size *= k;
                sec.format.extra_letter_spacing *= k;
                sec.format.line_height = sec.format.line_height.map(|h| h * k);
                sec.leading_space *= k;
            }
            job.first_row_min_height *= k;
            if job.wrap.max_width.is_finite() {
                job.wrap.max_width *= k;
            }
            ts.galley = p.layout_job(job);
            ts.pos = t * ts.pos;
            ts.underline.width *= k;
            Shape::Text(ts)
        }
        mut s => {
            s.transform(t);
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drawn in the overlay's frame and painted at a fifth of its size: shapes land scaled,
    /// and text comes out at the scaled size.
    #[test]
    fn the_overlay_is_scaled_to_the_video() {
        let mut o = crate::raster::Offscreen::new(192, 108, 1.0);
        let rect = o.rect();
        o.frame(|p| {
            scaled(p, rect, |p, r| {
                assert_eq!(r.height(), REF_H);
                p.rect_filled(Rect::from_min_max(r.center(), r.max), 0.0, Color32::WHITE);
                p.text(r.min, Align2::LEFT_TOP, "MMMM", FontId::monospace(100.0), Color32::WHITE);
            })
        });
        let px = |x: usize, y: usize| o.canvas.rgba[(y * 192 + x) * 4 + 3];
        assert_eq!(px(150, 80), 255, "the box, scaled");
        assert_eq!(px(90, 50), 0, "nothing beside it");
        // The text: 100 units tall in the frame is 20 pixels here (the top half holds only it).
        let ink: Vec<(usize, usize)> =
            (0..108).flat_map(|y| (0..192).map(move |x| (x, y))).filter(|&(x, y)| px(x, y) > 0 && y < 54).collect();
        let right = ink.iter().map(|p| p.0).max().unwrap();
        let bottom = ink.iter().map(|p| p.1).max().unwrap();
        // (monospace: about 0.6 of the size a character)
        assert!((40..56).contains(&right), "the text's width scaled: to x {right}");
        assert!((10..24).contains(&bottom), "and its height: to y {bottom}");
    }

    /// Widgets added one of each kind don't cover one another (the HUD aside, which covers
    /// the video).
    #[test]
    fn new_widgets_are_placed_apart() {
        let rects: Vec<Rect> =
            (1..KINDS.len()).map(|k| new_widget(k).rect_in(Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0)))).collect();
        for (i, a) in rects.iter().enumerate() {
            assert!(a.min.x >= 0.0 && a.min.y >= 0.0 && a.max.x <= 1.0 && a.max.y <= 1.0, "{} inside", KINDS[i + 1].0);
            for (j, b) in rects.iter().enumerate().skip(i + 1) {
                assert!(!a.intersects(*b), "{} and {} overlap", KINDS[i + 1].0, KINDS[j + 1].0);
            }
        }
    }

    #[test]
    fn a_layout_reads_back_as_saved() {
        let mut s = Settings { on: true, widgets: (0..KINDS.len()).map(new_widget).collect() };
        s.widgets[4].rect = [0.1, 0.2, 0.3, 0.4];
        s.widgets[4].color = Some([1, 2, 3]);
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        for (i, w) in s.widgets.iter().enumerate() {
            assert_eq!(w.kind.index(), i);
        }
    }
}
