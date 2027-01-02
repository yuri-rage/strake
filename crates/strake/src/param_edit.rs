//! New values noted for a log's parameters in the Parameters pane, to save as a `.param` file
//! and load on the vehicle. The log itself never changes.

use crate::params::{same, ParamMeta};
use crate::state::LogId;
use egui::RichText;
use logcore::fmt_num;
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
pub struct Edits {
    /// The pane's New value column is shown.
    pub on: bool,
    /// List only the parameters with a new value.
    pub only: bool,
    by_log: HashMap<LogId, BTreeMap<String, f64>>,
    /// The editor open now: whose, and the text in its value field.
    open: Option<Draft>,
    /// Counts changes, for what is worked out from the edits.
    generation: u64,
}

struct Draft {
    log: LogId,
    name: String,
    text: String,
    /// Narrows a long list of values.
    find: String,
    /// The cell it opened at. It stays there: the first edit can wrap the toolbar and move the
    /// table, which would put another bit under the next click.
    at: egui::Rect,
}

impl Edits {
    pub fn get(&self, log: LogId, name: &str) -> Option<f64> {
        self.by_log.get(&log)?.get(name).copied()
    }

    pub fn count(&self, log: LogId) -> usize {
        self.by_log.get(&log).map_or(0, BTreeMap::len)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Note `new` for a parameter logged as `logged`. None, or the logged value, is no change.
    pub fn set(&mut self, log: LogId, name: &str, logged: f64, new: Option<f64>) {
        let edits = self.by_log.entry(log).or_default();
        match new.filter(|v| v.is_finite() && !unchanged(logged, *v)) {
            Some(v) => edits.insert(name.to_string(), v),
            None => edits.remove(name),
        };
        self.generation += 1;
    }

    /// Forget a log's edits.
    pub fn clear(&mut self, log: LogId) {
        self.by_log.remove(&log);
        self.open.take_if(|d| d.log == log);
        self.generation += 1;
    }

    /// Drop all of a log's edits, and list every parameter again.
    pub fn discard(&mut self, log: LogId) {
        self.clear(log);
        self.only = false;
    }

    /// Whether **Edited only** lists this parameter: it has a new value, or is being given one
    /// (its row would otherwise go, and the editor with it, while its value is typed).
    pub fn lists(&self, log: LogId, name: &str) -> bool {
        self.get(log, name).is_some() || self.open.as_ref().is_some_and(|d| d.log == log && d.name == name)
    }

    /// The edits as a `.param` file's text, by name.
    pub fn param_text(&self, log: LogId) -> String {
        let edits = self.by_log.get(&log).into_iter().flatten();
        edits.map(|(n, v)| format!("{n},{}\n", file_value(*v))).collect()
    }
}

/// Whole numbers are compared exactly: a 32-bit mask has more digits than the 32-bit float
/// that other values are compared as.
fn unchanged(a: f64, b: f64) -> bool {
    if a.fract() == 0.0 && b.fract() == 0.0 {
        a == b
    } else {
        same(a, b)
    }
}

fn file_value(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        fmt_num(v)
    } else {
        crate::filter_sim::fmt_param(v)
    }
}

/// The documented name of a value. Codes are compared as numbers: some are written "1.0".
pub fn value_name(m: &ParamMeta, v: f64) -> Option<&str> {
    m.values.iter().find(|(c, _)| c.trim().parse().is_ok_and(|c| same(c, v))).map(|(_, n)| n.as_str())
}

/// How many bits a bitmask is stored in, as far as it matters for writing it; None when the
/// parameter isn't known to be a mask. ArduPilot takes every integer parameter as signed and
/// limits it to its type's range (`AP_Param::set_float`), so the highest bit of an 8-bit mask
/// must be written as -128: 128 would be stored as 127, every bit but that one. Logs and
/// descriptions don't give the type. A negative value shows it; otherwise it is known for the
/// 8-bit masks that use all their bits. `firmware`: its major and minor version.
fn width(name: &str, logged: f64, m: Option<&ParamMeta>, firmware: Option<(u32, u32)>) -> Option<u32> {
    let top = m.and_then(|m| m.bitmask.iter().filter_map(|(b, _)| b.parse::<u32>().ok()).max());
    // The harmonic notches' masks were 8 bits until 4.5 (ArduPilot b68ece1007). The latest
    // descriptions, standing in for an older release's, list 16.
    let old_harmonics = || name.ends_with("_HMNCS") && firmware.map_or(top == Some(7), |v| v < (4, 5));
    if (-128.0..128.0).contains(&logged) && (matches!(name, "EK2_GPS_CHECK" | "EK3_GPS_CHECK") || old_harmonics()) {
        return Some(8);
    }
    let top = top?;
    let narrow = [8, 16].into_iter().find(|w| top < *w && logged < 0.0 && logged >= -(2f64.powi(*w as i32 - 1)));
    Some(narrow.unwrap_or(32))
}

