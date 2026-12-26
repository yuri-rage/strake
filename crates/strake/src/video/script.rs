//! Script widgets: a widget of the overlay drawn by a script the user writes, or was given.
//!
//! A script is JavaScript, run by QuickJS in Strake itself. At its top it names the log
//! fields it reads (`field("ATT.Roll")`) and the options it has (`option("Color", "#fff")`);
//! its `draw(ctx, now)` then draws a frame with a canvas's calls.
//!
//! **A script is not trusted.** A layout from someone else can hold one, so:
//!
//! - It runs only once the user has allowed it, by its text ([`Allowed`]). Changed by
//!   anything but the user's own editing, it must be allowed again.
//! - It gets the language alone: no files, network, processes, modules or clock. The
//!   functions given to it (`Host`) read the fields it named, and nothing else.
//! - Memory, stack and work are limited. The work is counted, not timed, so whether a script
//!   is stopped doesn't depend on the computer (with a time limit behind it).
//! - Its text, its options and what it reads are given to it as values, never written into
//!   code; and what it hands back is data, checked here ([`checked`]) before it is drawn.
//!
//! It starts anew for each frame, so it can't carry anything from one to the next: the pane
//! and an export, which draws frames on several threads, show the same.

use egui::{pos2, vec2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke};
use rquickjs::context::{intrinsic, EvalOptions};
use rquickjs::{CatchResultExt, CaughtError, Context, Ctx, Function, Object, Runtime, Value as Js};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

/// The memory a script can use.
const MEMORY: usize = 16 << 20;
/// The stack it can use (a thread's is 2 MB).
const STACK: usize = 256 << 10;
/// How much work it can do: the engine asks each ten thousand or so steps.
const WORK: u32 = 1000;
/// And how long, for the few single steps that take long.
const TIME: std::time::Duration = std::time::Duration::from_secs(1);
/// What it can draw in a frame, and read.
const MAX_SHAPES: usize = 5_000;
const MAX_POINTS: usize = 50_000;
const MAX_TEXT: usize = 20_000;
/// The picture its text can cover, in square units: letters are kept as pictures.
const MAX_TEXT_AREA: f32 = 8e6;
const MAX_FIELDS: usize = 32;
const MAX_OPTIONS: usize = 32;
/// The longest script.
pub const MAX_CODE: usize = 200_000;

const PRELUDE: &str = include_str!("script_prelude.js");

/// An option's value: what the script gave it, or the user set.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Value {
    Yes(bool),
    Number(f64),
    Text(String),
}

impl Value {
    /// Whether they are the same kind of value: one saved for an option that has since become
    /// another kind isn't used.
    pub fn like(&self, other: &Value) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// Its color, if it is one (`#rrggbb`).
    pub fn color(&self) -> Option<[u8; 3]> {
        match self {
            Value::Text(s) if s.len() == 7 && s.starts_with('#') => {
                let c = color(s)?;
                Some([c.r(), c.g(), c.b()])
            }
            _ => None,
        }
    }
}

/// The options the user set, by name; the others are as the script gives them.
pub type Options = BTreeMap<String, Value>;

/// What a script's top says.
#[derive(Debug, Default)]
pub struct Program {
    /// The fields and expressions it reads.
    pub fields: Vec<String>,
    /// Its options, as the script gives them.
    pub options: Vec<(String, Value)>,
    /// Why it can't run.
    pub error: Option<String>,
    /// Why its last frame couldn't be drawn.
    failed: Mutex<Option<String>>,
    /// Why it was stopped, if it went over a limit: not run again until it is changed, as each
    /// try takes long. Set once, so an export's other threads can't lose the reason.
    stopped: std::sync::OnceLock<String>,
}

