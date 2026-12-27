//! Editing a plot series in place: the expression editor with autocomplete, and the
//! one-click transforms (derivative, low-pass, difference with another series, …) that
//! rewrite a series' expression.

use egui::text::{CCursor, CCursorRange};
use egui::{Key, Modifiers, RichText};
use logcore::Log;

// ---------------------------------------------------------------- autocomplete

/// Characters that make up a field reference or function name: `GPS[1].Spd`, `wrap_180`.
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '[' | ']')
}

/// The token ending at `caret` (a byte index): its start byte and text.
pub fn token_at(text: &str, caret: usize) -> (usize, &str) {
    // A caret from an earlier frame may sit inside a character of the current text.
    let caret = text.floor_char_boundary(caret);
    let before = &text[..caret];
    let start = before.char_indices().rev().take_while(|(_, c)| is_token_char(*c)).last().map_or(caret, |(i, _)| i);
    (start, &text[start..caret])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    /// Replaces the token being typed.
    pub insert: String,
    /// Shown in the list.
    pub label: String,
    /// Unit, signature or description, shown dimmed.
    pub detail: String,
}

const MAX_SUGGESTIONS: usize = 12;

/// Completions for `token`: a message's fields after `MSG.`, otherwise message names,
/// custom series and functions. Prefix matches come first, then other substring matches; case is ignored.
pub fn suggestions(log: Option<&Log>, token: &str) -> Vec<Suggestion> {
    if token.is_empty() || token.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return Vec::new();
    }
    let rank = |name: &str, want: &str| -> Option<u8> {
        let (n, w) = (name.to_ascii_lowercase(), want.to_ascii_lowercase());
        if n.starts_with(&w) {
            Some(0)
        } else if n.contains(&w) {
            Some(1)
        } else {
            None
        }
    };
    let mut out: Vec<(u8, Suggestion)> = Vec::new();
    if let Some((msg, partial)) = token.rsplit_once('.') {
        let Some(table) = log.and_then(|l| l.table(msg)) else { return Vec::new() };
        // Once the name is complete, only longer names starting with it are worth offering.
        let complete = table.fields.iter().any(|f| f.name == partial);
        for (i, f) in table.fields.iter().enumerate() {
            if !table.columns[i].is_num() {
                continue; // text fields can't be plotted
            }
            if f.name == partial {
                continue; // already typed; longer names (BAT.Curr → BAT.CurrTot) are still offered
            }
            let r = if partial.is_empty() { Some(0) } else { rank(&f.name, partial) };
            if let Some(r) = r.filter(|r| !complete || *r == 0) {
                out.push((
                    r,
                    Suggestion {
                        insert: format!("{msg}.{}", f.name),
                        label: f.name.clone(),
                        detail: f.unit.clone().unwrap_or_default(),
                    },
                ));
            }
        }
    } else {
        // Ranks: 0 and 1 for messages, custom series and functions (starting with the word,
        // then holding it); fields found by their own name follow each (2 and 3), so "att"
        // still offers ATT. first and "roll" finds ATT.Roll without the message typed.
        let rank = |name: &str, want: &str| rank(name, want).map(|r| r * 2);
        if let Some(log) = log {
            for (name, table) in &log.messages {
                if let Some(r) = rank(name, token) {
                    out.push((
                        r,
                        Suggestion { insert: format!("{name}."), label: name.clone(), detail: "message".into() },
                    ));
                }
                for (i, f) in table.fields.iter().enumerate() {
                    // Every table has a time field: not worth listing them all.
                    if !table.columns[i].is_num() || f.name == "TimeUS" || f.name == "TimeMS" {
                        continue;
                    }
                    if let Some(r) = rank(&f.name, token) {
                        let insert = format!("{name}.{}", f.name);
                        out.push((
                            r + 1,
                            Suggestion { label: insert.clone(), insert, detail: f.unit.clone().unwrap_or_default() },
                        ));
                    }
                }
            }
        }
        for d in crate::custom::all() {
            if d.name != token {
                if let Some(r) = rank(&d.name, token) {
                    out.push((
                        r,
                        Suggestion { insert: d.name.clone(), label: d.name, detail: format!("= {}", d.expr) },
                    ));
                }
            }
        }
        for f in expr::FUNCTIONS.iter().copied().chain(expr::message_functions()) {
            if let Some(r) = rank(f.name, token) {
                out.push((
                    r,
                    Suggestion { insert: format!("{}(", f.name), label: f.signature.into(), detail: f.help.into() },
                ));
            }
        }
    }
    out.sort_by(|a, b| {
        a.0.cmp(&b.0).then_with(|| a.1.label.len().cmp(&b.1.label.len())).then_with(|| a.1.label.cmp(&b.1.label))
    });
    out.into_iter().take(MAX_SUGGESTIONS).map(|(_, s)| s).collect()
}

