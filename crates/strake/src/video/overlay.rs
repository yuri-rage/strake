//! What is drawn over the video: the HUD, and widgets the user places over it. Widgets show
//! flight data (speed, altitude, mode and the like, from any log), the time, the battery,
//! the value or a scrolling graph of any expression, the active plot's values, the track,
//! the log's messages, and captions. The same drawing makes the pane's overlay and an
//! exported video's.
//!
//! The HUD is a layer of its own, always under the widgets and always the whole picture,
//! as on an aircraft's display: it is switched on or off, not placed. Widgets are laid out
//! on the video, not on the pane: each one's place is a fraction of the video's width and
//! height. Everything is drawn as if the video were [`REF_H`] units tall, then scaled to the
//! size it is shown or exported at, its text laid out again at that size so it stays sharp.
//! The pane, however large, and an export of any size look the same.

use super::script;
use crate::hud::{self, HudData};
use egui::emath::TSTransform;
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};
use logcore::Log;
use std::collections::HashMap;
use std::sync::Arc;

/// The height the overlay is laid out at, in its own units.
pub const REF_H: f32 = 540.0;

/// The graphics-safe margin, a fraction of the picture at each edge (EBU R 95: 5%), and the
/// action-safe one (3.5%). Editing shows the first and snaps to both.
pub const GRAPHICS_SAFE: f32 = 0.05;
pub const ACTION_SAFE: f32 = 0.035;

/// The overlay: whether it is shown, the HUD under everything, and the widgets, drawn in
/// order (the last on top).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    pub hud: bool,
    #[serde(deserialize_with = "readable_widgets")]
    pub widgets: Vec<Widget>,
    /// What editing snaps to; never drawn over the video otherwise.
    pub grid: Grid,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { on: false, hud: true, widgets: Vec::new(), grid: Grid::default() }
    }
}

/// The grid boxes snap to while editing: so many equal columns and rows over the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Grid {
    pub on: bool,
    pub columns: u8,
    pub rows: u8,
}

impl Default for Grid {
    /// 12 by 12, as WebTools' Video Overlay starts with.
    fn default() -> Self {
        Grid { on: false, columns: 12, rows: 12 }
    }
}

impl Grid {
    /// The most columns or rows: a cell stays larger than the smallest widget.
    pub const MAX: u8 = 48;

    /// Its lines across (axis 0) or down (axis 1), the picture's edges included.
    pub fn lines(self, axis: usize) -> impl Iterator<Item = f32> {
        let n = if axis == 0 { self.columns } else { self.rows }.clamp(1, Self::MAX);
        (0..=n).map(move |k| k as f32 / n as f32)
    }
}

/// A list of widgets, without those it can't read (a kind this version doesn't have): the
/// rest of a layout, or of the settings, still loads.
fn readable_widgets<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Widget>, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Maybe {
        Widget(Widget),
        Other(serde::de::IgnoredAny),
    }
    let all: Vec<Maybe> = serde::Deserialize::deserialize(d)?;
    Ok(all
        .into_iter()
        .filter_map(|m| match m {
            Maybe::Widget(mut w) => {
                w.rect = clamp_rect(w.rect);
                Some(w)
            }
            Maybe::Other(_) => None,
        })
        .collect())
}

/// The smallest a widget can be made, as a fraction of the video.
pub const MIN_SIZE: f32 = 0.02;

/// Kept inside the picture, and no smaller than [`MIN_SIZE`]; what isn't a number, at 0.
pub fn clamp_rect(r: [f32; 4]) -> [f32; 4] {
    let r = r.map(|v| if v.is_finite() { v } else { 0.0 });
    let (w, h) = (within(r[2], MIN_SIZE, 1.0), within(r[3], MIN_SIZE, 1.0));
    [within(r[0], 0.0, 1.0 - w), within(r[1], 0.0, 1.0 - h), w, h]
}

/// `v` between `lo` and `hi`; `lo` wins if they cross (`clamp` would panic).
pub fn within(v: f32, lo: f32, hi: f32) -> f32 {
    v.min(hi).max(lo)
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
    /// Left, top, width and height, as fractions of the video's width and height. Text is
    /// sized to fit: a bigger box, bigger text.
    pub rect: [f32; 4],
    pub shown: bool,
    /// The text and line color; None for the default (near white). A graph's lines have
    /// their own colors.
    pub color: Option<[u8; 3]>,
    /// A dark box behind it.
    pub background: bool,
    pub align: Align,
}

impl Default for Widget {
    fn default() -> Self {
        Widget {
            kind: Kind::Text { text: String::new() },
            rect: [0.4, 0.4, 0.2, 0.06],
            shown: true,
            color: None,
            background: true,
            align: Align::Left,
        }
    }
}

/// A flight-data readout: what the HUD shows, from whichever messages the log has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Item {
    GroundSpeed,
    Airspeed,
    Altitude,
    AltitudeMsl,
    Climb,
    Heading,
    Mode,
    Armed,
    Throttle,
    HomeDistance,
    Waypoint,
    LoadFactor,
    Roll,
    Pitch,
}

impl Item {
    pub const ALL: [Item; 14] = [
        Item::GroundSpeed,
        Item::Airspeed,
        Item::Altitude,
        Item::AltitudeMsl,
        Item::Climb,
        Item::Heading,
        Item::Mode,
        Item::Armed,
        Item::Throttle,
        Item::HomeDistance,
        Item::Waypoint,
        Item::LoadFactor,
        Item::Roll,
        Item::Pitch,
    ];

