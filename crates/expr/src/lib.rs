//! MAVExplorer-style expressions over log fields, e.g.
//! `degrees(atan2(GPS.VZ, GPS.Spd))`, `ATT.DesRoll-ATT.Roll`, `sqrt(IMU[1].AccX**2+IMU[1].AccY**2)`.
//!
//! Evaluation is vectorized. The time base is that of the first field referenced;
//! other fields are resampled onto it by zero-order hold.

use logcore::Log;

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    /// Message (possibly with instance, e.g. `GPS[1]`) and field.
    Field(String, String),
    Unary(UnaryOp, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnaryOp {
    /// `-x`
    Neg,
    /// `!x`: 1 where x is 0, else 0.
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub struct Series {
    pub time: Vec<f64>,
    pub values: Vec<f64>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum Error {
    #[error("parse error at {pos}: {msg}")]
    Parse { pos: usize, msg: String },
    #[error("unknown field {0}")]
    UnknownField(String),
    #[error("unknown function {0}")]
    UnknownFunction(String),
    #[error("{0}: wrong number of arguments")]
    Arity(String),
    #[error("{0}")]
    InvalidArg(String),
    #[error("expression references no log fields")]
    NoTimeBase,
}

// ---------------------------------------------------------------- lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

fn lex(s: &str) -> Result<Vec<(usize, Tok)>, Error> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c.is_ascii_digit() || (c == '.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            while i < b.len() && ((b[i] as char).is_ascii_digit() || b[i] == b'.') {
                i += 1;
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let save = i;
                i += 1;
                if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                    i += 1;
                }
                if i < b.len() && b[i].is_ascii_digit() {
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            let v = s[start..i].parse().map_err(|_| Error::Parse { pos: start, msg: "bad number".into() })?;
            out.push((start, Tok::Num(v)));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            // identifiers may contain dots and [n] instance suffixes: GPS[1].Spd
            while i < b.len() {
                let d = b[i] as char;
                if d.is_ascii_alphanumeric() || d == '_' || d == '.' {
                    i += 1;
                } else if d == '[' {
                    let close = s[i..].find(']').ok_or(Error::Parse { pos: i, msg: "unclosed [".into() })?;
                    i += close + 1;
                } else {
                    break;
                }
            }
            out.push((start, Tok::Ident(s[start..i].to_string())));
            continue;
        }
        let two = s.get(i..i + 2).unwrap_or("");
        let op2 = ["**", "<=", ">=", "==", "!=", "&&", "||"].into_iter().find(|o| *o == two);
        if let Some(o) = op2 {
            out.push((start, Tok::Op(o)));
            i += 2;
            continue;
        }
        let t = match c {
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            ',' => Tok::Comma,
            '+' => Tok::Op("+"),
            '-' => Tok::Op("-"),
            '*' => Tok::Op("*"),
            '/' => Tok::Op("/"),
            '%' => Tok::Op("%"),
            '^' => Tok::Op("**"),
            '<' => Tok::Op("<"),
            '>' => Tok::Op(">"),
            '!' => Tok::Op("!"),
            _ => {
                // Name the whole character, not its first byte read as Latin-1.
                let ch = s.get(i..).and_then(|r| r.chars().next()).unwrap_or(c);
                return Err(Error::Parse { pos: i, msg: format!("unexpected '{ch}'") });
            }
        };
        out.push((start, t));
        i += 1;
    }
    Ok(out)
}

// ---------------------------------------------------------------- parser (Pratt)

struct Parser {
    toks: Vec<(usize, Tok)>,
    i: usize,
    len: usize,
    /// Current nesting of `expr` calls.
    depth: usize,
    /// The message a bare field name (`Status`) belongs to, if any.
    default_msg: Option<String>,
}

fn binop(op: &str) -> Option<(BinOp, u8, bool)> {
    // (op, precedence, right-assoc)
    Some(match op {
        "||" => (BinOp::Or, 1, false),
        "&&" => (BinOp::And, 2, false),
        "==" => (BinOp::Eq, 3, false),
        "!=" => (BinOp::Ne, 3, false),
        "<" => (BinOp::Lt, 4, false),
        "<=" => (BinOp::Le, 4, false),
        ">" => (BinOp::Gt, 4, false),
        ">=" => (BinOp::Ge, 4, false),
        "+" => (BinOp::Add, 5, false),
        "-" => (BinOp::Sub, 5, false),
        "*" => (BinOp::Mul, 6, false),
        "/" => (BinOp::Div, 6, false),
        "%" => (BinOp::Mod, 6, false),
        "**" => (BinOp::Pow, 8, true),
        _ => return None,
    })
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i).map(|t| &t.1)
    }
    fn pos(&self) -> usize {
        self.toks.get(self.i).map(|t| t.0).unwrap_or(self.len)
    }
    fn err<T>(&self, msg: &str) -> Result<T, Error> {
        Err(Error::Parse { pos: self.pos(), msg: msg.into() })
    }
    fn expr(&mut self, min_prec: u8) -> Result<Expr, Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("nested too deeply");
        }
        let r = self.expr_inner(min_prec);
        self.depth -= 1;
        r
    }
    fn expr_inner(&mut self, min_prec: u8) -> Result<Expr, Error> {
        let mut lhs = self.atom()?;
        while let Some(Tok::Op(o)) = self.peek() {
            let Some((op, prec, right)) = binop(o) else { break };
            if prec < min_prec {
                break;
            }
            self.i += 1;
            let rhs = self.expr(if right { prec } else { prec + 1 })?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }
    fn atom(&mut self) -> Result<Expr, Error> {
        let Some(t) = self.peek().cloned() else { return self.err("unexpected end") };
        self.i += 1;
        match t {
            Tok::Num(v) => Ok(Expr::Num(v)),
            Tok::Op("-") => Ok(Expr::Unary(UnaryOp::Neg, Box::new(self.expr(7)?))),
            Tok::Op("+") => self.expr(7),
            Tok::Op("!") => Ok(Expr::Unary(UnaryOp::Not, Box::new(self.expr(7)?))),
            Tok::LParen => {
                let e = self.expr(0)?;
                if self.peek() != Some(&Tok::RParen) {
                    return self.err("expected )");
                }
                self.i += 1;
                Ok(e)
            }
            Tok::Ident(name) => {
                if self.peek() == Some(&Tok::LParen) {
                    self.i += 1;
                    let mut args = Vec::new();
                    if self.peek() != Some(&Tok::RParen) {
                        loop {
                            args.push(self.expr(0)?);
                            match self.peek() {
                                Some(Tok::Comma) => self.i += 1,
                                Some(Tok::RParen) => break,
                                _ => return self.err("expected , or )"),
                            }
                        }
                    }
                    self.i += 1;
                    return Ok(Expr::Call(name, args));
                }
                match name.as_str() {
                    "pi" | "PI" => return Ok(Expr::Num(std::f64::consts::PI)),
                    "e" => return Ok(Expr::Num(std::f64::consts::E)),
                    _ => {}
                }
                match (name.rsplit_once('.'), &self.default_msg) {
                    (Some((m, f)), _) if !m.is_empty() && !f.is_empty() => {
                        Ok(Expr::Field(m.to_string(), f.to_string()))
                    }
                    (None, Some(m)) => Ok(Expr::Field(m.clone(), name)),
                    _ => Err(Error::UnknownField(name)),
                }
            }
            _ => {
                self.i -= 1;
                self.err("unexpected token")
            }
        }
    }
}