/// Whether `token` is already a whole field reference, like `BAT.Curr`.
fn is_complete_field(log: Option<&Log>, token: &str) -> bool {
    let Some((msg, field)) = token.rsplit_once('.') else { return false };
    log.and_then(|l| l.table(msg)).is_some_and(|t| t.fields.iter().any(|f| f.name == field))
}

// ---------------------------------------------------------------- transforms

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

impl Op {
    pub const ALL: [Op; 4] = [Op::Sub, Op::Add, Op::Mul, Op::Div];

    pub fn symbol(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "-",
            Op::Mul => "*",
            Op::Div => "/",
        }
    }

    /// For menus: the true minus, times and divide signs.
    pub fn label(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "−",
            Op::Mul => "×",
            Op::Div => "÷",
        }
    }
}

/// A field, number or function call: safe on either side of any operator without brackets.
/// (Not one with a condition, `A{B}`: the condition ends an expression.)
fn is_atom(e: &str) -> bool {
    !e.contains('{')
        && matches!(
            expr::parse(e),
            Ok(expr::Expr::Num(_)
                | expr::Expr::Field(..)
                | expr::Expr::Name(_)
                | expr::Expr::Call(..)
                | expr::Expr::Str(_))
        )
}

/// `e` as the left operand of `op`: bracketed only if its own top operator binds more
/// loosely (so `a + b` before `*`, or `x == 0` before `+`).
fn left_operand(e: &str, op: Op) -> String {
    let p = match op {
        Op::Add | Op::Sub => expr::BinOp::Add,
        Op::Mul | Op::Div => expr::BinOp::Mul,
    }
    .precedence();
    match expr::parse(e) {
        // a condition ends an expression: `A{B} - C` doesn't parse
        _ if e.contains('{') => format!("({})", e.trim()),
        Ok(expr::Expr::Bin(o, ..)) if o.precedence() < p => format!("({})", e.trim()),
        Ok(_) => e.trim().to_string(),
        Err(_) => format!("({})", e.trim()),
    }
}

fn bracket(e: &str) -> String {
    if is_atom(e) {
        e.trim().to_string()
    } else {
        format!("({})", e.trim())
    }
}

/// `func(e, extra…)`: function arguments need no brackets.
pub fn wrap(e: &str, func: &str, extra: &[String]) -> String {
    let mut args = vec![e.trim().to_string()];
    args.extend(extra.iter().cloned());
    format!("{func}({})", args.join(", "))
}

/// `a op b` with brackets only where needed: the left side when its operator binds more
/// loosely than `op`, the right side whenever it isn't a single term (so `a - (b - c)`
/// keeps its meaning).
pub fn combine(a: &str, op: Op, b: &str) -> String {
    format!("{} {} {}", left_operand(a, op), op.symbol(), bracket(b))
}

/// `k·e + b`, leaving out a factor of 1 and an offset of 0.
pub fn scale_offset(e: &str, k: f64, b: f64) -> String {
    // Every digit typed: the shortest text that reads back as the same number.
    let fmt = |v: f64| if v != 0.0 && (v.abs() < 1e-4 || v.abs() >= 1e15) { format!("{v:e}") } else { format!("{v}") };
    let mut s = if k == 1.0 { e.trim().to_string() } else { format!("{} * {}", fmt(k), bracket(e)) };
    if b != 0.0 {
        if k == 1.0 && !is_atom(e) {
            s = format!("({s})");
        }
        s = if b < 0.0 { format!("{s} - {}", fmt(-b)) } else { format!("{s} + {}", fmt(b)) };
    }
    s
}

/// The one-click transforms offered on a series, in menu order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transform {
    Derivative,
    Integrate,
    Lowpass(f64),
    MovingAverage(u32),
    Abs,
    Degrees,
    Radians,
    Wrap180,
}

