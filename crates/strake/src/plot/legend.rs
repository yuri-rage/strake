//! The legend: one row per series, with its editor and right-click menu.

use super::*;

/// Replace a series' expression, keeping the old one for Undo.
pub(super) fn set_expr(s: &mut SeriesSpec, e: String) {
    if e != s.expr {
        let old = std::mem::replace(&mut s.expr, e);
        s.history.push(old);
        if s.history.len() > HISTORY {
            s.history.remove(0);
        }
    }
}

/// Clickable color dot: filled when the series is shown, hollow when hidden.
/// A series' color: a dot, or two dashes for a series drawn dashed; an outline when hidden.
pub(super) fn swatch(ui: &mut egui::Ui, color: Color32, visible: bool, dashed: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::click());
    let c = rect.center();
    if visible && dashed {
        for dx in [-3.5, 3.5] {
            let r = egui::Rect::from_center_size(c + egui::vec2(dx, 0.0), egui::vec2(5.0, 3.0));
            ui.painter().rect_filled(r, 1.0, color);
        }
    } else if visible {
        ui.painter().circle_filled(c, 5.0, color);
    } else {
        ui.painter().circle_stroke(c, 4.5, Stroke::new(1.5, color));
    }
    if resp.hovered() {
        ui.painter().circle_stroke(c, 7.0, Stroke::new(1.0, ui.visuals().weak_text_color()));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Compact rounded pill indicating which Y-axis a series belongs to.
/// Shows a left/right arrow in the 2-axis case, or `← N` / `N →` when 3+ axes are present.
pub(super) fn axis_badge(ui: &mut egui::Ui, axis: usize, show_num: bool, color: Color32) -> egui::Response {
    let size = if show_num { egui::vec2(28.0, 14.0) } else { egui::vec2(16.0, 13.0) };
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = color.gamma_multiply(if resp.hovered() { 0.28 } else { 0.14 });
    let border = Stroke::new(1.0, color.gamma_multiply(if resp.hovered() { 0.9 } else { 0.6 }));
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, fill);
    painter.rect_stroke(rect, 3.0, border, egui::StrokeKind::Inside);
    let c = rect.center();
    let arrow = Stroke::new(1.3, color);
    if show_num {
        let num = format!("{}", axis + 1);
        let right = axis_is_right(axis);
        if right {
            painter.text(
                egui::pos2(c.x - 4.0, c.y),
                egui::Align2::CENTER_CENTER,
                num,
                egui::FontId::monospace(10.0),
                color,
            );
            let tip = egui::pos2(c.x + 8.5, c.y);
            painter.line_segment([egui::pos2(c.x + 1.5, c.y), tip], arrow);
            painter.line_segment([egui::pos2(c.x + 5.7, c.y - 2.4), tip], arrow);
            painter.line_segment([egui::pos2(c.x + 5.7, c.y + 2.4), tip], arrow);
        } else {
            let tip = egui::pos2(c.x - 8.5, c.y);
            painter.line_segment([tip, egui::pos2(c.x - 1.5, c.y)], arrow);
            painter.line_segment([tip, egui::pos2(c.x - 5.7, c.y - 2.4)], arrow);
            painter.line_segment([tip, egui::pos2(c.x - 5.7, c.y + 2.4)], arrow);
            painter.text(
                egui::pos2(c.x + 4.5, c.y),
                egui::Align2::CENTER_CENTER,
                num,
                egui::FontId::monospace(10.0),
                color,
            );
        }
    } else if axis_is_right(axis) {
        let tip = egui::pos2(c.x + 3.8, c.y);
        painter.line_segment([egui::pos2(c.x - 4.0, c.y), tip], arrow);
        painter.line_segment([egui::pos2(c.x + 1.0, c.y - 2.6), tip], arrow);
        painter.line_segment([egui::pos2(c.x + 1.0, c.y + 2.6), tip], arrow);
    } else {
        let tip = egui::pos2(c.x - 3.8, c.y);
        painter.line_segment([tip, egui::pos2(c.x + 4.0, c.y)], arrow);
        painter.line_segment([tip, egui::pos2(c.x - 1.0, c.y - 2.6)], arrow);
        painter.line_segment([tip, egui::pos2(c.x - 1.0, c.y + 2.6)], arrow);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn edit_error_row(ui: &mut egui::Ui, edit: Option<&RowEdit>) {
    if let Some(err) = edit.and_then(|e| e.error.as_ref()) {
        ui.label("");
        ui.label("");
        ui.colored_label(ui.visuals().error_fg_color, err);
        ui.end_row();
    }
}

/// Apply or cancel the legend edit once its editor reports a result.
pub(super) fn finish_edit(st: &mut AppState, tab: &mut PlotTab, outcome: EditOutcome) {
    let (text, explicit) = match outcome {
        EditOutcome::Editing => return,
        EditOutcome::Cancel => {
            tab.edit = None;
            return;
        }
        EditOutcome::Apply { text, explicit } => (text, explicit),
    };
    let Some(row) = tab.edit.as_ref().map(|e| e.row) else { return };
    let text = text.trim();
    if text.is_empty() {
        // Emptied: an existing row is removed, a new one simply not added.
        if let Some(i) = row {
            tab.series.remove(i);
            compact_axes(&mut tab.series);
        }
        tab.edit = None;
        return;
    }
    if !explicit && row.is_some_and(|i| tab.series[i].expr == text) {
        tab.edit = None; // clicked away without changing anything
        return;
    }
    let Some(log) = row.map(|i| tab.series[i].log).or(st.current_id()) else {
        tab.edit = None;
        return;
    };
    // Several expressions (a pasted MAVExplorer graph spec) are allowed; each must evaluate.
    let parts = expr::split_graph_spec(text);
    let mut errs = Vec::new();
    let ctx = st.ctx.clone();
    if let Some(l) = st.log_mut(log) {
        // One still being read is checked when it has been, in its legend row.
        for (e, _) in &parts {
            if !l.ready(e, &ctx) {
                continue;
            }
            if let Err(err) = l.series(e) {
                errs.push(if parts.len() > 1 { format!("{e}: {err}") } else { err.to_string() });
            }
        }
    }
    if !errs.is_empty() {
        if let Some(e) = tab.edit.as_mut() {
            e.error = Some(errs.join("; "));
        }
        return;
    }
    let mut parts = parts.into_iter();
    match row {
        Some(i) => {
            if let Some((e, right)) = parts.next() {
                let s = &mut tab.series[i];
                set_expr(s, e);
                if right && s.axis == 0 {
                    s.axis = 1;
                }
            }
            // Any further expressions become new rows just below.
            for (k, (e, right)) in parts.enumerate() {
                let mut spec = st.spec(log, &e, right);
                if !right {
                    super::choose_axis_when_read(st, &tab.series, &mut spec);
                }
                spec.color = super::free_color(&tab.series);
                tab.series.insert(i + 1 + k, spec);
            }
        }
        None => {
            for (e, right) in parts {
                let spec = st.spec(log, &e, right);
                push_series(st, tab, spec);
            }
        }
    }
    tab.edit = None;
}

/// What a legend row's menu can combine with or move to: the other rows of its log, and
/// the value axes (index, label).
pub(super) struct RowTargets<'a> {
    pub(super) others: &'a [&'a str],
    /// The row's unit, for the unit conversions offered.
    pub(super) unit: Option<&'a str>,
    pub(super) axes: &'a [(usize, String)],
}