    /// Its name in menus.
    pub fn name(self) -> &'static str {
        match self {
            Item::GroundSpeed => "Ground speed",
            Item::Airspeed => "Airspeed",
            Item::Altitude => "Altitude above home",
            Item::AltitudeMsl => "Altitude above sea level",
            Item::Climb => "Climb rate",
            Item::Heading => "Heading",
            Item::Mode => "Flight mode",
            Item::Armed => "Armed or disarmed",
            Item::Throttle => "Throttle",
            Item::HomeDistance => "Distance to home",
            Item::Waypoint => "Waypoint",
            Item::LoadFactor => "Load factor",
            Item::Roll => "Roll",
            Item::Pitch => "Pitch",
        }
    }

    /// The short label an OSD gives it.
    pub fn label(self) -> &'static str {
        match self {
            Item::GroundSpeed => "GS",
            Item::Airspeed => "AS",
            Item::Altitude => "ALT",
            Item::AltitudeMsl => "MSL",
            Item::Climb => "VS",
            Item::Heading => "HDG",
            Item::Mode | Item::Armed => "",
            Item::Throttle => "THR",
            Item::HomeDistance => "HOME",
            Item::Waypoint => "WP",
            Item::LoadFactor => "G",
            Item::Roll => "ROLL",
            Item::Pitch => "PITCH",
        }
    }

    /// Its value in `d`, written with `units`.
    pub(crate) fn write(self, d: &HudData, units: crate::units::Units) -> String {
        let dash = || "--".to_string();
        match self {
            Item::GroundSpeed => d.ground_speed.map_or_else(dash, |v| units.fmt_speed(v, 1)),
            Item::Airspeed => d.airspeed.map_or_else(dash, |v| units.fmt_speed(v, 1)),
            Item::Altitude => d.rel_alt.map_or_else(dash, |v| units.fmt_alt(v, 1)),
            Item::AltitudeMsl => d.alt.map_or_else(dash, |v| units.fmt_alt(v, 0)),
            Item::Climb => d.climb.map_or_else(dash, |v| units.fmt_climb(v)),
            Item::Heading => d.att.map(|a| a.2).or(d.track).map_or_else(dash, crate::util::fmt_heading),
            Item::Mode => d.mode.clone().unwrap_or_else(dash),
            Item::Armed => match d.armed {
                Some(true) => "ARMED".into(),
                Some(false) => "DISARMED".into(),
                None => dash(),
            },
            Item::Throttle => d.throttle.map_or_else(dash, |t| format!("{t:.0}%")),
            Item::HomeDistance => d.home.map_or_else(dash, |(_, m)| units.fmt_dist(m)),
            Item::Waypoint => match d.wp {
                (Some(s), n, _) if n > 0 => format!("{s}/{n}"),
                (Some(s), _, _) => s.to_string(),
                _ => dash(),
            },
            Item::LoadFactor => d.nz.map_or_else(dash, |n| format!("{n:.1} g")),
            Item::Roll => d.att.map_or_else(dash, |a| format!("{:+.0}°", a.0)),
            Item::Pitch => d.att.map_or_else(dash, |a| format!("{:+.0}°", a.1)),
        }
    }
}

/// What a widget shows.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
pub enum Kind {
    /// A flight-data readout, with its label (the OSD's short one at first).
    Flight {
        item: Item,
        label: String,
    },
    Time,
    Battery,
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
    /// The active plot's series of this log, at the time shown, in their colors.
    PlotValues,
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
    /// Widgets placed, moved and sized as one: their places are fractions of its box, and
    /// it has a grid of its own.
    Group {
        name: String,
        #[serde(default)]
        grid: Grid,
        #[serde(deserialize_with = "readable_widgets")]
        widgets: Vec<Widget>,
    },
    /// Drawn by a script ([`script`]), once the user has allowed it to run.
    Script {
        name: String,
        code: String,
        /// Its options changed from what the script gives them.
        #[serde(default)]
        options: script::Options,
    },
    /// The pilot's RC sticks (`crate::sticks`), in a transmitter mode.
    Sticks {
        #[serde(default)]
        mode: crate::sticks::StickMode,
    },
}

/// A line of a graph.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GraphSeries {
    pub expr: String,
    pub color: [u8; 3],
}

/// The kinds of widget, for the Add menu and the command palette: (name, what it shows).
pub const KINDS: [(&str, &str); 12] = [
    ("Flight data", "Speed, altitude, climb, heading, mode and more, from any log"),
    ("Time", "The time, as the Time setting writes it"),
    ("Battery", "Voltage, current, used and remaining"),
    ("Value", "Any field or expression, labeled (or drop a field from Fields on the video)"),
    ("Graph", "Fields or expressions over the last seconds, scrolling"),
    ("Plot values", "The active plot's series at the time shown, in their colors"),
    ("Map", "The track, north up, with the vehicle on it"),
    ("Messages", "The log's text messages as they come"),
    ("Text", "A caption of your own, with values in it: Alt {BARO.Alt:1} m"),
    ("Group", "Widgets placed, moved and sized as one"),
    ("Script", "Drawn by a script of your own: a dial, an attitude indicator, a bar, or anything else"),
    ("RC sticks", "The pilot's sticks, from the log's RC inputs"),
];