impl Program {
    /// Why it can't run, or couldn't draw.
    pub fn problem(&self) -> Option<String> {
        let known = self.error.as_ref().or_else(|| self.stopped.get());
        known.cloned().or_else(|| self.failed.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

/// The SHA-256 of a script's text.
pub fn hash(code: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(code.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The scripts the user allowed to run, by the SHA-256 of their text (the newest last).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Allowed(Vec<String>);

impl Allowed {
    /// Those kept.
    const KEPT: usize = 500;

    pub fn has(&self, code: &str) -> bool {
        let h = hash(code);
        self.0.iter().rev().any(|x| *x == h)
    }

    /// No longer allow `code`.
    pub fn forget(&mut self, code: &str) {
        let h = hash(code);
        self.0.retain(|x| *x != h);
    }

    pub fn allow(&mut self, code: &str) {
        let h = hash(code);
        self.0.retain(|x| *x != h);
        self.0.push(h);
        let over = self.0.len().saturating_sub(Self::KEPT);
        self.0.drain(..over);
    }
}

/// A field a script reads, read.
#[derive(Clone)]
pub struct Field {
    pub series: Arc<crate::state::CachedSeries>,
    pub names: Option<Arc<logcore::EnumTable>>,
}

/// What a frame is drawn from.
pub struct Frame<'a> {
    /// The log time, and what to add to it for the plots' timeline (the fields' times).
    pub t: f64,
    pub offset: f64,
    /// The time as the Time setting writes it, and in UTC (seconds) if the log has it.
    pub time: &'a str,
    pub utc: Option<f64>,
    pub hud: &'a crate::hud::HudData,
    /// The field named, if it is read.
    pub field: &'a dyn Fn(&str) -> Option<Field>,
}

/// What a script's functions work on.
#[derive(Default)]
struct Host {
    offset: f64,
    fields: RefCell<Vec<(String, Option<Field>)>>,
    options: RefCell<Vec<(String, Value)>>,
    set: Options,
}

/// Something a script drew, as the prelude hands it over.
#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Drawn {
    Fill {
        points: Vec<[f32; 2]>,
        color: String,
        alpha: Option<f32>,
    },
    Line {
        points: Vec<[f32; 2]>,
        closed: bool,
        width: Option<f32>,
        color: String,
        alpha: Option<f32>,
    },
    Text {
        text: String,
        x: f32,
        y: f32,
        size: Option<f32>,
        angle: Option<f32>,
        align: String,
        baseline: String,
        color: String,
        alpha: Option<f32>,
    },
}

/// Run `then` in a new engine, with the limits set and `host`'s functions there. The error
/// says whether a limit was reached.
fn run<T>(
    code: &str,
    host: Rc<Host>,
    then: impl for<'js> FnOnce(&Ctx<'js>, Function<'js>) -> Result<T, String>,
) -> Result<T, (String, bool)> {
    run_in(MEMORY, code, host, then)
}

/// As [`run`], with `memory` bytes.
fn run_in<T>(
    memory: usize,
    code: &str,
    host: Rc<Host>,
    then: impl for<'js> FnOnce(&Ctx<'js>, Function<'js>) -> Result<T, String>,
) -> Result<T, (String, bool)> {
    if code.len() > MAX_CODE {
        return Err((format!("the script is longer than {MAX_CODE} characters"), true));
    }
    let failed = |e: rquickjs::Error| (format!("the script engine didn't start: {e}"), false);
    let rt = Runtime::new().map_err(failed)?;
    rt.set_memory_limit(memory);
    rt.set_max_stack_size(STACK);
    let over = Rc::new(Cell::new(false));
    let (start, o) = (std::time::Instant::now(), over.clone());
    let mut asked = 0;
    rt.set_interrupt_handler(Some(Box::new(move || {
        asked += 1;
        if asked > WORK || start.elapsed() > TIME {
            o.set(true);
        }
        o.get()
    })));
    // No regular expressions, typed arrays, proxies or weak references: a widget has no need
    // of them, and there is less for a hostile script to try. Promises must be there: QuickJS
    // aborts the process on an async function without them.
    let ctx =
        Context::custom::<(intrinsic::Eval, intrinsic::Date, intrinsic::Json, intrinsic::MapSet, intrinsic::Promise)>(
            &rt,
        )
        .map_err(failed)?;
    let r = ctx.with(|ctx| {
        let frame = (|| {
            let prelude: Function = ctx.eval_with_options(PRELUDE, named("strake"))?;
            prelude.call::<_, Function>((functions(&ctx, host)?,))
        })()
        .catch(&ctx)
        .map_err(|e| said(e))?;
        ctx.eval_with_options::<(), _>(code, named("script")).catch(&ctx).map_err(|e| said(e))?;
        then(&ctx, frame)
    });
    r.map_err(|e| {
        if over.get() {
            ("stopped: it does too much work (an endless loop?)".into(), true)
        } else {
            // (out of memory: the same again at each frame)
            let memory = e.contains("out of memory");
            (e, memory)
        }
    })
}

fn named(name: &str) -> EvalOptions {
    let mut o = EvalOptions::default();
    // As a script on a page: its top-level names are its own.
    o.strict = false;
    o.filename = Some(name.into());
    o
}

/// What went wrong in a script, on one line, with the line of the script.
fn said(e: CaughtError) -> String {
    let cap = |s: String| s.chars().filter(|c| !c.is_control()).take(300).collect::<String>();
    match e {
        CaughtError::Exception(x) => {
            let what = cap(x.message().unwrap_or_default());
            // The innermost place in the script itself: "at draw (script:12:5)".
            let line = x.stack().and_then(|s| {
                let i = s.find("script:")? + "script:".len();
                let n: String = s[i..].chars().take_while(char::is_ascii_digit).collect();
                n.parse::<u32>().ok()
            });
            match line {
                Some(n) => format!("line {n}: {what}"),
                None => what,
            }
        }
        CaughtError::Value(v) => match v.as_string().and_then(|s| s.to_string().ok()) {
            Some(s) => cap(s),
            None => "it threw something that isn't an Error".into(),
        },
        CaughtError::Error(e) => cap(e.to_string()),
    }
}

/// The functions a script is given (by way of the prelude): the whole of what it can reach.
fn functions<'js>(ctx: &Ctx<'js>, host: Rc<Host>) -> rquickjs::Result<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    let error = |ctx: &Ctx, s: &str| rquickjs::Exception::throw_message(ctx, s);
    // Field `i`, with `f`; `none` if there is no such field, or it isn't read.
    fn with<T>(h: &Host, i: usize, none: T, f: impl FnOnce(&Field) -> T) -> T {
        h.fields.borrow().get(i).and_then(|x| x.1.as_ref()).map_or(none, f)
    }
    let h = host.clone();
    o.set(
        "open",
        Function::new(ctx.clone(), move |ctx: Ctx, expr: String| {
            let mut f = h.fields.borrow_mut();
            if let Some(i) = f.iter().position(|x| x.0 == expr) {
                return Ok(i);
            }
            // (when drawing, those named before are all there)
            if f.len() >= MAX_FIELDS || expr.len() > 1000 {
                return Err(error(&ctx, &format!("a script can read {MAX_FIELDS} fields")));
            }
            f.push((expr, None));
            Ok(f.len() - 1)
        })?,
    )?;
    let h = host.clone();
    let at = move |i: usize, t: f64| {
        with(&h, i, f64::NAN, |f| {
            crate::util::value_at(&f.series.time, &f.series.values, t + h.offset).unwrap_or(f64::NAN)
        })
    };
    o.set("at", Function::new(ctx.clone(), at)?)?;
    let h = host.clone();
    let smooth = move |i: usize, t: f64| with(&h, i, f64::NAN, |f| smooth(&f.series, t + h.offset));
    o.set("smooth", Function::new(ctx.clone(), smooth)?)?;
    let h = host.clone();
    let text = move |i: usize, t: f64| {
        with(&h, i, "--".to_string(), |f| {
            super::overlay::write_value(&f.series, t + h.offset, None, f.names.as_deref())
        })
    };
    o.set("text", Function::new(ctx.clone(), text)?)?;
    let h = host.clone();
    let range = move |i: usize, from: f64, to: f64, points: f64| {
        with(&h, i, Vec::new(), |f| {
            // About two points for each asked for one.
            let n = (points.clamp(32.0, 4000.0) / 2.0) as usize;
            let (a, b) = (from + h.offset, to + h.offset);
            crate::util::decimate(&f.series.time, &f.series.values, a, b, n)
                .into_iter()
                .filter(|p| p[0] >= a && p[0] <= b && p[1].is_finite())
                .map(|p| vec![p[0] - h.offset, p[1]])
                .collect::<Vec<_>>()
        })
    };
    o.set("range", Function::new(ctx.clone(), range)?)?;
    let h = host.clone();
    o.set("min", Function::new(ctx.clone(), move |i: usize| with(&h, i, f64::NAN, |f| f.series.min))?)?;
    let h = host.clone();
    o.set("max", Function::new(ctx.clone(), move |i: usize| with(&h, i, f64::NAN, |f| f.series.max))?)?;
    let h = host.clone();
    let unit = move |i: usize| with(&h, i, String::new(), |f| f.series.unit.clone().unwrap_or_default());
    o.set("unit", Function::new(ctx.clone(), unit)?)?;
    let h = host;
    o.set(
        "option",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, v: Js<'js>| {
            let given = if let Some(b) = v.as_bool() {
                Value::Yes(b)
            } else if let Some(n) = v.as_number().filter(|n| n.is_finite()) {
                Value::Number(n)
            } else if let Some(s) = v.as_string() {
                Value::Text(s.to_string()?)
            } else {
                return Err(error(&ctx, "an option is a number, a text, or true or false"));
            };
            let mut all = h.options.borrow_mut();
            if !all.iter().any(|(n, _)| *n == name) {
                if all.len() >= MAX_OPTIONS || name.len() > 100 {
                    return Err(error(&ctx, &format!("a script can have {MAX_OPTIONS} options, with short names")));
                }
                all.push((name.clone(), given.clone()));
            }
            use rquickjs::IntoJs;
            match h.set.get(&name).filter(|s| s.like(&given)).unwrap_or(&given) {
                Value::Yes(b) => b.into_js(&ctx),
                Value::Number(n) => n.into_js(&ctx),
                Value::Text(s) => s.as_str().into_js(&ctx),
            }
        })?,
    )?;
    o.set("charWidth", CHAR_WIDTH)?;
    Ok(o)
}