/// Limits that keep parsing, evaluating and dropping an expression within the stack:
/// nesting (parentheses, calls, unary signs, `**` chains) and length (which bounds a long
/// chain like `a + a + …`, whose tree grows one level per operator).
const MAX_DEPTH: usize = 100;
const MAX_TOKENS: usize = 1000;

pub fn parse(s: &str) -> Result<Expr, Error> {
    parse_with(s, None)
}

/// Parse with bare field names (`Status < 3`) read as fields of message `msg`
/// (`GPS.Status < 3`); `MSG.Field` names still work.
pub fn parse_in(s: &str, msg: &str) -> Result<Expr, Error> {
    parse_with(s, Some(msg.to_string()))
}

fn parse_with(s: &str, default_msg: Option<String>) -> Result<Expr, Error> {
    let toks = lex(s)?;
    if toks.len() > MAX_TOKENS {
        return Err(Error::Parse { pos: 0, msg: format!("expression too long (over {MAX_TOKENS} tokens)") });
    }
    let mut p = Parser { toks, i: 0, len: s.len(), depth: 0, default_msg };
    let e = p.expr(0)?;
    if p.i != p.toks.len() {
        return p.err("unexpected trailing input");
    }
    Ok(e)
}

impl Expr {
    /// All `MSG.Field` references in order of appearance.
    pub fn fields(&self) -> Vec<(String, String)> {
        let mut v = Vec::new();
        self.collect_fields(&mut v);
        v
    }
    /// Whether every function called is one `eval` knows (`FUNCTIONS`).
    pub fn functions_known(&self) -> bool {
        match self {
            Expr::Call(name, args) => {
                FUNCTIONS.iter().any(|f| f.name == name) && args.iter().all(Expr::functions_known)
            }
            Expr::Unary(_, e) => e.functions_known(),
            Expr::Bin(_, a, b) => a.functions_known() && b.functions_known(),
            Expr::Num(_) | Expr::Field(..) => true,
        }
    }
    fn collect_fields(&self, v: &mut Vec<(String, String)>) {
        match self {
            Expr::Field(m, f) => v.push((m.clone(), f.clone())),
            Expr::Unary(_, e) => e.collect_fields(v),
            Expr::Bin(_, a, b) => {
                a.collect_fields(v);
                b.collect_fields(v);
            }
            Expr::Call(_, a) => a.iter().for_each(|e| e.collect_fields(v)),
            Expr::Num(_) => {}
        }
    }
}

// ---------------------------------------------------------------- evaluation

enum Val {
    Scalar(f64),
    Vec(Vec<f64>),
}