/// A group's index in [`KINDS`].
pub const GROUP: usize = 9;
/// A script's.
#[cfg(test)]
pub const SCRIPT: usize = 10;

/// Colors for a graph's lines, in the order they are added.
pub const GRAPH_COLORS: [[u8; 3]; 4] = [[96, 165, 250], [251, 146, 60], [74, 222, 128], [244, 114, 182]];

/// A new widget of kind `k` (an index into [`KINDS`]), at a place of its own inside the
/// graphics-safe area and clear of the HUD's readouts.
pub fn new_widget(k: usize) -> Widget {
    let (kind, rect) = match k {
        0 => (Kind::Flight { item: Item::GroundSpeed, label: "GS".into() }, [0.05, 0.12, 0.2, 0.05]),
        1 => (Kind::Time, [0.05, 0.18, 0.24, 0.05]),
        2 => (Kind::Battery, [0.05, 0.24, 0.36, 0.05]),
        3 => {
            (Kind::Value { label: "Speed".into(), expr: "GPS.Spd".into(), decimals: Some(1) }, [0.7, 0.12, 0.25, 0.05])
        }
        4 => (
            Kind::Graph {
                title: "Altitude".into(),
                series: vec![GraphSeries { expr: "BARO.Alt".into(), color: GRAPH_COLORS[0] }],
                seconds: 30.0,
            },
            [0.63, 0.6, 0.32, 0.22],
        ),
        5 => (Kind::PlotValues, [0.05, 0.3, 0.28, 0.18]),
        6 => (Kind::Map, [0.75, 0.18, 0.2, 0.24]),
        7 => (Kind::Messages { lines: 4, seconds: 10.0 }, [0.05, 0.6, 0.42, 0.14]),
        8 => (Kind::Text { text: "Caption".into() }, [0.3, 0.85, 0.3, 0.06]),
        9 => {
            (Kind::Group { name: String::new(), grid: Grid::default(), widgets: Vec::new() }, [0.05, 0.77, 0.22, 0.16])
        }
        11 => (Kind::Sticks { mode: Default::default() }, [0.28, 0.745, 0.2, 0.1]),
        _ => {
            let (name, _, code) = script::EXAMPLES[0];
            let kind = Kind::Script { name: name.into(), code: code.into(), options: Default::default() };
            (kind, [0.49, 0.6, 0.12, 0.213])
        }
    };
    let align = if matches!(kind, Kind::Text { .. }) { Align::Center } else { Align::Left };
    // A group's widgets have boxes of their own, and a script draws its own.
    let background = !matches!(kind, Kind::Group { .. } | Kind::Script { .. });
    Widget { kind, rect, align, background, ..Widget::default() }
}

/// The widgets `path` leads to: into the group it numbers first, then the one in that, and
/// so on. None if it doesn't lead to a group that is shown.
pub fn list<'a>(widgets: &'a [Widget], path: &[usize]) -> Option<&'a [Widget]> {
    let Some((&i, rest)) = path.split_first() else { return Some(widgets) };
    match widgets.get(i) {
        Some(Widget { kind: Kind::Group { widgets, .. }, shown: true, .. }) => list(widgets, rest),
        _ => None,
    }
}

/// As [`list`], to change.
pub fn list_mut<'a>(widgets: &'a mut Vec<Widget>, path: &[usize]) -> Option<&'a mut Vec<Widget>> {
    let Some((&i, rest)) = path.split_first() else { return Some(widgets) };
    match widgets.get_mut(i) {
        Some(Widget { kind: Kind::Group { widgets, .. }, shown: true, .. }) => list_mut(widgets, rest),
        _ => None,
    }
}

/// Where the group `path` leads to is drawn, in `area` (`area` itself for no path).
pub fn area(widgets: &[Widget], path: &[usize], video: Rect) -> Rect {
    let (mut ws, mut r) = (widgets, video);
    for &i in path {
        let Some(w) = ws.get(i) else { break };
        r = w.rect_in(r);
        ws = list(std::slice::from_ref(w), &[0]).unwrap_or_default();
    }
    r
}

/// The front shown widget at `at` that `is` wants, drawn in `area`, in groups too: the path
/// to it.
pub fn find_at(widgets: &[Widget], area: Rect, at: Pos2, is: &dyn Fn(&Kind) -> bool) -> Option<Vec<usize>> {
    widgets.iter().enumerate().rev().filter(|(_, w)| w.shown && w.rect_in(area).contains(at)).find_map(|(i, w)| {
        if is(&w.kind) {
            return Some(vec![i]);
        }
        let Kind::Group { widgets, .. } = &w.kind else { return None };
        let mut path = find_at(widgets, w.rect_in(area), at, is)?;
        path.insert(0, i);
        Some(path)
    })
}

/// The box around `rects`.
pub fn union(rects: impl IntoIterator<Item = [f32; 4]>) -> [f32; 4] {
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for r in rects {
        for k in 0..2 {
            lo[k] = lo[k].min(r[k]);
            hi[k] = hi[k].max(r[k] + r[k + 2]);
        }
    }
    [lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]]
}

/// `r`, a place on the picture, as a place in the box `outer` of the picture: the same spot,
/// made to fit inside.
pub fn into_box(r: [f32; 4], outer: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = outer;
    clamp_rect([(r[0] - x) / w, (r[1] - y) / h, r[2] / w, r[3] / h])
}