/// A character's width, a fraction of the text's size (the overlay's font is monospaced).
const CHAR_WIDTH: f32 = 0.6;

/// `s` at `t`, the way between the samples around it.
fn smooth(s: &crate::state::CachedSeries, t: f64) -> f64 {
    let Some(a) = crate::util::value_at(&s.time, &s.values, t) else { return f64::NAN };
    let i = s.time.partition_point(|&x| logcore::at_or_before(x, t)).saturating_sub(1);
    match (crate::util::between(&s.time, i, t), s.values.get(i + 1)) {
        (Some(f), Some(b)) if b.is_finite() => a + (b - a) * f,
        _ => a,
    }
}

/// What the top of `code` says, with these options set: run once, and kept while it is shown.
/// Only for a script the user allowed.
pub fn program(code: &str, set: &Options) -> Arc<Program> {
    type Kept = HashMap<(String, String), Arc<Program>>;
    static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
    let key = (code.to_string(), serde_json::to_string(set).unwrap_or_default());
    if let Some(p) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return p.clone();
    }
    let host = Rc::new(Host { set: set.clone(), ..Default::default() });
    let r = run(code, host.clone(), |ctx, _| draw_function(ctx).map(|_| ()));
    let p = Arc::new(Program {
        fields: host.fields.borrow().iter().map(|f| f.0.clone()).collect(),
        options: host.options.borrow().clone(),
        error: r.err().map(|e| e.0),
        ..Default::default()
    });
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if kept.len() >= 64 {
        kept.clear();
    }
    kept.entry(key).or_insert(p).clone()
}

/// The script's `draw`.
fn draw_function<'js>(ctx: &Ctx<'js>) -> Result<Function<'js>, String> {
    let f: Js = ctx
        .eval_with_options("typeof draw === 'function' ? draw : undefined", named("strake"))
        .catch(ctx)
        .map_err(said)?;
    f.into_function().ok_or_else(|| "it has no function draw(ctx, now)".into())
}

/// Draw a frame of the script in the box `r`; what goes wrong is written there instead.
/// Only for a script the user allowed.
pub fn draw(p: &Painter, r: Rect, code: &str, set: &Options, f: &Frame) {
    let prog = program(code, set);
    let result = if let Some(e) = prog.error.as_ref().or_else(|| prog.stopped.get()) {
        Err(e.clone())
    } else {
        let r = frame(code, set, &prog, f, [r.width(), r.height()]);
        let r = r.map_err(|(e, limit)| {
            if limit {
                let _ = prog.stopped.set(e.clone());
            }
            e
        });
        *prog.failed.lock().unwrap_or_else(|e| e.into_inner()) = r.as_ref().err().cloned();
        r
    };
    match result {
        Ok(drawn) => paint(p, r, drawn),
        Err(e) => message(p, r, &format!("Script: {e}")),
    }
}

/// `text` in the box, wrapped: why a script isn't drawn.
pub fn message(p: &Painter, r: Rect, text: &str) {
    p.rect_filled(r, 3.0, Color32::from_black_alpha(170));
    let g =
        p.layout(text.into(), FontId::monospace(11.0), Color32::from_rgb(251, 191, 36), (r.width() - 8.0).max(20.0));
    p.galley(r.min + vec2(4.0, 4.0), g, Color32::WHITE);
}

