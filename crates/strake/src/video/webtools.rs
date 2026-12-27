//! Layouts of ArduPilot's Video Overlay WebTool: read as Strake's own, and written for it.
//!
//! A WebTools widget is a web page's script. None is run, or kept: the widgets WebTools comes
//! with are known by their scripts' text, and become the widgets of Strake's that show the
//! same, with the options the user gave them. Any other (written or edited by someone) can't
//! be, and is marked where it was: a guess at what it showed could put a wrong value on a
//! video.
//!
//! The format is from WebTools' `VideoOverlay.js` and `SubGrid.js`: a grid of cells, each
//! widget's place in cells, and in a sub-grid widgets on a grid of its own. Numbers may be
//! written as texts, and a list as an object keyed "0", "1" and so on.
//!
//! Written, each widget WebTools has a match for carries WebTools' own script, from its palette
//! (`data/webtools`); the others are left out, and named. WebTools places widgets in whole
//! cells, none over another, so they are moved to the nearest cells that are free.

use super::overlay::{
    clamp_rect, template, Align, GraphSeries, Grid, Item, Kind, Part, Settings, Widget, GRAPH_COLORS, GROUP,
};
use super::script;
use crate::clock::ClockMode;
use logcore::Log;
use serde_json::{json, Value};

/// A widget WebTools comes with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stock {
    Value,
    Graph,
    Attitude,
    Time,
}

/// Their scripts' SHA-256, for each version there has been (WebTools' git history of
/// `Default_Palette.json` and `Default_Layout.json`, to 2026-12-26; those of one widget
/// differ in nothing it shows).
const KNOWN: [(&str, Stock); 9] = [
    ("50735fb07f37ff3b1731fb90267ae27c516a1051d160b42cc98345b78086d5df", Stock::Value),
    ("103a3e5f88d3af5813b7ada1e0063e235b33cab61105e4d4902e3d716cea618e", Stock::Value),
    ("0c01b2fca089959c7fb9315804a67e4ab67fe7bcb923d6776f71e0acf7c1f923", Stock::Graph),
    ("246ca168c8dd00e31eff6d4b15520fe15e94a176589933c26611e23959889b1a", Stock::Graph),
    ("d546cc9a50b8a2d1b29894df0a0c14624620d6e57c5b86ec97c601b6f604a2f6", Stock::Attitude),
    ("e0495fd77f48823e2e8c8b4632d62724e02e5269f471450f156d0ece8a14194b", Stock::Attitude),
    ("5c0d0b76b65d8748cdb94a548b11fe119df4e81a506d571c87c72caa25c76d5d", Stock::Attitude),
    ("36f6b81ed481ee03da1137dd10e8f1fbdde8f8f1c46bad6f3f28c8c024a65fad", Stock::Time),
    ("ed1d875ba6e77316f09294bc315995687b620503109137f74f15e901cf832ffb", Stock::Time),
];

/// Which of WebTools' own widgets `code` is, to the letter.
fn known(code: &str) -> Option<Stock> {
    let h = script::hash(code);
    KNOWN.iter().find(|k| k.0 == h).map(|k| k.1)
}

/// What a WebTools file holds.
#[derive(Debug, PartialEq)]
pub enum File {
    Layout(Settings),
    /// One widget, saved by itself: to add to the layout there is.
    Widget(Box<Widget>),
}

/// Whether `v` was saved by a WebTool (of any kind).
pub fn is(v: &Value) -> bool {
    v["header"]["tool"].is_string()
}

/// Read a WebTools file: what it holds, and the names of the widgets that couldn't be made
/// Strake's.
pub fn read(v: &Value) -> Result<(File, Vec<String>), String> {
    read_with(v, &known)
}

fn read_with(v: &Value, known: &dyn Fn(&str) -> Option<Stock>) -> Result<(File, Vec<String>), String> {
    match v["header"]["tool"].as_str() {
        Some("videoOverlay") => {}
        Some(t) => return Err(format!("a WebTools file, but for another tool ({t})")),
        None => return Err("not a WebTools layout".into()),
    }
    let mut r = Reader { known, left: Vec::new() };
    if v.get("widgets").is_some() {
        let cells = [cells(&v["grid"]["columns"], 12.0), cells(&v["grid"]["rows"], 12.0)];
        let widgets = r.widgets(&v["widgets"], cells);
        let layout = Settings { on: true, hud: false, widgets, grid: grid(cells) };
        return Ok((File::Layout(layout), r.left));
    }
    match v.get("widget") {
        Some(w) if w.is_object() => {
            let w = r.widget(w, [12.0, 12.0]);
            Ok((File::Widget(Box::new(w)), r.left))
        }
        _ => Err("a WebTools file with no widgets".into()),
    }
}

/// A number, or a text that is one.
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|x| x.is_finite())
}

fn cells(v: &Value, or: f64) -> f64 {
    number(v).filter(|n| *n >= 1.0).unwrap_or(or).min(1000.0).floor()
}

fn grid([columns, rows]: [f64; 2]) -> Grid {
    let n = |c: f64| c.min(Grid::MAX.into()) as u8;
    Grid { on: true, columns: n(columns), rows: n(rows) }
}

struct Reader<'a> {
    known: &'a dyn Fn(&str) -> Option<Stock>,
    left: Vec<String>,
}