/// The value typed for a parameter, or why it can't be one. A mask of `width` bits can be typed
/// as the sum of its bits: it is written as the vehicle takes it.
fn typed_value(text: &str, width: Option<u32>) -> Result<f64, String> {
    let v: f64 = text.trim().parse().map_err(|_| "Not a number: no change kept")?;
    if !(v as f32).is_finite() {
        return Err("Not a value a parameter can hold: no change kept".into());
    }
    let Some(w) = width else { return Ok(v) };
    let (low, high) = (-(2f64.powi(w as i32 - 1)), 2f64.powi(w as i32) - 1.0);
    if v.fract() != 0.0 || !(low..=high).contains(&v) {
        return Err(format!("Takes whole numbers from {low} to {high}: no change kept"));
    }
    Ok(from_bits(to_bits(v, w), w))
}

/// A parameter's value as its bitmask's tooltip takes it: only the bits it is stored in, as a
/// negative 8-bit value would otherwise show bits 8 to 31 set.
pub fn mask_value(p: &logcore::Param, m: &ParamMeta, firmware: Option<(u32, u32)>) -> f64 {
    width(&p.name, p.value, Some(m), firmware).map_or(p.value, |w| f64::from(to_bits(p.value, w)))
}

/// A mask's bits, of the `width` it is stored in.
fn to_bits(v: f64, width: u32) -> u32 {
    let v = if v.is_finite() { v as i64 as u32 } else { 0 };
    v & (u32::MAX >> (32 - width))
}

/// The value to write for a mask's bits: signed, as the vehicle takes it.
fn from_bits(bits: u32, width: u32) -> f64 {
    let unused = 32 - width;
    f64::from(((bits << unused) as i32) >> unused)
}

/// Whether the pointer is on this cell's row, in a table `across` wide (and not on a menu or
/// window over it). Panes side by side share a layer, so the layer doesn't tell them apart.
fn row_hovered(ui: &egui::Ui, across: egui::Rangef) -> bool {
    let Some(pos) = ui.ctx().pointer_hover_pos() else { return false };
    // (with the gap between rows: it would blink as the pointer crossed them)
    across.contains(pos.x)
        && ui.max_rect().y_range().expand(ui.spacing().item_spacing.y / 2.0).contains(pos.y)
        && ui.clip_rect().y_range().contains(pos.y)
        && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
}

/// The New value cell: the new value, or a button to enter one. Opens the editor. The button
/// is the whole cell, and says so only on the row under the pointer or with the keyboard on
/// it: on every row it would be most of what the pane shows. `table`: the table's left and right.
pub fn cell(
    ui: &mut egui::Ui,
    edits: &mut Edits,
    log: LogId,
    p: &logcore::Param,
    m: Option<&ParamMeta>,
    firmware: Option<(u32, u32)>,
    table: egui::Rangef,
) {
    let w = width(&p.name, p.value, m, firmware);
    let new = edits.get(log, &p.name);
    // By name: a row's place in the table changes with the filter.
    let id = egui::Id::unique(("param-edit", log, &p.name));
    let text = match new {
        Some(v) => {
            let name = m.and_then(|m| value_name(m, v)).map_or(String::new(), |n| format!(" ({n})"));
            RichText::new(format!("{}{name}", file_value(v))).monospace().color(crate::theme::highlight(ui.visuals()))
        }
        None => RichText::new(""),
    };
    let label = match new {
        Some(v) => format!("New value of {}: {}", p.name, file_value(v)),
        None => format!("Edit {}", p.name),
    };
    let size = ui.available_size();
    // (the space that grows keeps the text at the left)
    let r = ui.add(egui::Button::new((text, egui::Atom::grow())).small().frame(false).truncate().min_size(size));
    if new.is_none() && (row_hovered(ui, table) || r.has_focus() || egui::Popup::is_id_open(ui.ctx(), id)) {
        let font = egui::TextStyle::Button.resolve(ui.style());
        ui.painter().text(
            r.rect.left_center(),
            egui::Align2::LEFT_CENTER,
            "Edit…",
            font,
            ui.visuals().weak_text_color(),
        );
    }
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let at = edits.open.as_ref().filter(|d| d.log == log && d.name == p.name).map_or(r.rect, |d| d.at);
    let shown = egui::Popup::menu(&r)
        .id(id)
        .anchor(at)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| editor(ui, edits, log, p, m, w, at));
    if shown.is_none() {
        if edits.open.as_ref().is_some_and(|d| d.log == log && d.name == p.name) {
            edits.open = None;
            edits.generation += 1;
        }
        if let (Some(v), Some(m), Some(w)) = (new, m.filter(|m| !m.bitmask.is_empty()), w) {
            // (as `mask_value`)
            r.on_hover_ui(|ui| crate::params::bits_ui(ui, f64::from(to_bits(v, w)), m));
        }
    }
}

