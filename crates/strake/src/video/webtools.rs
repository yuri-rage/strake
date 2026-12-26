//! Layouts saved by ArduPilot's Video Overlay WebTool, read as Strake's own.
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

use super::overlay::{clamp_rect, Align, GraphSeries, Grid, Kind, Settings, Widget, GRAPH_COLORS, GROUP};
use super::script;
use serde_json::Value;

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
            let decimals = number(&set["decimalPlaces"]).unwrap_or(2.0).clamp(0.0, 9.0).round();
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

/// The field a widget reads, times its scale factor, as an expression. Only a field's name
/// (`GPS[0].Spd`, as WebTools takes it) is taken: nothing else gets into the expression.
fn scaled_field(set: &Value) -> Option<String> {
    let item = set["logItem"].as_str()?.trim();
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
    let path = match instance.map(|i| i.trim_start_matches('0')) {
        None | Some("") => format!("{base}.{field}"),
        Some(i) => format!("{base}[{i}].{field}"),
    };
    Some(match number(&set["scaleFactor"]) {
        None | Some(1.0) => path,
        Some(k) if k < 0.0 => format!("{path}*({k})"),
        Some(k) => format!("{path}*{k}"),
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
    let [r, g, b] = rgb.map(|v| (v as f32 / 255.0).powf(2.2));
    (0.2126 * r + 0.7152 * g + 0.0722 * b > 0.18).then_some(rgb)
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
}