impl Reader<'_> {
    fn widgets(&mut self, v: &Value, cells: [f64; 2]) -> Vec<Widget> {
        let all: Vec<&Value> = match v {
            Value::Array(a) => a.iter().collect(),
            Value::Object(o) => {
                let mut a: Vec<_> = o.iter().collect();
                a.sort_by_key(|(k, _)| k.parse::<u32>().unwrap_or(u32::MAX));
                a.into_iter().map(|x| x.1).collect()
            }
            _ => Vec::new(),
        };
        all.into_iter().filter(|w| w.is_object()).map(|w| self.widget(w, cells)).collect()
    }

    /// A widget on a grid of so many columns and rows.
    fn widget(&mut self, w: &Value, [columns, rows]: [f64; 2]) -> Widget {
        let at = |k: &str| number(&w[k]).unwrap_or(0.0).max(0.0);
        // (a size left out is a cell)
        let size = |k: &str| number(&w[k]).filter(|n| *n >= 1.0).unwrap_or(1.0);
        let rect = [at("x") / columns, at("y") / rows, size("w") / columns, size("h") / rows].map(|v| v as f32);
        let o = &w["options"];
        let set = &o["form_content"];
        let made = match w["type"].as_str().unwrap_or("") {
            "WidgetSubGridVideoOverlay" => {
                let cells = [cells(&set["columns"], 2.0), cells(&set["rows"], 2.0)];
                let widgets = self.widgets(&o["widgets"], cells);
                let kind = Kind::Group { name: String::new(), grid: grid(cells), widgets };
                Some(Widget { kind, ..super::overlay::new_widget(GROUP) })
            }
            "WidgetSandBoxVideoOverlay" => {
                o["sandbox"].as_str().and_then(self.known).and_then(|stock| stock_widget(stock, set))
            }
            _ => None,
        };
        let made = made.unwrap_or_else(|| {
            let name: String = match o["about"]["name"].as_str().map(str::trim) {
                Some(n) if !n.is_empty() => n.chars().filter(|c| !c.is_control()).take(60).collect(),
                _ => "custom widget".into(),
            };
            let text = format!("WebTools:\n{}", literal(&name));
            self.left.push(name);
            Widget { kind: Kind::Text { text }, align: Align::Center, ..Widget::default() }
        });
        Widget { rect: clamp_rect(rect), ..made }
    }
}

/// One of WebTools' own widgets as Strake's, with the options `set`; None if it reads
/// something that isn't a field.
fn stock_widget(stock: Stock, set: &Value) -> Option<Widget> {
    let text = |k: &str| set[k].as_str().unwrap_or("").trim().to_string();
    let color = readable(&text("color"));
    let own = |i: usize, options: script::Options| {
        let (name, _, code) = script::EXAMPLES[i];
        let kind = Kind::Script { name: name.into(), code: code.into(), options };
        Widget { kind, background: false, ..Widget::default() }
    };
    Some(match stock {
        // The label over the value, as there: a text, as the label often has the unit in it.
        Stock::Value => {
            let decimals = number(&set["decimalPlaces"]).unwrap_or(2.0).clamp(0.0, 9.0).round() as u8;
            let value = format!("{{{}:{decimals}}}", scaled_field(set)?);
            let label = literal(&text("label"));
            let text = if label.is_empty() { value } else { format!("{label}\n{value}") };
            Widget { kind: Kind::Text { text }, align: Align::Center, color, ..Widget::default() }
        }
        Stock::Graph => {
            let title = Some(text("title")).filter(|t| !t.is_empty()).unwrap_or_else(|| text("label"));
            let series = vec![GraphSeries { expr: scaled_field(set)?, color: color.unwrap_or(GRAPH_COLORS[0]) }];
            let seconds = number(&set["time"]).filter(|s| *s > 0.0).unwrap_or(30.0).clamp(1.0, 3600.0) as f32;
            Widget { kind: Kind::Graph { title, series, seconds }, ..Widget::default() }
        }
        Stock::Attitude => own(script::ATTITUDE, Default::default()),
        Stock::Time => {
            let mut options = script::Options::new();
            if let Some(f) = set["timeFormat"].as_str() {
                options.insert("Format".into(), script::Value::Text(f.chars().take(200).collect()));
            }
            if let Some([r, g, b]) = color {
                options.insert("Color".into(), script::Value::Text(format!("#{r:02x}{g:02x}{b:02x}")));
            }
            own(script::CLOCK, options)
        }
    })
}

/// WebTools' widgets, as its palette has them.
const PALETTE: &str = include_str!("../../data/webtools/video_overlay_palette.json");

/// A layout for WebTools, and what of it isn't in there, or not as it was. Fields are named as
/// `log` has them (WebTools wants the instance of a message that has them), and the time is
/// written as `clock` has it, as near as WebTools comes.
pub fn write(s: &Settings, log: Option<&Log>, clock: ClockMode) -> Result<(Value, Vec<String>), String> {
    let palette: Value = serde_json::from_str(PALETTE).map_err(|e| e.to_string())?;
    let mut w = Writer { palette, log, clock, notes: Vec::new() };
    if s.hud {
        w.notes.push("the HUD".into());
    }
    let grid = if s.grid.on { s.grid } else { Grid::default() };
    let (columns, rows) = (grid.columns.clamp(1, Grid::MAX), grid.rows.clamp(1, Grid::MAX));
    let widgets = w.widgets(&s.widgets, [columns, rows]);
    if widgets.as_object().is_none_or(|o| o.is_empty()) {
        return Err("WebTools has no match for any widget shown".into());
    }
    let file = json!({
        "header": { "tool": "videoOverlay", "version": 1 },
        "grid": { "columns": columns, "rows": rows, "color": "" },
        "widgets": widgets,
    });
    Ok((file, w.notes))
}