fn frame(code: &str, set: &Options, prog: &Program, f: &Frame, size: [f32; 2]) -> Result<Vec<Drawn>, (String, bool)> {
    // The fields its top named, in the same order: no others are there to be read.
    let fields = prog.fields.iter().map(|e| (e.clone(), (f.field)(e))).collect();
    let host = Rc::new(Host { offset: f.offset, fields: RefCell::new(fields), set: set.clone(), ..Default::default() });
    run(code, host, |ctx, call| {
        let draw = draw_function(ctx)?;
        let now = now(ctx, f).catch(ctx).map_err(said)?;
        let out: String = call.call((draw, size[0], size[1], now)).catch(ctx).map_err(said)?;
        checked(&out)
    })
}

/// The time and the vehicle's state, as a script is given them: numbers in SI units and
/// degrees, null for what the log doesn't have.
fn now<'js>(ctx: &Ctx<'js>, f: &Frame) -> rquickjs::Result<Object<'js>> {
    let o = Object::new(ctx.clone())?;
    let null = || Js::new_null(ctx.clone());
    let num = |k: &str, v: Option<f64>| match v.filter(|v| v.is_finite()) {
        Some(v) => o.set(k, v),
        None => o.set(k, null()),
    };
    let d = f.hud;
    o.set("t", f.t)?;
    o.set("time", f.time)?;
    num("utc", f.utc.map(|s| (s * 1000.0).round()))?;
    num("roll", d.att.map(|a| a.0))?;
    num("pitch", d.att.map(|a| a.1))?;
    num("heading", d.att.map(|a| a.2).or(d.track).map(|h| h.rem_euclid(360.0)))?;
    num("groundSpeed", d.ground_speed)?;
    num("airspeed", d.airspeed)?;
    num("altitude", d.rel_alt)?;
    num("altitudeMsl", d.alt)?;
    num("climb", d.climb)?;
    num("throttle", d.throttle)?;
    num("loadFactor", d.nz)?;
    num("homeBearing", d.home.map(|h| h.0))?;
    num("homeDistance", d.home.map(|h| h.1))?;
    num("volts", d.volt)?;
    num("amps", d.curr)?;
    num("mAhUsed", d.used_mah)?;
    num("batteryPercent", d.remaining)?;
    match &d.mode {
        Some(m) => o.set("mode", m.as_str())?,
        None => o.set("mode", null())?,
    }
    match d.armed {
        Some(a) => o.set("armed", a)?,
        None => o.set("armed", null())?,
    }
    Ok(o)
}

/// What a script handed back, read and checked: only shapes this draws, no more of them than
/// the limits, and no number that isn't one, or is far outside any picture.
fn checked(out: &str) -> Result<Vec<Drawn>, String> {
    let mut drawn: Vec<Drawn> = serde_json::from_str(out).map_err(|_| "it drew something that can't be read")?;
    let much = || Err("it draws too much".to_string());
    if drawn.len() > MAX_SHAPES {
        return much();
    }
    let far = 1e5f32;
    let (mut points, mut chars) = (0, 0);
    for d in &mut drawn {
        match d {
            Drawn::Fill { points: ps, .. } | Drawn::Line { points: ps, .. } => {
                points += ps.len();
                ps.retain(|q| q.iter().all(|v| v.is_finite()));
                for q in ps {
                    *q = q.map(|v| v.clamp(-far, far));
                }
            }
            Drawn::Text { text, x, y, .. } => {
                chars += text.len();
                text.retain(|c| !c.is_control());
                (*x, *y) = (within(*x), within(*y));
            }
        }
    }
    fn within(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(-1e5, 1e5)
        } else {
            0.0
        }
    }
    if points > MAX_POINTS || chars > MAX_TEXT {
        return much();
    }
    Ok(drawn)
}

fn paint(p: &Painter, r: Rect, drawn: Vec<Drawn>) {
    let at = |q: [f32; 2]| r.min + vec2(q[0], q[1]);
    let tint = |c: &str, a: Option<f32>| {
        let a = a.filter(|a| a.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0);
        color(c).unwrap_or(Color32::from_gray(235)).gamma_multiply(a)
    };
    // The work of cutting up shapes that aren't convex, over the whole frame.
    let mut work = 2_000_000usize;
    let mut area = MAX_TEXT_AREA;
    for d in drawn {
        match d {
            Drawn::Fill { points, color, alpha } => {
                fill(p, points.into_iter().map(at).collect(), tint(&color, alpha), &mut work)
            }
            Drawn::Line { points, closed, width, color, alpha } => {
                let points: Vec<Pos2> = points.into_iter().map(at).collect();
                let width = width.filter(|w| w.is_finite()).unwrap_or(1.0).clamp(0.1, 1000.0);
                let stroke = Stroke::new(width, tint(&color, alpha));
                if points.len() > 1 {
                    p.add(if closed { Shape::closed_line(points, stroke) } else { Shape::line(points, stroke) });
                }
            }
            Drawn::Text { text, x, y, size, angle, align, baseline, color, alpha } => {
                // In half sizes: each size's letters are drawn once and kept.
                let size = (size.filter(|s| s.is_finite()).unwrap_or(16.0).clamp(2.0, 300.0) * 2.0).round() / 2.0;
                area -= size * size * text.chars().count() as f32;
                if area < 0.0 {
                    continue;
                }
                let c = tint(&color, alpha);
                let g = p.layout_no_wrap(text, FontId::monospace(size), c);
                let dx = match align.as_str() {
                    "center" => 0.5,
                    "right" | "end" => 1.0,
                    _ => 0.0,
                } * g.size().x;
                let dy = match baseline.as_str() {
                    "top" | "hanging" => 0.0,
                    "middle" => 0.5 * g.size().y,
                    "bottom" | "ideographic" => g.size().y,
                    _ => g
                        .rows
                        .first()
                        .map_or(0.8 * g.size().y, |r| r.row.glyphs.first().map_or(0.8 * g.size().y, |g| g.pos.y)),
                };
                let angle = angle.filter(|a| a.is_finite()).unwrap_or(0.0);
                let (s, k) = angle.sin_cos();
                let pos = at([x, y]) - vec2(dx * k - dy * s, dx * s + dy * k);
                p.add(egui::epaint::TextShape::new(pos, g, c).with_angle(angle));
            }
        }
    }
}