/// Right-click menu of a legend row: transforms, combining with another row, and options.
pub(super) fn row_menu(
    ui: &mut egui::Ui,
    i: usize,
    s: &mut SeriesSpec,
    to: &RowTargets,
    p: &mut TransformParams,
    edit: &mut Option<RowEdit>,
    action: &mut Option<Action>,
) {
    let mut set = |a: Action, ui: &mut egui::Ui| {
        *action = Some(a);
        ui.close();
    };
    ui.menu_button("Transform", |ui| {
        for t in [Transform::Derivative, Transform::Integrate, Transform::Abs] {
            if ui.button(t.label()).clicked() {
                set(Action::SetExpr(i, t.apply(&s.expr)), ui);
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .button(Transform::Lowpass(0.0).label())
                .on_hover_text("lowpass(x, factor): higher = smoother")
                .clicked()
            {
                set(Action::SetExpr(i, Transform::Lowpass(p.lowpass).apply(&s.expr)), ui);
            }
            ui.add(egui::DragValue::new(&mut p.lowpass).range(0.0..=0.999).speed(0.005).prefix("factor "));
        });
        ui.horizontal(|ui| {
            if ui
                .button(Transform::MovingAverage(0).label())
                .on_hover_text("mavg(x, n): centered, over n samples")
                .clicked()
            {
                set(Action::SetExpr(i, Transform::MovingAverage(p.mavg).apply(&s.expr)), ui);
            }
            ui.add(egui::DragValue::new(&mut p.mavg).range(2..=10_000).suffix(" samples"));
        });
        // Moving RMS and standard deviation over the same window as the moving average.
        ui.horizontal(|ui| {
            for (f, tip) in [("rms", "rms(x, n): moving RMS"), ("mstd", "mstd(x, n): moving standard deviation")] {
                if ui.button(f).on_hover_text(format!("{tip}, over the samples set above")).clicked() {
                    set(Action::SetExpr(i, format!("{f}({}, {})", s.expr, p.mavg)), ui);
                }
            }
        });
        ui.horizontal(|ui| {
            for (f, func, tip) in [
                ("Low-pass", "lpf", "lpf(x, hz): first-order low-pass, like ArduPilot's LowPassFilter"),
                (
                    "2-pole",
                    "lpf2",
                    "lpf2(x, hz): second-order low-pass, as on ArduPilot's gyros, accels and D terms \
                     (INS_GYRO_FILTER, ATC_RAT_*_FLTD)",
                ),
                ("High-pass", "hpf", "hpf(x, hz): keeps what's above the cutoff"),
            ] {
                if ui.button(f).on_hover_text(tip).clicked() {
                    set(Action::SetExpr(i, format!("{func}({}, {})", s.expr, p.hz)), ui);
                }
            }
            ui.add(egui::DragValue::new(&mut p.hz).range(0.01..=1000.0).speed(0.1).suffix(" Hz"));
        });
        ui.horizontal(|ui| {
            if ui
                .button("Shift")
                .on_hover_text("shift(x, s): delays x by s seconds (advances it if negative)")
                .clicked()
            {
                set(Action::SetExpr(i, format!("shift({}, {})", s.expr, p.shift)), ui);
            }
            ui.add(egui::DragValue::new(&mut p.shift).range(-60.0..=60.0).speed(0.005).suffix(" s"));
        });
        ui.separator();
        for t in [Transform::Degrees, Transform::Radians, Transform::Wrap180] {
            if ui.button(t.label()).clicked() {
                set(Action::SetExpr(i, t.apply(&s.expr)), ui);
            }
        }
        let rad = to.unit.is_some_and(|u| u == "rad");
        let tip = if rad {
            "unwrap(x, 2*pi): radians without their jumps"
        } else {
            "unwrap(x): degrees without their ±180° jumps"
        };
        if ui.button("Unwrap").on_hover_text(tip).clicked() {
            let e = if rad { format!("unwrap({}, 2*pi)", s.expr) } else { format!("unwrap({})", s.expr) };
            set(Action::SetExpr(i, e), ui);
        }
        if ui.button("Sample rate").on_hover_text("rate(x): samples per second, for spotting logging drops").clicked() {
            set(Action::SetExpr(i, format!("rate({})", s.expr)), ui);
        }
        // Conversions for the row's unit (all of them when it has none, as an expression).
        let conv = se::unit_conversions(to.unit);
        if !conv.is_empty() {
            ui.separator();
            for (func, label) in conv {
                if ui.button(*label).on_hover_text(format!("{func}(x)")).clicked() {
                    set(Action::SetExpr(i, format!("{func}({})", s.expr)), ui);
                }
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Scale & offset").on_hover_text("k × x + b").clicked() {
                set(Action::SetExpr(i, se::scale_offset(&s.expr, p.scale, p.offset)), ui);
            }
            ui.add(egui::DragValue::new(&mut p.scale).speed(0.01).prefix("× "));
            ui.add(egui::DragValue::new(&mut p.offset).speed(0.1).prefix("+ "));
        });
    });
    ui.add_enabled_ui(!to.others.is_empty(), |ui| {
        ui.menu_button("Combine with", |ui| {
            for other in to.others {
                ui.horizontal(|ui| {
                    for op in Op::ALL {
                        let hover = se::combine(&s.expr, op, other);
                        if ui.button(op.label()).on_hover_text(&hover).clicked() {
                            set(Action::SetExpr(i, hover), ui);
                        }
                    }
                    ui.label(RichText::new(*other).monospace());
                });
            }
        });
    })
    .response
    .on_disabled_hover_text("Needs another series from the same log");
    if let Some(prev) = s.history.last() {
        if ui.button("Undo").on_hover_text(format!("Back to {prev}")).clicked() {
            set(Action::Undo(i), ui);
        }
    }
    ui.separator();
    if ui.button("Edit expression").clicked() {
        *edit = Some(RowEdit::new(Some(i), s.expr.clone()));
        ui.close();
    }
    let bare = s.expr.trim();
    if crate::custom::get(bare).is_some() {
        if ui.button(format!("Edit custom series {bare}…")).clicked() {
            crate::custom::open_editor(ui.ctx(), Some(bare), "");
            ui.close();
        }
    } else if ui
        .button("Save as custom series…")
        .on_hover_text("Name this expression to use it in other expressions and on other logs")
        .clicked()
    {
        crate::custom::open_editor(ui.ctx(), None, &s.expr);
        ui.close();
    }
    ui.menu_button("Axis", |ui| {
        for (ax, label) in to.axes {
            if ui.radio(s.axis == *ax, label).clicked() {
                set(Action::SetAxis(i, *ax), ui);
            }
        }
        ui.separator();
        let next = to.axes.last().map_or(1, |(ax, _)| ax + 1);
        let side = if axis_is_right(next) { "right" } else { "left" };
        if ui.button(format!("New axis ({}, {side})", next + 1)).clicked() {
            set(Action::SetAxis(i, next), ui);
        }
    });
    // A submenu, not a color button: the button's picker is a popup of its own, and
    // opening it would close this menu (and the picker with it).
    ui.menu_button("Color", |ui| {
        let dark = ui.visuals().dark_mode;
        // The plot palette: stored as the palette color, so it follows the theme.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for c in crate::util::PALETTE {
                let shown = series_color(c, dark);
                let (rect, r) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::click());
                // Compared as shown: a color picked in the light theme is the palette's
                // light version.
                let selected = series_color(s.color, dark) == shown;
                ui.painter().rect_filled(rect.shrink(if r.hovered() { 0.0 } else { 1.0 }), 3.0, shown);
                if selected {
                    ui.painter().rect_stroke(
                        rect,
                        3.0,
                        Stroke::new(2.0, ui.visuals().strong_text_color()),
                        egui::StrokeKind::Outside,
                    );
                }
                if r.clicked() {
                    s.color = c;
                }
            }
        });
        ui.separator();
        // Any color: kept as picked. Starts from the color as shown in this theme.
        let mut c = series_color(s.color, dark);
        if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
            s.color = c;
        }
    });
    if ui.button("Remove").clicked() {
        set(Action::Remove(i), ui);
    }
}