struct Writer<'a> {
    palette: Value,
    log: Option<&'a Log>,
    clock: ClockMode,
    notes: Vec<String>,
}

/// A value as WebTools' widgets read one: a field, times a factor.
struct Reads {
    item: String,
    scale: f64,
    unit: Option<String>,
}

impl Writer<'_> {
    /// The widgets shown, in cells of a grid of so many columns and rows.
    fn widgets(&mut self, all: &[Widget], [columns, rows]: [u8; 2]) -> Value {
        let mut taken = vec![vec![false; columns.into()]; rows.into()];
        let mut out = serde_json::Map::new();
        for w in all.iter().filter(|w| w.shown) {
            let (title, before) = (w.title(), self.notes.len());
            let Some((kind, options)) = self.widget(w) else {
                // (a group's own are named already)
                if self.notes.len() == before {
                    self.notes.push(title);
                }
                continue;
            };
            let Some([x, y, w, h]) = place(w.rect, &mut taken) else {
                self.notes.push(format!("{title} (no room on the grid)"));
                continue;
            };
            // Numbers as texts, as WebTools writes them.
            let n = |v: usize| v.to_string();
            let made = json!({ "x": n(x), "y": n(y), "w": n(w), "h": n(h), "type": kind, "options": options });
            out.insert(out.len().to_string(), made);
        }
        Value::Object(out)
    }

    /// The type and options of WebTools' widget for `w`, if it has one.
    fn widget(&mut self, w: &Widget) -> Option<(&'static str, Value)> {
        let color = |c: Option<[u8; 3]>| {
            // WebTools' boxes are white: what is too light for them is black, as it has it.
            let [r, g, b] = c.filter(|c| luminance(*c) < 0.75).unwrap_or([0; 3]);
            format!("#{r:02x}{g:02x}{b:02x}")
        };
        let with_unit = |label: &str, unit: &Option<String>| match unit {
            Some(u) if !u.is_empty() && !label.contains(&format!("({u})")) => {
                format!("{label} ({u})").trim().to_string()
            }
            _ => label.to_string(),
        };
        let value = |label: String, r: &Reads, decimals: Option<u8>| {
            let decimals = decimals.unwrap_or(2);
            json!({ "label": label, "logItem": r.item, "scaleFactor": r.scale, "decimalPlaces": decimals,
                "color": color(w.color) })
        };
        match &w.kind {
            Kind::Value { label, expr, decimals } => {
                let r = self.reads(expr)?;
                self.stock(Stock::Value, value(with_unit(label, &r.unit), &r, *decimals))
            }
            Kind::Text { text } => {
                // A caption with one value in it: the words before and after are its label.
                let parts = template(text);
                let mut values = parts.iter().filter_map(|p| match p {
                    Part::Value { expr, decimals } => Some((*expr, *decimals)),
                    Part::Text(_) => None,
                });
                let (expr, decimals) = values.next()?;
                if values.next().is_some() {
                    return None;
                }
                let words = parts.iter().filter_map(|p| match p {
                    Part::Text(t) => Some(t.split_whitespace().collect::<Vec<_>>().join(" ")),
                    Part::Value { .. } => None,
                });
                let label = words.filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
                self.stock(Stock::Value, value(label, &self.reads(expr)?, decimals))
            }
            Kind::Flight { item, label } => {
                let (expr, unit, decimals) = self.flight(*item)?;
                let label = if label.is_empty() { item.name() } else { label };
                let r = self.reads(&expr)?;
                self.stock(Stock::Value, value(with_unit(label, &Some(unit.into())), &r, Some(decimals)))
            }
            Kind::Time => {
                // As the clock does: a log without GPS time has no UTC to show.
                let wall = self.log.is_none_or(|l| l.utc_offset.is_some());
                let format = match self.clock {
                    ClockMode::Utc | ClockMode::Local if wall => "{dHH}:{dMM}:{dSS}",
                    _ => "{HH}:{MM}:{SS}",
                };
                match self.clock {
                    ClockMode::Local if wall => self.notes.push("Time (in UTC there, not local time)".into()),
                    ClockMode::LogStart => self.notes.push("Time (since boot there, not the log's start)".into()),
                    _ => {}
                }
                self.stock(Stock::Time, json!({ "timeFormat": format, "color": color(w.color) }))
            }
            Kind::Battery => {
                let mut cells = serde_json::Map::new();
                for (x, (label, expr)) in
                    [("Voltage (V)", "BAT.Volt"), ("Current (A)", "BAT.Curr")].into_iter().enumerate()
                {
                    let (kind, options) = self.stock(Stock::Value, value(label.into(), &self.reads(expr)?, Some(2)))?;
                    let cell =
                        json!({ "x": x.to_string(), "y": "0", "w": "1", "h": "1", "type": kind, "options": options });
                    cells.insert(x.to_string(), cell);
                }
                Some(sub_grid([2, 1], Value::Object(cells)))
            }
            Kind::Graph { title, series, seconds } => {
                let mut all = series.iter().filter_map(|s| Some((self.reads(&s.expr)?, s.color)));
                let (r, c) = all.next()?;
                let set = json!({ "title": title, "label": with_unit(&r.item, &r.unit), "logItem": r.item,
                    "scaleFactor": r.scale, "time": seconds, "color": color(Some(c)) });
                if series.len() > 1 {
                    self.notes.push(format!("{} (one line only, {})", w.title(), r.item));
                }
                self.stock(Stock::Graph, set)
            }
            Kind::Group { grid, widgets, .. } => {
                // (12 is the most WebTools' own form takes)
                let grid = if grid.on { *grid } else { Grid::default() };
                let cells = [grid.columns, grid.rows].map(|n| n.clamp(1, 12));
                let inner = self.widgets(widgets, cells);
                let empty = inner.as_object().is_none_or(|o| o.is_empty());
                (!empty).then(|| sub_grid(cells, inner))
            }
            Kind::Script { code, .. } if *code == script::EXAMPLES[script::ATTITUDE].2 => {
                self.stock(Stock::Attitude, json!({}))
            }
            Kind::Script { code, options, .. } if *code == script::EXAMPLES[script::CLOCK].2 => {
                let format = match options.get("Format") {
                    Some(script::Value::Text(f)) => f.as_str(),
                    _ => "{dHH}:{dMM}:{dSS}",
                };
                let c = color(options.get("Color").and_then(script::Value::color));
                self.stock(Stock::Time, json!({ "timeFormat": format, "color": c }))
            }
            _ => None,
        }
    }

    /// WebTools' own widget `stock`, with the options `set` changed.
    fn stock(&self, stock: Stock, set: Value) -> Option<(&'static str, Value)> {
        let all = self.palette["widgets"].as_array().map(|a| a.iter().collect::<Vec<_>>());
        let all = all.or_else(|| Some(self.palette["widgets"].as_object()?.values().collect()))?;
        let found = all.into_iter().find(|w| w["options"]["sandbox"].as_str().and_then(known) == Some(stock))?;
        let mut o = found["options"].clone();
        for (k, v) in set.as_object()? {
            o["form_content"][k] = v.clone();
        }
        Some(("WidgetSandBoxVideoOverlay", o))
    }

    /// `expr`, if it is a field, or one times a number, of a DataFlash log.
    fn reads(&self, expr: &str) -> Option<Reads> {
        let expr: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
        let factor =
            |s: &str| s.trim_start_matches('(').trim_end_matches(')').parse::<f64>().ok().filter(|k| k.is_finite());
        let (path, scale) = match expr.split_once('*') {
            None => (expr.as_str(), 1.0),
            Some((a, b)) => match (factor(a), factor(b)) {
                (None, Some(k)) => (a, k),
                (Some(k), None) => (b, k),
                _ => return None,
            },
        };
        let path = field_name(path)?;
        let (msg, field) = path.split_once('.')?;
        let base = msg.split('[').next()?;
        // (a longer name is a .tlog's, which WebTools doesn't read)
        if base.len() > 4 {
            return None;
        }
        let table = self.log.and_then(|l| l.table(msg));
        let instance = match table {
            Some(t) => t.instance,
            None if msg.contains('[') => None,
            // As ArduPilot logs them since 4.1.
            None => ["ACC", "ARSP", "BARO", "BAT", "ESC", "GPA", "GPS", "GYR", "IMU", "MAG", "RFND", "VIBE", "XKF1"]
                .contains(&base)
                .then_some(0),
        };
        let item = match instance {
            Some(i) => format!("{base}[{i}].{field}"),
            None => path.clone(),
        };
        let unit = table.and_then(|t| t.fields.get(t.field_index(field)?)?.unit.clone()).filter(|_| scale == 1.0);
        Some(Reads { item, scale, unit })
    }

    /// The field a flight-data readout shows, its unit and decimals: the first the HUD reads
    /// that the log has. None for what isn't one field's number.
    fn flight(&self, item: Item) -> Option<(String, &'static str, u8)> {
        use logcore::VehicleType;
        // Copter and Sub log it from 0 to 1, Plane in percent: without a log, there is no telling.
        let throttle: &[&str] = match self.log.map(|l| l.vehicle) {
            Some(VehicleType::Copter | VehicleType::Sub) => &["CTUN.ThO*100"],
            Some(_) => &["CTUN.ThO", "THR.ThrOut"],
            None => &[],
        };
        let (fields, unit, decimals): (&[&str], _, _) = match item {
            Item::GroundSpeed => (&["GPS.Spd"], "m/s", 1),
            Item::Airspeed => (&["ARSP.Airspeed", "CTUN.As"], "m/s", 1),
            Item::Altitude => (&["POS.RelHomeAlt"], "m", 1),
            Item::AltitudeMsl => (&["POS.Alt", "GPS.Alt"], "m", 0),
            Item::Climb => (&["XKF1.VD*-1", "NKF1.VD*-1", "GPS.VZ*-1"], "m/s", 1),
            Item::Heading => (&["ATT.Yaw"], "deg", 0),
            Item::Roll => (&["ATT.Roll"], "deg", 0),
            Item::Pitch => (&["ATT.Pitch"], "deg", 0),
            Item::Throttle => (throttle, "%", 0),
            Item::Mode | Item::Armed | Item::HomeDistance | Item::Waypoint | Item::LoadFactor => return None,
        };
        let has = |e: &&&str| self.log.is_none_or(|l| l.has_field(e.split('*').next().unwrap_or(e)));
        fields.iter().find(has).map(|e| (e.to_string(), unit, decimals))
    }
}