impl Transform {
    pub fn label(self) -> &'static str {
        match self {
            Transform::Derivative => "Derivative (per second)",
            Transform::Integrate => "Integrate over time",
            Transform::Lowpass(_) => "Low-pass",
            Transform::MovingAverage(_) => "Moving average",
            Transform::Abs => "Absolute value",
            Transform::Degrees => "Radians → degrees",
            Transform::Radians => "Degrees → radians",
            Transform::Wrap180 => "Wrap to ±180°",
        }
    }

    pub fn apply(self, e: &str) -> String {
        match self {
            Transform::Derivative => wrap(e, "delta", &[]),
            Transform::Integrate => wrap(e, "integrate", &[]),
            Transform::Lowpass(f) => wrap(e, "lowpass", &[logcore::fmt_num(f)]),
            Transform::MovingAverage(n) => wrap(e, "mavg", &[n.to_string()]),
            Transform::Abs => wrap(e, "abs", &[]),
            Transform::Degrees => wrap(e, "degrees", &[]),
            Transform::Radians => wrap(e, "radians", &[]),
            Transform::Wrap180 => wrap(e, "wrap_180", &[]),
        }
    }
}

/// The unit conversions for a row in `unit` (a log's unit label), by function and menu
/// label: by its unit, or all of them for a row without one (an expression).
pub fn unit_conversions(unit: Option<&str>) -> &'static [(&'static str, &'static str)] {
    const LENGTH: &[(&str, &str)] = &[("feet", "Meters → feet")];
    const SPEED: &[(&str, &str)] = &[("knots", "m/s → knots"), ("kmh", "m/s → km/h"), ("mph", "m/s → mph")];
    const TEMP: &[(&str, &str)] = &[("fahrenheit", "°C → °F")];
    const ALL: &[(&str, &str)] = &[
        ("feet", "Meters → feet"),
        ("knots", "m/s → knots"),
        ("kmh", "m/s → km/h"),
        ("mph", "m/s → mph"),
        ("fahrenheit", "°C → °F"),
    ];
    match unit.map(str::trim) {
        Some("m") => LENGTH,
        Some("m/s") => SPEED,
        Some("degC" | "°C") => TEMP,
        None | Some("") => ALL,
        Some(_) => &[],
    }
}

// ---------------------------------------------------------------- editor widget

/// An expression being edited in a legend row.
#[derive(Clone, Debug, Default)]
pub struct RowEdit {
    /// The row being edited, or `None` for a new row (from "+ Add series").
    pub row: Option<usize>,
    pub text: String,
    pub error: Option<String>,
    /// Highlighted suggestion.
    sel: usize,
    /// The highlight was moved with the arrow keys since the text last changed.
    navigated: bool,
    /// Caret (byte index) as of the last frame.
    caret: usize,
    /// Text when the suggestion list was dismissed with Esc (it reopens once the text changes).
    dismissed_at: Option<String>,
    /// Focus has been requested once.
    focused: bool,
    /// A suggestion was clicked: put the caret here and keep editing.
    refocus_at: Option<usize>,
    popup_hovered: bool,
    /// The suggestions are listed in the editor's own `Ui`, under the field, rather than
    /// floating over what is below: inside a menu, which a click on another layer closes.
    inline: bool,
    /// The field's hint while empty (the default names an expression).
    hint: Option<&'static str>,
}

impl RowEdit {
    pub fn new(row: Option<usize>, text: impl Into<String>) -> Self {
        let text = text.into();
        RowEdit { row, caret: text.len(), text, ..Default::default() }
    }

    /// For a box in a menu: the suggestions listed inline, and focus left to a click (the
    /// menu's other items stay usable from the keyboard when it opens).
    pub fn in_menu(text: impl Into<String>, hint: &'static str) -> Self {
        RowEdit { inline: true, focused: true, hint: Some(hint), ..Self::new(None, text) }
    }
}

pub enum EditOutcome {
    Editing,
    /// Apply this text. `explicit` is true for Enter, false when focus moved elsewhere.
    Apply {
        text: String,
        explicit: bool,
    },
    Cancel,
}