/// Fill the outline `pts`. Shapes that aren't convex are cut into triangles, while `work`
/// lasts.
fn fill(p: &Painter, mut pts: Vec<Pos2>, color: Color32, work: &mut usize) {
    pts.dedup_by(|a, b| (*a - *b).length_sq() < 1e-6);
    while pts.len() > 1 && (pts[0] - pts[pts.len() - 1]).length_sq() < 1e-6 {
        pts.pop();
    }
    if pts.len() < 3 {
        return;
    }
    if convex(&pts) {
        p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        return;
    }
    let triangles = triangles(&pts, work);
    let mut mesh = egui::Mesh::default();
    for &q in &pts {
        mesh.colored_vertex(q, color);
    }
    for [a, b, c] in triangles {
        mesh.add_triangle(a as u32, b as u32, c as u32);
    }
    p.add(Shape::mesh(mesh));
    // A mesh's edge is jagged: a thin line along it smooths it (not under a see-through
    // color, where it would show).
    if color.is_opaque() {
        p.add(Shape::closed_line(pts, Stroke::new(0.7, color)));
    }
}

fn cross(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

/// Whether the outline turns one way only, and once around.
fn convex(p: &[Pos2]) -> bool {
    let n = p.len();
    let (mut left, mut right, mut turned) = (false, false, 0.0);
    for i in 0..n {
        let (a, b) = (p[(i + 1) % n] - p[i], p[(i + 2) % n] - p[(i + 1) % n]);
        let c = a.x * b.y - a.y * b.x;
        // (a hair's bend either way is a straight line's rounding)
        let e = 1e-4 * a.length() * b.length();
        left |= c > e;
        right |= c < -e;
        turned += c.atan2(a.x * b.x + a.y * b.y).abs();
    }
    !(left && right) && turned < std::f32::consts::TAU * 1.01
}

/// The outline cut into triangles, by its ears (Meisters 1975): as many as `work` allows.
fn triangles(p: &[Pos2], work: &mut usize) -> Vec<[usize; 3]> {
    let area: f32 = (0..p.len()).map(|i| cross(pos2(0.0, 0.0), p[i], p[(i + 1) % p.len()])).sum();
    let way = if area < 0.0 { -1.0 } else { 1.0 };
    let mut left: Vec<usize> = (0..p.len()).collect();
    let mut out = Vec::with_capacity(p.len());
    let (mut i, mut tried) = (0, 0);
    while left.len() > 3 {
        let n = left.len();
        let [a, b, c] = [left[i % n], left[(i + 1) % n], left[(i + 2) % n]];
        if *work < n {
            return out;
        }
        *work -= n;
        let turn = cross(p[a], p[b], p[c]) * way;
        // An ear: a corner pointing out, with no other point in it. If none is left (an
        // outline that crosses itself), any corner will do.
        let ear = turn > 0.0
            && !left.iter().any(|&k| {
                let q = p[k];
                ![p[a], p[b], p[c]].contains(&q)
                    && cross(p[a], p[b], q) * way >= 0.0
                    && cross(p[b], p[c], q) * way >= 0.0
                    && cross(p[c], p[a], q) * way >= 0.0
            });
        if ear || turn == 0.0 || tried > n {
            if turn != 0.0 {
                out.push([a, b, c]);
            }
            left.remove((i + 1) % n);
            tried = 0;
        } else {
            i += 1;
            tried += 1;
        }
        i %= left.len();
    }
    out.push([left[0], left[1], left[2]]);
    out
}

/// A color as a canvas takes it: `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(…)`, `rgba(…)`, or one
/// of the common names.
fn color(s: &str) -> Option<Color32> {
    let s = s.trim().to_ascii_lowercase();
    let s = s.as_str();
    if let Some(h) = s.strip_prefix('#') {
        let d: Vec<u8> = h.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        let two = |i: usize| d[i] * 16 + d[i + 1];
        return match d.len() {
            3 => Some(Color32::from_rgb(d[0] * 17, d[1] * 17, d[2] * 17)),
            6 => Some(Color32::from_rgb(two(0), two(2), two(4))),
            8 => Some(Color32::from_rgba_unmultiplied(two(0), two(2), two(4), two(6))),
            _ => None,
        };
    }
    if let Some(v) = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb(")).and_then(|s| s.strip_suffix(')')) {
        let v: Vec<f32> = v.split(',').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
        // (`as` keeps a color's number from 0 to 255)
        return match v[..] {
            [r, g, b] => Some(Color32::from_rgb(r as u8, g as u8, b as u8)),
            [r, g, b, a] => Some(Color32::from_rgba_unmultiplied(r as u8, g as u8, b as u8, (a * 255.0) as u8)),
            _ => None,
        };
    }
    Some(match s {
        "white" => Color32::WHITE,
        "black" => Color32::BLACK,
        "gray" | "grey" => Color32::from_rgb(128, 128, 128),
        "red" => Color32::from_rgb(255, 0, 0),
        "green" => Color32::from_rgb(0, 128, 0),
        "lime" => Color32::from_rgb(0, 255, 0),
        "blue" => Color32::from_rgb(0, 0, 255),
        "yellow" => Color32::from_rgb(255, 255, 0),
        "orange" => Color32::from_rgb(255, 165, 0),
        "cyan" => Color32::from_rgb(0, 255, 255),
        "magenta" => Color32::from_rgb(255, 0, 255),
        "transparent" => Color32::TRANSPARENT,
        _ => return None,
    })
}

/// Scripts to start from: (name, what it draws, the script).
pub const EXAMPLES: [(&str, &str, &str); 4] = [
    ("Dial", "A round gauge with a needle, for any field", include_str!("scripts/dial.js")),
    ("Attitude", "An attitude indicator: roll and pitch", include_str!("scripts/attitude.js")),
    ("Bar", "A field's value as a bar that fills", include_str!("scripts/bar.js")),
    ("Time", "The time, in a format of your own", include_str!("scripts/time.js")),
];
/// Two of them, in it.
pub const ATTITUDE: usize = 1;
pub const CLOCK: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_of<'a>(hud: &'a crate::hud::HudData, field: &'a dyn Fn(&str) -> Option<Field>) -> Frame<'a> {
        Frame { t: 10.0, offset: 100.0, time: "00:10", utc: Some(1e9), hud, field }
    }

    /// A field that climbs by 2 a second, on a timeline 100 s after the log's.
    fn ramp(_: &str) -> Option<Field> {
        let time: Vec<f64> = (0..200).map(|i| 100.0 + i as f64 * 0.5).collect();
        let values: Vec<f64> = (0..200).map(f64::from).collect();
        let stats = crate::util::RangeStats::new(&values);
        let series = crate::state::CachedSeries { time, values, min: 0.0, max: 199.0, unit: Some("m".into()), stats };
        Some(Field { series: Arc::new(series), names: None })
    }

    fn drawn(code: &str) -> Result<Vec<Drawn>, String> {
        let hud = crate::hud::HudData { att: Some((10.0, -5.0, 370.0)), ..Default::default() };
        let p = program(code, &Options::new());
        if let Some(e) = &p.error {
            return Err(e.clone());
        }
        frame(code, &Options::new(), &p, &frame_of(&hud, &ramp), [200.0, 100.0]).map_err(|e| e.0)
    }

    fn texts(code: &str) -> Vec<String> {
        drawn(code)
            .unwrap()
            .into_iter()
            .filter_map(|d| if let Drawn::Text { text, .. } = d { Some(text) } else { None })
            .collect()
    }

    #[test]
    fn a_script_reads_its_fields_and_the_state() {
        let code = r#"
            const f = field("A.B"), again = field("A.B");
            function draw(ctx, now) {
                for (const v of [f.at(now.t), f.at(), f.smooth(10.25), again.text(), f.unit, f.max, f.range(1, 2).length,
                                 f.at(-1), now.time, now.roll, now.heading, now.volts, new Date(now.utc).getUTCFullYear(),
                                 ctx.width, Date.now() === now.utc])
                    ctx.fillText(v, 0, 0);
            }"#;
        assert_eq!(program(code, &Options::new()).fields, ["A.B"]);
        let want =
            ["20", "20", "20.5", "20 m", "m", "199", "3", "NaN", "00:10", "10", "10", "null", "2001", "200", "true"];
        assert_eq!(texts(code), want);
    }

    /// Options are the script's, unless the user set them to a value of the same kind.
    #[test]
    fn options_are_values_not_code() {
        let code = r##"const a = option("A", 1), b = option("B", "x"), c = option("C", "#102030");
            function draw(ctx) { ctx.fillText(a + "|" + b, 0, 0); }"##;
        let hostile = r#"");throw new Error("run");("#;
        let set = Options::from([("A".into(), Value::Text("2".into())), ("B".into(), Value::Text(hostile.into()))]);
        let p = program(code, &set);
        assert_eq!(p.error, None);
        assert_eq!(p.options[0], ("A".to_string(), Value::Number(1.0)));
        assert_eq!((p.options[1].1.color(), p.options[2].1.color()), (None, Some([16, 32, 48])));
        let r = frame(code, &set, &p, &frame_of(&Default::default(), &ramp), [1.0, 1.0]).unwrap();
        assert!(matches!(&r[0], Drawn::Text { text, .. } if *text == format!("1|{hostile}")), "{r:?}");
    }

    /// The whole of what a script can name: the language, and field and option. Something new
    /// here (from the engine, or from Strake) is to be thought about before it is added.
    #[test]
    fn a_script_reaches_nothing_else() {
        let code = r#"function draw(ctx) {
            ctx.fillText(Object.getOwnPropertyNames(globalThis).sort().join(" "), 0, 0);
        }"#;
        let known = "AggregateError Array AsyncDisposableStack BigInt Boolean Date DisposableStack Error EvalError \
            Function Infinity InternalError Iterator JSON Map Math NaN Number Object Promise RangeError ReferenceError \
            Reflect Set String SuppressedError Symbol SyntaxError TypeError URIError WeakMap WeakSet decodeURI \
            decodeURIComponent draw encodeURI encodeURIComponent escape eval field globalThis isFinite isNaN option \
            parseFloat parseInt queueMicrotask undefined unescape";
        let known: Vec<&str> = known.split_whitespace().collect();
        let has = texts(code).remove(0);
        for g in has.split(' ') {
            assert!(known.contains(&g), "a script can reach {g}");
        }
        // No module can be loaded, and the host's own functions aren't to be had.
        assert!(drawn("import 'fs'; function draw() {}").is_err());
        assert_eq!(
            texts("let r = 'no'; import('fs').then(() => (r = 'yes')); function draw(c) { c.fillText(r, 0, 0) }"),
            ["no"]
        );
        assert_eq!(texts("function draw(c) { c.fillText(typeof host, 0, 0) }"), ["undefined"]);
        assert!(drawn("function draw() { field('X.Y') }").is_err_and(|e| e.contains("top of the script")));
    }

    /// Scripts that loop, recurse, use up memory or draw without end are stopped, with an
    /// error, and soon.
    #[test]
    fn hostile_scripts_are_stopped() {
        let top = [
            "while (true) {}",
            "while (true) { try { while (true) {} } catch (e) {} }",
            "function f() { f(); } f();",
            "const a = []; while (true) a.push('x'.repeat(1000) + a.length);",
            "new Array(4e9).fill(1);",
            "'x'.repeat(1e9);",
            "let b = 2n; while (true) b = b * b;",
            "let a = []; for (let i = 0; i < 1e5; i++) a = [a]; JSON.stringify(a);",
            "Object.defineProperty(Object.prototype, 'x', { get() { return this.x; } }); ({}).x;",
            "throw { toString() { while (true) {} } };",
            "throw null;",
            "const e = new Error('a'); Object.defineProperty(e, 'message', { get() { while (true) {} } }); throw e;",
            "[3, 2, 1].sort(() => { while (true) {} });",
            "for (let i = 0; ; i++) field('A.B' + i);",
            "for (let i = 0; ; i++) option('A' + i, 1);",
            "const a = 1; let a = 2;",
            "/(a+)+$/.test('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab');",
        ];
        let draws = [
            "while (true) {}",
            "while (true) ctx.fillText('x', 0, 0);",
            "for (let i = 0; i < 6000; i++) ctx.fillRect(0, 0, 1, 1);",
            "ctx.fillText('x'.repeat(30000), 0, 0);",
            "for (let i = 0; i < 60000; i++) ctx.lineTo(i, i % 7); ctx.stroke();",
        ];
        let draws = draws.map(|d| format!("function draw(ctx) {{ {d} }}"));
        let tops = top.map(|t| format!("function draw() {{}}\n{t}"));
        for code in tops.iter().chain(&draws) {
            let start = std::time::Instant::now();
            let r = drawn(code);
            assert!(r.is_err(), "{code}: {r:?}");
            assert!(start.elapsed().as_secs() < 5, "{code}: took {:?}", start.elapsed());
        }
        assert_eq!(drawn(&tops[0]).unwrap_err(), "stopped: it does too much work (an endless loop?)");
        // Promises never settle: nothing runs once draw() has returned. And they are there:
        // without them, an async function would abort the process.
        assert!(drawn("async function f() { await 1; while (true) {} } f(); function draw() { f(); }").is_ok());
    }

    /// Memory running out anywhere (in the engine's own setting up, the prelude, the script,
    /// or the answer) is an error, not the end of the process.
    #[test]
    fn memory_can_run_out_anywhere() {
        let code = "const a = []; class A { #x = [1, 2]; async f() { await this; } } \
            function draw(ctx) { for (let i = 0; i < 300; i++) { a.push(new A(), [i], 'x' + i, new Map([[i, a]])); \
            new A().f(); ctx.fillText('x' + i, 0, 0); } }";
        let mut worked = 0;
        for kb in (40..1200).step_by(3) {
            let r = run_in(kb << 10, code, Rc::new(Host::default()), |ctx, call| {
                let draw = draw_function(ctx)?;
                let now = now(ctx, &frame_of(&Default::default(), &ramp)).catch(ctx).map_err(said)?;
                call.call::<_, String>((draw, 1, 1, now)).catch(ctx).map_err(said)
            });
            worked += r.is_ok() as u32;
        }
        assert!(worked > 0 && worked < 387, "some of them ran out, some didn't: {worked}");
    }

    /// Whatever a script makes of the prelude's own tools, what comes out is checked.
    #[test]
    fn what_a_script_hands_back_is_checked() {
        for out in ["", "null", "{}", "[1]", r#"[{"op":"exec"}]"#, r#"[{"op":"fill","points":[[1]],"color":"red"}]"#] {
            assert!(checked(out).is_err(), "{out}");
        }
        let odd = r#"[{"op":"line","points":[[1e30,1],[1e300,2],[-1e30,3]],"closed":false,"width":1e300,"color":"x","alpha":null},
            {"op":"text","text":"a\u0000\nb","x":1e300,"y":2,"size":1e300,"angle":1e300,"align":"","baseline":"","color":"","alpha":9}]"#;
        let mut d = checked(odd).unwrap();
        assert!(matches!(&d[0], Drawn::Line { points, .. } if *points == [[1e5, 1.0], [-1e5, 3.0]]), "{d:?}");
        assert!(matches!(&d[1], Drawn::Text { text, x, .. } if text == "ab" && *x == 0.0), "{d:?}");
        let mut o = crate::raster::Offscreen::new(50, 50, 1.0);
        let r = o.rect();
        o.frame(|p| paint(p, r, std::mem::take(&mut d)));
        // Built-ins replaced: the script's own drawing suffers, nothing else.
        let _ = drawn("Array.prototype.push = () => { throw 1 }; function draw(c) { c.fillRect(0, 0, 1, 1) }");
        let _ = drawn("Object.prototype.toJSON = () => '[]'; function draw(c) { c.fillRect(0, 0, 1, 1) }");
    }

    /// Each frame starts anew, and draws the same each time.
    #[test]
    fn frames_are_drawn_alike() {
        let code = "let n = 0; function draw(c) { n++; c.fillText(n + ' ' + Math.random(), 0, 0); }";
        let first = texts(code);
        assert!(first[0].starts_with("1 0."), "{first:?}");
        assert_eq!(texts(code), first);
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(drawn("function draw() {\n\n  nope();\n}").unwrap_err(), "line 3: nope is not defined");
        assert!(drawn("function draw( {").unwrap_err().starts_with("line 1: "));
        assert_eq!(drawn("let x = 1").unwrap_err(), "it has no function draw(ctx, now)");
        assert_eq!(drawn("throw 'mine'").unwrap_err(), "mine");
    }

    #[test]
    fn a_script_is_allowed_by_its_text() {
        let mut a = Allowed::default();
        assert!(!a.has("x"));
        a.allow("x");
        assert!(a.has("x") && !a.has("x "));
        for i in 0..Allowed::KEPT {
            a.allow(&i.to_string());
        }
        assert!(!a.has("x") && a.has("0") && a.0.len() == Allowed::KEPT);
    }

    /// The examples draw something, inside their boxes.
    #[test]
    fn the_examples_draw() {
        let hud = crate::hud::HudData { att: Some((20.0, 5.0, 90.0)), ..Default::default() };
        for (name, _, code) in EXAMPLES {
            assert!(
                drawn(code).unwrap_or_else(|e| panic!("{name}: {e}")).len() > (if name == "Time" { 0 } else { 3 }),
                "{name}"
            );
            let mut o = crate::raster::Offscreen::new(200, 200, 1.0);
            let r = o.rect();
            o.frame(|p| draw(p, r.shrink(10.0), code, &Options::new(), &frame_of(&hud, &ramp)));
            assert_eq!(program(code, &Options::new()).problem(), None, "{name}");
            let ink = o.canvas.rgba.chunks(4).filter(|p| p[3] > 0).count();
            assert!(ink > (if name == "Time" { 500 } else { 5_000 }), "{name}: {ink} pixels");
        }
        let format = "{HH}h{m}m{SS}.{mmm} {TotalS} {YYYY}-{MO}-{DD} {dHH}:{dMM}:{dSS} {?}";
        let set = Options::from([("Format".into(), Value::Text(format.into()))]);
        let code = EXAMPLES[CLOCK].2;
        let f = Frame { t: 3725.25, ..frame_of(&hud, &ramp) };
        let d = frame(code, &set, &program(code, &set), &f, [100.0, 20.0]).unwrap();
        let want = "01h2m05.250 3725.250 2001-09-09 01:46:40 {?}";
        assert!(matches!(&d[0], Drawn::Text { text, .. } if text == want), "{d:?}");
    }

    /// No clock: every way to ask for the time now gives the frame's.
    #[test]
    fn the_time_now_is_the_frames() {
        let code = "const top = new Date().getTime(); function draw(c, now) { \
            for (const d of [new Date(), new (new Date(0).constructor)(), new (class extends Date {})()]) \
                c.fillText(d.getTime() === now.utc && d instanceof Date, 0, 0); \
            c.fillText(Date() === new Date(now.utc).toString(), 0, 0); \
            c.fillText([top, new Date(5).getTime(), Date.UTC(1970, 0, 2), new Date(1970, 0).getFullYear()], 0, 0); }";
        assert_eq!(texts(code), ["true", "true", "true", "true", "NaN,5,86400000,1970"]);
    }

    /// Once a script is stopped its reason stays, whatever frames under way on other threads
    /// come to.
    #[test]
    fn why_a_script_was_stopped_is_kept() {
        let code = "function draw(c, now) { while (now.t > 10) {} c.fillRect(0, 0, 1, 1); }";
        let (hud, set) = (Default::default(), Options::new());
        let mut o = crate::raster::Offscreen::new(50, 50, 1.0);
        let r = o.rect();
        o.frame(|p| draw(p, r, code, &set, &Frame { t: 11.0, ..frame_of(&hud, &ramp) }));
        let p = program(code, &set);
        *p.failed.lock().unwrap() = None; // (a frame begun before it that went well)
        assert!(p.problem().is_some_and(|e| e.starts_with("stopped: ")), "{:?}", p.problem());
        o.frame(|p| draw(p, r, code, &set, &frame_of(&hud, &ramp)));
        assert!(p.problem().is_some(), "not run again");
    }

    /// Curves start where the path is, placed as it was then; a path goes on from the start
    /// of one closed.
    #[test]
    fn curves_start_where_the_path_is() {
        let points = |path: &str| -> Vec<[f32; 2]> {
            let code = format!("function draw(c) {{ {path} c.stroke(); }}");
            match drawn(&code).unwrap().pop() {
                Some(Drawn::Line { points, .. }) => points,
                d => panic!("{d:?}"),
            }
        };
        let p = points("c.moveTo(10, 10); c.translate(50, 0); c.quadraticCurveTo(0, 0, 0, 10);");
        assert_eq!((p[0], p[24]), ([10.0, 10.0], [50.0, 10.0]));
        assert!(p[1][0] > 10.0 && p[1][0] < 20.0, "on from where it was: {:?}", p[1]);
        // With no path, it starts at its first control point.
        let p = points("c.moveTo(90, 90); c.lineTo(95, 95); c.beginPath(); c.bezierCurveTo(1, 2, 3, 4, 5, 6);");
        assert_eq!((p[0], p[32]), ([1.0, 2.0], [5.0, 6.0]));
        assert_eq!(points("c.rect(1, 2, 3, 4); c.lineTo(9, 9);"), [[1.0, 2.0], [9.0, 9.0]]);
    }

    #[test]
    fn colors_are_read_in_any_case() {
        assert_eq!(color(" Red "), color("#FF0000"));
        assert_eq!(color("RGB(1, 2, 3)"), Some(Color32::from_rgb(1, 2, 3)));
        assert_eq!(color("Rgba(255,255,255,1)"), color("WHITE"));
        assert_eq!(color("nope"), None);
    }

    /// Outlines that aren't convex are filled whole, once.
    #[test]
    fn shapes_are_cut_into_triangles() {
        let star: Vec<Pos2> = (0..10)
            .map(|i| {
                let (a, r) = (i as f32 * std::f32::consts::PI / 5.0, if i % 2 == 0 { 10.0 } else { 4.0 });
                pos2(r * a.cos(), r * a.sin())
            })
            .collect();
        let l = [(0., 0.), (4., 0.), (4., 1.), (1., 1.), (1., 4.), (0., 4.)].map(|(x, y)| pos2(x, y)).to_vec();
        let area =
            |p: &[Pos2]| ((0..p.len()).map(|i| cross(Pos2::ZERO, p[i], p[(i + 1) % p.len()])).sum::<f32>() / 2.0).abs();
        for mut p in [star, l] {
            assert!(!convex(&p));
            for _ in 0..2 {
                let ts = triangles(&p, &mut 1_000_000);
                let sum: f32 = ts.iter().map(|t| area(&t.map(|i| p[i]))).sum();
                assert!((sum - area(&p)).abs() < 1e-3, "{sum} of {}", area(&p));
                p.reverse();
            }
        }
        let square = [(0., 0.), (1., 0.), (1., 1.), (0., 1.)].map(|(x, y)| pos2(x, y));
        assert!(convex(&square));
        // One that crosses itself, and too much work, end.
        let bow = [(0., 0.), (4., 4.), (4., 0.), (0., 4.), (2., 9.)].map(|(x, y)| pos2(x, y));
        assert!(triangles(&bow, &mut 1_000_000).len() <= 3);
        assert!(triangles(&bow, &mut 3).is_empty());
    }
}
