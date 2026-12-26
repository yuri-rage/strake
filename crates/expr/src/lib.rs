//! MAVExplorer-style expressions over log fields, e.g.
//! `degrees(atan2(GPS.VZ, GPS.Spd))`, `ATT.DesRoll-ATT.Roll`, `sqrt(IMU[1].AccX**2+IMU[1].AccY**2)`.
//!
//! Evaluation is vectorized. The time base is that of the first field referenced;
//! other fields are resampled onto it by zero-order hold.

use logcore::Log;

mod mavextra;
pub mod wmm;

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    /// Message (possibly with instance, e.g. `GPS[1]`) and field.
    Field(String, String),
    /// A bare name (`RollErr`): a custom series, replaced by its definition before
    /// evaluation (see [`Expr::expand`]).
    Name(String),
    Unary(UnaryOp, Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    /// A quoted string (`"Lat"`): only the key MAVExplorer's stateful functions take
    /// (`diff(GPS.Lat, "Lat")`), which evaluation passes over.
    Str(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnaryOp {
    /// `-x`
    Neg,
    /// `!x`: 1 where x is 0, else 0.
    Not,
    /// `~x`: bitwise NOT of a whole number (`-x - 1`, as in Python).
    BitNot,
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
    /// `&`: bitwise AND of whole numbers.
    BitAnd,
    /// `|`: bitwise OR of whole numbers.
    BitOr,
    /// `<<`
    Shl,
    /// `>>`
    Shr,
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
    #[error("unknown name {0} (a field is MSG.Field)")]
    UnknownName(String),
    #[error("custom series {0} refers to itself")]
    Cycle(String),
}

/// `text` with every use of the name `old` (a custom series) written `new`; fields,
/// functions and numbers stay as typed. None when `text` doesn't lex.
pub fn rename_name(text: &str, old: &str, new: &str) -> Option<String> {
    let toks = lex(text).ok()?;
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (k, (pos, tok)) in toks.iter().enumerate() {
        let call = matches!(toks.get(k + 1), Some((_, Tok::LParen)));
        if matches!(tok, Tok::Ident(n) if n == old) && !call {
            out.push_str(&text[at..*pos]);
            out.push_str(new);
            at = pos + old.len();
        }
    }
    out.push_str(&text[at..]);
    Some(out)
}

// ---------------------------------------------------------------- lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Str(String),
    /// `.x` after a call's `)`: a part of the vector it gives.
    Member(String),
    Op(&'static str),
    LParen,
    RParen,
    /// `{` and `}` around MAVExplorer's condition after an expression: `GPS.Alt{GPS.Status>=3}`.
    LBrace,
    RBrace,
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
            // Python's `and` and `or`, as MAVExplorer's conditions are written.
            out.push((
                start,
                match &s[start..i] {
                    "and" => Tok::Op("&&"),
                    "or" => Tok::Op("||"),
                    name => Tok::Ident(name.to_string()),
                },
            ));
            continue;
        }
        if c == '.'
            && matches!(out.last(), Some((_, Tok::RParen)))
            && b.get(i + 1).is_some_and(|d| d.is_ascii_alphabetic())
        {
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((start, Tok::Member(s[start + 1..i].to_string())));
            continue;
        }
        if c == '"' || c == '\'' {
            let close = s[i + 1..].find(c).ok_or(Error::Parse { pos: i, msg: "unclosed string".into() })?;
            out.push((start, Tok::Str(s[i + 1..i + 1 + close].to_string())));
            i += close + 2;
            continue;
        }
        let two = s.get(i..i + 2).unwrap_or("");
        let op2 = ["**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||"].into_iter().find(|o| *o == two);
        if let Some(o) = op2 {
            out.push((start, Tok::Op(o)));
            i += 2;
            continue;
        }
        let t = match c {
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            '{' => Tok::LBrace,
            '}' => Tok::RBrace,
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
            '~' => Tok::Op("~"),
            '&' => Tok::Op("&"),
            '|' => Tok::Op("|"),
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
    /// The text parsed, for the arguments of a function of whole messages.
    src: String,
}

fn binop(op: &str) -> Option<(BinOp, u8, bool)> {
    // (op, precedence, right-assoc). The bitwise operators bind tighter than comparisons,
    // as in Python (MAVExplorer's expressions are Python), so `XKF4.SS & 4 != 0` tests a
    // bit rather than reading as C's `XKF4.SS & (4 != 0)`.
    Some(match op {
        "||" => (BinOp::Or, 1, false),
        "&&" => (BinOp::And, 2, false),
        "==" => (BinOp::Eq, 3, false),
        "!=" => (BinOp::Ne, 3, false),
        "<" => (BinOp::Lt, 4, false),
        "<=" => (BinOp::Le, 4, false),
        ">" => (BinOp::Gt, 4, false),
        ">=" => (BinOp::Ge, 4, false),
        "|" => (BinOp::BitOr, 5, false),
        "&" => (BinOp::BitAnd, 6, false),
        "<<" => (BinOp::Shl, 7, false),
        ">>" => (BinOp::Shr, 7, false),
        "+" => (BinOp::Add, 8, false),
        "-" => (BinOp::Sub, 8, false),
        "*" => (BinOp::Mul, 9, false),
        "/" => (BinOp::Div, 9, false),
        "%" => (BinOp::Mod, 9, false),
        "**" => (BinOp::Pow, 11, true),
        _ => return None,
    })
}

impl BinOp {
    /// Binding strength, as the parser applies it: higher binds tighter.
    pub fn precedence(self) -> u8 {
        let sym = match self {
            BinOp::Or => "||",
            BinOp::And => "&&",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::BitOr => "|",
            BinOp::BitAnd => "&",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Pow => "**",
        };
        binop(sym).map_or(0, |(_, p, _)| p)
    }
}

/// Signs and `!` bind tighter than every binary operator but `**` (`-x**2` is `-(x**2)`).
const UNARY_PREC: u8 = 10;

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
    /// An expression with MAVExplorer's condition after it, if any: `A - B{C > 0}` is
    /// `where(A - B, C > 0)`, the condition applying to all that comes before it.
    fn whole(&mut self) -> Result<Expr, Error> {
        let e = self.expr(0)?;
        if self.peek() != Some(&Tok::LBrace) {
            return Ok(e);
        }
        self.i += 1;
        let cond = self.expr(0)?;
        if self.peek() != Some(&Tok::RBrace) {
            return self.err("expected }");
        }
        self.i += 1;
        Ok(Expr::Call("where".into(), vec![e, cond]))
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
            Tok::Str(v) => Ok(Expr::Str(v)),
            Tok::Op("-") => Ok(Expr::Unary(UnaryOp::Neg, Box::new(self.expr(UNARY_PREC)?))),
            Tok::Op("+") => self.expr(UNARY_PREC),
            Tok::Op("!") => Ok(Expr::Unary(UnaryOp::Not, Box::new(self.expr(UNARY_PREC)?))),
            Tok::Op("~") => Ok(Expr::Unary(UnaryOp::BitNot, Box::new(self.expr(UNARY_PREC)?))),
            Tok::LParen => {
                let e = self.whole()?;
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
                    let mut texts = Vec::new();
                    if self.peek() != Some(&Tok::RParen) {
                        loop {
                            let start = self.pos();
                            args.push(self.whole()?);
                            texts.push(self.src[start..self.pos()].trim().to_string());
                            match self.peek() {
                                Some(Tok::Comma) => self.i += 1,
                                Some(Tok::RParen) => break,
                                _ => return self.err("expected , or )"),
                            }
                        }
                    }
                    self.i += 1;
                    let member = match self.peek() {
                        Some(Tok::Member(m)) => Some(m.clone()),
                        _ => None,
                    };
                    if mavextra::is_message_function(&name) {
                        if member.is_some() {
                            self.i += 1;
                        }
                        // Written out over the messages' fields, and parsed in its place.
                        let text = mavextra::expand(&name, &texts, member.as_deref())?;
                        return parse_expanded(&text);
                    }
                    if let Some(m) = member {
                        return self.err(&format!("{name}(…) has no .{m}"));
                    }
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
                    (None, None) => Ok(Expr::Name(name)),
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
    let s = split_label(s).0;
    let toks = lex(s)?;
    if toks.len() > MAX_TOKENS {
        return Err(Error::Parse { pos: 0, msg: format!("expression too long (over {MAX_TOKENS} tokens)") });
    }
    let mut p = Parser { toks, i: 0, len: s.len(), depth: 0, default_msg, src: s.to_string() };
    let e = p.whole()?;
    if p.i != p.toks.len() {
        return p.err("unexpected trailing input");
    }
    Ok(e)
}

/// Parse a function of whole messages written out over their fields: longer than a typed
/// expression may be, but no deeper.
fn parse_expanded(s: &str) -> Result<Expr, Error> {
    let toks = lex(s)?;
    let mut p = Parser { toks, i: 0, len: s.len(), depth: 0, default_msg: None, src: s.to_string() };
    let e = p.whole()?;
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
            Expr::Num(_) | Expr::Field(..) | Expr::Name(_) | Expr::Str(_) => true,
        }
    }
    /// All bare names (custom series) in order of appearance, without repeats.
    pub fn names(&self) -> Vec<String> {
        let mut v = Vec::new();
        self.walk(&mut |e| {
            if let Expr::Name(n) = e {
                if !v.contains(n) {
                    v.push(n.clone());
                }
            }
        });
        v
    }
    fn walk(&self, f: &mut impl FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Unary(_, e) => e.walk(f),
            Expr::Bin(_, a, b) => {
                a.walk(f);
                b.walk(f);
            }
            Expr::Call(_, a) => a.iter().for_each(|e| e.walk(f)),
            Expr::Num(_) | Expr::Field(..) | Expr::Name(_) | Expr::Str(_) => {}
        }
    }
    /// Replace every bare name with its definition from `lookup`, and the names in those
    /// definitions in turn. An unknown name is an error, and so is a definition that
    /// leads back to itself.
    pub fn expand(&self, lookup: &dyn Fn(&str) -> Option<Expr>) -> Result<Expr, Error> {
        self.expand_in(lookup, &mut Vec::new())
    }
    fn expand_in(&self, lookup: &dyn Fn(&str) -> Option<Expr>, stack: &mut Vec<String>) -> Result<Expr, Error> {
        Ok(match self {
            Expr::Name(n) => {
                if stack.contains(n) {
                    return Err(Error::Cycle(n.clone()));
                }
                // Deep chains are refused like deep nesting, before the stack runs out.
                if stack.len() >= MAX_DEPTH {
                    return Err(Error::Parse { pos: 0, msg: "custom series nested too deeply".into() });
                }
                let def = lookup(n).ok_or_else(|| Error::UnknownName(n.clone()))?;
                stack.push(n.clone());
                let e = def.expand_in(lookup, stack)?;
                stack.pop();
                e
            }
            Expr::Unary(op, e) => Expr::Unary(*op, Box::new(e.expand_in(lookup, stack)?)),
            Expr::Bin(op, a, b) => {
                Expr::Bin(*op, Box::new(a.expand_in(lookup, stack)?), Box::new(b.expand_in(lookup, stack)?))
            }
            Expr::Call(f, a) => {
                Expr::Call(f.clone(), a.iter().map(|e| e.expand_in(lookup, stack)).collect::<Result<_, _>>()?)
            }
            Expr::Num(_) | Expr::Field(..) | Expr::Str(_) => self.clone(),
        })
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
            Expr::Num(_) | Expr::Name(_) | Expr::Str(_) => {}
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

/// `%` as in Python, and so in MAVExplorer's graphs: the remainder has the divisor's sign.
fn modulo(x: f64, y: f64) -> f64 {
    let r = x % y;
    if r != 0.0 && (r < 0.0) != (y < 0.0) {
        r + y
    } else {
        r
    }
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
                    Val::Vec(v.into_owned())
                } else {
                    Val::Vec(resample(&t.time, &v, self.time))
                }
            }
            Expr::Unary(UnaryOp::Neg, e) => self.eval(e)?.map(|x| -x),
            Expr::Unary(UnaryOp::Not, e) => self.eval(e)?.map(|x| if x.is_nan() { x } else { b(x == 0.0) }),
            Expr::Unary(UnaryOp::BitNot, e) => self.eval(e)?.map(|x| bits2(x, 0.0, |p, _| Some(!p))),
            Expr::Bin(op, a, bb) => {
                let (a, bb) = (self.eval(a)?, self.eval(bb)?);
                match op {
                    BinOp::Add => a.zip(bb, |x, y| x + y),
                    BinOp::Sub => a.zip(bb, |x, y| x - y),
                    BinOp::Mul => a.zip(bb, |x, y| x * y),
                    BinOp::Div => a.zip(bb, |x, y| x / y),
                    BinOp::Mod => a.zip(bb, modulo),
                    BinOp::Pow => a.zip(bb, f64::powf),
                    BinOp::Lt => a.zip(bb, |x, y| cmp3(x, y, x < y)),
                    BinOp::Le => a.zip(bb, |x, y| cmp3(x, y, x <= y)),
                    BinOp::Gt => a.zip(bb, |x, y| cmp3(x, y, x > y)),
                    BinOp::Ge => a.zip(bb, |x, y| cmp3(x, y, x >= y)),
                    BinOp::Eq => a.zip(bb, |x, y| cmp3(x, y, x == y)),
                    BinOp::Ne => a.zip(bb, |x, y| cmp3(x, y, x != y)),
                    BinOp::And => a.zip(bb, and3),
                    BinOp::Or => a.zip(bb, or3),
                    BinOp::BitAnd => a.zip(bb, |x, y| bits2(x, y, |p, q| Some(p & q))),
                    BinOp::BitOr => a.zip(bb, |x, y| bits2(x, y, |p, q| Some(p | q))),
                    BinOp::Shl => {
                        // Bits shifted out of the top are no answer either, not a silent zero.
                        a.zip(bb, |x, y| {
                            bits2(x, y, |p, q| {
                                let q = u32::try_from(q).ok()?;
                                let r = p.checked_shl(q)?;
                                (r.checked_shr(q) == Some(p)).then_some(r)
                            })
                        })
                    }
                    BinOp::Shr => {
                        a.zip(bb, |x, y| bits2(x, y, |p, q| u32::try_from(q).ok().and_then(|q| p.checked_shr(q))))
                    }
                }
            }
            Expr::Call(name, args) => self.call(name, args)?,
            Expr::Name(n) => return Err(Error::UnknownName(n.clone())),
            Expr::Str(v) => {
                return Err(Error::InvalidArg(format!("\"{v}\": a string can only be a function's argument")))
            }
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
            "mode" => {
                // 1 while the vehicle is in any of the modes named (or numbered), else 0
                if args.is_empty() {
                    return Err(Error::Arity(name.into()));
                }
                let known = self.log.vehicle.modes();
                let mut want: Vec<u32> = Vec::new();
                for a in args {
                    let num = match a {
                        Expr::Str(m) => known
                            .iter()
                            .find(|(_, k)| k.eq_ignore_ascii_case(m))
                            .map(|(n, _)| *n)
                            .or_else(|| self.log.modes.iter().find(|c| c.name.eq_ignore_ascii_case(m)).map(|c| c.num))
                            .ok_or_else(|| {
                                let names: Vec<&str> = known.iter().map(|(_, k)| *k).collect();
                                Error::InvalidArg(if names.is_empty() {
                                    format!("mode: no mode {m} in this log")
                                } else {
                                    format!("mode: no mode {m} ({})", names.join(", "))
                                })
                            })?,
                        Expr::Num(v) if *v >= 0.0 && *v <= f64::from(u32::MAX) && v.fract() == 0.0 => *v as u32,
                        _ => {
                            return Err(Error::InvalidArg(
                                "mode: give modes by name in quotes, or by number: mode(\"LOITER\", \"AUTO\")".into(),
                            ))
                        }
                    };
                    want.push(num);
                }
                let changes = &self.log.modes;
                Ok(Val::Vec(
                    self.time
                        .iter()
                        .map(|&t| {
                            let k = changes.partition_point(|c| logcore::at_or_before(c.time, t));
                            match k.checked_sub(1) {
                                Some(i) if want.contains(&changes[i].num) => 1.0,
                                _ => 0.0,
                            }
                        })
                        .collect(),
                ))
            }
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
            // MAVExplorer's diff(x, key) and delta(x, key[, time_us]): the key names the
            // function's saved state there, which evaluating a whole series at once needs no
            // more, so it may be left out.
            "diff" => {
                // the change from the previous sample
                if !(1..=2).contains(&args.len()) {
                    return Err(Error::Arity(name.to_string()));
                }
                let v = self.eval(&args[0])?.into_vec(n);
                // A gap (a condition that doesn't hold) is stepped over, as MAVExplorer never
                // evaluates those rows: the next value is compared with the last one there was.
                let mut last = None;
                Ok(Val::Vec(
                    v.iter()
                        .map(|&x| {
                            if x.is_nan() {
                                return f64::NAN;
                            }
                            let d = last.map_or(0.0, |l| x - l);
                            last = Some(x);
                            d
                        })
                        .collect(),
                ))
            }
            "delta" => {
                // rate of change per second
                if !(1..=3).contains(&args.len()) {
                    return Err(Error::Arity(name.to_string()));
                }
                let v = self.eval(&args[0])?.into_vec(n);
                let t = match args.get(2) {
                    Some(us) => self.eval(us)?.map(|x| x * 1e-6).into_vec(n),
                    None => self.time.to_vec(),
                };
                Ok(Val::Vec(slope(&v, &t)))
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
            "earth_field" | "declination" => {
                // The WMM's field at each sample's position, when the log was flown.
                arity(if name == "earth_field" { 3 } else { 2 })?;
                let (lat, lon) = (self.eval(&args[0])?.into_vec(n), self.eval(&args[1])?.into_vec(n));
                let axis = if name == "earth_field" {
                    match self.eval(&args[2])? {
                        Val::Scalar(a) if [0.0, 1.0, 2.0].contains(&a) => Some(a as usize),
                        _ => {
                            return Err(Error::InvalidArg(
                                "earth_field: the axis must be 0 (north), 1 (east) or 2 (down)".into(),
                            ))
                        }
                    }
                } else {
                    None
                };
                let year = self.log.utc_start.map_or(2025.5, |ts| 1970.0 + ts as f64 / 31_557_600.0);
                // Positions to the nearest 0.01° (about 1 km), over which the field hardly
                // changes, so a long log works it out once a place.
                let mut seen: std::collections::HashMap<(i64, i64), wmm::WmmField> = std::collections::HashMap::new();
                Ok(Val::Vec(
                    lat.iter()
                        .zip(&lon)
                        .map(|(&la, &lo)| {
                            if !(la.is_finite() && lo.is_finite()) || la.abs() > 90.0 || lo.abs() > 360.0 {
                                return f64::NAN;
                            }
                            let key = ((la * 100.0).round() as i64, (lo * 100.0).round() as i64);
                            let f = *seen.entry(key).or_insert_with(|| wmm::field_ned(la, lo, 0.0, year));
                            axis.map_or(f.decl_deg, |a| f.ned_mg[a])
                        })
                        .collect(),
                ))
            }
            "param" => {
                let Some(Expr::Str(p)) = args.first() else {
                    return Err(Error::InvalidArg(
                        "param: give the parameter's name in quotes, e.g. param(\"COMPASS_DEC\")".into(),
                    ));
                };
                if !self.log.params.contains_key(p.as_str()) {
                    return match args.get(1) {
                        Some(default) if args.len() == 2 => self.eval(default),
                        _ if args.len() > 2 => Err(Error::Arity(name.to_string())),
                        _ => Err(Error::InvalidArg(format!("no parameter {p} in this log"))),
                    };
                }
                if args.len() > 2 {
                    return Err(Error::Arity(name.to_string()));
                }
                let param = &self.log.params[p.as_str()];
                if param.history.is_empty() {
                    // never changed in flight: one value, without a lookup per sample
                    return Ok(Val::Scalar(param.value));
                }
                Ok(Val::Vec(self.time.iter().map(|&t| self.log.param_at(p, t).unwrap_or(f64::NAN)).collect()))
            }
            "first" => {
                arity(2)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let c = self.eval(&args[1])?.into_vec(n);
                let at = (0..n).find(|&i| c[i] != 0.0 && !c[i].is_nan() && !v[i].is_nan());
                Ok(Val::Scalar(at.map_or(f64::NAN, |i| v[i])))
            }
            "lowpass" => {
                // MAVExplorer semantics: y = factor*y + (1-factor)*x. Its form with a key,
                // lowpass(x, key, factor), works too.
                if !(2..=3).contains(&args.len()) {
                    return Err(Error::Arity(name.to_string()));
                }
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(f) = self.eval(&args[args.len() - 1])? else {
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
                if !k.is_finite() {
                    return Err(Error::InvalidArg(format!("{name}: the window must be a number of samples")));
                }
                let k = (k.max(1.0) as usize).min(n.max(1));
                // NaN gaps are skipped; sums around the window's own mean keep the precision of
                // a series far from zero or drifting (an altitude, a time).
                Ok(Val::Vec(windowed_moments(&v, k).into_iter().map(|(_, mean, _)| mean).collect()))
            }
            "mmed" | "despike" => {
                // centered moving median over k samples; despike replaces samples more than
                // `t` (default 3) scaled median absolute deviations from it (a Hampel filter)
                if !(args.len() == 2 || (name == "despike" && args.len() == 3)) {
                    return Err(Error::Arity(name.to_string()));
                }
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(k) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg(format!("{name}: the window must be a constant")));
                };
                if !k.is_finite() {
                    return Err(Error::InvalidArg(format!("{name}: the window must be a number of samples")));
                }
                let k = (k.max(1.0) as usize).min(n.max(1));
                let t = match args.get(2) {
                    None => 3.0,
                    Some(a) => match self.eval(a)? {
                        Val::Scalar(t) if t > 0.0 && t.is_finite() => t,
                        _ => return Err(Error::InvalidArg("despike: the threshold must be a constant above 0".into())),
                    },
                };
                Ok(Val::Vec(moving_median(&v, k, (name == "despike").then_some(t))))
            }
            "rms" | "mstd" => {
                // centered windows of k samples, like mavg
                arity(2)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(k) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg(format!("{name}: the window must be a constant")));
                };
                if !k.is_finite() {
                    return Err(Error::InvalidArg(format!("{name}: the window must be a number of samples")));
                }
                let k = (k.max(1.0) as usize).min(n.max(1));
                let rms = name == "rms";
                Ok(Val::Vec(
                    windowed_moments(&v, k)
                        .into_iter()
                        .map(|(c, mean, var)| {
                            if c == 0 {
                                f64::NAN
                            } else if rms {
                                (var + mean * mean).sqrt()
                            } else {
                                var.sqrt()
                            }
                        })
                        .collect(),
                ))
            }
            "bit" => {
                arity(2)?;
                Ok(self
                    .eval(&args[0])?
                    .zip(self.eval(&args[1])?, |x, k| bits2(x, k, |p, q| (0..64).contains(&q).then(|| (p >> q) & 1))))
            }
            "xor" => {
                arity(2)?;
                Ok(self.eval(&args[0])?.zip(self.eval(&args[1])?, |x, y| bits2(x, y, |p, q| Some(p ^ q))))
            }
            "unwrap" => {
                // undo wraps of an angle (degrees, or a period given: 2*pi for radians): a
                // step of more than half the period is taken as a wrap, and the rest of the
                // series is moved by the period to make it continuous
                let period = match args.len() {
                    1 => 360.0,
                    2 => match self.eval(&args[1])? {
                        Val::Scalar(p) if p > 0.0 && p.is_finite() => p,
                        _ => return Err(Error::InvalidArg("unwrap: the period must be a constant above 0".into())),
                    },
                    _ => return Err(Error::Arity(name.to_string())),
                };
                let v = self.eval(&args[0])?.into_vec(n);
                let (mut off, mut last) = (0.0, f64::NAN);
                Ok(Val::Vec(
                    v.iter()
                        .map(|&x| {
                            if !x.is_finite() {
                                return f64::NAN;
                            }
                            if last.is_finite() {
                                off -= period * ((x - last) / period).round();
                            }
                            last = x;
                            x + off
                        })
                        .collect(),
                ))
            }
            "shift" => {
                // x(t - dt): later by dt seconds (earlier when dt is negative)
                arity(2)?;
                let Val::Scalar(dt) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg("shift: the time must be a constant".into()));
                };
                if !dt.is_finite() {
                    return Err(Error::InvalidArg("shift: the time must be a number of seconds".into()));
                }
                let shifted: Vec<f64> = self.time.iter().map(|t| t - dt).collect();
                let inner = Ctx { log: self.log, time: &shifted };
                // On its own rows, then moved: a filter or difference inside runs over the
                // samples it was logged at, not over the shifted grid.
                let own = time_base(self.log, &args[0]);
                // The inner expression's values at the shifted times are the shifted series:
                // none before its first time (as resampling gives) nor past its last, where
                // resampling would hold the last value and make up a flat tail.
                // (NaN times sort last: the last real one.)
                let end = time_base(self.log, &args[0])
                    .and_then(|t| t.iter().rev().copied().find(|t| !t.is_nan()))
                    .unwrap_or(f64::INFINITY);
                let mut v = match own {
                    Some(tb) => {
                        let at_own = Ctx { log: self.log, time: tb }.eval(&args[0])?.into_vec(tb.len());
                        resample(tb, &at_own, &shifted)
                    }
                    None => inner.eval(&args[0])?.into_vec(n),
                };
                for (x, t) in v.iter_mut().zip(&shifted) {
                    if *t > end {
                        *x = f64::NAN;
                    }
                }
                Ok(Val::Vec(v))
            }
            "lpf" | "hpf" | "zlpf" => {
                // first-order filter with its cutoff in Hz, stepped by each sample's own
                // time step, so the cutoff holds whatever the logging rate; zlpf runs it
                // forward and then backward, for no lag (analysis only: it uses the future)
                arity(2)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(hz) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg(format!("{name}: the cutoff must be a constant")));
                };
                if !(hz > 0.0 && hz.is_finite()) {
                    return Err(Error::InvalidArg(format!("{name}: the cutoff must be above 0 Hz")));
                }
                let mut low = first_order_lowpass(&v, self.time, hz);
                if name == "zlpf" {
                    let back: Vec<f64> = low.iter().rev().copied().collect();
                    let t_back: Vec<f64> = self.time.iter().rev().map(|t| -t).collect();
                    low = first_order_lowpass(&back, &t_back, hz);
                    low.reverse();
                }
                if name == "hpf" {
                    for (l, x) in low.iter_mut().zip(&v) {
                        *l = x - *l;
                    }
                }
                Ok(Val::Vec(low))
            }
            "lpf2" | "zlpf2" => {
                // ArduPilot's LowPassFilter2p (DigitalBiquadFilter): the 2-pole Butterworth
                // its gyro, accel and D-term filters use. The firmware runs it at a fixed
                // loop rate: here, the series' typical rate (its median step).
                arity(2)?;
                let v = self.eval(&args[0])?.into_vec(n);
                let Val::Scalar(hz) = self.eval(&args[1])? else {
                    return Err(Error::InvalidArg(format!("{name}: the cutoff must be a constant")));
                };
                if !(hz > 0.0 && hz.is_finite()) {
                    return Err(Error::InvalidArg(format!("{name}: the cutoff must be above 0 Hz")));
                }
                let mut steps: Vec<f64> =
                    self.time.windows(2).map(|w| w[1] - w[0]).filter(|d| d.is_finite() && *d > 0.0).collect();
                if steps.is_empty() {
                    return Ok(Val::Vec(v));
                }
                let mid = steps.len() / 2;
                let fs = 1.0 / *steps.select_nth_unstable_by(mid, |a, b| a.total_cmp(b)).1;
                if !(fs.is_finite() && fs > 0.0) {
                    // steps too small for a rate (subnormal): nothing to filter by
                    return Ok(Val::Vec(v));
                }
                let mut y = biquad_lowpass(&v, fs, hz);
                if name == "zlpf2" {
                    // and backward, for no lag (forward-backward, as scipy's filtfilt)
                    y.reverse();
                    y = biquad_lowpass(&y, fs, hz);
                    y.reverse();
                }
                Ok(Val::Vec(y))
            }
            "dt" | "rate" => {
                // the step before each sample of the argument's own rows (its first field's
                // table): dt(GPS.Spd) is the GPS rows' spacing wherever it is used, held
                // between them on another time base
                arity(1)?;
                let rate = name == "rate";
                // Its fields, names and functions must exist; their values aren't needed, only
                // the rows' times (so nothing is copied to check them).
                for (m, f) in args[0].fields() {
                    let path = format!("{m}.{f}");
                    if !self.log.has_field(&path) {
                        return Err(Error::UnknownField(path));
                    }
                }
                if let Some(n) = args[0].names().into_iter().next() {
                    return Err(Error::UnknownName(n));
                }
                if let Some(f) = unknown_call(&args[0]) {
                    return Err(Error::UnknownFunction(f));
                }
                let t = time_base(self.log, &args[0])
                    .ok_or_else(|| Error::InvalidArg(format!("{name}: needs a field (MSG.Field) for its rows")))?;
                let steps: Vec<f64> = (0..t.len())
                    .map(|i| {
                        let d = if i == 0 { f64::NAN } else { t[i] - t[i - 1] };
                        match (rate, d > 0.0) {
                            (false, _) => d,
                            (true, true) => 1.0 / d,
                            (true, false) => f64::NAN,
                        }
                    })
                    .collect();
                // The same rows (the same table's times): no resampling.
                let same = std::ptr::eq(t.as_ptr(), self.time.as_ptr()) && t.len() == self.time.len();
                Ok(Val::Vec(if same { steps } else { resample(t, &steps, self.time) }))
            }
            _ => Err(Error::UnknownFunction(name.to_string())),
        }
    }
}