impl Val {
    fn into_vec(self, n: usize) -> Vec<f64> {
        match self {
            Val::Scalar(s) => vec![s; n],
            Val::Vec(v) => v,
        }
    }
    fn map(self, f: impl Fn(f64) -> f64) -> Val {
        match self {
            Val::Scalar(s) => Val::Scalar(f(s)),
            Val::Vec(mut v) => {
                v.iter_mut().for_each(|x| *x = f(*x));
                Val::Vec(v)
            }
        }
    }
    fn zip(self, o: Val, f: impl Fn(f64, f64) -> f64) -> Val {
        match (self, o) {
            (Val::Scalar(a), Val::Scalar(b)) => Val::Scalar(f(a, b)),
            (Val::Vec(mut a), Val::Scalar(b)) => {
                a.iter_mut().for_each(|x| *x = f(*x, b));
                Val::Vec(a)
            }
            (Val::Scalar(a), Val::Vec(mut b)) => {
                b.iter_mut().for_each(|x| *x = f(a, *x));
                Val::Vec(b)
            }
            (Val::Vec(mut a), Val::Vec(b)) => {
                a.iter_mut().zip(b).for_each(|(x, y)| *x = f(*x, y));
                Val::Vec(a)
            }
        }
    }
}

/// Zero-order-hold resample of (t, v) onto `base` (both in time order): each base time
/// gets the last value at or before it, and NaN before the first sample (no value yet).
pub fn resample(t: &[f64], v: &[f64], base: &[f64]) -> Vec<f64> {
    let n = t.len().min(v.len());
    if n == 0 {
        return vec![f64::NAN; base.len()];
    }
    let mut out = Vec::with_capacity(base.len());
    let mut j = 0;
    for &bt in base {
        while j + 1 < n && t[j + 1] <= bt {
            j += 1;
        }
        out.push(if bt >= t[0] { v[j] } else { f64::NAN });
    }
    out
}

pub fn wrap_180(x: f64) -> f64 {
    let r = (x + 180.0).rem_euclid(360.0) - 180.0;
    if r == -180.0 {
        180.0
    } else {
        r
    }
}

struct Ctx<'a> {
    log: &'a Log,
    time: &'a [f64],
}