/// The other way: `r`, a place in the box `outer`, as a place on the picture.
pub fn out_of_box(r: [f32; 4], outer: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = outer;
    clamp_rect([x + r[0] * w, y + r[1] * h, r[2] * w, r[3] * h])
}

/// A Value widget for a field dropped on the video, centered on `at` (fractions).
pub fn dropped_value(expr: &str, at: Pos2) -> Widget {
    let (w, h) = (0.26, 0.05);
    let x = (at.x - w / 2.0).clamp(0.0, 1.0 - w);
    let y = (at.y - h / 2.0).clamp(0.0, 1.0 - h);
    Widget {
        kind: Kind::Value {
            label: expr.rsplit('.').next().unwrap_or(expr).to_string(),
            expr: expr.into(),
            decimals: None,
        },
        rect: [x, y, w, h],
        ..Widget::default()
    }
}

/// Built-in layouts to start from: (name, what it is, HUD on, widgets).
pub fn presets() -> Vec<(&'static str, &'static str, bool, Vec<Widget>)> {
    let flight = |item: Item, rect: [f32; 4], align: Align| Widget {
        kind: Kind::Flight { item, label: item.label().into() },
        rect,
        align,
        ..Widget::default()
    };
    let at = |k: usize, rect: [f32; 4]| Widget { rect, ..new_widget(k) };
    let (l, r) = (GRAPHICS_SAFE, 1.0 - GRAPHICS_SAFE);
    vec![
        ("HUD", "The HUD alone", true, Vec::new()),
        (
            "OSD",
            "An FPV OSD: battery and time at the top, speed and altitude at the bottom corners, mode and messages \
             at the bottom center, inside the graphics-safe area",
            false,
            vec![
                Widget { rect: [l, l, 0.4, 0.05], ..new_widget(2) },
                Widget { rect: [r - 0.24, l, 0.24, 0.05], align: Align::Right, ..new_widget(1) },
                flight(Item::GroundSpeed, [l, r - 0.06, 0.22, 0.06], Align::Left),
                flight(Item::Altitude, [r - 0.22, r - 0.06, 0.22, 0.06], Align::Right),
                flight(Item::Mode, [0.35, r - 0.06, 0.3, 0.06], Align::Center),
                flight(Item::Climb, [r - 0.22, r - 0.12, 0.22, 0.05], Align::Right),
                flight(Item::HomeDistance, [l, r - 0.12, 0.22, 0.05], Align::Left),
                Widget { rect: [0.25, r - 0.26, 0.5, 0.12], align: Align::Center, ..new_widget(7) },
            ],
        ),
        (
            "HUD and telemetry",
            "The HUD, with the track, an altitude graph and the battery placed clear of its readouts",
            true,
            vec![at(6, [0.75, 0.12, 0.2, 0.26]), at(4, [0.63, 0.6, 0.32, 0.22]), at(2, [l, 0.12, 0.36, 0.05])],
        ),
        (
            "Data",
            "No HUD: the track, an altitude graph, flight data and messages, for reviewing a flight",
            false,
            vec![
                at(6, [r - 0.3, l, 0.3, 0.4]),
                at(4, [r - 0.4, 0.55, 0.4, 0.3]),
                flight(Item::GroundSpeed, [l, l, 0.22, 0.05], Align::Left),
                flight(Item::Altitude, [l, l + 0.06, 0.22, 0.05], Align::Left),
                flight(Item::Climb, [l, l + 0.12, 0.22, 0.05], Align::Left),
                flight(Item::Mode, [l, l + 0.18, 0.22, 0.05], Align::Left),
                Widget { rect: [l, 0.62, 0.45, 0.23], ..new_widget(7) },
            ],
        ),
    ]
}