/// Prefix sums of a series' finite values, for the mean and variance of any run of
/// samples. Taken around the first value, so a large constant (an altitude, a time)
/// doesn't swamp small changes in rounding.
/// Count, mean and population variance of centered windows of `k` samples (`i - k/2 ..
/// i + k - k/2`, cut at the ends), for each `i` in `0..v.len()`; NaNs are skipped.
///
/// Sliding sums of `x - c`. Subtracting what leaves the window loses precision when the sums
/// were once far larger than they are now (a step or a drift far from `c`), so then the
/// window is summed again around its own mean. That is rare: the cost stays near O(n).
fn windowed_moments(v: &[f64], k: usize) -> Vec<(usize, f64, f64)> {
    let n = v.len();
    let (mut lo, mut hi) = (0usize, 0usize);
    let mut c = v.iter().copied().find(|x| x.is_finite()).unwrap_or(0.0);
    let (mut s1, mut s2, mut cnt, mut peak) = (0.0f64, 0.0f64, 0usize, 0.0f64);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (want_lo, want_hi) = (i.saturating_sub(k / 2), (i + k - k / 2).min(n));
        while hi < want_hi {
            let x = v[hi];
            if x.is_finite() {
                let d = x - c;
                s1 += d;
                s2 += d * d;
                cnt += 1;
                peak = peak.max(s2);
            }
            hi += 1;
        }
        while lo < want_lo {
            let x = v[lo];
            if x.is_finite() {
                let d = x - c;
                s1 -= d;
                s2 -= d * d;
                cnt -= 1;
            }
            lo += 1;
        }
        if cnt == 0 {
            (s1, s2, peak) = (0.0, 0.0, 0.0);
            out.push((0, f64::NAN, f64::NAN));
            continue;
        }
        let nf = cnt as f64;
        let mut m = s1 / nf;
        let mut m2 = s2 - nf * m * m;
        // (and when the sums overflowed: NaN or infinite)
        if m2 < peak * 1e-9 || !m2.is_finite() {
            // Exactly, around the window's mean.
            let w = v[lo..hi].iter().filter(|x| x.is_finite());
            c = w.clone().sum::<f64>() / nf;
            (s1, s2) = w.fold((0.0, 0.0), |(a, b), x| (a + (x - c), b + (x - c) * (x - c)));
            peak = s2;
            m = s1 / nf;
            m2 = s2 - nf * m * m;
        }
        out.push((cnt, c + m, (m2 / nf).max(0.0)));
    }
    out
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