fn sub_grid([columns, rows]: [u8; 2], widgets: Value) -> (&'static str, Value) {
    let set = json!({ "rows": rows, "columns": columns, "borderColor": "#c8c8c8", "backgroundColor": "#ffffff",
        "backgroundImage": [] });
    ("WidgetSubGridVideoOverlay", json!({ "form_content": set, "widgets": widgets }))
}

/// The cells for a box: the nearest that are free, for the most of its size there is room for;
/// they are then taken.
fn place(rect: [f32; 4], taken: &mut [Vec<bool>]) -> Option<[usize; 4]> {
    let (rows, columns) = (taken.len(), taken.first()?.len());
    let [x, y, w, h] = rect;
    let cells = |lo: f32, size: f32, n: usize| {
        let a = ((lo * n as f32).round() as usize).min(n - 1);
        (a, (((lo + size) * n as f32).round() as usize).clamp(a + 1, n) - a)
    };
    let ((x, w), (y, h)) = (cells(x, w, columns), cells(y, h, rows));
    // How many cells are taken above and to the left of each corner: a box is free if there are
    // none in it, told from its four corners.
    let mut sum = vec![vec![0u32; columns + 1]; rows + 1];
    for r in 0..rows {
        for c in 0..columns {
            sum[r + 1][c + 1] = sum[r][c + 1] + sum[r + 1][c] - sum[r][c] + u32::from(taken[r][c]);
        }
    }
    let free = |x: usize, y: usize, w: usize, h: usize| sum[y + h][x + w] + sum[y][x] == sum[y][x + w] + sum[y + h][x];
    let mut sizes: Vec<_> = (1..=h).flat_map(|h| (1..=w).map(move |w| (w, h))).collect();
    sizes.sort_by_key(|&(w, h)| std::cmp::Reverse(w * h));
    let found = sizes.into_iter().find_map(|(w, h)| {
        let spots = (0..=rows - h).flat_map(|y| (0..=columns - w).map(move |x| (x, y)));
        let near = spots.filter(|&(a, b)| free(a, b, w, h));
        near.min_by_key(|&(a, b)| a.abs_diff(x).pow(2) + b.abs_diff(y).pow(2)).map(|(x, y)| [x, y, w, h])
    });
    if let Some([x, y, w, h]) = found {
        taken[y..y + h].iter_mut().for_each(|r| r[x..x + w].fill(true));
    }
    found
}