impl Ctx<'_> {
    fn eval(&self, e: &Expr) -> Result<Val, Error> {
        Ok(match e {
            Expr::Num(v) => Val::Scalar(*v),
            Expr::Field(m, f) => {
                let path = format!("{m}.{f}");
                let (t, v) = self.log.field(&path).ok_or(Error::UnknownField(path))?;
                if t.time.as_ptr() == self.time.as_ptr() && t.time.len() == self.time.len() && v.len() == t.time.len() {
                    Val::Vec(v.to_vec())
                } else {
                    Val::Vec(resample(&t.time, &v, self.time))
                }
            }
            Expr::Unary(UnaryOp::Neg, e) => self.eval(e)?.map(|x| -x),
            Expr::Unary(UnaryOp::Not, e) => self.eval(e)?.map(|x| if x.is_nan() { x } else { b(x == 0.0) }),
            Expr::Bin(op, a, bb) => {
                let (a, bb) = (self.eval(a)?, self.eval(bb)?);
                match op {
                    BinOp::Add => a.zip(bb, |x, y| x + y),
                    BinOp::Sub => a.zip(bb, |x, y| x - y),
                    BinOp::Mul => a.zip(bb, |x, y| x * y),
                    BinOp::Div => a.zip(bb, |x, y| x / y),
                    BinOp::Mod => a.zip(bb, |x, y| x.rem_euclid(y)),
                    BinOp::Pow => a.zip(bb, f64::powf),
                    BinOp::Lt => a.zip(bb, |x, y| cmp3(x, y, x < y)),
                    BinOp::Le => a.zip(bb, |x, y| cmp3(x, y, x <= y)),
                    BinOp::Gt => a.zip(bb, |x, y| cmp3(x, y, x > y)),
                    BinOp::Ge => a.zip(bb, |x, y| cmp3(x, y, x >= y)),
                    BinOp::Eq => a.zip(bb, |x, y| cmp3(x, y, x == y)),
                    BinOp::Ne => a.zip(bb, |x, y| cmp3(x, y, x != y)),
                    BinOp::And => a.zip(bb, and3),
                    BinOp::Or => a.zip(bb, or3),
                }
            }
            Expr::Call(name, args) => self.call(name, args)?,
        })
    }

    fn call(&self, name: &str, args: &[Expr]) -> Result<Val, Error> {
        let n = self.time.len();
        let arity = |k: usize| if args.len() == k { Ok(()) } else { Err(Error::Arity(name.to_string())) };
        let unary = |f: fn(f64) -> f64| -> Result<Val, Error> {
            arity(1)?;
            Ok(self.eval(&args[0])?.map(f))
        };
        let binary = |f: fn(f64, f64) -> f64| -> Result<Val, Error> {
            arity(2)?;
            Ok(self.eval(&args[0])?.zip(self.eval(&args[1])?, f))
        };
        match name {
            "abs" => unary(f64::abs),
            "sqrt" => unary(f64::sqrt),
            "sin" => unary(f64::sin),
            "cos" => unary(f64::cos),
            "tan" => unary(f64::tan),
            "asin" => unary(f64::asin),
            "acos" => unary(f64::acos),
            "atan" => unary(f64::atan),
            "exp" => unary(f64::exp),
            "log" | "ln" => unary(f64::ln),
            "log10" => unary(f64::log10),
            "floor" => unary(f64::floor),
            "ceil" => unary(f64::ceil),
            "round" => unary(f64::round),
            // Not f64::signum, which gives 1 for 0 (and -1 for -0).
            "sign" => unary(|x| {
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    x * 0.0
                }
            }),
            "degrees" => unary(f64::to_degrees),
            "radians" => unary(f64::to_radians),
            "wrap_180" => unary(wrap_180),
            "wrap_360" => unary(|x| x.rem_euclid(360.0)),
            // Unit conversions: MAVExplorer's (mavextra.py), with its factors, then strake's own.
            "kmh" => unary(|x| x * 3.6),
            "feet" => unary(|x| x / 0.3048),
            "knots" => unary(|x| x / 0.51444),
            "mph" => unary(|x| x / 0.44704),
            "fahrenheit" => unary(|x| x * 1.8 + 32.0),
            "atan2" => binary(f64::atan2),
            "pow" => binary(f64::powf),
            "min" => binary(f64::min),
            "max" => binary(f64::max),
            "fmod" => binary(|a, b| a % b),
            // MAVExplorer's `set condition`, per series: NaN is a gap that plots, statistics
            // and exports leave out (unlike `x * cond`, which gives zeros).
            "where" => binary(|x, c| if c != 0.0 && !c.is_nan() { x } else { f64::NAN }),
            "hypot" | "mag" => {
                if args.is_empty() {
                    return Err(Error::Arity(name.into()));
                }
                let mut acc = Val::Scalar(0.0);
                for a in args {
                    acc = acc.zip(self.eval(a)?, |s, x| s + x * x);
                }
                Ok(acc.map(f64::sqrt))
            }
            "constrain" | "clamp" => {
                arity(3)?;
                // A gap stays a gap (`f64::max` would make it the lower bound).
                let v = self.eval(&args[0])?.zip(self.eval(&args[1])?, |x, lo| if x.is_nan() { x } else { x.max(lo) });
                Ok(v.zip(self.eval(&args[2])?, |x, hi| if x.is_nan() { x } else { x.min(hi) }))
            }
            // ---- time-series functions
            "delta" => {
                arity(1)?;
                let v = self.eval(&args[0])?.into_vec(n);
                Ok(Val::Vec((0..n).map(|i| if i == 0 { 0.0 } else { v[i] - v[i - 1] }).collect()))
            }
            "diff" => {
                // derivative per second
                arity(1)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let t = self.time;
                Ok(Val::Vec(
                    (0..n)
                        .map(|i| {
                            if i == 0 {
                                0.0
                            } else {
                                let dt = t[i] - t[i - 1];
                                if dt > 0.0 {
                                    (v[i] - v[i - 1]) / dt
                                } else {
                                    0.0
                                }
                            }
                        })
                        .collect(),
                ))
            }
            "integrate" => {
                arity(1)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let t = self.time;
                let mut acc = 0.0;
                Ok(Val::Vec(
                    (0..n)
                        .map(|i| {
                            if i > 0 {
                                // A gap (NaN) or a time step backwards adds nothing, rather
                                // than ending the integral.
                                let area = 0.5 * (v[i] + v[i - 1]) * (t[i] - t[i - 1]);
                                if area.is_finite() && t[i] > t[i - 1] {
                                    acc += area;
                                }
                            }
                            acc
                        })
                        .collect(),
                ))
            }
            "cumsum" => {
                arity(1)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let mut acc = 0.0;
                Ok(Val::Vec(
                    v.iter()
                        .map(|x| {
                            if x.is_finite() {
                                acc += x;
                            }
                            acc
                        })
                        .collect(),
                ))
            }
            "lowpass" => {
                // MAVExplorer semantics: y = factor*y + (1-factor)*x
                arity(2)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(f) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg("lowpass: the factor must be a constant".into()));
                };
                // A missing sample (NaN) stays missing in the output; the filter carries on
                // from its last value instead of restarting.
                let mut y = f64::NAN;
                Ok(Val::Vec(
                    v.iter()
                        .map(|&x| {
                            if !x.is_finite() {
                                return f64::NAN;
                            }
                            y = if y.is_nan() { x } else { f * y + (1.0 - f) * x };
                            y
                        })
                        .collect(),
                ))
            }
            "mavg" | "smooth" => {
                // centered moving average over k samples
                arity(2)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(k) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg(format!("{name}: the window must be a constant")));
                };
                let k = (k.max(1.0) as usize).min(n.max(1));
                // Prefix sums over finite values only, so NaN gaps don't poison the rest. The
                // sums are taken around the first value, so a large constant (an altitude, a
                // time) doesn't swamp small changes in rounding.
                let base = v.iter().copied().find(|x| x.is_finite()).unwrap_or(0.0);
                let mut pre = vec![0.0; n + 1];
                let mut cnt = vec![0usize; n + 1];
                for (i, x) in v.iter().enumerate() {
                    let ok = x.is_finite();
                    pre[i + 1] = pre[i] + if ok { x - base } else { 0.0 };
                    cnt[i + 1] = cnt[i] + ok as usize;
                }
                // Samples i - k/2 ..< i + k - k/2, cut at the ends of the data (narrower at
                // the edges, but still centered on the side that has data).
                Ok(Val::Vec(
                    (0..n)
                        .map(|i| {
                            let lo = i.saturating_sub(k / 2);
                            let hi = (i + k - k / 2).min(n);
                            let c = cnt[hi] - cnt[lo];
                            if c == 0 {
                                f64::NAN
                            } else {
                                base + (pre[hi] - pre[lo]) / c as f64
                            }
                        })
                        .collect(),
                ))
            }
            _ => Err(Error::UnknownFunction(name.to_string())),
        }
    }
}