/// A value as a whole number for bitwise operators: none (a gap in the result) for NaN, a
/// fraction or anything beyond what an f64 holds exactly.
fn whole(x: f64) -> Option<i64> {
    const EXACT: f64 = (1u64 << 53) as f64;
    (x.fract() == 0.0 && x.abs() <= EXACT).then_some(x as i64)
}

/// A bitwise operation on two values, NaN where either isn't a whole number or the
/// operation has no answer (a shift by a negative amount or by 64 or more).
fn bits2(x: f64, y: f64, f: impl Fn(i64, i64) -> Option<i64>) -> f64 {
    const EXACT: i64 = 1 << 53;
    match (whole(x), whole(y)) {
        // A result beyond what an f64 holds exactly (1 << 60) is no answer either.
        (Some(p), Some(q)) => f(p, q).filter(|r| (-EXACT..=EXACT).contains(r)).map_or(f64::NAN, |r| r as f64),
        _ => f64::NAN,
    }
}

/// A first-order low-pass over `v` with its cutoff in Hz, stepped by each sample's time
/// step (`time` increasing), started at the first value. A gap (NaN) gives a gap.
/// The derivative per second of `v` sampled at times `t`, as MAVExplorer's `delta`: 0 at
/// the first sample, a missing sample (NaN) stays missing and is skipped over, and a sample
/// at the same time as the one before repeats its answer.
fn slope(v: &[f64], t: &[f64]) -> Vec<f64> {
    let mut last: Option<(f64, f64, f64)> = None;
    v.iter()
        .zip(t)
        .map(|(&x, &tn)| {
            if x.is_nan() || tn.is_nan() {
                // a gap, in the value or its time: the next sample slopes from the last good one
                return f64::NAN;
            }
            let r = match last {
                Some((_, lt, lr)) if lt == tn => lr,
                Some((lv, lt, _)) => (x - lv) / (tn - lt),
                None => 0.0,
            };
            last = Some((x, tn, r));
            r
        })
        .collect()
}