/// `w`: the bits a mask is stored in ([`width`]).
fn editor(
    ui: &mut egui::Ui,
    edits: &mut Edits,
    log: LogId,
    p: &logcore::Param,
    m: Option<&ParamMeta>,
    w: Option<u32>,
    at: egui::Rect,
) {
    ui.set_width(340.0);
    let current = edits.get(log, &p.name).unwrap_or(p.value);
    let opened = edits.open.as_ref().is_none_or(|d| d.log != log || d.name != p.name);
    let mut draft = match edits.open.take() {
        Some(d) if !opened => d,
        _ => Draft { log, name: p.name.clone(), text: file_value(current), find: String::new(), at },
    };
    if opened {
        edits.generation += 1;
    }
    let mut set: Option<Option<f64>> = None;

    ui.strong(&p.name);
    if let Some(m) = m {
        ui.add(egui::Label::new(&m.human).wrap());
        if m.read_only {
            ui.weak("Documented as read-only: a new value may have no effect.");
        }
    }
    let named = |v: f64| match m.and_then(|m| value_name(m, v)) {
        Some(n) => format!("{} ({n})", file_value(v)),
        None => file_value(v),
    };
    ui.weak(format!("Logged: {}", named(p.value)));

    let mask = m.filter(|m| !m.bitmask.is_empty());
    let typed = ui
        .horizontal(|ui| {
            let label = ui.label("New value:");
            let r = ui.add(egui::TextEdit::singleline(&mut draft.text).desired_width(120.0)).labelled_by(label.id);
            if opened {
                // All of it selected: typing replaces the logged value.
                r.request_focus();
                let mut state = egui::text_edit::TextEditState::load(ui.ctx(), r.id).unwrap_or_default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(&draft.text)));
                state.store(ui.ctx(), r.id);
            }
            if let Some(m) = m.filter(|m| !m.units.is_empty()) {
                ui.weak(&m.units);
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                // Not with a value that wasn't kept: the reason is shown here. Escape closes.
                if typed_value(&draft.text, w).is_ok() {
                    ui.close();
                } else {
                    r.request_focus();
                }
            }
            r.changed()
        })
        .inner;
    let parsed = typed_value(&draft.text, w);
    if typed {
        set = Some(parsed.as_ref().ok().copied());
    }
    if let Some(m) = m.filter(|m| !m.range.is_empty()) {
        ui.weak(format!("Range: {}", m.range));
    }

    if let (Some(m), Some(w)) = (mask, w) {
        ui.separator();
        let mut bits = to_bits(current, w);
        let before = bits;
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            let mut documented = 0;
            for (b, what) in &m.bitmask {
                let Some(b) = b.parse::<u32>().ok().filter(|b| *b < 32) else { continue };
                documented |= 1 << b;
                // (grayed: one this mask can't hold)
                ui.add_enabled_ui(b < w, |ui| bit_box(ui, &mut bits, b, &format!("bit {b}: {what}")));
            }
            // Kept unless cleared here: a newer or older firmware's, say.
            let others = (before | to_bits(p.value, w)) & !documented;
            for b in (0..32).filter(|b| others & (1 << b) != 0) {
                bit_box(ui, &mut bits, b, &format!("bit {b}: (not documented)"));
            }
        });
        if bits != before {
            let v = from_bits(bits, w);
            draft.text = file_value(v);
            set = Some(Some(v));
        }
    } else if let Some(m) = m.filter(|m| !m.values.is_empty()) {
        ui.separator();
        if m.values.len() > 15 {
            ui.add(egui::TextEdit::singleline(&mut draft.find).hint_text("Find a value").desired_width(f32::INFINITY));
        }
        let find = crate::util::Fuzzy::new(draft.find.trim());
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (code, what) in &m.values {
                let text = format!("{code}: {what}");
                let Some(v) = code.trim().parse::<f64>().ok().filter(|_| find.matches(&text)) else { continue };
                let r = ui.selectable_label(same(v, current), text);
                if opened && same(v, current) {
                    r.scroll_to_me(Some(egui::Align::Center));
                }
                if r.clicked() {
                    set = Some(Some(v));
                    ui.close();
                }
            }
        });
    } else if m.is_none() {
        ui.weak("No description of this parameter is loaded. Enter a number, or use Download descriptions for its values and bits.");
    }

    if let Some(new) = set {
        edits.set(log, &p.name, p.value, new);
    }
    let noted = edits.get(log, &p.name);
    // Always there, in one row: a list that moved as its first bit was ticked would put another
    // bit under the next click.
    ui.horizontal(|ui| {
        if ui.add_enabled(noted.is_some(), egui::Button::new("Undo change")).clicked() {
            edits.set(log, &p.name, p.value, None);
            draft.text = file_value(p.value);
        }
        let warn = ui.visuals().warn_fg_color;
        if let (true, Err(why)) = (noted.is_none(), &parsed) {
            ui.add(egui::Label::new(RichText::new(why).color(warn)).wrap());
        } else if let Some(v) = noted.filter(|v| v.fract() == 0.0 && f64::from(*v as f32) != *v) {
            ui.colored_label(warn, format!("Sent as {}", file_value(f64::from(v as f32)))).on_hover_text(
                "MAVLink sends parameters as 32-bit floats, which can't hold this value exactly. \
                 Check it on the vehicle after loading the file.",
            );
        } else if let Some(v) = noted.filter(|v| w.is_some() && *v < 0.0) {
            ui.weak(format!("Saved as {}", file_value(v)))
                .on_hover_text("ArduPilot stores a mask as a signed number: with its highest bit set, it is negative.");
        }
    });
    edits.open = Some(draft);
}