/// A legend number in monospace, keeping its trailing spaces: they line up the decimal point.
pub(super) fn mono_cell(ui: &mut egui::Ui, text: String, color: Color32) -> egui::Response {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
    job.keep_trailing_whitespace = true;
    ui.label(job)
}

/// Significant figures of a legend row's largest number.
pub(super) const SIG: usize = 5;

/// How a legend row writes its numbers: min, max, mean and the cursor value all with the
/// same decimals, enough for [`SIG`] significant figures of the row's largest magnitude, so
/// the row reads at one resolution and its numbers line up on the decimal point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NumStyle {
    /// This many decimals. A whole number is written without them.
    Fixed(usize),
    /// Scientific notation, for magnitudes too small or too large to write out.
    Sci,
}

impl NumStyle {
    pub(crate) fn for_magnitude(max_abs: f64) -> Self {
        if !max_abs.is_finite() || max_abs == 0.0 {
            return Self::Fixed(0);
        }
        let mag = max_abs.log10().floor() as i32;
        if !(-4..10).contains(&mag) {
            return Self::Sci;
        }
        Self::Fixed((SIG as i32 - 1 - mag).max(0) as usize)
    }

    /// The number split at its decimal point: the sign and whole part, and the rest (the
    /// point onward, empty for a whole number).
    pub(crate) fn split(self, v: f64) -> (String, String) {
        if !v.is_finite() {
            return (format!("{v}"), String::new());
        }
        let mut s = match self {
            Self::Fixed(_) if v.fract() == 0.0 => format!("{v:.0}"),
            Self::Fixed(d) => format!("{v:.d$}"),
            Self::Sci => format!("{v:.*e}", SIG - 1),
        };
        // A small negative number rounded to zero has no sign.
        if s.starts_with('-') && s[1..].bytes().take_while(|b| *b != b'e').all(|b| b == b'0' || b == b'.') {
            s.remove(0);
        }
        match s.find('.') {
            Some(i) => {
                let frac = s.split_off(i);
                (s, frac)
            }
            None => (s, String::new()),
        }
    }
}