fn first_order_lowpass(v: &[f64], time: &[f64], hz: f64) -> Vec<f64> {
    let rc = 1.0 / (2.0 * std::f64::consts::PI * hz);
    let (mut y, mut ty) = (f64::NAN, f64::NAN);
    v.iter()
        .zip(time)
        .map(|(&x, &ti)| {
            if !x.is_finite() || !ti.is_finite() {
                // a gap, in the value or its time: the filter stays as it was
                return f64::NAN;
            }
            let dt = ti - ty;
            if y.is_nan() {
                y = x;
            } else if dt > 0.0 {
                y += (x - y) * dt / (rc + dt);
            }
            ty = ti;
            y
        })
        .collect()
}

/// The centered moving median of `v` over `k` samples (NaNs skipped). With `hampel`, `v`
/// itself, except samples more than that many scaled MADs from the median, which become
/// the median.
fn moving_median(v: &[f64], k: usize, hampel: Option<f64>) -> Vec<f64> {
    let n = v.len();
    let (mut lo, mut hi) = (0usize, 0usize);
    // The window's finite values, sorted.
    let mut win: Vec<f64> = Vec::with_capacity(k + 1);
    let median = |w: &[f64]| {
        let m = w.len();
        if m % 2 == 1 {
            w[m / 2]
        } else {
            // (halfway without overflowing for the largest values)
            w[m / 2 - 1] + (w[m / 2] - w[m / 2 - 1]) / 2.0
        }
    };
    (0..n)
        .map(|i| {
            let (want_lo, want_hi) = (i.saturating_sub(k / 2), (i + k - k / 2).min(n));
            while hi < want_hi {
                if v[hi].is_finite() {
                    let at = win.partition_point(|&x| x < v[hi]);
                    win.insert(at, v[hi]);
                }
                hi += 1;
            }
            while lo < want_lo {
                if v[lo].is_finite() {
                    let at = win.partition_point(|&x| x < v[lo]);
                    win.remove(at);
                }
                lo += 1;
            }
            if win.is_empty() {
                return f64::NAN;
            }
            let med = median(&win);
            let Some(t) = hampel else { return med };
            if !v[i].is_finite() {
                return v[i];
            }
            // The median absolute deviation, read off the sorted window: below the median the
            // deviations grow leftward, above it rightward, two sorted runs to pick from.
            let p = win.partition_point(|&x| x < med);
            let below = |i: usize| med - win[p - 1 - i];
            let above = |j: usize| win[p + j] - med;
            let m = win.len();
            let dev_median = if m % 2 == 1 {
                kth_of_two(below, p, above, m - p, m / 2)
            } else {
                let (a, b) = (kth_of_two(below, p, above, m - p, m / 2 - 1), kth_of_two(below, p, above, m - p, m / 2));
                a + (b - a) / 2.0
            };
            // 1.4826: the MAD of normal noise times this is its standard deviation.
            let mad = 1.4826 * dev_median;
            if (v[i] - med).abs() > t * mad && mad > 0.0 {
                med
            } else {
                v[i]
            }
        })
        .collect()
}

/// The `r`-th smallest (from 0) of two sorted runs `a(0..na)` and `b(0..nb)` together, in
/// O(log) steps.
fn kth_of_two(a: impl Fn(usize) -> f64, na: usize, b: impl Fn(usize) -> f64, nb: usize, r: usize) -> f64 {
    // Take i from a and r + 1 - i from b; find the i where neither side's last taken is
    // above the other's first left.
    let want = r + 1;
    let (mut lo, mut hi) = (want.saturating_sub(nb), want.min(na));
    loop {
        let i = (lo + hi) / 2;
        let j = want - i;
        if i < na && j > 0 && b(j - 1) > a(i) {
            lo = i + 1;
        } else if i > 0 && j < nb && a(i - 1) > b(j) {
            hi = i - 1;
        } else {
            let last_a = if i > 0 { a(i - 1) } else { f64::NEG_INFINITY };
            let last_b = if j > 0 { b(j - 1) } else { f64::NEG_INFINITY };
            return last_a.max(last_b);
        }
    }
}