/// The field a widget reads, times its scale factor, as an expression. Only a field's name
/// (`GPS[0].Spd`, as WebTools takes it) is taken: nothing else gets into the expression.
fn scaled_field(set: &Value) -> Option<String> {
    let path = field_name(set["logItem"].as_str()?.trim())?;
    Some(match number(&set["scaleFactor"]) {
        None | Some(1.0) => path,
        Some(k) if k < 0.0 => format!("{path}*({k})"),
        Some(k) => format!("{path}*{k}"),
    })
}

/// `item`, if it is a field's name and nothing more, without the number of a first instance.
fn field_name(item: &str) -> Option<String> {
    let (msg, field) = item.split_once('.')?;
    let (base, instance) = match msg.strip_suffix(']') {
        Some(m) => m.split_once('[').map(|(b, i)| (b, Some(i)))?,
        None => (msg, None),
    };
    let word = |s: &str| !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !word(base) || !word(field) || instance.is_some_and(|i| i.is_empty() || !i.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    // The first instance goes by the message's name, whether or not the log has others.
    Some(match instance.map(|i| i.trim_start_matches('0')) {
        None | Some("") => format!("{base}.{field}"),
        Some(i) => format!("{base}[{i}].{field}"),
    })
}

/// A caption's text, its braces standing for themselves.
fn literal(s: &str) -> String {
    s.replace('{', "{{").replace('}', "}}")
}

/// A color the user gave, if it can be read on Strake's dark boxes: WebTools' are white, and
/// its text black unless changed.
fn readable(c: &str) -> Option<[u8; 3]> {
    let rgb = script::Value::Text(c.into()).color()?;
    (luminance(rgb) > 0.18).then_some(rgb)
}

/// How light a color is, from 0 to 1.
fn luminance(rgb: [u8; 3]) -> f32 {
    let [r, g, b] = rgb.map(|v| (v as f32 / 255.0).powf(2.2));
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stand_in(code: &str) -> Option<Stock> {
        match code {
            "value" => Some(Stock::Value),
            "graph" => Some(Stock::Graph),
            "attitude" => Some(Stock::Attitude),
            "time" => Some(Stock::Time),
            _ => None,
        }
    }

    fn sandbox(code: &str, at: [Value; 4], set: Value) -> Value {
        let [x, y, w, h] = at;
        json!({ "x": x, "y": y, "w": w, "h": h, "type": "WidgetSandBoxVideoOverlay",
            "options": { "form": {}, "form_content": set, "about": { "name": "Mine {x}" }, "sandbox": code } })
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
    }

    /// A layout as WebTools saves one: a sub-grid of values, a gauge, a graph, the time, and a
    /// widget of someone's own.
    #[test]
    fn a_webtools_layout_becomes_strakes() {
        let null = Value::Null;
        let value = |x: &str, y: &str, set| sandbox("value", [json!(x), json!(y), null.clone(), null.clone()], set);
        let file = json!({
            "header": { "tool": "videoOverlay", "version": 1 },
            "grid": { "columns": 12, "rows": "6", "color": "" },
            "widgets": {
                "10": sandbox("alert('mine')", [json!(5), json!(5), json!(2), json!(1)], json!({})),
                "0": { "x": "0", "y": "3", "w": "3", "h": "3", "type": "WidgetSubGridVideoOverlay", "options": {
                    "form_content": { "rows": 2, "columns": 2 },
                    "widgets": {
                        "0": value("0", "1", json!({ "label": "Current(A)", "decimalPlaces": 1, "logItem": "BAT[0].Curr",
                            "scaleFactor": 1, "color": "#000000" })),
                        "1": value("1", "0", json!({ "label": "Thr {%}", "logItem": "CTUN.ThO", "scaleFactor": "100",
                            "color": "#ffcc00" })),
                    } } },
                "1": sandbox("attitude", [json!("0"), json!("0"), json!("3"), json!("3")], json!({})),
                "2": sandbox("graph", [json!("8"), json!("0"), json!("4"), json!("3")], json!({ "title": "Speed",
                    "label": "m/s", "logItem": "GPS[1].Spd", "scaleFactor": -2.5, "time": 20, "color": "#000000" })),
                "3": sandbox("time", [json!(4), json!(0), json!(2), json!(1)], json!({ "timeFormat": "{HH}:{MM}" })),
            }
        });
        let (File::Layout(l), left) = read_with(&file, &stand_in).unwrap() else { panic!("a layout") };
        assert!(l.on && !l.hud);
        assert_eq!(l.grid, Grid { on: true, columns: 12, rows: 6 });
        assert_eq!(left, ["Mine {x}"]);
        let ws = &l.widgets;
        assert_eq!(
            ws.iter().map(|w| w.kind.name()).collect::<Vec<_>>(),
            ["Group", "Script", "Graph", "Script", "Text"]
        );
        assert!(close(ws[0].rect, [0.0, 0.5, 0.25, 0.5]) && close(ws[2].rect, [8.0 / 12.0, 0.0, 4.0 / 12.0, 0.5]));
        let Kind::Group { grid, widgets, .. } = &ws[0].kind else { panic!() };
        assert_eq!((grid.columns, grid.rows), (2, 2));
        assert!(close(widgets[0].rect, [0.0, 0.5, 0.5, 0.5]) && close(widgets[1].rect, [0.5, 0.0, 0.5, 0.5]));
        assert_eq!(widgets[0].kind, Kind::Text { text: "Current(A)\n{BAT.Curr:1}".into() });
        assert_eq!(widgets[1].kind, Kind::Text { text: "Thr {{%}}\n{CTUN.ThO*100:2}".into() });
        assert_eq!((widgets[0].color, widgets[1].color), (None, Some([255, 204, 0])));
        assert_eq!(widgets[1].kind.exprs(&|_| false), ["CTUN.ThO*100"]);
        let Kind::Graph { title, series, seconds } = &ws[2].kind else { panic!() };
        assert_eq!((title.as_str(), series[0].expr.as_str(), *seconds), ("Speed", "GPS[1].Spd*(-2.5)", 20.0));
        let Kind::Script { code, options, .. } = &ws[3].kind else { panic!() };
        assert_eq!((*code == script::EXAMPLES[script::CLOCK].2, options.len()), (true, 1));
        assert_eq!(ws[4].kind, Kind::Text { text: "WebTools:\nMine {{x}}".into() });
        // Nothing of the file's scripts is kept: only Strake's own are there.
        for c in ws.iter().flat_map(|w| w.kind.scripts(true)) {
            assert!(script::EXAMPLES.iter().any(|e| e.2 == c));
        }
    }

    #[test]
    fn one_widget_and_other_files() {
        let one = json!({ "header": { "tool": "videoOverlay" },
            "widget": sandbox("attitude", [json!(3), json!(3), json!(6), json!(6)], json!({})) });
        let (File::Widget(w), left) = read_with(&one, &stand_in).unwrap() else { panic!("a widget") };
        assert!(left.is_empty() && close(w.rect, [0.25, 0.25, 0.5, 0.5]));
        let other = json!({ "header": { "tool": "TelemetryDashboard" }, "widgets": {} });
        assert!(is(&other) && read(&other).unwrap_err().contains("another tool"));
        assert!(!is(&json!({ "strake_video_overlay": 1 })) && !is(&json!([1])));
        // Odd numbers and shapes don't stop it, or end up outside the picture.
        let odd = json!({ "header": { "tool": "videoOverlay" }, "grid": { "columns": 0, "rows": 1e300 },
            "widgets": [1, null, { "x": -5, "y": "NaN", "w": 1e300, "type": 7 },
                sandbox("value", [json!(1e300), json!(0), json!(0), json!("x")], json!(null))] });
        let (File::Layout(l), left) = read_with(&odd, &stand_in).unwrap() else { panic!() };
        assert_eq!((l.widgets.len(), left.len()), (2, 2));
        for w in &l.widgets {
            assert_eq!(w.rect, clamp_rect(w.rect));
        }
    }

    /// Only a field's name goes into an expression.
    #[test]
    fn fields_are_names_only() {
        let f = |item: &str| scaled_field(&json!({ "logItem": item, "scaleFactor": 1 }));
        assert_eq!(f("GPS[0].Spd").as_deref(), Some("GPS.Spd"));
        assert_eq!(f(" POS.RelHomeAlt ").as_deref(), Some("POS.RelHomeAlt"));
        for bad in
            ["", "GPS", "GPS.", ".Spd", "GPS[].Spd", "GPS[a].Spd", "GPS.Spd}x{", "GPS.Spd+1", "a b.c", "GPS.Spd.x"]
        {
            assert_eq!(f(bad), None, "{bad}");
        }
    }

    #[test]
    fn scripts_are_known_to_the_letter() {
        assert!(KNOWN.iter().all(|k| k.0.len() == 64) && known("value").is_none());
        for (i, k) in KNOWN.iter().enumerate() {
            assert!(!KNOWN[..i].iter().any(|o| o.0 == k.0));
        }
    }

    /// The palette is WebTools' own, and each of its scripts is known: after a refresh of the
    /// file, this names what to add to `KNOWN`.
    #[test]
    fn the_bundled_palette_is_known() {
        let p: Value = serde_json::from_str(PALETTE).unwrap();
        let mut found = Vec::new();
        for w in p["widgets"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| p["widgets"].as_object().unwrap().values().cloned().collect())
        {
            if let Some(code) = w["options"]["sandbox"].as_str() {
                let stock = known(code);
                assert!(stock.is_some(), "not in KNOWN: {} {}", w["options"]["about"]["name"], script::hash(code));
                found.extend(stock);
            }
        }
        for s in [Stock::Value, Stock::Graph, Stock::Attitude, Stock::Time] {
            assert!(found.contains(&s), "{s:?}");
        }
    }

    fn copter() -> Log {
        crate::test_logs::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs/copter.bin"))
    }

    /// Saved for WebTools and opened again, what WebTools has is as it was: what it reads, its
    /// scale, words, colors and place.
    #[test]
    fn a_layout_goes_to_webtools_and_back() {
        let log = copter();
        let at = |rect, kind| Widget { kind, rect, ..Widget::default() };
        let text = |t: &str| Kind::Text { text: t.into() };
        let example = |i: usize, options| Kind::Script {
            name: script::EXAMPLES[i].0.into(),
            code: script::EXAMPLES[i].2.into(),
            options,
        };
        let format = script::Options::from([("Format".to_string(), script::Value::Text("{HH}:{MM}".into()))]);
        let group = Kind::Group {
            name: String::new(),
            grid: Grid { on: true, columns: 2, rows: 2 },
            widgets: vec![
                Widget {
                    align: Align::Center,
                    color: Some([230, 90, 40]),
                    ..at([0.5, 0.0, 0.5, 0.5], text("Thr {{%}}\n{CTUN.ThO*100:2}"))
                },
                Widget { align: Align::Center, ..at([0.0, 0.5, 0.5, 0.5], text("Volts\n{BAT.Volt:1}")) },
            ],
        };
        let graph = Kind::Graph {
            title: "Speed".into(),
            seconds: 20.0,
            series: vec![GraphSeries { expr: "GPS.Spd*(-2.5)".into(), color: [96, 165, 250] }],
        };
        let own = |w: Widget| Widget { background: false, ..w };
        let s = Settings {
            on: true,
            hud: false,
            grid: Grid { on: true, columns: 12, rows: 12 },
            widgets: vec![
                own(at([0.0, 0.75, 0.25, 0.25], group)),
                own(at([0.0, 0.0, 0.25, 0.25], example(script::ATTITUDE, Default::default()))),
                at([8.0 / 12.0, 0.0, 4.0 / 12.0, 0.25], graph),
                own(at([0.25, 0.0, 0.25, 1.0 / 12.0], example(script::CLOCK, format))),
            ],
        };
        let (file, notes) = write(&s, Some(&log), ClockMode::Boot).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        // As WebTools' scripts look fields up: by instance, where the log has them.
        // (The last is in the palette's Time widget, whose script doesn't read it.)
        let items: Vec<String> = file
            .to_string()
            .split("\"logItem\":\"")
            .skip(1)
            .map(|s| s.split('"').next().unwrap().to_string())
            .collect();
        assert_eq!(items, ["CTUN.ThO", "BAT[0].Volt", "GPS[0].Spd", "CTUN.ThO"]);
        let (File::Layout(back), left) = read(&file).unwrap() else { panic!() };
        assert!(left.is_empty());
        assert_eq!((back.grid, back.widgets.len()), (s.grid, 4));
        fn same(a: &[Widget], b: &[Widget]) {
            for (a, b) in a.iter().zip(b) {
                assert!(close(a.rect, b.rect), "{:?} {:?}", a.rect, b.rect);
                assert_eq!((a.color, a.background), (b.color, b.background), "{}", a.title());
                match (&a.kind, &b.kind) {
                    (Kind::Group { widgets: x, grid: g, .. }, Kind::Group { widgets: y, grid: h, .. }) => {
                        assert_eq!(g, h);
                        same(x, y);
                    }
                    (x, y) => assert_eq!(x, y),
                }
            }
        }
        same(&s.widgets, &back.widgets);
    }

    /// One of each kind: what has a like there is written, in cells of its own, and the rest is
    /// named.
    #[test]
    fn what_webtools_has_no_like_of_is_named() {
        let log = copter();
        let mut widgets: Vec<Widget> =
            (0..super::super::overlay::KINDS.len()).map(super::super::overlay::new_widget).collect();
        // All in one place; one hidden.
        widgets.iter_mut().for_each(|w| w.rect = [0.4, 0.4, 0.3, 0.3]);
        widgets.push(Widget { shown: false, ..widgets[6].clone() });
        let (file, notes) =
            write(&Settings { hud: true, widgets, ..Default::default() }, Some(&log), ClockMode::Local).unwrap();
        assert_eq!(notes[0], "the HUD");
        for left in [
            "Time (in UTC there, not local time)",
            "Plot values",
            "Map",
            "Messages",
            "“Caption”",
            "Group of 0",
            "Dial",
            "RC sticks",
        ] {
            assert!(notes.iter().any(|n| n == left), "{left}: {notes:?}");
        }
        assert_eq!(notes.len(), 9, "{notes:?}");
        let ws: Vec<&Value> = file["widgets"].as_object().unwrap().values().collect();
        assert_eq!(ws.len(), 5, "flight data, time, battery, value, graph");
        let labels: Vec<_> = ws.iter().filter_map(|w| w["options"]["form_content"]["label"].as_str()).collect();
        assert!(labels.contains(&"GS (m/s)"), "{labels:?}");
        let mut taken = std::collections::HashSet::new();
        for w in ws {
            let [x, y, c, r] = ["x", "y", "w", "h"].map(|k| number(&w[k]).unwrap() as u32);
            assert!(c >= 1 && r >= 1 && x + c <= 12 && y + r <= 12);
            for cell in (x..x + c).flat_map(|x| (y..y + r).map(move |y| (x, y))) {
                assert!(taken.insert(cell), "two in {cell:?}");
            }
        }
        let map = Settings { widgets: vec![super::super::overlay::new_widget(6)], ..Default::default() };
        assert!(write(&map, Some(&log), ClockMode::Boot).is_err());
    }

    #[test]
    fn expressions_webtools_can_read() {
        let log = copter();
        for log in [Some(&log), None] {
            let w = Writer { palette: Value::Null, log, clock: ClockMode::Boot, notes: Vec::new() };
            let r = |e: &str| w.reads(e).map(|r| (r.item, r.scale));
            assert_eq!(r("GPS.Spd * 3.6"), Some(("GPS[0].Spd".into(), 3.6)));
            assert_eq!(r("-1*ATT.Roll"), Some(("ATT.Roll".into(), -1.0)));
            assert_eq!(r("BARO[1].Alt"), Some(("BARO[1].Alt".into(), 1.0)));
            for no in
                ["GPS.Spd+1", "ATT.Roll*ATT.Pitch", "2*3", "sin(ATT.Roll)", "VFR_HUD.groundspeed", "", "GPS.Spd*2*3"]
            {
                assert_eq!(r(no), None, "{no}");
            }
        }
    }

    /// Full, a grid takes no more; boxes move and shrink to fit before that.
    #[test]
    fn cells_are_found_for_boxes() {
        let mut t = vec![vec![false; 3]; 2];
        assert_eq!(place([0.0, 0.0, 0.66, 1.0], &mut t), Some([0, 0, 2, 2]));
        assert_eq!(place([0.0, 0.0, 0.66, 0.5], &mut t), Some([2, 0, 1, 1]));
        assert_eq!(place([1.0, 1.0, 0.0, 0.0], &mut t), Some([2, 1, 1, 1]));
        assert_eq!(place([0.0, 0.0, 1.0, 1.0], &mut t), None);
        // A 2 x 2 box keeps the longer side there is room for, whichever it is.
        let mut wide = vec![vec![false, false, true], vec![true; 3]];
        assert_eq!(place([0.0, 0.0, 0.66, 1.0], &mut wide), Some([0, 0, 2, 1]));
        let mut tall = vec![vec![true, true, false]; 2];
        assert_eq!(place([0.0, 0.0, 0.66, 1.0], &mut tall), Some([2, 0, 1, 2]));
    }

    /// Any number of decimals in a file gives a value that can be read, "-0" too.
    #[test]
    fn decimals_are_whole_and_small() {
        for (d, want) in
            [(json!(-0.0), 0), (json!("-0"), 0), (json!(-3), 0), (json!(1.6), 2), (json!(1e9), 9), (json!("x"), 2)]
        {
            let w = stock_widget(Stock::Value, &json!({ "logItem": "GPS.Spd", "decimalPlaces": d })).unwrap();
            let Kind::Text { text } = w.kind else { panic!() };
            assert!(
                matches!(template(&text)[..], [Part::Value { expr: "GPS.Spd", decimals: Some(n) }] if n == want),
                "{d}: {text}"
            );
        }
    }
}