/// Width of a legend number column, in characters on each side of the decimal point, and
/// of its numbers in scientific notation (right-aligned whole: their points can't line up
/// with the others', and their long tails would pad every other number).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ColWidth {
    pub(super) int: usize,
    pub(super) frac: usize,
    pub(super) sci: usize,
}

fn is_sci(frac: &str) -> bool {
    frac.contains(['e', 'E'])
}

impl ColWidth {
    pub(super) fn fit(&mut self, (int, frac): &(String, String)) {
        if is_sci(frac) {
            self.sci = self.sci.max(int.chars().count() + frac.chars().count());
            return;
        }
        self.int = self.int.max(int.chars().count());
        self.frac = self.frac.max(frac.chars().count());
    }

    /// Wide enough for a heading, which is right-aligned over the numbers.
    pub(super) fn with_heading(mut self, heading: &str) -> Self {
        self.int = self.int.max(heading.chars().count().saturating_sub(self.frac));
        self
    }

    pub(super) fn total(&self) -> usize {
        (self.int + self.frac).max(self.sci)
    }

    /// The number padded so its decimal point sits in the column's.
    pub(super) fn pad(&self, (int, frac): &(String, String)) -> String {
        if is_sci(frac) {
            return format!("{:>w$}", format!("{int}{frac}"), w = self.total());
        }
        format!("{int:>iw$}{frac:<fw$}", iw = self.total() - self.frac, fw = self.frac)
    }