/// ArduPilot's `LowPassFilter2p` over `v` sampled at `fs` Hz, cutoff `hz` (held under 0.4
/// of the sample rate, as the firmware does), started at the first value as `reset` does.
/// A gap (NaN) gives a gap and leaves the filter as it was.
fn biquad_lowpass(v: &[f64], fs: f64, hz: f64) -> Vec<f64> {
    let cutoff = hz.min(fs * 0.4);
    let ohm = (std::f64::consts::PI / (fs / cutoff)).tan();
    let k = 2.0 * (std::f64::consts::PI / 4.0).cos();
    let c = 1.0 + k * ohm + ohm * ohm;
    let b0 = ohm * ohm / c;
    if !(b0.is_finite() && b0 > 0.0) {
        // a cutoff too low for the rate to hold in an f64: no filter to run
        return vec![f64::NAN; v.len()];
    }
    let (b1, b2) = (2.0 * b0, b0);
    let a1 = 2.0 * (ohm * ohm - 1.0) / c;
    let a2 = (1.0 - k * ohm + ohm * ohm) / c;
    let (mut d1, mut d2) = (f64::NAN, f64::NAN);
    v.iter()
        .map(|&x| {
            if !x.is_finite() {
                return f64::NAN;
            }
            if d1.is_nan() {
                // 1 + a1 + a2 is 4·b0 exactly; written so, it doesn't cancel at low cutoffs.
                d1 = x / (4.0 * b0);
                d2 = d1;
            }
            let d0 = x - d1 * a1 - d2 * a2;
            let y = d0 * b0 + d1 * b1 + d2 * b2;
            (d2, d1) = (d1, d0);
            y
        })
        .collect()
}

/// The time base an expression is evaluated on by itself: its first field's table's times.
fn time_base<'a>(log: &'a Log, e: &Expr) -> Option<&'a [f64]> {
    let fields = e.fields();
    let (m, f) = fields.first()?;
    // (the table only: a float column isn't widened to find it)
    log.field_column(&format!("{m}.{f}")).filter(|(_, c)| c.is_num()).map(|(t, _)| t.time.as_slice())
}