fn bit_box(ui: &mut egui::Ui, bits: &mut u32, b: u32, text: &str) {
    let mut on = *bits & (1 << b) != 0;
    if ui.checkbox(&mut on, text).changed() {
        *bits ^= 1 << b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(bits: std::ops::Range<u32>) -> ParamMeta {
        ParamMeta { bitmask: bits.map(|b| (b.to_string(), format!("B{b}"))).collect(), ..Default::default() }
    }

    /// Bits as written and read back, as ArduPilot's `set_float` limits them to the type.
    #[test]
    fn a_masks_highest_bit_is_written_signed() {
        let (all8, all16) = (mask(0..8), mask(0..16));
        let w = width("EK3_GPS_CHECK", 31.0, Some(&all8), None).unwrap();
        assert_eq!(from_bits(to_bits(31.0, w) | 1 << 7, w), -97.0, "-128 + 31, not 159");
        // Logged negative: clearing the highest bit leaves the others alone.
        let w = width("SOME_MASK", -97.0, Some(&all8), None).unwrap();
        assert_eq!(from_bits(to_bits(-97.0, w) & !(1 << 7), w), 31.0);
        // All bits (-1) but one.
        let w = width("ARMING_CHECK", -1.0, Some(&mask(0..20)), None).unwrap();
        assert_eq!((w, from_bits(to_bits(-1.0, w) & !4, w)), (32, -5.0));
        // Wider masks: bit 15 is an ordinary bit of a 32-bit one, and bit 31 its sign.
        let w = width("INS_HNTCH_HMNCS", 3.0, Some(&all16), Some((4, 5))).unwrap();
        assert_eq!(from_bits(to_bits(3.0, w) | 1 << 15, w), 32771.0);
        assert_eq!(from_bits(1 << 31, 32), -2147483648.0);
    }

    /// The notches' harmonics were 8 bits before 4.5, whichever release's description is shown.
    #[test]
    fn harmonics_by_firmware() {
        let (all8, all16) = (mask(0..8), mask(0..16));
        let w = |logged, m, fw| width("INS_HNTC2_HMNCS", logged, m, fw);
        for fw in [(4, 4), (4, 0), (3, 9)] {
            assert_eq!(w(3.0, Some(&all16), Some(fw)), Some(8), "{fw:?}");
            assert_eq!(w(3.0, None, Some(fw)), Some(8), "{fw:?}, without descriptions");
        }
        assert_eq!(w(3.0, Some(&all16), Some((4, 10))), Some(32));
        assert_eq!(w(3.0, Some(&all8), None), Some(8), "no version: as documented");
        assert_eq!(w(3.0, Some(&all16), None), Some(32));
        assert_eq!(w(200.0, Some(&all8), None), Some(32), "more than 8 bits hold");
    }

    /// The logged value's tooltip: an 8-bit mask has no bits 8 to 31.
    #[test]
    fn a_negative_masks_bits() {
        let p = |name: &str, value| logcore::Param { name: name.into(), value, default: None, history: Vec::new() };
        assert_eq!(mask_value(&p("EK3_GPS_CHECK", -97.0), &mask(0..8), None), 159.0);
        assert_eq!(mask_value(&p("ARMING_CHECK", -1.0), &mask(0..20), None), f64::from(u32::MAX));
        assert_eq!(mask_value(&p("LOG_BITMASK", 180222.0), &mask(0..22), None), 180222.0);
    }

    /// A number typed for a mask is its bits' sum, and one it can't hold is turned down.
    #[test]
    fn typed_values() {
        // (known by name, without its description)
        let w = width("EK3_GPS_CHECK", 31.0, None, None);
        assert_eq!(typed_value("255", w), Ok(-1.0));
        assert_eq!(typed_value(" 159 ", w), Ok(-97.0));
        assert_eq!(typed_value("-97", w), Ok(-97.0));
        for bad in ["256", "300", "-129", "1.5", "", "x", "nan", "inf"] {
            assert!(typed_value(bad, w).is_err(), "{bad}");
        }
        assert_eq!(typed_value("4294967295", Some(32)), Ok(-1.0));
        assert!(typed_value("4294967296", Some(32)).is_err());
        assert_eq!(width("RATE_P", 0.1, Some(&ParamMeta::default()), None), None);
        assert_eq!(typed_value("0.00012345", None), Ok(0.00012345));
        assert_eq!(file_value(0.00012345), "0.00012345", "shown as saved");
        assert!(typed_value("1e39", None).is_err(), "infinite as a 32-bit float");
    }

    #[test]
    fn values_named_by_number() {
        let m = ParamMeta {
            values: vec![("1.0".into(), "High".into()), ("0.15".into(), "Low".into())],
            ..Default::default()
        };
        assert_eq!(value_name(&m, 1.0), Some("High"));
        assert_eq!(value_name(&m, f64::from(0.15f32)), Some("Low"));
        assert_eq!(value_name(&m, 2.0), None);
    }

    /// Only real changes are kept, each log's apart, and the file reads back as they are.
    #[test]
    fn edits_to_a_param_file() {
        let (a, b) = (1, 2);
        let mut e = Edits::default();
        e.set(a, "RATE_P", f64::from(0.135f32), Some(0.135));
        e.set(a, "MODE", 3.0, Some(3.0));
        e.set(a, "BAD", 3.0, Some(f64::NAN));
        assert_eq!(e.count(a), 0, "the logged values");
        e.set(a, "RATE_P", f64::from(0.135f32), Some(0.15));
        e.set(a, "MODE", 3.0, Some(5.0));
        e.set(a, "BIG_MASK", 1073741824.0, Some(1073741825.0));
        e.set(b, "MODE", 3.0, Some(7.0));
        assert_eq!(e.param_text(a), "BIG_MASK,1073741825\nMODE,5\nRATE_P,0.15\n");
        let read = crate::params::parse_param_file(&e.param_text(a));
        assert_eq!((read["MODE"], read["RATE_P"]), (5.0, 0.15));
        e.set(a, "MODE", 3.0, None);
        assert_eq!((e.count(a), e.get(b, "MODE")), (2, Some(7.0)));
        let (name, text, at) = ("MODE".to_string(), String::new(), egui::Rect::ZERO);
        e.open = Some(Draft { log: b, name, text, find: String::new(), at });
        e.clear(a);
        assert_eq!((e.count(a), e.count(b), e.param_text(a).as_str()), (0, 1, ""));
        assert!(e.open.is_some(), "another log's editor stays open");
        e.clear(b);
        assert!(e.open.is_none());
    }
}