/// Point Value and Graph widgets whose fields this log doesn't have at the ones it has for
/// the same thing (a .tlog has VFR_HUD.groundspeed where a .bin has GPS.Spd), so a new
/// widget or a preset shows something whatever the log.
pub fn fit_to_log(widgets: &mut [Widget], log: &Log) {
    const SAME: [&[&str]; 2] = [&["GPS.Spd", "VFR_HUD.groundspeed"], &["BARO.Alt", "VFR_HUD.alt", "GPS.Alt"]];
    let fit = |e: &mut String| {
        if log.field_column(e).is_some() {
            return;
        }
        if let Some(group) = SAME.iter().find(|g| g.contains(&e.as_str())) {
            if let Some(f) = group.iter().find(|f| log.field_column(f).is_some()) {
                *e = f.to_string();
            }
        }
    };
    for w in widgets {
        match &mut w.kind {
            Kind::Value { expr, .. } => fit(expr),
            Kind::Graph { series, .. } => series.iter_mut().for_each(|s| fit(&mut s.expr)),
            Kind::Group { widgets, .. } => fit_to_log(widgets, log),
            // (only Strake's own examples come here: layouts read from files don't)
            Kind::Script { code, options, .. } => {
                for (name, v) in &script::program(code, options).options {
                    if let script::Value::Text(was) = v {
                        let mut e = was.clone();
                        fit(&mut e);
                        if e != *was {
                            options.insert(name.clone(), script::Value::Text(e));
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Kind {
    /// Its index in [`KINDS`].
    pub fn index(&self) -> usize {
        match self {
            Kind::Flight { .. } => 0,
            Kind::Time => 1,
            Kind::Battery => 2,
            Kind::Value { .. } => 3,
            Kind::Graph { .. } => 4,
            Kind::PlotValues => 5,
            Kind::Map => 6,
            Kind::Messages { .. } => 7,
            Kind::Text { .. } => 8,
            Kind::Group { .. } => 9,
            Kind::Script { .. } => 10,
            Kind::Sticks { .. } => 11,
        }
    }

    pub fn name(&self) -> &'static str {
        KINDS[self.index()].0
    }

    /// Whether it, or a widget shown in it, is `kind`.
    fn has(&self, kind: &Kind) -> bool {
        match self {
            Kind::Group { widgets, .. } => widgets.iter().any(|w| w.shown && w.kind.has(kind)),
            k => k == kind,
        }
    }

    /// Whether it, or a widget shown in it, draws the sticks (whatever their mode).
    fn has_sticks(&self) -> bool {
        match self {
            Kind::Group { widgets, .. } => widgets.iter().any(|w| w.shown && w.kind.has_sticks()),
            k => matches!(k, Kind::Sticks { .. }),
        }
    }

    /// The scripts it runs, or a widget in it does; with `hidden`, those of hidden widgets in
    /// it too.
    pub fn scripts(&self, hidden: bool) -> Vec<&str> {
        match self {
            Kind::Script { code, .. } => vec![code],
            Kind::Group { widgets, .. } => {
                widgets.iter().filter(|w| hidden || w.shown).flat_map(|w| w.kind.scripts(hidden)).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The expressions it reads. A script is run to find its own, so only one that is
    /// `allowed`.
    pub fn exprs(&self, allowed: &dyn Fn(&str) -> bool) -> Vec<String> {
        match self {
            Kind::Value { expr, .. } => vec![expr.clone()],
            Kind::Graph { series, .. } => series.iter().map(|s| s.expr.clone()).collect(),
            Kind::Script { code, options, .. } if allowed(code) => script::program(code, options).fields.clone(),
            Kind::Text { text } => template(text)
                .into_iter()
                .filter_map(|p| match p {
                    Part::Value { expr, .. } => Some(expr.to_string()),
                    Part::Text(_) => None,
                })
                .collect(),
            Kind::Group { widgets, .. } => {
                widgets.iter().filter(|w| w.shown).flat_map(|w| w.kind.exprs(allowed)).collect()
            }
            _ => Vec::new(),
        }
    }
}

impl Widget {
    /// Its name in lists: what tells it from others.
    pub fn title(&self) -> String {
        let what = match &self.kind {
            Kind::Flight { item, .. } => item.name().to_string(),
            Kind::Value { label, expr, .. } if label.is_empty() => expr.clone(),
            Kind::Value { label, .. } => label.clone(),
            Kind::Graph { title, series, .. } if title.is_empty() => {
                series.iter().map(|s| s.expr.as_str()).collect::<Vec<_>>().join(", ")
            }
            Kind::Graph { title, .. } => format!("Graph: {title}"),
            Kind::Text { text } => format!("“{}”", text.lines().next().unwrap_or("")),
            Kind::Group { name, widgets, .. } if name.is_empty() => format!("Group of {}", widgets.len()),
            Kind::Group { name, .. } | Kind::Script { name, .. } => name.clone(),
            _ => String::new(),
        };
        if what.is_empty() {
            return self.kind.name().to_string();
        }
        let short: String = what.chars().take(28).collect();
        if short.len() < what.len() {
            format!("{short}…")
        } else {
            short
        }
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
    pub names: Option<Arc<logcore::EnumTable>>,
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
    /// The HUD is drawn, under the widgets.
    pub show_hud: bool,
    /// The widgets shown.
    pub widgets: Vec<Widget>,
    /// The widgets' expressions read so far, or why they can't be. Their times are on the
    /// plots' timeline: the log's plus `offset`.
    series: HashMap<String, Result<Arc<crate::state::CachedSeries>, String>>,
    offset: f64,
    /// Names for the values of the expressions that are a discrete field (a mode, a status).
    enums: HashMap<String, Arc<logcore::EnumTable>>,
    plot_values: Vec<Value>,
    /// The scripts, of those in the widgets, that the user allowed to run.
    scripts: std::collections::HashSet<String>,
    /// Expressions still being read: an export waits for them.
    pub pending: usize,
}

/// The overlay at one time.
pub struct Frame {
    /// The log time.
    pub t: f64,
    pub hud: HudData,
    pub time: String,
    pub sticks: Option<crate::sticks::Sticks>,
}

impl Source {
    /// The current log's, as the pane shows it now: nothing when the overlay is off.
    /// Expressions not read yet are left out (asked for, so they come) and counted in
    /// `pending`.
    pub fn of(st: &mut crate::state::AppState, ctx: &egui::Context) -> Option<Source> {
        let id = st.current_log()?.id;
        let plot = st.shared.active_plot;
        Self::for_log(st, ctx, id, plot)
    }

    /// As [`of`](Self::of), for log `lid` and Plot values from `plot` (an export keeps to
    /// the log and plot it was started with, whichever is shown meanwhile); None once the
    /// log is closed.
    pub fn for_log(
        st: &mut crate::state::AppState,
        ctx: &egui::Context,
        lid: crate::state::LogId,
        plot: Option<u64>,
    ) -> Option<Source> {
        let l = st.log(lid)?;
        let (lid, log, track, offset) = (l.id, l.log.clone(), l.track.clone(), l.offset());
        let clock = crate::clock::Clock::new(st.settings.clock, log.utc_offset, log.t_min, 0.0);
        let o = &st.settings.video_overlay;
        let widgets: Vec<Widget> =
            if o.on { o.widgets.iter().filter(|w| w.shown).cloned().collect() } else { Vec::new() };
        let show_hud = o.on && o.hud;
        let scripts: std::collections::HashSet<String> = widgets
            .iter()
            .flat_map(|w| w.kind.scripts(false))
            .filter(|c| st.settings.overlay_scripts.has(c))
            .map(str::to_string)
            .collect();
        let mut exprs: Vec<String> = widgets.iter().flat_map(|w| w.kind.exprs(&|c| scripts.contains(c))).collect();
        exprs.retain(|e| !e.trim().is_empty());
        exprs.sort();
        exprs.dedup();
        let enums = exprs.iter().filter_map(|e| st.log_enums.for_expr(&log, e).map(|t| (e.clone(), t))).collect();
        let plot_sources: Vec<(_, Option<Arc<logcore::EnumTable>>)> =
            if widgets.iter().any(|w| w.kind.has(&Kind::PlotValues)) {
                plot.and_then(|id| st.plot_sources.get(&id))
                    .map(|v| {
                        v.iter()
                            .filter(|s| s.log == lid)
                            .map(|s| (s.clone(), st.log_enums.for_expr(&log, &s.expr)))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
        let l = st.log_mut(lid)?;
        let mut series = HashMap::new();
        let mut pending = 0;
        for e in exprs {
            if l.ready(&e, ctx) {
                let r = l.series(&e);
                series.insert(e, r);
            } else {
                pending += 1;
            }
        }
        let mut plot_values = Vec::new();
        for (s, names) in plot_sources {
            if l.ready(&s.expr, ctx) {
                if let Ok(series) = l.series(&s.expr) {
                    plot_values.push(Value { name: s.name, color: s.color, series, names });
                }
            } else {
                pending += 1;
            }
        }
        Some(Source {
            log,
            track,
            clock,
            units: st.settings.units,
            hud: st.settings.hud,
            show_hud,
            widgets,
            series,
            offset,
            enums,
            plot_values,
            scripts,
            pending,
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
            show_hud: true,
            widgets,
            series: HashMap::new(),
            offset: 0.0,
            enums: HashMap::new(),
            plot_values: Vec::new(),
            scripts: Default::default(),
            pending: 0,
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
        let sticks =
            self.widgets.iter().any(|w| w.kind.has_sticks()).then(|| crate::sticks::at(&self.log, t)).flatten();
        Frame { t, hud: hud::at(&self.log, t, pos), time: self.clock.fmt(t), sticks }
    }

    /// Draw the overlay for `f` over the video shown in `video`.
    pub fn draw(&self, p: &Painter, video: Rect, f: &Frame) {
        scaled(p, video, |p, r| {
            if self.show_hud {
                hud::draw(p, r, &f.hud, hud::Background::Clear, None, self.hud, self.units);
            }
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
        if w.background
            && matches!(
                w.kind,
                Kind::Graph { .. } | Kind::Map | Kind::Group { .. } | Kind::Script { .. } | Kind::Sticks { .. }
            )
        {
            p.rect_filled(r, 3.0, BOX);
        }
        // The series' times are on the plots' timeline.
        let pt = f.t + self.offset;
        match &w.kind {
            Kind::Flight { item, label } => {
                let v = item.write(&f.hud, self.units);
                let s = if label.is_empty() { v } else { format!("{label} {v}") };
                text_box(p, r, w, &[(s, color)], 1);
            }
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
                    .map(|v| (format!("{} {}", v.name, write_value(&v.series, pt, None, v.names.as_deref())), v.color))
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
                let lines: Vec<(String, Color32)> = text.lines().map(|l| (self.fill(l, pt), color)).collect();
                text_box(p, r, w, &lines, 1);
            }
            Kind::Group { widgets, .. } => {
                for w in widgets.iter().filter(|w| w.shown) {
                    self.widget(p, w.rect_in(r), w, f);
                }
            }
            Kind::Script { code, options, .. } => {
                if !self.scripts.contains(code) {
                    script::message(p, r, "This script came with the layout. Review it to let it run.");
                    return;
                }
                let field = |e: &str| {
                    let series = self.series.get(e)?.as_ref().ok()?.clone();
                    Some(script::Field { series, names: self.enums.get(e).cloned() })
                };
                let frame = script::Frame {
                    t: f.t,
                    offset: self.offset,
                    time: &f.time,
                    utc: self.log.utc_offset.map(|o| o + f.t),
                    hud: &f.hud,
                    field: &field,
                };
                script::draw(p, r, code, options, &frame);
            }
            Kind::Sticks { mode } => match &f.sticks {
                Some(s) => crate::sticks::draw(p, r.shrink(r.height().min(r.width()) * 0.06), s, *mode, color),
                None => script::message(p, r, "No RC inputs in this log"),
            },
        }
    }

    /// A text's line with its values written in, at `t` (the plots' timeline).
    fn fill(&self, line: &str, t: f64) -> String {
        template(line)
            .into_iter()
            .map(|p| match p {
                Part::Text(s) => s,
                Part::Value { expr, decimals } => match self.series.get(expr) {
                    Some(Ok(s)) => write_bare(s, t, decimals, self.enums.get(expr).map(|e| &**e)),
                    _ => "--".into(),
                },
            })
            .collect()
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
        let plot = Rect::from_min_max(pos2(inner.left(), (top + pad * 0.5).min(inner.bottom())), inner.max);
        if plot.height() < 2.0 || plot.width() < 2.0 {
            return;
        }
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
        // At most a few thousand points (picked once): a long track drawn this small loses
        // nothing.
        let idx = tr.outline();
        let Some(&first) = idx.first() else { return };
        let kx = tr.lat[first].to_radians().cos().max(0.01);
        let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for &i in idx {
            let (x, y) = (tr.lon[i] * kx, tr.lat[i]);
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
        let inner = map_area(r);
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

/// Where a map's track goes in its box: a margin inside, never so wide that a box made very
/// small has no inside left (the track would be drawn mirrored).
fn map_area(r: Rect) -> Rect {
    let side = r.width().min(r.height());
    r.shrink((side * 0.1).max(4.0).min(side * 0.25))
}

/// A piece of a text: as written, or a value written in where `{expr}` or `{expr:decimals}`
/// stands (`{{` and `}}` for braces themselves).
#[derive(Debug, PartialEq)]
pub enum Part<'a> {
    Text(String),
    Value { expr: &'a str, decimals: Option<u8> },
}

/// `text` in pieces: what is written, and the values to write in.
pub fn template(text: &str) -> Vec<Part<'_>> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        lit.push_str(&rest[..i]);
        let c = rest.as_bytes()[i];
        let after = &rest[i + 1..];
        if after.as_bytes().first() == Some(&c) {
            lit.push(c as char);
            rest = &after[1..];
            continue;
        }
        if c == b'}' {
            lit.push('}');
            rest = after;
            continue;
        }
        let Some(end) = after.find('}') else {
            lit.push('{');
            rest = after;
            continue;
        };
        let inner = &after[..end];
        // The decimals after the last colon, if a number (an expression has no colon of its
        // own, but keep it whole if what follows isn't one).
        let (expr, decimals) = match inner.rsplit_once(':') {
            Some((e, d)) if d.trim().parse::<u8>().is_ok() => (e, d.trim().parse::<u8>().ok().map(|d| d.min(9))),
            _ => (inner, None),
        };
        if !lit.is_empty() {
            out.push(Part::Text(std::mem::take(&mut lit)));
        }
        out.push(Part::Value { expr: expr.trim(), decimals });
        rest = &after[end + 1..];
    }
    lit.push_str(rest);
    if !lit.is_empty() {
        out.push(Part::Text(lit));
    }
    out
}

/// `s` at `t`, as [`write_value`] writes it but without its unit: a text says its own.
fn write_bare(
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
    match decimals {
        Some(d) => format!("{x:.*}", d as usize),
        None => {
            let (a, b) = crate::plot::NumStyle::for_magnitude(s.min.abs().max(s.max.abs())).split(x);
            format!("{a}{b}")
        }
    }
}

/// `s` at `t` (the plots' timeline), written as the plots write it (or with `decimals`),
/// with its unit; a discrete field's value by name.
pub(super) fn write_value(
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
    // Measured at one size, then laid out at the size that fits. The font is monospaced:
    // a line of plain characters measures as one of them (laid out once, and kept by egui)
    // times their count; only others are laid out to measure.
    let probe = 20.0;
    let one = p.layout_no_wrap("0".into(), FontId::monospace(probe), TEXT).size();
    let (mut widest, mut tall) = (1.0f32, one.y.max(1.0));
    for (s, _) in lines {
        let w = if s.is_ascii() {
            s.len() as f32 * one.x
        } else {
            let g = p.layout_no_wrap(s.clone(), FontId::monospace(probe), TEXT);
            tall = tall.max(g.size().y);
            g.size().x
        };
        widest = widest.max(w);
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

    fn unit() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0))
    }

    /// No two of `ws` overlap, and each is inside the graphics-safe area.
    fn apart(what: &str, ws: &[Widget]) {
        let safe = unit().shrink(GRAPHICS_SAFE - 1e-6);
        for (i, a) in ws.iter().enumerate() {
            let ra = a.rect_in(unit());
            assert!(safe.contains_rect(ra), "{what}: {} inside the safe area: {ra:?}", a.title());
            for b in &ws[i + 1..] {
                assert!(!ra.intersects(b.rect_in(unit())), "{what}: {} and {} overlap", a.title(), b.title());
            }
        }
    }

    /// A widget of each kind, added one after another, and each preset's widgets: inside the
    /// graphics-safe area, and none over another.
    #[test]
    fn widgets_are_placed_apart_and_inside_the_safe_area() {
        apart("new widgets", &(0..KINDS.len()).map(new_widget).collect::<Vec<_>>());
        for (name, _, _, ws) in presets() {
            apart(name, &ws);
        }
    }

    /// A layout with a widget of a kind this version doesn't know still loads, without it.
    #[test]
    fn values_are_written_into_a_text() {
        let v = |expr, decimals| Part::Value { expr, decimals };
        assert_eq!(
            template("Alt {BARO.Alt:1} m, {GPS.Spd*3.6} km/h"),
            [
                Part::Text("Alt ".into()),
                v("BARO.Alt", Some(1)),
                Part::Text(" m, ".into()),
                v("GPS.Spd*3.6", None),
                Part::Text(" km/h".into())
            ]
        );
        assert_eq!(template("{{braces}} and {open"), [Part::Text("{braces} and {open".into())]);
        assert_eq!(template("{ MODE.Mode }"), [v("MODE.Mode", None)]);
        assert_eq!(template("{a ? b : c}"), [v("a ? b : c", None)], "a colon in the expression");
    }

    #[test]
    fn unknown_widgets_are_left_out() {
        let json = r#"{"on":true,"hud":false,"widgets":[{"kind":{"type":"Hologram"}},{"kind":{"type":"Time"},"rect":[0.1,0.1,0.2,0.05]}]}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(s.on && !s.hud);
        assert_eq!(s.widgets.len(), 1);
        assert_eq!(s.widgets[0].kind, Kind::Time);
    }

    #[test]
    fn a_small_map_keeps_an_inside() {
        // The smallest box on a portrait video.
        let small = Rect::from_min_size(Pos2::ZERO, vec2(REF_H * 9.0 / 16.0, REF_H) * MIN_SIZE);
        for r in [small, Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))] {
            let a = map_area(r);
            assert!(a.width() > 0.0 && a.height() > 0.0 && r.contains_rect(a), "{r:?}: {a:?}");
        }
    }

    #[test]
    fn flight_data_is_written_with_the_units() {
        let d = HudData {
            ground_speed: Some(12.34),
            rel_alt: Some(100.0),
            mode: Some("LOITER".into()),
            ..Default::default()
        };
        let u = crate::units::Units::default();
        assert_eq!(Item::GroundSpeed.write(&d, u), u.fmt_speed(12.34, 1));
        assert_eq!(Item::Altitude.write(&d, u), u.fmt_alt(100.0, 1));
        assert_eq!(Item::Mode.write(&d, u), "LOITER");
        assert_eq!(Item::Airspeed.write(&d, u), "--");
    }

    #[test]
    fn a_layout_reads_back_as_saved() {
        let mut s = Settings {
            on: true,
            hud: false,
            widgets: (0..KINDS.len()).map(new_widget).collect(),
            grid: Grid { on: true, columns: 16, rows: 9 },
        };
        s.widgets[4].rect = [0.1, 0.2, 0.3, 0.4];
        s.widgets[4].color = Some([1, 2, 3]);
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        for (i, w) in s.widgets.iter().enumerate() {
            assert_eq!(w.kind.index(), i);
        }
    }

    /// A group with a widget in it, in another group.
    fn nested() -> Vec<Widget> {
        let group = |rect, widgets| Widget {
            kind: Kind::Group { name: String::new(), grid: Grid::default(), widgets },
            rect,
            ..new_widget(GROUP)
        };
        let value = Widget { rect: [0.5, 0.5, 0.5, 0.5], ..new_widget(3) };
        vec![new_widget(1), group([0.2, 0.2, 0.4, 0.4], vec![group([0.5, 0.0, 0.5, 0.5], vec![value])])]
    }

    /// What is in a group is read, found by where it is drawn, and led to by its path; a
    /// hidden group's isn't.
    #[test]
    fn widgets_in_groups_are_reached() {
        let mut ws = nested();
        assert_eq!(ws[1].kind.exprs(&|_| false), ["GPS.Spd"]);
        assert!(ws[1].kind.has(&new_widget(3).kind) && !ws[1].kind.has(&Kind::Time));
        let r = area(&ws, &[1, 0, 0], unit());
        assert!((r.min - pos2(0.5, 0.3)).length() < 1e-6 && (r.max - pos2(0.6, 0.4)).length() < 1e-6, "{r:?}");
        let value = |k: &Kind| matches!(k, Kind::Value { .. });
        assert_eq!(find_at(&ws, unit(), pos2(0.55, 0.35), &value), Some(vec![1, 0, 0]));
        assert_eq!(find_at(&ws, unit(), pos2(0.45, 0.25), &value), None);
        assert_eq!(list(&ws, &[1, 0]).unwrap().len(), 1);
        assert!(list(&ws, &[0]).is_none(), "not a group");
        assert!(list(&ws, &[1, 0, 0]).is_none() && list(&ws, &[7]).is_none());
        ws[1].shown = false;
        assert!(list_mut(&mut ws, &[1, 0]).is_none(), "hidden");
        let json = serde_json::to_string(&nested()).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Widget>>(&json).unwrap(), nested());
    }

    /// Grouped, widgets are drawn as they were, to a pixel's rounding.
    #[test]
    fn a_group_draws_as_its_widgets_did() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.bin");
        let log = Arc::new(crate::test_logs::load(&path));
        let draw = |ws: &[Widget]| {
            let mut src = Source::of_log(log.clone(), ws.to_vec());
            src.show_hud = false;
            let mut o = crate::raster::Offscreen::new(960, 540, 1.0);
            let rect = o.rect();
            let f = src.at((log.t_min + log.t_max) / 2.0);
            o.frame(|p| src.draw(p, rect, &f));
            o.canvas.rgba.clone()
        };
        let mut ws: Vec<Widget> = [1, 2, 6].map(new_widget).to_vec();
        let before = draw(&ws);
        assert!(before.iter().any(|&b| b > 0));
        let sel = super::super::overlay_ui::apply_all(&mut ws, &[0, 1, 2], super::super::overlay_ui::Op::Group);
        assert_eq!((sel, ws.len()), (vec![0], 1));
        let after = draw(&ws);
        let off = before.iter().zip(&after).filter(|(a, b)| a.abs_diff(**b) > 24).count();
        assert!(off * 1000 < before.len(), "{off} of {} differ", before.len());
    }
}