/// The first function `e` calls that `eval` doesn't know.
fn unknown_call(e: &Expr) -> Option<String> {
    match e {
        Expr::Call(name, args) if !FUNCTIONS.iter().any(|f| f.name == name) => Some(name.clone()),
        Expr::Call(_, args) => args.iter().find_map(unknown_call),
        Expr::Unary(_, a) => unknown_call(a),
        Expr::Bin(_, a, b) => unknown_call(a).or_else(|| unknown_call(b)),
        Expr::Num(_) | Expr::Field(..) | Expr::Name(_) | Expr::Str(_) => None,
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
    if let Some(n) = e.names().into_iter().next() {
        return Err(Error::UnknownName(n));
    }
    let fields = e.fields();
    let (m, f) = fields.first().ok_or(Error::NoTimeBase)?;
    let path = format!("{m}.{f}");
    let (table, _) = log.field_column(&path).filter(|(_, c)| c.is_num()).ok_or(Error::UnknownField(path))?;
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
    f("fmod", "fmod(a, b)", "remainder of a / b, with a's sign (a % b has b's)"),
    f(
        "mode",
        "mode(\"NAME\", ...)",
        "1 while in any of these flight modes (names in quotes, or numbers), else 0, e.g. where(x, mode(\"AUTO\"))",
    ),
    f("where", "where(x, cond)", "x where cond is true, a gap elsewhere (e.g. where(BAT.Curr, GPS.Status >= 3))"),
    f("hypot", "hypot(a, b, ...)", "vector length sqrt(a² + b² + ...) (also mag)"),
    f("mag", "mag(a, b, ...)", "vector length"),
    f("constrain", "constrain(x, lo, hi)", "clamp x to lo..hi (also clamp)"),
    f("clamp", "clamp(x, lo, hi)", "clamp x to lo..hi"),
    f("diff", "diff(x[, key])", "change from the previous sample, across gaps (the key is MAVExplorer's, and not needed)"),
    f(
        "delta",
        "delta(x[, key[, time_us]])",
        "rate of change per second, by the rows' times or by a time field in µs (the key is MAVExplorer's)",
    ),
    f("integrate", "integrate(x)", "running integral over time"),
    f("cumsum", "cumsum(x)", "running sum of samples"),
    f(
        "lowpass",
        "lowpass(x, factor)",
        "low-pass filter; factor 0..1, higher = smoother (MAVExplorer's lowpass(x, key, factor) works too)",
    ),
    f("mavg", "mavg(x, n)", "centered moving average over n samples (also smooth)"),
    f("smooth", "smooth(x, n)", "centered moving average over n samples"),
    f(
        "lpf2",
        "lpf2(x, hz)",
        "2-pole low-pass filter (ArduPilot's LowPassFilter2p, used for gyro, accel and D-term filtering) at the series' typical rate",
    ),
    f(
        "lpf",
        "lpf(x, hz)",
        "low-pass filter with its cutoff in Hz (ArduPilot's first-order LowPassFilter), stepped by each sample's time",
    ),
    f("hpf", "hpf(x, hz)", "high-pass filter with its cutoff in Hz: x - lpf(x, hz)"),
    f("zlpf", "zlpf(x, hz)", "lpf run forward and then backward: no lag, steeper (analysis only)"),
    f("zlpf2", "zlpf2(x, hz)", "lpf2 run forward and then backward: no lag, steeper (analysis only)"),
    f("mmed", "mmed(x, n)", "centered moving median over n samples"),
    f("despike", "despike(x, n[, t])", "x with outliers (beyond t = 3 scaled MADs from the moving median over n) replaced by that median"),
    f("rms", "rms(x, n)", "centered moving RMS over n samples"),
    f("mstd", "mstd(x, n)", "centered moving standard deviation over n samples"),
    f("unwrap", "unwrap(x[, period])", "angle without its ±180° or 0/360° jumps; degrees, or give 2*pi for radians"),
    f("shift", "shift(x, dt)", "x moved later by dt seconds (earlier if negative), to check lag"),
    f("dt", "dt(x)", "seconds since the previous row of x's first field"),
    f("rate", "rate(x)", "rate of x's first field's rows in Hz, to spot logging drops"),
    f(
        "param",
        "param(\"NAME\"[, default])",
        "a parameter's value at each sample, as it was changed in flight; default if the log doesn't have it",
    ),
    f("first", "first(x, cond)", "x's value where cond first holds (and x has a value), at every sample"),
    f(
        "earth_field",
        "earth_field(lat, lon, axis)",
        "the WMM2025 Earth field at a position in degrees, when the log was flown: axis 0 north, 1 east, 2 down, in mGauss",
    ),
    f("declination", "declination(lat, lon)", "the WMM2025 magnetic declination at a position, in degrees"),
    f("bit", "bit(x, n)", "1 if bit n of x is set (bit 0 is the lowest), else 0"),
    f("xor", "xor(a, b)", "bitwise exclusive or (^ is a power, as in MAVExplorer)"),
];

/// MAVExplorer's functions of whole messages (`expected_mag(GPS, ATT).x`), for autocomplete
/// and help. They are written out over the messages' fields when parsed.
pub fn message_functions() -> impl Iterator<Item = FnInfo> {
    mavextra::FUNCTIONS.iter().map(|&(name, signature, help)| FnInfo { name, signature, help })
}

pub fn eval_str(log: &Log, s: &str) -> Result<Series, Error> {
    eval(log, &parse(s)?)
}

/// An expression and MAVExplorer's legend label after it, if any: `ATT.Roll<Roll>` is
/// `ATT.Roll` labeled "Roll". (No expression ends in `>`, so the suffix can't be one.)
pub fn split_label(s: &str) -> (&str, Option<&str>) {
    let t = s.trim_end();
    let label = t.strip_suffix('>').and_then(|rest| {
        let open = rest.rfind('<')?;
        let label = &rest[open + 1..];
        // Not an operator pair such as `a << b>`: a label starts with neither < nor =.
        let ok = !label.is_empty() && !label.starts_with(['<', '=', '>']) && open > 0;
        ok.then_some((&rest[..open], label))
    });
    match label {
        Some((e, l)) => (e, Some(l)),
        None => (s, None),
    }
}

/// `e` without spaces, for a graph spec (where spaces separate expressions): `and` and `or`
/// become `&&` and `||`, and quoted text is kept as it is.
pub fn compact(e: &str) -> String {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        out.push_str(match word.as_str() {
            "and" => "&&",
            "or" => "||",
            w => w,
        });
        word.clear();
    };
    for c in e.chars() {
        if let Some(q) = quote {
            out.push(c);
            if c == q {
                quote = None;
            }
        } else if ident(c) {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            if c == '\'' || c == '"' {
                quote = Some(c);
                out.push(c);
            } else if !c.is_whitespace() {
                out.push(c);
            }
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Split a MAVExplorer graph spec ("ATT.Roll ATT.DesRoll:2") into expressions,
/// each with a flag for the secondary (right) axis.
pub fn split_graph_spec(spec: &str) -> Vec<(String, bool)> {
    let mut words = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in spec.chars() {
        match c {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = (depth - 1).max(0), // a stray ')' doesn't stop the split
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
    // A legend label (`ATT.Roll<Roll>`, `BAT.Curr:2<Amps>`) is dropped: Strake's legend names
    // a series by its expression.
    let words: Vec<String> = words
        .into_iter()
        .map(|w| match split_label(&w) {
            (e, Some(_)) => e.to_string(),
            _ => w,
        })
        .collect();
    // `and` and `or` are operators too ("A > 1 and B > 1")
    let is_op = |w: &str| w == "and" || w == "or" || (!w.is_empty() && w.chars().all(|c| "+-*/%^<>=!&|".contains(c)));
    let ends_op = |w: &str| {
        (w.ends_with(|c: char| "+-*/%^<>=&|,".contains(c)) && !w.ends_with(":2"))
            || w.ends_with(" and")
            || w.ends_with(" or")
    };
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

    /// Values from Python 3.
    #[test]
    fn modulo_as_in_python() {
        for (x, y, want) in [
            (5.0, 3.0, 2.0),
            (-5.0, 3.0, 1.0),
            (5.0, -3.0, -1.0),
            (-5.0, -3.0, -2.0),
            (5.5, -2.0, -0.5),
            (6.0, -3.0, 0.0),
        ] {
            assert_eq!(modulo(x, y), want, "{x} % {y}");
        }
        assert!(modulo(5.0, 0.0).is_nan());
    }

    #[test]
    fn renaming_a_name_leaves_the_rest() {
        assert_eq!(
            rename_name("abs(Err) + Err*2 - Errs + ATT.Err", "Err", "RollErr").as_deref(),
            Some("abs(RollErr) + RollErr*2 - Errs + ATT.Err")
        );
        // a function of the same name is not the series
        assert_eq!(rename_name("abs(abs)", "abs", "x").as_deref(), Some("abs(x)"));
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
    fn diff_is_the_change_from_the_last_sample() {
        let l = log();
        let v = |e: &str| eval_str(&l, e).unwrap().values;
        assert_eq!(v("diff(ATT.Roll)"), [0.0, 1.0, 1.0], "the first sample has no change");
        assert_eq!(v("diff(ATT.DesRoll)"), [0.0, 1.0, -0.5]);
        assert!(matches!(eval_str(&l, "diff(5)"), Err(Error::NoTimeBase)), "no field, no samples");
        assert!(eval_str(&l, "delta(ATT.Roll, 2, 3, 4)").is_err(), "one to three");
        assert!(eval_str(&l, "diff(ATT.Roll, 2, 3)").is_err(), "one or two");
        // A gap is stepped over: the next value is compared with the last before it.
        assert!(v("diff(where(ATT.DesRoll, ATT.Roll != 2))")[1].is_nan());
        assert_eq!(v("diff(where(ATT.DesRoll, ATT.Roll != 2))")[2], 0.5);
        // The key never changes the meaning: diff is the change, delta the rate, either way.
        assert_eq!(v("diff(ATT.DesRoll)"), v("diff(ATT.DesRoll, 'k')"));
        assert_eq!(v("delta(ATT.DesRoll)"), v("delta(ATT.DesRoll, 0)"));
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
        // Without a message, a bare name is a custom series, unknown until expanded.
        assert_eq!(parse("Roll > 1").unwrap().names(), ["Roll"]);
        assert_eq!(eval_str(&log(), "Roll > 1").unwrap_err(), Error::UnknownName("Roll".into()));
    }

    #[test]
    fn custom_series_expand() {
        let defs = |n: &str| match n {
            "Err" => Some(parse("ATT.DesRoll - ATT.Roll").unwrap()),
            "AbsErr" => Some(parse("abs(Err)").unwrap()),
            "Loop" => Some(parse("Loop2 + 1").unwrap()),
            "Loop2" => Some(parse("ATT.Roll * Loop").unwrap()),
            "Self" => Some(parse("Self").unwrap()),
            _ => None,
        };
        let e = parse("AbsErr * 2 + Err").unwrap().expand(&defs).unwrap();
        assert_eq!(e, parse("abs(ATT.DesRoll - ATT.Roll) * 2 + (ATT.DesRoll - ATT.Roll)").unwrap());
        assert_eq!(eval(&log(), &e).unwrap().values, vec![1.5, 1.5, 1.0]);
        assert_eq!(parse("Loop").unwrap().expand(&defs).unwrap_err(), Error::Cycle("Loop".into()));
        assert_eq!(parse("Self").unwrap().expand(&defs).unwrap_err(), Error::Cycle("Self".into()));
        assert_eq!(parse("Nope + 1").unwrap().expand(&defs).unwrap_err(), Error::UnknownName("Nope".into()));
        // the same name twice is not a cycle
        assert!(parse("Err + Err").unwrap().expand(&defs).is_ok());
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

    /// mode(): 1 while in the modes named or numbered, from each mode change on.
    #[test]
    fn mode_marks_the_modes_named() {
        let mut l = log();
        l.vehicle = logcore::VehicleType::Copter;
        let change =
            |time: f64, num: u32, name: &str| logcore::ModeChange { time, num, name: name.into(), reason: None };
        // ATT rows at 1, 2, 3: LOITER (5) from 1.5, AUTO (3) from 3.
        l.modes = vec![change(1.5, 5, "LOITER"), change(3.0, 3, "AUTO")];
        let v = |e: &str| eval_str(&l, e).unwrap_or_else(|err| panic!("{e}: {err}")).values;
        assert_eq!(v("ATT.Roll * 0 + mode(\"LOITER\")"), [0.0, 1.0, 0.0], "none before the first change");
        assert_eq!(v("ATT.Roll * 0 + mode(\"loiter\", \"AUTO\")"), [0.0, 1.0, 1.0]);
        assert_eq!(v("ATT.Roll * 0 + mode(3)"), [0.0, 0.0, 1.0]);
        // A mode the log never enters is 0; one the vehicle doesn't have is an error.
        assert_eq!(v("ATT.Roll * 0 + mode(\"RTL\")"), [0.0, 0.0, 0.0]);
        assert!(
            matches!(eval_str(&l, "ATT.Roll + mode(\"LOITR\")"), Err(Error::InvalidArg(m)) if m.contains("LOITER"))
        );
        assert!(matches!(eval_str(&l, "ATT.Roll + mode(ATT.Roll)"), Err(Error::InvalidArg(_))));
        assert!(matches!(eval_str(&l, "ATT.Roll + mode(1e20)"), Err(Error::InvalidArg(_))));
        assert!(eval_str(&l, "where(ATT.Roll, mode(\"AUTO\"))").unwrap().values[..2].iter().all(|x| x.is_nan()));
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
            // Those that take a name, a choice of axis, or modes.
            let e = match f.name {
                "param" => "ATT.Roll + param(\"NOPE\", 0.5)".to_string(),
                "earth_field" => "earth_field(ATT.Roll, 0.5, 2)".to_string(),
                "mode" => "ATT.Roll + mode(0)".to_string(),
                _ => e,
            };
            assert!(eval_str(&l, &e).is_ok(), "{} failed: {:?}", e, eval_str(&l, &e).err());
        }
    }

    /// MAVExplorer's stateful functions take a key (a string or a number) naming their
    /// saved state; here it is read past, and each keeps MAVExplorer's meaning.
    #[test]
    fn mavexplorer_keyed_functions() {
        let l = log();
        // diff(x, key): the change from the previous sample. ATT.Roll is 1, 2, 3.
        assert_eq!(eval_str(&l, "diff(ATT.Roll, \"r\")").unwrap().values, [0.0, 1.0, 1.0]);
        assert_eq!(eval_str(&l, "diff(ATT.Roll, 'r')").unwrap().values, [0.0, 1.0, 1.0]);
        // delta(x, key[, time_us]): per second, by the rows' times or by a µs field.
        assert_eq!(eval_str(&l, "delta(ATT.Roll*2, 0)").unwrap().values, [0.0, 2.0, 2.0]);
        assert_eq!(eval_str(&l, "delta(ATT.Roll, 'x', ATT.Roll*1e6)").unwrap().values, [0.0, 1.0, 1.0]);
        // lowpass(x, key, factor) is lowpass(x, factor).
        assert_eq!(
            eval_str(&l, "lowpass(ATT.Roll, \"lp\", 0.5)").unwrap().values,
            eval_str(&l, "lowpass(ATT.Roll, 0.5)").unwrap().values
        );
        assert_eq!(eval_str(&l, "lowpass(ATT.Roll, 0, 0.5)").unwrap().values, [1.0, 1.5, 2.25]);
        // delta(x) is delta(x, key) by the rows' times.
        assert_eq!(eval_str(&l, "delta(ATT.Roll*2)").unwrap().values, [0.0, 2.0, 2.0]);
        // A string anywhere else is an error, and so is one never closed.
        assert!(matches!(eval_str(&l, "ATT.Roll + \"a\""), Err(Error::InvalidArg(_))));
        assert!(matches!(parse("diff(ATT.Roll, \"r)"), Err(Error::Parse { .. })));
    }

    #[test]
    fn earth_field_arity_is_an_error() {
        let l = log();
        for e in ["earth_field()", "earth_field(1)", "declination()", "declination(1, 2, 3)"] {
            assert!(matches!(eval_str(&l, &format!("ATT.Roll + {e}")), Err(Error::Arity(_))), "{e}");
        }
    }

    /// delta's slope: a gap stays a gap and is stepped over; a repeated time repeats.
    #[test]
    fn slope_matches_mavexplorer_delta() {
        let v = [1.0, f64::NAN, 3.0, 5.0];
        let t = [0.0, 1.0, 2.0, 2.0];
        let s = slope(&v, &t);
        assert_eq!(s[0], 0.0);
        assert!(s[1].is_nan());
        assert_eq!(s[2], 1.0);
        assert_eq!(s[3], 1.0);
        // a time not yet known doesn't spoil the next slope
        let s = slope(&[1.0, 2.0, 4.0], &[0.0, f64::NAN, 2.0]);
        assert!(s[1].is_nan());
        assert_eq!(s[2], 1.5);
    }

    /// MAVExplorer's `expr{condition}`: points only where the condition holds.
    #[test]
    fn mavexplorer_conditions() {
        let l = log();
        let v = |e: &str| eval_str(&l, e).unwrap_or_else(|err| panic!("{e}: {err}")).values;
        // ATT.Roll is 1, 2, 3; ATT.DesRoll 1.5, 2.5, 2.
        let r = v("ATT.Roll{ATT.DesRoll > 1.8}");
        assert!(r[0].is_nan() && r[1..] == [2.0, 3.0]);
        // The condition applies to all that comes before it.
        let r = v("ATT.DesRoll - ATT.Roll {ATT.Roll >= 2}");
        assert!(r[0].is_nan() && r[1..] == [0.5, -1.0]);
        assert_eq!(parse("A.b-C.d{E.f==1}").unwrap(), parse("where(A.b-C.d, E.f==1)").unwrap());
        // Inside brackets and a call's arguments too, so a transform can wrap one.
        assert_eq!(parse("lowpass(A.b{C.d}, 0.9)").unwrap(), parse("lowpass(where(A.b, C.d), 0.9)").unwrap());
        assert_eq!(parse("(A.b{C.d}) * 2").unwrap(), parse("where(A.b, C.d) * 2").unwrap());
        // Python's and / or, as conditions are written there.
        assert_eq!(parse("A.b > 1 and C.d or E.f").unwrap(), parse("A.b > 1 && C.d || E.f").unwrap());
        assert!(matches!(parse("A.b{C.d"), Err(Error::Parse { .. })));
        assert!(matches!(parse("A.b{C.d} + 1"), Err(Error::Parse { .. })), "the condition ends the expression");
    }

    /// MAVExplorer's `expr<label>`: read past (Strake's legend names a series by its
    /// expression).
    #[test]
    fn mavexplorer_labels() {
        assert_eq!(split_label("ATT.Roll<Roll>"), ("ATT.Roll", Some("Roll")));
        assert_eq!(split_label("ATT.Roll<Roll angle> "), ("ATT.Roll", Some("Roll angle")));
        assert_eq!(split_label("ATT.Roll"), ("ATT.Roll", None));
        assert_eq!(split_label("A.b < C.d"), ("A.b < C.d", None));
        assert_eq!(parse("ATT.Roll<Roll>").unwrap(), parse("ATT.Roll").unwrap());
        assert_eq!(
            split_graph_spec("ATT.Roll<Roll> BAT.Curr:2<Amps> GPS.Alt{GPS.Status >= 3}"),
            [
                ("ATT.Roll".to_string(), false),
                ("BAT.Curr".to_string(), true),
                ("GPS.Alt{GPS.Status >= 3}".to_string(), false)
            ]
        );
        // and / or between words are operators, not separators
        assert_eq!(
            split_graph_spec("A.x > 1 and B.y < 2 C.z"),
            [("A.x > 1 and B.y < 2".to_string(), false), ("C.z".to_string(), false)]
        );
    }

    #[test]
    fn compact_keeps_and_or() {
        assert_eq!(compact("GPS.Alt{GPS.Status >= 3 and GPS.NSats >= 6}"), "GPS.Alt{GPS.Status>=3&&GPS.NSats>=6}");
        assert_eq!(compact("A.x or(B.y)"), "A.x||(B.y)");
        assert_eq!(compact("Command.and + lowpass(x, 'a b', 0.9)"), "Command.and+lowpass(x,'a b',0.9)");
        assert_eq!(parse(&compact("A.x > 1 and B.y < 2")).unwrap(), parse("A.x > 1 and B.y < 2").unwrap());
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
        let s = eval_str(&l, "delta(ATT.Roll)").unwrap();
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

    /// A log with one message `X` of field `V` at times `t`.
    fn one(t: Vec<f64>, v: Vec<f64>) -> Log {
        let mut l = Log::new(LogFormat::DataFlashBin);
        l.messages.insert(
            "X".into(),
            MsgTable {
                name: "X".into(),
                base: "X".into(),
                instance: None,
                fields: vec![FieldMeta { name: "V".into(), ..Default::default() }],
                columns: vec![Column::Num(v)],
                time: t,
            },
        );
        l
    }

    fn vals(l: &Log, e: &str) -> Vec<f64> {
        eval_str(l, e).unwrap_or_else(|err| panic!("{e}: {err}")).values
    }

    #[test]
    fn bitwise_operators_bind_tighter_than_comparisons() {
        let l = one(vec![0.0, 1.0, 2.0, 3.0], vec![0.0, 4.0, 5.0, 12.0]);
        assert_eq!(vals(&l, "X.V & 4"), vec![0.0, 4.0, 4.0, 4.0]);
        // Python's reading, not C's: (X.V & 4) != 0
        assert_eq!(vals(&l, "X.V & 4 != 0"), vec![0.0, 1.0, 1.0, 1.0]);
        assert_eq!(vals(&l, "X.V | 1"), vec![1.0, 5.0, 5.0, 13.0]);
        assert_eq!(vals(&l, "X.V >> 2"), vec![0.0, 1.0, 1.0, 3.0]);
        assert_eq!(vals(&l, "X.V * 0 + (1 << 2 + 1)"), vec![8.0; 4]);
        assert_eq!(vals(&l, "X.V & 1 | 2"), vec![2.0, 2.0, 3.0, 2.0]);
        assert_eq!(vals(&l, "bit(X.V, 2)"), vec![0.0, 1.0, 1.0, 1.0]);
        assert_eq!(vals(&l, "bit(X.V, 0)"), vec![0.0, 0.0, 1.0, 0.0]);
        assert_eq!(vals(&l, "xor(X.V, 5)"), vec![5.0, 1.0, 0.0, 9.0]);
        // && and || still lex as logic, not as two bitwise operators
        assert_eq!(vals(&l, "X.V & 4 && X.V & 1"), vec![0.0, 0.0, 1.0, 0.0]);
        // ^ is still a power
        assert_eq!(vals(&l, "X.V ^ 2"), vec![0.0, 16.0, 25.0, 144.0]);
    }

    #[test]
    fn bitwise_gaps() {
        let l = one(vec![0.0, 1.0, 2.0], vec![f64::NAN, 2.5, 3.0]);
        let v = vals(&l, "X.V & 1");
        assert!(v[0].is_nan() && v[1].is_nan() && v[2] == 1.0, "{v:?}");
        assert!(vals(&l, "X.V << -1")[2].is_nan());
        assert!(vals(&l, "X.V >> 64")[2].is_nan());
        assert!(vals(&l, "bit(X.V, 64)")[2].is_nan());
    }

    #[test]
    fn unwrap_removes_wraps() {
        let l = one(vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0], vec![170.0, -175.0, -160.0, f64::NAN, 175.0, 10.0]);
        let v = vals(&l, "unwrap(X.V)");
        assert_eq!(&v[..3], &[170.0, 185.0, 200.0]);
        assert!(v[3].is_nan());
        // after the gap, carries on from the last value: -160 -> 175 is a wrap backwards
        assert_eq!(&v[4..], &[175.0, 10.0]);
        // radians
        let pi = std::f64::consts::PI;
        let l = one(vec![0.0, 1.0], vec![3.0, -3.0]);
        let v = vals(&l, "unwrap(X.V, 2 * pi)");
        assert!((v[1] - (2.0 * pi - 3.0)).abs() < 1e-12, "{v:?}");
        assert!(eval_str(&l, "unwrap(X.V, 0)").is_err());
    }

    #[test]
    fn shift_delays_a_series() {
        let l = one(vec![0.0, 1.0, 2.0, 3.0], vec![10.0, 20.0, 30.0, 40.0]);
        let v = vals(&l, "shift(X.V, 1)");
        assert!(v[0].is_nan());
        assert_eq!(&v[1..], &[10.0, 20.0, 30.0]);
        let v = vals(&l, "shift(X.V, -2)");
        // earlier by 2 s: nothing past the series' end, rather than its last value held
        assert_eq!(&v[..2], &[30.0, 40.0]);
        assert!(v[2].is_nan() && v[3].is_nan(), "{v:?}");
        // the lag between a series and itself shifted
        assert_eq!(&vals(&l, "X.V - shift(X.V, 1)")[1..], &[10.0, 10.0, 10.0]);
        assert!(eval_str(&l, "shift(X.V, X.V)").is_err());
    }

    #[test]
    fn lpf_step_response_matches_first_order() {
        // A unit step sampled at 1 kHz through a 1 Hz filter reaches 1 - 1/e after 1/(2π) s.
        let n = 2000;
        let t: Vec<f64> = (0..n).map(|i| i as f64 / 1000.0).collect();
        let x: Vec<f64> = (0..n).map(|i| if i == 0 { 0.0 } else { 1.0 }).collect();
        let l = one(t.clone(), x);
        let v = vals(&l, "lpf(X.V, 1)");
        let tau = 1.0 / (2.0 * std::f64::consts::PI);
        let i = (tau * 1000.0).round() as usize;
        assert!((v[i] - (1.0 - (-t[i] / tau).exp())).abs() < 0.005, "{}", v[i]);
        let h = vals(&l, "hpf(X.V, 1)");
        assert!((h[i] + v[i] - 1.0).abs() < 1e-12);
        // the same cutoff at a different logging rate gives the same response
        let t2: Vec<f64> = (0..n / 4).map(|i| i as f64 / 250.0).collect();
        let l2 = one(t2.clone(), (0..n / 4).map(|i| if i == 0 { 0.0 } else { 1.0 }).collect());
        let v2 = vals(&l2, "lpf(X.V, 1)");
        let j = (tau * 250.0).round() as usize;
        assert!((v2[j] - (1.0 - (-t2[j] / tau).exp())).abs() < 0.02, "{}", v2[j]);
        assert!(eval_str(&l, "lpf(X.V, 0)").is_err());
    }

    #[test]
    fn lpf2_is_the_firmware_biquad() {
        // At 1 kHz: a constant passes unchanged from the first sample (the firmware's reset),
        // and a sine at the cutoff comes out at 1/sqrt(2) (Butterworth, -3 dB).
        let fs = 1000.0;
        let n = 4000;
        let t: Vec<f64> = (0..n).map(|i| i as f64 / fs).collect();
        let l = one(t.clone(), vec![2.5; n]);
        assert!(vals(&l, "lpf2(X.V, 20)").iter().all(|y| (y - 2.5).abs() < 1e-9));
        let sine = |f: f64| t.iter().map(|&x| (2.0 * std::f64::consts::PI * f * x).sin()).collect::<Vec<_>>();
        let peak = |e: &str, f: f64| {
            let y = vals(&one(t.clone(), sine(f)), e);
            y[n / 2..].iter().fold(0.0f64, |m, v| m.max(v.abs()))
        };
        assert!((peak("lpf2(X.V, 20)", 20.0) - 0.5f64.sqrt()).abs() < 0.01);
        // 2 poles: a decade above, about 1/100
        assert!(peak("lpf2(X.V, 20)", 200.0) < 0.012);
        // the cutoff is held under 0.4 of the sample rate, as in the firmware
        let fast = one(t.clone(), sine(300.0));
        assert_eq!(vals(&fast, "lpf2(X.V, 450)"), vals(&fast, "lpf2(X.V, 900)"));
        // gaps stay gaps and don't upset the filter
        let mut g = vec![1.0; 10];
        g[3] = f64::NAN;
        let y = vals(&one(t[..10].to_vec(), g), "lpf2(X.V, 20)");
        assert!(y[3].is_nan() && (y[9] - 1.0).abs() < 1e-9);
        assert!(eval_str(&l, "lpf2(X.V, 0)").is_err());
        // a cutoff far below the sample rate still starts at the first value
        let slow = vals(&l, "lpf2(X.V, 0.000001)");
        assert!(slow.iter().all(|y| (y - 2.5).abs() < 1e-6), "{:?}", &slow[..3]);
    }

    #[test]
    fn dt_and_rate() {
        let l = one(vec![0.0, 0.1, 0.2, 0.5], vec![1.0, 2.0, 3.0, 4.0]);
        let d = vals(&l, "dt(X.V)");
        assert!(d[0].is_nan());
        assert!((d[1] - 0.1).abs() < 1e-12 && (d[3] - 0.3).abs() < 1e-12);
        let r = vals(&l, "rate(X.V)");
        assert!((r[1] - 10.0).abs() < 1e-9 && (r[3] - 1.0 / 0.3).abs() < 1e-9);
        // on another time base, the argument's own rows' rate, held between them
        let mut l = l;
        let mut y = l.messages["X"].clone();
        (y.name, y.base, y.time) = ("Y".into(), "Y".into(), vec![0.0, 1.0, 2.0, 3.0]);
        l.messages.insert("Y".into(), y);
        let r = vals(&l, "Y.V * 0 + rate(X.V)");
        assert!((r[1] - 1.0 / 0.3).abs() < 1e-9, "{r:?}");
        // each its own rate, not 1 everywhere
        let r = vals(&l, "rate(Y.V) / rate(X.V)");
        assert!((r[1] - 0.3).abs() < 1e-9, "{r:?}");
        // a bad argument is an error, even with another field giving the times
        assert!(matches!(eval_str(&l, "Y.V * 0 + rate(NOPE.Foo)"), Err(Error::UnknownField(_))));
        assert!(matches!(eval_str(&l, "Y.V + rate(X.V + NOPE.Foo)"), Err(Error::UnknownField(_))));
        assert!(eval_str(&l, "Y.V + rate(123)").is_err());
    }

    #[test]
    fn bitwise_results_beyond_exact_floats_are_gaps() {
        let l = one(vec![0.0], vec![1.0]);
        assert!(vals(&l, "X.V << 63")[0].is_nan());
        assert!(vals(&l, "X.V << 54")[0].is_nan());
        assert_eq!(vals(&l, "X.V << 52"), vec![(1u64 << 52) as f64]);
        assert!(eval_str(&l, "mstd(X.V, 0/0)").is_err());
    }

    #[test]
    fn moving_std_keeps_precision_far_from_the_first_value() {
        // A ±1 square wave that steps up by 1e9 early on: the std of any 4 samples after the
        // step is 1, though sums from the first value would be around 1e23.
        let n = 200_000;
        let v: Vec<f64> =
            (0..n).map(|i| if i < 100 { 0.0 } else { 1e9 } + if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let w = windowed_moments(&v, 4);
        for &(c, mean, var) in w.iter().skip(n - 10).take(5) {
            assert_eq!(c, 4);
            assert!((var.sqrt() - 1.0).abs() < 1e-3, "std {}", var.sqrt());
            assert!((mean - 1e9).abs() < 1e-3, "mean {mean}");
        }
        // With gaps: NaNs are skipped, and a window of only NaNs has no value.
        let w = windowed_moments(&[1.0, f64::NAN, f64::NAN, f64::NAN, 3.0], 1);
        assert_eq!(w[0], (1, 1.0, 0.0));
        assert_eq!(w[1].0, 0);
    }

    #[test]
    fn moving_rms_and_std() {
        let l = one(vec![0.0, 1.0, 2.0, 3.0], vec![1000.0, 1002.0, 1000.0, 1002.0]);
        let s = vals(&l, "mstd(X.V, 4)");
        // window of 4 centered: samples 0..2 at i=0, 0..3 at i=1, 0..4 at i=2
        assert!((s[2] - 1.0).abs() < 1e-9, "{s:?}");
        let r = vals(&l, "rms(X.V - 1001, 4)");
        assert!((r[2] - 1.0).abs() < 1e-9, "{r:?}");
    }

    #[test]
    fn bitwise_not() {
        let l = one(vec![0.0, 1.0, 2.0], vec![0.0, 5.0, 0.5]);
        // As Python: ~x is -x - 1; not a whole number: no value.
        let v = vals(&l, "~X.V");
        assert_eq!(&v[..2], &[-1.0, -6.0]);
        assert!(v[2].is_nan());
        // Clearing a bit with a mask.
        let l = one(vec![0.0, 1.0], vec![7.0, 12.0]);
        assert_eq!(vals(&l, "X.V & ~4"), vec![3.0, 8.0]);
    }

    #[test]
    fn moving_median_and_despike() {
        let t: Vec<f64> = (0..9).map(|i| i as f64).collect();
        let l = one(t, vec![1.0, 2.0, 3.0, 100.0, 5.0, 6.0, 7.0, f64::NAN, 9.0]);
        let m = vals(&l, "mmed(X.V, 3)");
        assert_eq!(&m[..7], &[1.5, 2.0, 3.0, 5.0, 6.0, 6.0, 6.5]);
        // The spike becomes the median around it; everything else is left alone.
        let d = vals(&l, "despike(X.V, 5)");
        assert_eq!(d[3], 5.0);
        assert_eq!(&d[..3], &[1.0, 2.0, 3.0]);
        assert_eq!(&d[4..7], &[5.0, 6.0, 7.0]);
        assert!(d[7].is_nan());
        assert!(eval_str(&l, "despike(X.V, 5, 0)").is_err());
    }

    #[test]
    fn filters_survive_bad_times_and_shifts_lose_no_bits() {
        // A NaN time is a gap; the filter carries on after it.
        let y = first_order_lowpass(&[1.0, 1.0, 2.0, 2.0], &[0.0, f64::NAN, 1.0, 2.0], 1.0);
        assert!(y[1].is_nan());
        assert!(y[2] > 1.0 && y[3] > y[2]);
        // Steps of infinity or subnormal size give no rate: the series comes back as is.
        let l = one(vec![0.0, f64::INFINITY], vec![1.0, 2.0]);
        assert_eq!(vals(&l, "lpf2(X.V, 5)"), vec![1.0, 2.0]);
        let l = one(vec![0.0, 1e-320, 2e-320], vec![1.0, 2.0, 3.0]);
        assert!(vals(&l, "lpf2(X.V, 5)").iter().all(|v| v.is_finite()));
        // Bits pushed out of the top are no answer, not zero.
        let l = one(vec![0.0], vec![1.0]);
        assert!(vals(&l, "(X.V << 50) << 14")[0].is_nan());
        assert_eq!(vals(&l, "X.V << 52")[0], (1u64 << 52) as f64);
        // shift's cut past the end holds with NaN times at the end of the table.
        // dt checks what it is given, though it reads only the rows' times.
        let l = one(vec![0.0, 1.0], vec![1.0, 2.0]);
        assert!(matches!(eval_str(&l, "dt(X.V + Nope)"), Err(Error::UnknownName(_))));
        assert!(matches!(eval_str(&l, "dt(foo(X.V))"), Err(Error::UnknownFunction(_))));
        let l = one(vec![0.0, 1.0, 2.0, f64::NAN], vec![1.0, 2.0, 3.0, 4.0]);
        let v = vals(&l, "shift(X.V, -1)");
        assert_eq!(v[1], 3.0);
        assert!(v[2].is_nan());
    }

    #[test]
    fn kth_of_two_sorted_runs() {
        let (a, b) = ([1.0, 4.0, 9.0], [2.0, 3.0, 10.0, 11.0]);
        let mut all: Vec<f64> = a.iter().chain(&b).copied().collect();
        all.sort_by(f64::total_cmp);
        for (r, want) in all.iter().enumerate() {
            assert_eq!(kth_of_two(|i| a[i], 3, |j| b[j], 4, r), *want, "r = {r}");
            assert_eq!(kth_of_two(|j| b[j], 4, |i| a[i], 3, r), *want, "r = {r}, swapped");
        }
        assert_eq!(kth_of_two(|_| 0.0, 0, |j| b[j], 4, 2), 10.0);
    }

    #[test]
    fn zero_lag_filters_do_not_delay_a_peak() {
        // A smooth bump at t = 5 s, sampled at 100 Hz: lpf moves its peak later, zlpf doesn't.
        let t: Vec<f64> = (0..1000).map(|i| i as f64 / 100.0).collect();
        let v: Vec<f64> = t.iter().map(|t| (-(t - 5.0) * (t - 5.0)).exp()).collect();
        let l = one(t.clone(), v);
        let peak = |e: &str| {
            let y = vals(&l, e);
            let i = (0..y.len()).max_by(|&a, &b| y[a].total_cmp(&y[b])).unwrap();
            t[i]
        };
        assert!(peak("lpf(X.V, 0.5)") > 5.1);
        assert!((peak("zlpf(X.V, 0.5)") - 5.0).abs() < 0.02);
        assert!(peak("lpf2(X.V, 0.5)") > 5.1);
        assert!((peak("zlpf2(X.V, 0.5)") - 5.0).abs() < 0.02);
    }
}