/// A comparison with NaN as "no data yet": unknown (NaN) when either side is, as `!`, `&&`
/// and `||` treat it, so `where(x, a != 0)` leaves out the samples where `a` has no value.
fn cmp3(x: f64, y: f64, holds: bool) -> f64 {
    if x.is_nan() || y.is_nan() {
        f64::NAN
    } else {
        b(holds)
    }
}

/// `&&` with NaN as "no data yet": false if either side is, unknown (NaN) if that depends on
/// a missing side.
fn and3(x: f64, y: f64) -> f64 {
    if x == 0.0 || y == 0.0 {
        0.0
    } else if x.is_nan() || y.is_nan() {
        f64::NAN
    } else {
        1.0
    }
}

/// `||` with NaN as "no data yet": true if either side is, unknown (NaN) if that depends on
/// a missing side.
fn or3(x: f64, y: f64) -> f64 {
    if (x != 0.0 && !x.is_nan()) || (y != 0.0 && !y.is_nan()) {
        1.0
    } else if x.is_nan() || y.is_nan() {
        f64::NAN
    } else {
        0.0
    }
}

fn b(x: bool) -> f64 {
    if x {
        1.0
    } else {
        0.0
    }
}

/// Evaluate an expression against a log. The result uses the time base of the first field.
pub fn eval(log: &Log, e: &Expr) -> Result<Series, Error> {
    let fields = e.fields();
    let (m, f) = fields.first().ok_or(Error::NoTimeBase)?;
    let path = format!("{m}.{f}");
    let (table, _) = log.field(&path).ok_or(Error::UnknownField(path))?;
    let ctx = Ctx { log, time: &table.time };
    let values = ctx.eval(e)?.into_vec(table.time.len());
    Ok(Series { time: table.time.clone(), values })
}

/// Evaluate an expression at the times `time` (in time order): every field is taken at its
/// last value at or before each, a field sampled at exactly these times as it is.
pub fn eval_on(log: &Log, e: &Expr, time: &[f64]) -> Result<Vec<f64>, Error> {
    Ok(Ctx { log, time }.eval(e)?.into_vec(time.len()))
}

/// A function the expression language provides, for autocomplete and help.
#[derive(Clone, Copy, Debug)]
pub struct FnInfo {
    pub name: &'static str,
    /// Call shape, e.g. `lowpass(x, factor)`.
    pub signature: &'static str,
    pub help: &'static str,
}

const fn f(name: &'static str, signature: &'static str, help: &'static str) -> FnInfo {
    FnInfo { name, signature, help }
}

/// Every function `eval` understands (aliases listed separately). Kept in step with
/// `Ctx::call` by a test.
pub const FUNCTIONS: &[FnInfo] = &[
    f("abs", "abs(x)", "absolute value"),
    f("sqrt", "sqrt(x)", "square root"),
    f("sin", "sin(x)", "sine of x in radians"),
    f("cos", "cos(x)", "cosine of x in radians"),
    f("tan", "tan(x)", "tangent of x in radians"),
    f("asin", "asin(x)", "arcsine, in radians"),
    f("acos", "acos(x)", "arccosine, in radians"),
    f("atan", "atan(x)", "arctangent, in radians"),
    f("atan2", "atan2(y, x)", "angle of (x, y), in radians"),
    f("exp", "exp(x)", "e to the power x"),
    f("log", "log(x)", "natural logarithm (also ln)"),
    f("ln", "ln(x)", "natural logarithm"),
    f("log10", "log10(x)", "base-10 logarithm"),
    f("pow", "pow(x, p)", "x to the power p (also x**p)"),
    f("floor", "floor(x)", "round down"),
    f("ceil", "ceil(x)", "round up"),
    f("round", "round(x)", "round to nearest"),
    f("sign", "sign(x)", "-1, 0 or 1"),
    f("degrees", "degrees(x)", "radians to degrees"),
    f("radians", "radians(x)", "degrees to radians"),
    f("wrap_180", "wrap_180(x)", "wrap angle to -180..180"),
    f("wrap_360", "wrap_360(x)", "wrap angle to 0..360"),
    f("feet", "feet(x)", "meters to feet"),
    f("knots", "knots(x)", "m/s to knots"),
    f("kmh", "kmh(x)", "m/s to km/h"),
    f("mph", "mph(x)", "m/s to miles per hour"),
    f("fahrenheit", "fahrenheit(x)", "°C to °F"),
    f("min", "min(a, b)", "smaller of two"),
    f("max", "max(a, b)", "larger of two"),
    f("fmod", "fmod(a, b)", "remainder of a / b"),
    f("where", "where(x, cond)", "x where cond is true, a gap elsewhere (e.g. where(BAT.Curr, GPS.Status >= 3))"),
    f("hypot", "hypot(a, b, ...)", "vector length sqrt(a² + b² + ...) (also mag)"),
    f("mag", "mag(a, b, ...)", "vector length"),
    f("constrain", "constrain(x, lo, hi)", "clamp x to lo..hi (also clamp)"),
    f("clamp", "clamp(x, lo, hi)", "clamp x to lo..hi"),
    f("diff", "diff(x)", "derivative per second"),
    f("delta", "delta(x)", "change from the previous sample"),
    f("integrate", "integrate(x)", "running integral over time"),
    f("cumsum", "cumsum(x)", "running sum of samples"),
    f("lowpass", "lowpass(x, factor)", "low-pass filter; factor 0..1, higher = smoother"),
    f("mavg", "mavg(x, n)", "centered moving average over n samples (also smooth)"),
    f("smooth", "smooth(x, n)", "centered moving average over n samples"),
];