    pub(super) fn heading(&self, heading: &str) -> String {
        format!("{heading:>w$}", w = self.total())
    }
}

#[cfg(test)]
mod num_tests {
    use super::*;

    fn s(style: NumStyle, v: f64) -> String {
        let (a, b) = style.split(v);
        a + &b
    }

    #[test]
    fn style_follows_the_largest_magnitude() {
        assert_eq!(NumStyle::for_magnitude(0.0), NumStyle::Fixed(0));
        assert_eq!(NumStyle::for_magnitude(1.5), NumStyle::Fixed(4));
        assert_eq!(NumStyle::for_magnitude(12.3), NumStyle::Fixed(3));
        assert_eq!(NumStyle::for_magnitude(1234.0), NumStyle::Fixed(1));
        assert_eq!(NumStyle::for_magnitude(98_765.0), NumStyle::Fixed(0));
        assert_eq!(NumStyle::for_magnitude(3.2e9), NumStyle::Fixed(0));
        assert_eq!(NumStyle::for_magnitude(0.0012), NumStyle::Fixed(7));
        assert_eq!(NumStyle::for_magnitude(2e-5), NumStyle::Sci);
        assert_eq!(NumStyle::for_magnitude(2e10), NumStyle::Sci);
        assert_eq!(NumStyle::for_magnitude(f64::NAN), NumStyle::Fixed(0));
    }

    #[test]
    fn numbers_of_a_row_share_decimals() {
        let st = NumStyle::for_magnitude(123.0);
        assert_eq!(s(st, 123.456), "123.46");
        assert_eq!(s(st, 0.5), "0.50");
        assert_eq!(s(st, 1500.0), "1500");
        assert_eq!(s(st, -0.001), "0.00");
        assert_eq!(s(st, -2.0), "-2");
        assert_eq!(s(NumStyle::Sci, 1.23456e-6), "1.2346e-6");
        assert_eq!(s(NumStyle::Sci, -1e-12), "-1.0000e-12");
        assert_eq!(s(st, f64::NAN), "NaN");
    }

    #[test]
    fn padding_lines_up_decimal_points() {
        let st = NumStyle::for_magnitude(123.0);
        let mut w = ColWidth::default();
        let nums = [st.split(-123.5), st.split(7.0), st.split(0.25)];
        for n in &nums {
            w.fit(n);
        }
        let padded: Vec<String> = nums.iter().map(|n| w.pad(n)).collect();
        assert_eq!(padded, ["-123.50", "   7   ", "   0.25"]);
        let w = w.with_heading("cursor value");
        assert_eq!(w.total(), 12);
        assert_eq!(w.pad(&st.split(1.0)).find('1'), Some(8));
        assert_eq!(w.heading("min").len(), 12);
        // Scientific notation beside whole numbers: it doesn't pad them.
        let mut w = ColWidth::default();
        let nums = [NumStyle::Fixed(0).split(7.0), NumStyle::Sci.split(1.5e12)];
        for n in &nums {
            w.fit(n);
        }
        let padded: Vec<String> = nums.iter().map(|n| w.pad(n)).collect();
        assert_eq!(padded, ["        7", "1.5000e12"]);
    }
}