/// Show the editor for `edit` in the current cell, with autocomplete from `log`.
pub fn editor(
    ui: &mut egui::Ui,
    id: egui::Id,
    edit: &mut RowEdit,
    log: Option<&Log>,
    width: f32,
    color: egui::Color32,
) -> EditOutcome {
    // The token being typed, as of the last frame: a suggestion replaces start..end.
    let end = edit.text.floor_char_boundary(edit.caret);
    let (start, token) = token_at(&edit.text, end);
    let token = token.to_string();
    // `BAT.Curr` is complete but `BAT.CurrTot` still matches: Enter applies, Tab completes.
    let complete = is_complete_field(log, &token);
    let popup_open = edit.dismissed_at.as_deref() != Some(edit.text.as_str());
    let sugg = if popup_open { suggestions(log, &token) } else { Vec::new() };
    if edit.sel >= sugg.len() {
        edit.sel = 0;
    }

    // Keys the list owns are taken before the text field sees them.
    let has_focus = ui.memory(|m| m.has_focus(id));
    let mut accept: Option<Suggestion> = None;
    let mut outcome = EditOutcome::Editing;
    if has_focus {
        let take = |ui: &mut egui::Ui, k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if !sugg.is_empty() {
            if take(ui, Key::ArrowDown) {
                edit.sel = (edit.sel + 1) % sugg.len();
                edit.navigated = true;
            }
            if take(ui, Key::ArrowUp) {
                edit.sel = (edit.sel + sugg.len() - 1) % sugg.len();
                edit.navigated = true;
            }
            if take(ui, Key::Tab) {
                accept = Some(sugg[edit.sel].clone());
            }
            if take(ui, Key::Enter) {
                if complete && !edit.navigated {
                    outcome = EditOutcome::Apply { text: edit.text.clone(), explicit: true };
                } else {
                    accept = Some(sugg[edit.sel].clone());
                }
            }
            if take(ui, Key::Escape) {
                edit.dismissed_at = Some(edit.text.clone());
            }
        } else {
            if take(ui, Key::Enter) {
                outcome = EditOutcome::Apply { text: edit.text.clone(), explicit: true };
            }
            if take(ui, Key::Escape) {
                outcome = EditOutcome::Cancel;
            }
        }
    }

    let out = egui::TextEdit::singleline(&mut edit.text)
        .id(id)
        .desired_width(width)
        .font(egui::TextStyle::Monospace)
        .text_color(color)
        .hint_text(RichText::new(edit.hint.unwrap_or("expression, e.g. ATT.Roll")).weak())
        .show(ui);
    let resp = out.response.response.clone();
    if resp.changed() {
        edit.navigated = false;
    }
    if !edit.focused {
        resp.request_focus();
        edit.focused = true;
    }
    if let Some(r) = out.cursor_range {
        let ci = r.primary.index.0;
        edit.caret = edit.text.char_indices().nth(ci).map_or(edit.text.len(), |(b, _)| b);
    }

    // Draw the list under the field.
    if !sugg.is_empty() && (has_focus || edit.popup_hovered) {
        let list = |ui: &mut egui::Ui, edit: &mut RowEdit, accept: &mut Option<Suggestion>| {
            egui::Frame::popup(ui.style())
                .show(ui, |ui| {
                    ui.set_min_width(width.max(220.0));
                    for (i, s) in sugg.iter().enumerate() {
                        let text = format!("{}   {}", s.label, s.detail);
                        let r = ui.selectable_label(i == edit.sel, RichText::new(text).monospace());
                        if r.hovered() {
                            edit.sel = i;
                        }
                        if r.clicked() {
                            *accept = Some(s.clone());
                        }
                    }
                    let hint = if complete && !edit.navigated {
                        "↑↓ choose · Tab insert · Enter apply · Esc close"
                    } else {
                        "↑↓ choose · Tab/Enter insert · Esc close"
                    };
                    ui.label(RichText::new(hint).small().weak());
                })
                .response
        };
        let hovered = if edit.inline {
            list(ui, edit, &mut accept).contains_pointer()
        } else {
            egui::Area::new(id.with("popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(resp.rect.left_bottom() + egui::vec2(0.0, 2.0))
                .show(ui.ctx(), |ui| list(ui, edit, &mut accept))
                .response
                .contains_pointer()
        };
        edit.popup_hovered = hovered;
        // A click on the list's empty space (the hint line) took focus: give it back.
        if edit.popup_hovered && accept.is_none() && ui.input(|i| i.pointer.any_released()) {
            edit.refocus_at = Some(edit.caret.min(edit.text.len()));
        }
    } else {
        edit.popup_hovered = false;
    }

    // Replace the token captured before the field ran. If the text changed under it this
    // frame, the range may no longer fit: skip rather than cut the string wrongly.
    if let Some(s) = accept {
        if start <= end
            && end <= edit.text.len()
            && edit.text.is_char_boundary(start)
            && edit.text.is_char_boundary(end)
        {
            edit.text.replace_range(start..end, &s.insert);
            let caret = start + s.insert.len();
            edit.caret = caret;
            edit.sel = 0;
            edit.navigated = false;
            edit.refocus_at = Some(caret);
        }
    }
    if let Some(caret) = edit.refocus_at.take() {
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let ci = edit.text[..edit.text.floor_char_boundary(caret)].chars().count();
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(ci))));
        state.store(ui.ctx(), id);
        resp.request_focus();
        return EditOutcome::Editing;
    }
    // Clicking elsewhere ends the edit (not a click on the suggestion list).
    if matches!(outcome, EditOutcome::Editing) && resp.lost_focus() && !edit.popup_hovered {
        outcome = EditOutcome::Apply { text: edit.text.clone(), explicit: false };
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat, MsgTable};

    fn log() -> Log {
        let mut l = Log::new(LogFormat::DataFlashBin);
        let mk = |name: &str, fields: &[(&str, Option<&str>)]| MsgTable {
            name: name.into(),
            base: name.split('[').next().unwrap().into(),
            instance: None,
            fields: fields
                .iter()
                .map(|(n, u)| FieldMeta { name: n.to_string(), unit: u.map(String::from), ..Default::default() })
                .collect(),
            columns: fields.iter().map(|_| Column::Num(vec![1.0, 2.0])).collect(),
            time: vec![0.0, 1.0],
        };
        l.messages
            .insert("ATT".into(), mk("ATT", &[("TimeUS", None), ("Roll", Some("deg")), ("DesRoll", Some("deg"))]));
        l.messages.insert("GPS[1]".into(), mk("GPS[1]", &[("Spd", Some("m/s"))]));
        l.messages.insert("BAT".into(), mk("BAT", &[("Curr", Some("A")), ("CurrTot", Some("Ah"))]));
        l
    }

    #[test]
    fn a_caret_inside_a_character_does_not_panic() {
        // "°" is two bytes: a caret at 4 is inside it.
        assert_eq!(token_at("ATT°x", 4), (0, "ATT"));
        assert_eq!(token_at("ATT°x", 99), (5, "x"));
    }

    #[test]
    fn token_under_caret() {
        assert_eq!(token_at("ATT.Ro", 6), (0, "ATT.Ro"));
        assert_eq!(token_at("abs(GPS[1].S", 12), (4, "GPS[1].S"));
        assert_eq!(token_at("ATT.Roll - AT", 13), (11, "AT"));
        assert_eq!(token_at("ATT.Roll - ", 11), (11, ""));
        assert_eq!(token_at("x", 0), (0, ""));
    }

    #[test]
    fn suggests_messages_fields_and_functions() {
        let l = log();
        let s = suggestions(Some(&l), "AT");
        assert_eq!(s[0].insert, "ATT.");
        assert!(s.iter().any(|s| s.insert == "atan(" || s.insert == "atan2("));
        let s = suggestions(Some(&l), "ATT.Ro");
        assert_eq!(s[0].insert, "ATT.Roll");
        assert_eq!(s[0].detail, "deg");
        assert!(s.iter().any(|s| s.insert == "ATT.DesRoll"), "substring matches follow");
        let s = suggestions(Some(&l), "ATT.");
        assert!(s.iter().any(|s| s.insert == "ATT.Roll"));
        let s = suggestions(Some(&l), "GPS[1].");
        assert_eq!(s[0].insert, "GPS[1].Spd");
        assert!(suggestions(Some(&l), "ATT.Roll").is_empty(), "complete field with nothing longer");
        let s = suggestions(Some(&l), "BAT.Curr");
        assert_eq!(
            s.iter().map(|s| s.insert.as_str()).collect::<Vec<_>>(),
            ["BAT.CurrTot"],
            "longer names still offered"
        );
        assert!(is_complete_field(Some(&l), "BAT.Curr") && !is_complete_field(Some(&l), "BAT.Cur"));
        assert!(suggestions(Some(&l), "NOPE.").is_empty());
        assert!(suggestions(Some(&l), "12").is_empty());
        assert_eq!(suggestions(Some(&l), "lowp")[0].insert, "lowpass(");
    }

    #[test]
    fn a_bare_word_finds_fields_by_their_own_name() {
        let l = log();
        let s = suggestions(Some(&l), "roll");
        let got: Vec<_> = s.iter().map(|s| s.insert.as_str()).collect();
        assert_eq!(got[0], "ATT.Roll", "starting with the word first");
        assert!(got.contains(&"ATT.DesRoll"), "then holding it");
        assert_eq!(s[0].detail, "deg");
        let s = suggestions(Some(&l), "spd");
        assert_eq!(s[0].insert, "GPS[1].Spd");
        // A message name still comes before fields that hold it.
        assert_eq!(suggestions(Some(&l), "AT")[0].insert, "ATT.");
        assert!(suggestions(Some(&l), "time").iter().all(|s| !s.insert.ends_with("TimeUS")));
    }

    #[test]
    fn transforms_bracket_correctly() {
        assert_eq!(combine("ATT.DesRoll", Op::Sub, "ATT.Roll - 1"), "ATT.DesRoll - (ATT.Roll - 1)");
        assert_eq!(combine("ATT.DesRoll", Op::Sub, "ATT.Roll"), "ATT.DesRoll - ATT.Roll");
        assert_eq!(combine("a.x + a.y", Op::Mul, "b.z"), "(a.x + a.y) * b.z");
        assert_eq!(combine("a.x + a.y", Op::Add, "abs(b.z)"), "a.x + a.y + abs(b.z)");
        assert_eq!(combine("a.x == 0", Op::Add, "1"), "(a.x == 0) + 1");
        assert_eq!(combine("a.x * 2", Op::Mul, "b.z"), "a.x * 2 * b.z");
        assert_eq!(
            combine("ATT.Roll{GPS.Status >= 3}", Op::Sub, "ATT.Pitch"),
            "(ATT.Roll{GPS.Status >= 3}) - ATT.Pitch"
        );
        assert!(expr::parse(&combine("ATT.Roll{GPS.Status >= 3}", Op::Sub, "ATT.Pitch")).is_ok());
        assert_eq!(wrap("ATT.Roll - 1", "diff", &[]), "diff(ATT.Roll - 1)");
        assert_eq!(Transform::Lowpass(0.9).apply("ATT.Roll"), "lowpass(ATT.Roll, 0.9)");
        assert_eq!(scale_offset("BAT.Curr", 2.0, -1.5), "2 * BAT.Curr - 1.5");
        assert_eq!(scale_offset("a.x + a.y", 1.0, 3.0), "(a.x + a.y) + 3");
        assert_eq!(scale_offset("a.x", 1.0, 0.0), "a.x");
        // Every digit kept: seconds to hours is not rounded to 0.000278.
        assert_eq!(scale_offset("a.x", 1.0 / 3600.0, 1013.2500123), "0.0002777777777777778 * a.x + 1013.2500123");
        let tiny = scale_offset("a.x", 1.2345e-7, 0.0);
        assert_eq!(tiny, "1.2345e-7 * a.x");
        match expr::parse(&tiny) {
            Ok(expr::Expr::Bin(_, l, _)) => assert!(matches!(*l, expr::Expr::Num(v) if v == 1.2345e-7)),
            other => panic!("{other:?}"),
        }
        let l = log();
        for e in [
            combine("ATT.DesRoll", Op::Div, "ATT.Roll - 1"),
            combine("ATT.Roll * 2", Op::Sub, "-BAT.Curr"),
            scale_offset("ATT.Roll", 0.5, 2.0),
            Transform::MovingAverage(5).apply("ATT.Roll"),
            Transform::Wrap180.apply("degrees(ATT.Roll)"),
        ] {
            assert!(expr::eval_str(&l, &e).is_ok(), "{e}");
        }
    }
}