pub fn eval_str(log: &Log, s: &str) -> Result<Series, Error> {
    eval(log, &parse(s)?)
}

/// Split a MAVExplorer graph spec ("ATT.Roll ATT.DesRoll:2") into expressions,
/// each with a flag for the secondary (right) axis.
pub fn split_graph_spec(spec: &str) -> Vec<(String, bool)> {
    let mut words = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in spec.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = (depth - 1).max(0), // a stray ')' doesn't stop the split
            _ => {}
        }
        if c.is_whitespace() && depth == 0 {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    // Rejoin binary operators written with spaces ("ATT.DesRoll - ATT.Roll").
    // A word that is only an operator, or a word ending in one, continues the expression.
    // "A -B" stays two expressions, as in MAVExplorer.
    let is_op = |w: &str| !w.is_empty() && w.chars().all(|c| "+-*/%^<>=!&|".contains(c));
    let ends_op = |w: &str| w.ends_with(|c: char| "+-*/%^<>=&|,".contains(c)) && !w.ends_with(":2");
    let mut merged: Vec<String> = Vec::new();
    for w in words {
        match merged.last_mut() {
            // "A:2 - B": the axis suffix ends an expression.
            Some(prev) if (is_op(&w) && !prev.ends_with(":2") && !prev.ends_with(":1")) || ends_op(prev) => {
                prev.push(' ');
                prev.push_str(&w);
            }
            _ => merged.push(w),
        }
    }
    merged
        .into_iter()
        .map(|s| match s.strip_suffix(":2") {
            Some(e) => (e.to_string(), true),
            None => (s.strip_suffix(":1").unwrap_or(&s).to_string(), false),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat, MsgTable};

    fn log() -> Log {
        let mut l = Log::new(LogFormat::DataFlashBin);
        let mk = |name: &str, fields: &[(&str, Vec<f64>)], time: Vec<f64>| MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        };
        l.messages.insert(
            "ATT".into(),
            mk("ATT", &[("Roll", vec![1.0, 2.0, 3.0]), ("DesRoll", vec![1.5, 2.5, 2.0])], vec![1.0, 2.0, 3.0]),
        );
        l.messages.insert("GPS[1]".into(), mk("GPS[1]", &[("Spd", vec![10.0, 20.0])], vec![0.5, 2.5]));
        l
    }

    #[test]
    fn unit_conversions_match_mavexplorer() {
        let l = log();
        let v = |e: &str| eval_str(&l, e).unwrap().values[0];
        assert!((v("feet(GPS[1].Spd)") - 32.808_398_950).abs() < 1e-6);
        assert!((v("knots(GPS[1].Spd)") - 10.0 / 0.51444).abs() < 1e-9);
        assert_eq!(v("kmh(GPS[1].Spd)"), 36.0);
        assert!((v("mph(GPS[1].Spd)") - 22.369_362_9).abs() < 1e-6);
        assert_eq!(v("fahrenheit(GPS[1].Spd)"), 50.0);
    }

    #[test]
    fn logic_treats_nan_as_unknown() {
        let n = f64::NAN;
        assert_eq!((and3(n, 0.0), and3(1.0, 1.0)), (0.0, 1.0));
        assert!(and3(n, 1.0).is_nan());
        assert_eq!((or3(n, 2.0), or3(0.0, 0.0)), (1.0, 0.0));
        assert!(or3(n, 0.0).is_nan());
    }

    #[test]
    fn comparisons_and_logic_give_one_or_zero() {
        let l = log();
        let v = |e: &str| eval_str(&l, e).unwrap().values;
        // ATT.Roll is 1, 2, 3 and ATT.DesRoll 1.5, 2.5, 2.
        assert_eq!(v("ATT.Roll < 2"), [1.0, 0.0, 0.0]);
        assert_eq!(v("ATT.Roll <= 2"), [1.0, 1.0, 0.0]);
        assert_eq!(v("ATT.Roll > 2"), [0.0, 0.0, 1.0]);
        assert_eq!(v("ATT.Roll >= 2"), [0.0, 1.0, 1.0]);
        assert_eq!(v("ATT.Roll == 2"), [0.0, 1.0, 0.0]);
        assert_eq!(v("ATT.Roll != 2"), [1.0, 0.0, 1.0]);
        assert_eq!(v("ATT.Roll > ATT.DesRoll"), [0.0, 0.0, 1.0]);
        assert_eq!(v("ATT.Roll > 1 && ATT.Roll < 3"), [0.0, 1.0, 0.0]);
        assert_eq!(v("ATT.Roll < 2 || ATT.Roll > 2"), [1.0, 0.0, 1.0]);
        assert_eq!(v("!(ATT.Roll == 2)"), [1.0, 0.0, 1.0]);
        // Any nonzero value counts as true.
        assert_eq!(v("(ATT.Roll - 2) && 1"), [1.0, 0.0, 1.0]);
        // Arithmetic binds tighter than comparison, and comparison than && and ||.
        assert_eq!(v("ATT.Roll + 1 > 3 || ATT.Roll == 1 && 0"), [0.0, 0.0, 1.0]);
        // A comparison's result is a number that can be scaled.
        assert_eq!(v("(ATT.Roll >= 2) * 10"), [0.0, 10.0, 10.0]);
    }

    #[test]
    fn delta_is_the_change_from_the_last_sample() {
        let l = log();
        let v = |e: &str| eval_str(&l, e).unwrap().values;
        assert_eq!(v("delta(ATT.Roll)"), [0.0, 1.0, 1.0], "the first sample has no change");
        assert_eq!(v("delta(ATT.DesRoll)"), [0.0, 1.0, -0.5]);
        assert!(matches!(eval_str(&l, "delta(5)"), Err(Error::NoTimeBase)), "no field, no samples");
        assert!(eval_str(&l, "delta(ATT.Roll, 2)").is_err(), "one argument");
    }

    #[test]
    fn deep_or_long_expressions_are_refused_not_crashing() {
        let deep = |open: &str, close: &str| format!("{}ATT.Roll{}", open.repeat(50_000), close.repeat(50_000));
        for e in [deep("(", ")"), deep("-", ""), deep("!", ""), deep("abs(", ")"), "ATT.Roll**".repeat(50_000) + "2"] {
            assert!(matches!(parse(&e), Err(Error::Parse { .. })), "{}", &e[..20]);
        }
        let long = vec!["ATT.Roll"; 100_000].join("+");
        assert!(matches!(parse(&long), Err(Error::Parse { .. })));
        // Ordinary nesting and length still work.
        let l = log();
        let ok = format!("{}ATT.Roll{}", "(".repeat(40), ")".repeat(40));
        assert_eq!(eval_str(&l, &ok).unwrap().values, [1.0, 2.0, 3.0]);
        assert_eq!(eval_str(&l, &vec!["ATT.Roll"; 400].join("+")).unwrap().values, [400.0, 800.0, 1200.0]);
    }

    #[test]
    fn resample_holds_values_and_has_none_before_the_first() {
        let r = resample(&[1.0, 2.0, 2.0, 4.0], &[10.0, 20.0, 21.0, 40.0], &[0.5, 1.0, 2.0, 3.0, 9.0]);
        assert!(r[0].is_nan());
        assert_eq!(&r[1..], [10.0, 21.0, 21.0, 40.0]);
        assert!(resample(&[], &[], &[1.0]).iter().all(|x| x.is_nan()));
        // Fewer values than times: never read past them.
        assert_eq!(resample(&[1.0, 2.0, 3.0], &[10.0], &[1.0, 5.0]), [10.0, 10.0]);
    }

    #[test]
    fn running_functions_and_gaps() {
        let mut l = log();
        let t = vec![0.0, 1.0, 2.0, 3.0, 4.0];
        l.messages.insert(
            "X".into(),
            MsgTable {
                name: "X".into(),
                base: "X".into(),
                instance: None,
                fields: ["V", "W"].map(|n| FieldMeta { name: n.into(), ..Default::default() }).to_vec(),
                columns: vec![
                    Column::Num(vec![1.0, f64::NAN, 3.0, 4.0, 5.0]),
                    Column::Num(vec![1e9 + 1.0, 1e9 + 2.0, 1e9 + 3.0, 1e9 + 4.0, 1e9 + 5.0]),
                ],
                time: t,
            },
        );
        let v = |e: &str| eval_str(&l, e).unwrap().values;
        // A gap adds nothing; the sums carry on after it.
        assert_eq!(v("cumsum(X.V)"), [1.0, 1.0, 4.0, 8.0, 13.0]);
        assert_eq!(v("integrate(X.V)"), [0.0, 0.0, 0.0, 3.5, 8.0]);
        let lp = v("lowpass(X.V, 0.5)");
        assert!(lp[1].is_nan());
        assert_eq!([lp[0], lp[2], lp[3]], [1.0, 2.0, 3.0], "carries on from its last value");
        // Centered windows, narrower at the edges; no rounding trouble far from zero.
        assert_eq!(v("mavg(X.W, 3)"), [1.5, 2.0, 3.0, 4.0, 4.5].map(|x| 1e9 + x));
        assert_eq!(v("mavg(X.W, 4)"), [1.5, 2.0, 2.5, 3.5, 4.0].map(|x| 1e9 + x));
        // Non-constant arguments: a plain message.
        let e = eval_str(&l, "mavg(X.V, X.V)").unwrap_err();
        assert_eq!(e.to_string(), "mavg: the window must be a constant");
        assert!(matches!(eval_str(&l, "lowpass(X.V, X.V)"), Err(Error::InvalidArg(_))));
    }

    #[test]
    fn errors_name_whole_characters() {
        let e = parse("ATT.Roll ° 2").unwrap_err();
        assert_eq!(e, Error::Parse { pos: 9, msg: "unexpected '°'".into() });
    }

    #[test]
    fn graph_spec_edge_cases() {
        assert_eq!(
            split_graph_spec("ATT.Roll:2 - ATT.Pitch"),
            [("ATT.Roll".to_string(), true), ("- ATT.Pitch".to_string(), false)]
        );
        assert_eq!(
            split_graph_spec("ATT.Roll) ATT.Pitch"),
            [("ATT.Roll)".to_string(), false), ("ATT.Pitch".to_string(), false)]
        );
    }

    #[test]
    fn bare_names_in_a_message() {
        let e = parse_in("Roll > 1 && GPS[1].Spd > 0 && pi > 3", "ATT").unwrap();
        assert_eq!(e.fields(), [("ATT".into(), "Roll".into()), ("GPS[1]".into(), "Spd".into())]);
        assert!(parse("Roll > 1").is_err());
    }

    #[test]
    fn where_leaves_gaps() {
        let l = log();
        let s = eval_str(&l, "where(ATT.Roll, ATT.Roll > 1)").unwrap();
        let r = eval_str(&l, "ATT.Roll").unwrap();
        for (w, x) in s.values.iter().zip(&r.values) {
            if *x > 1.0 {
                assert_eq!(w, x);
            } else {
                assert!(w.is_nan());
            }
        }
        assert!(eval_str(&l, "where(ATT.Roll)").is_err());
    }

    /// Comparisons and clamp keep a gap a gap. On GPS[1]'s times ATT.Roll has no value yet
    /// at 0.5 s (NaN), and 2 at 2.5 s.
    #[test]
    fn comparisons_and_clamp_keep_gaps() {
        let l = log();
        for e in [
            "where(GPS[1].Spd, ATT.Roll != 0)",
            "where(GPS[1].Spd, !(ATT.Roll == 0))",
            "where(GPS[1].Spd, ATT.Roll > 0)",
        ] {
            let v = eval_str(&l, e).unwrap().values;
            assert!(v[0].is_nan() && v[1] == 20.0, "{e}: {v:?}");
        }
        let v = eval_str(&l, "clamp(GPS[1].Spd * 0 + ATT.Roll, 0, 1.5)").unwrap().values;
        assert!(v[0].is_nan() && v[1] == 1.5, "{v:?}");
    }

    #[test]
    fn sign_of_zero_is_zero() {
        let l = log();
        let s = eval_str(&l, "sign(ATT.Roll - 2)").unwrap();
        assert_eq!(s.values, vec![-1.0, 0.0, 1.0]);
    }

    #[test]
    fn every_listed_function_evaluates() {
        let l = log();
        for f in FUNCTIONS {
            // Fill each parameter slot of the signature with a field or a constant.
            let n = f.signature.matches(',').count() + 1;
            let args: Vec<&str> = (0..n).map(|i| if i == 0 { "ATT.Roll" } else { "0.5" }).collect();
            let e = format!("{}({})", f.name, args.join(", ").replace(", ...", ""));
            let e = e.replace("...", "0.5");
            assert!(eval_str(&l, &e).is_ok(), "{} failed: {:?}", e, eval_str(&l, &e).err());
        }
    }

    #[test]
    fn precedence() {
        let e = parse("1+2*3**2").unwrap();
        let l = log();
        let ctx = Ctx { log: &l, time: &[0.0] };
        match ctx.eval(&e).unwrap() {
            Val::Scalar(v) => assert_eq!(v, 19.0),
            _ => panic!(),
        }
        assert_eq!(parse("-2**2").unwrap(), Expr::Unary(UnaryOp::Neg, Box::new(parse("2**2").unwrap())));
    }

    #[test]
    fn field_math_and_resample() {
        let l = log();
        let s = eval_str(&l, "ATT.DesRoll - ATT.Roll").unwrap();
        assert_eq!(s.values, vec![0.5, 0.5, -1.0]);
        let s = eval_str(&l, "ATT.Roll + GPS[1].Spd").unwrap();
        assert_eq!(s.values, vec![11.0, 12.0, 23.0]);
        let s = eval_str(&l, "diff(ATT.Roll)").unwrap();
        assert_eq!(s.values, vec![0.0, 1.0, 1.0]);
        assert!(matches!(eval_str(&l, "ATT.Nope"), Err(Error::UnknownField(_))));
        assert!(matches!(eval_str(&l, "foo(ATT.Roll)"), Err(Error::UnknownFunction(_))));
    }

    #[test]
    fn graph_spec() {
        assert_eq!(
            split_graph_spec("ATT.Roll degrees(atan2(a.b, c.d)):2"),
            vec![("ATT.Roll".to_string(), false), ("degrees(atan2(a.b, c.d))".to_string(), true)]
        );
    }

    #[test]
    fn graph_spec_spaces_around_operators() {
        assert_eq!(
            split_graph_spec("ATT.DesRoll - ATT.Roll ATT.Pitch * 2:2 GPS.Spd -GPS.VZ"),
            vec![
                ("ATT.DesRoll - ATT.Roll".to_string(), false),
                ("ATT.Pitch * 2".to_string(), true),
                ("GPS.Spd".to_string(), false),
                ("-GPS.VZ".to_string(), false),
            ]
        );
    }

    #[test]
    fn mavg_skips_nan() {
        let mut l = log();
        if let Some(t) = l.messages.get_mut("ATT") {
            t.columns[0] = Column::Num(vec![1.0, f64::NAN, 3.0]);
        }
        let s = eval_str(&l, "mavg(ATT.Roll, 2)").unwrap();
        assert_eq!(s.values, vec![1.0, 1.0, 3.0]);
    }

    #[test]
    fn wrap() {
        assert_eq!(wrap_180(190.0), -170.0);
        assert_eq!(wrap_180(-190.0), 170.0);
    }
}
