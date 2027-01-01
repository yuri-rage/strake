//! Value axes: grouping series onto axes, the axis mapping, and drawing the axes with
//! their ticks.

use super::*;

/// A series' id and expression: edited, it is other data.
pub(super) type SeriesKey = (u64, String);
/// A value range per axis.
pub(super) type HeldRanges = std::collections::BTreeMap<usize, (f64, f64)>;

/// Linear map of the right axis onto the left axis' value range.
#[derive(Clone, Copy)]
pub(super) struct AxisMap {
    pub(super) k: f64,
    pub(super) b: f64,
}
impl AxisMap {
    /// The map that puts `range` where `base` is.
    pub(super) fn onto(range: (f64, f64), base: (f64, f64)) -> Self {
        let k = (base.1 - base.0) / (range.1 - range.0);
        AxisMap { k, b: base.0 - range.0 * k }
    }
    /// This axis' values at the bottom and top of a plot showing `bounds`.
    pub(super) fn shown(&self, bounds: (f64, f64)) -> (f64, f64) {
        (self.inv(bounds.0), self.inv(bounds.1))
    }
    pub(super) fn fwd(&self, v: f64) -> f64 {
        v * self.k + self.b
    }
    pub(super) fn inv(&self, v: f64) -> f64 {
        (v - self.b) / self.k
    }
}

/// Each axis with its series' names, the first few of them, and how many it has.
pub(super) fn axis_names(series: impl Iterator<Item = (usize, String)>) -> Vec<(usize, String, usize)> {
    const MOST: usize = 3;
    let mut by_axis: std::collections::BTreeMap<usize, Vec<String>> = Default::default();
    for (ax, name) in series {
        by_axis.entry(ax).or_default().push(ellipsize(&name, 32));
    }
    let list = |names: &[String]| match names.len() {
        n if n > MOST => format!("{} and {} more", names[..MOST - 1].join(", "), n - (MOST - 1)),
        _ => names.join(", "),
    };
    by_axis.into_iter().map(|(ax, names)| (ax, list(&names), names.len())).collect()
}

/// A value axis' right-click menu. `axes` are all the plot's, by name, with how many series
/// each has.
pub(super) fn axis_menu(
    ui: &mut egui::Ui,
    ax: usize,
    axes: &[(usize, String, usize)],
    action: &mut Option<AxisAction>,
) {
    let Some((_, name, n)) = axes.iter().find(|a| a.0 == ax) else { return };
    ui.label(RichText::new(name).weak());
    ui.separator();
    ui.add_enabled_ui(axes.len() > 1, |ui| {
        ui.menu_button("Combine with", |ui| {
            for (to, name, _) in axes.iter().filter(|a| a.0 != ax) {
                if ui.button(name).clicked() {
                    *action = Some(AxisAction::Combine { from: ax, to: *to });
                    ui.close();
                }
            }
        })
        .response
        .on_disabled_hover_text("The plot has no other axis");
    });
    let split = ui
        .add_enabled(*n > 1, egui::Button::new("Split into one axis per series"))
        .on_disabled_hover_text("The axis has only one series");
    if split.clicked() {
        *action = Some(AxisAction::Split(ax));
        ui.close();
    }
    if ui.button("Fit to the data in view").clicked() {
        *action = Some(AxisAction::Fit(ax));
        ui.close();
    }
}

/// The room left above and below an axis' range, as a part of it.
const MARGIN: f64 = 0.05;

pub(super) fn with_margin((lo, hi): (f64, f64)) -> (f64, f64) {
    let pad = (hi - lo) * MARGIN;
    (lo - pad, hi + pad)
}

/// The range that [`with_margin`] widens to this one.
pub(super) fn without_margin((lo, hi): (f64, f64)) -> (f64, f64) {
    let pad = (hi - lo) * MARGIN / (1.0 + 2.0 * MARGIN);
    (lo + pad, hi - pad)
}

/// What the mouse does to one value axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum AxisMove {
    /// Up by this part of the axis' height.
    Shift(f64),
    /// Zoom in this many times around a point, as a part of the height from the bottom.
    Scale(f64, f64),
    /// Back to the data in view.
    Fit,
}

/// What the mouse asks of the value axis drawn in `strip`, beside the plot's `frame`.
pub(super) fn axis_move(ui: &egui::Ui, strip: &egui::Response, frame: egui::Rect) -> Option<AxisMove> {
    let h = frame.height();
    if h <= 0.0 {
        return None;
    }
    if strip.double_clicked() {
        return Some(AxisMove::Fit);
    }
    if strip.dragged_by(egui::PointerButton::Primary) {
        let dy = strip.drag_delta().y;
        return (dy != 0.0).then_some(AxisMove::Shift((-dy / h) as f64));
    }
    let at = strip.hover_pos()?;
    // (Shift turns the wheel sideways on some systems: either direction, as on the plot)
    let scroll = ui.input(|i| i.smooth_scroll_delta);
    let d = if scroll.y != 0.0 { scroll.y } else { scroll.x };
    let from_bottom = ((frame.bottom() - at.y) / h).clamp(0.0, 1.0);
    (d != 0.0).then(|| AxisMove::Scale(from_bottom as f64, (d as f64 * 0.003).exp()))
}

/// `range` with the data on it moved up by `by` of its height. None when it gets out of hand.
pub(super) fn shifted((lo, hi): (f64, f64), by: f64) -> Option<(f64, f64)> {
    let d = (hi - lo) * by;
    usable((lo - d, hi - d))
}

/// `range` zoomed in `factor` times, the value at `at` of its height staying put.
pub(super) fn scaled((lo, hi): (f64, f64), at: f64, factor: f64) -> Option<(f64, f64)> {
    let v = lo + (hi - lo) * at;
    usable((v - (v - lo) / factor, v + (hi - v) / factor))
}

/// Not zoomed past what an f64 tells apart.
fn usable((lo, hi): (f64, f64)) -> Option<(f64, f64)> {
    let size = lo.abs().max(hi.abs());
    (size < 1e300 && hi - lo > size * 1e-12 && hi - lo > 1e-300).then_some((lo, hi))
}

/// The held ranges once series were added, removed or moved: each stays with the series it
/// was set for, on its axis while any of them is still there, and goes when they have gone or
/// have joined others.
pub(super) fn follow_axes(held: &HeldRanges, old: &[(SeriesKey, usize)], new: &[(SeriesKey, usize)]) -> HeldRanges {
    let was = |k: &SeriesKey| old.iter().find(|(o, _)| o == k).map(|(_, a)| *a);
    held.iter()
        .filter_map(|(&ax, &range)| {
            let now = || new.iter().filter(|(k, _)| was(k) == Some(ax)).map(|(_, a)| *a);
            let to = now().find(|&a| a == ax).or_else(|| now().next())?;
            let same = new.iter().filter(|(_, a)| *a == to).all(|(k, _)| was(k).is_none_or(|a| a == ax));
            same.then_some((to, range))
        })
        .collect()
}

/// Value range of the visible series over the visible time range, in primary-axis units.
pub(super) fn visible_y_range(
    evaluated: &[Evaluated],
    view_stats: &[Option<crate::util::Stats>],
    series: &[SeriesSpec],
    axis_maps: &std::collections::HashMap<usize, AxisMap>,
) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for ((i, _, _), st) in evaluated.iter().zip(view_stats) {
        let (Some(st), Some(s)) = (st, series.get(*i)) else { continue };
        if !s.visible {
            continue;
        }
        let (mut a, mut b) = (st.min, st.max);
        if let Some(m) = axis_maps.get(&s.axis) {
            (a, b) = (m.fwd(a).min(m.fwd(b)), m.fwd(a).max(m.fwd(b)));
        }
        lo = lo.min(a);
        hi = hi.max(b);
    }
    (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
}

/// Gridlines at the named values in view, thinned out if there are too many to label.
/// (Only inside the view: egui_plot paints axis labels for marks beyond the plot's edge.)
pub(super) fn enum_grid(t: &EnumTable, (lo, hi): (f64, f64)) -> Vec<GridMark> {
    const MAX: usize = 24;
    let vals: Vec<f64> = t.values().iter().map(|v| v.value as f64).filter(|v| *v >= lo && *v <= hi).collect();
    let every = vals.len().div_ceil(MAX).max(1);
    vals.into_iter().step_by(every).map(|value| GridMark { value, step_size: 1.0 }).collect()
}

/// Threshold above which sharing a Y-axis would squash one series too much.
pub(super) const CRUSH_THRESHOLD: f64 = 6.0;
/// Maximum number of Y-axes created automatically (users can still add more manually).
pub(super) const MAX_AUTO_AXES: usize = 4;

pub(super) fn axis_is_right(axis: usize) -> bool {
    axis % 2 == 1
}

/// Renumber used axis indices densely to `0..k` so removing/moving series leaves no gaps.
pub(super) fn compact_axes(series: &mut [SeriesSpec]) {
    let mut used: Vec<usize> = series.iter().map(|s| s.axis).collect();
    used.sort_unstable();
    used.dedup();
    for s in series.iter_mut() {
        if let Some(pos) = used.iter().position(|&a| a == s.axis) {
            s.axis = pos;
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct SeriesMeta {
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) unit: Option<String>,
    pub(super) discrete: bool,
}

pub(super) fn series_meta(st: &mut AppState, s: &SeriesSpec) -> Option<SeriesMeta> {
    let discrete = st.log(s.log).and_then(|l| st.log_enums.for_expr(&l.log, &s.expr)).is_some();
    // Not one still being read from the log: that would wait for it.
    let ctx = st.ctx.clone();
    let l = st.log_mut(s.log)?;
    if s.axis_pending || !l.ready(&s.expr, &ctx) {
        return None;
    }
    let cs = l.series(&s.expr).ok()?;
    if !cs.min.is_finite() || !cs.max.is_finite() {
        return None;
    }
    Some(SeriesMeta { min: cs.min, max: cs.max, unit: cs.unit.clone(), discrete })
}

pub(super) fn widen_range((lo, hi): (f64, f64)) -> (f64, f64) {
    if hi - lo > 1e-9 {
        (lo, hi)
    } else {
        let pad = 1.0_f64.max(lo.abs() * 0.1);
        (lo - pad, hi + pad)
    }
}

pub(super) fn crush_score(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (a0, a1) = widen_range(a);
    let (b0, b1) = widen_range(b);
    let sa = a1 - a0;
    let sb = b1 - b0;
    let sab = a1.max(b1) - a0.min(b0);
    (sab / sa).max(sab / sb)
}

pub(super) fn group_range(items: &[SeriesMeta]) -> (f64, f64) {
    let lo = items.iter().map(|m| m.min).fold(f64::INFINITY, f64::min);
    let hi = items.iter().map(|m| m.max).fold(f64::NEG_INFINITY, f64::max);
    (lo, hi)
}

pub(super) fn choose_axis(st: &mut AppState, existing: &[SeriesSpec], new_spec: &SeriesSpec) -> usize {
    let Some(new_meta) = series_meta(st, new_spec) else {
        return 0;
    };
    // Hidden series too: they keep their axis, and share it once shown again.
    let mut groups: std::collections::BTreeMap<usize, Vec<SeriesMeta>> = std::collections::BTreeMap::new();
    for s in existing {
        if let Some(m) = series_meta(st, s) {
            groups.entry(s.axis).or_default().push(m);
        }
    }
    let groups: Vec<(usize, Vec<SeriesMeta>)> = groups.into_iter().collect();
    choose_axis_meta(&groups, &new_meta)
}

pub(super) fn choose_axis_meta(groups: &[(usize, Vec<SeriesMeta>)], new_meta: &SeriesMeta) -> usize {
    if groups.is_empty() {
        return 0;
    }
    let next_axis = groups.iter().map(|(ax, _)| *ax).max().map_or(0, |m| m + 1);
    let can_add = groups.len() < MAX_AUTO_AXES;

    // 1. Separate discrete (named enum) series from continuous series.
    if new_meta.discrete {
        if let Some((ax, _)) = groups.iter().find(|(_, ms)| ms.iter().all(|m| m.discrete)) {
            return *ax;
        }
        if can_add {
            return next_axis;
        }
    }

    let cont_groups: Vec<&(usize, Vec<SeriesMeta>)> =
        groups.iter().filter(|(_, ms)| !ms.iter().all(|m| m.discrete)).collect();
    if cont_groups.is_empty() {
        return if can_add { next_axis } else { groups[0].0 };
    }

    // 2. Match known units across existing continuous axes.
    if let Some(u) = new_meta.unit.as_deref() {
        if let Some((ax, _)) = cont_groups.iter().find(|(_, ms)| ms.iter().any(|m| m.unit.as_deref() == Some(u))) {
            return *ax;
        }
        if can_add && cont_groups.iter().all(|(_, ms)| ms.iter().any(|m| m.unit.is_some())) {
            return next_axis;
        }
    }

    // 3. Otherwise join the axis with the lowest crush score, or spawn a new one if badly squashed.
    let (best_ax, best_crush) = cont_groups
        .iter()
        .map(|(ax, ms)| (*ax, crush_score(group_range(ms), (new_meta.min, new_meta.max))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    if best_crush > CRUSH_THRESHOLD && can_add {
        next_axis
    } else {
        best_ax
    }
}

/// Re-group all series on a plot onto Y-axes by unit and scale: hidden ones too, so none
/// keeps an axis that now holds something else.
pub(super) fn auto_arrange_axes(st: &mut AppState, series: &mut [SeriesSpec]) {
    let mut indexed: Vec<(usize, SeriesMeta)> = Vec::new();
    for (i, s) in series.iter().enumerate() {
        if let Some(m) = series_meta(st, s) {
            indexed.push((i, m));
        }
    }
    if indexed.len() < 2 {
        for s in series.iter_mut() {
            s.axis = 0;
        }
        return;
    }
    let metas: Vec<SeriesMeta> = indexed.iter().map(|(_, m)| m.clone()).collect();
    let axes = arrange_axes_meta(&metas);
    for ((idx, _), ax) in indexed.into_iter().zip(axes) {
        series[idx].axis = ax;
    }
    compact_axes(series);
}

/// Assign each item to an axis index `0..MAX_AUTO_AXES`, keeping `items[0]` on axis `0`.
pub(super) fn arrange_axes_meta(items: &[SeriesMeta]) -> Vec<usize> {
    let mut groups: Vec<(usize, Vec<SeriesMeta>)> = Vec::new();
    let mut out = Vec::with_capacity(items.len());
    for m in items {
        let ax = choose_axis_meta(&groups, m);
        out.push(ax);
        if let Some((_, ms)) = groups.iter_mut().find(|(a, _)| *a == ax) {
            ms.push(m.clone());
        } else {
            groups.push((ax, vec![m.clone()]));
        }
    }
    out
}

/// Narrowest and widest the strip of an axis of numbers gets. The widest holds
/// [`MAX_LABEL`] characters.
pub(super) const AXIS_WIDTH: (f32, f32) = (56.0, 82.0);
/// Longest number label, in characters: a longitude to 1e-7 degrees (-179.1234567).
pub(super) const MAX_LABEL: usize = 12;

/// Paint one custom Y-axis strip beside the plot canvas (no built-in resize/drag cursor).
/// Returns the width its text needs, for the strip's width on the next frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_y_axis(
    ui: &egui::Ui,
    rect: egui::Rect,
    frame: egui::Rect,
    y0: f64,
    y1: f64,
    m: AxisMap,
    header: &str,
    tint: Option<Color32>,
    en: Option<&EnumTable>,
    right: bool,
) -> f32 {
    if !y0.is_finite() || !y1.is_finite() || y1 <= y0 || frame.height() <= 8.0 {
        return AXIS_WIDTH.0;
    }
    let painter = ui.painter_at(rect);
    let spine_color = ui.visuals().text_color().gamma_multiply(0.28);
    let text_color = tint.unwrap_or_else(|| ui.visuals().text_color().gamma_multiply(0.85));
    let spine_x = if right { rect.left() + 0.5 } else { rect.right() - 0.5 };
    painter.line_segment(
        [egui::pos2(spine_x, frame.top()), egui::pos2(spine_x, frame.bottom())],
        Stroke::new(1.0, spine_color),
    );

    // The gap between the text and the spine, and a little air on the other side.
    const PAD: f32 = 6.0 + 2.0;
    let mut text_w = 0.0f32;
    // (Named values have a strip wide enough for more.)
    let header = if en.is_some() { header.to_owned() } else { ellipsize(header, MAX_LABEL) };
    let header_h = if !header.is_empty() {
        let (pos, align) = if right {
            (egui::pos2(rect.left() + 6.0, frame.top() + 2.0), egui::Align2::LEFT_TOP)
        } else {
            (egui::pos2(rect.right() - 6.0, frame.top() + 2.0), egui::Align2::RIGHT_TOP)
        };
        text_w = painter.text(pos, align, &header, egui::FontId::monospace(10.0), text_color).width();
        15.0
    } else {
        4.0
    };

    let ny0 = m.inv(y0).min(m.inv(y1));
    let ny1 = m.inv(y0).max(m.inv(y1));
    let tick_font = egui::FontId::monospace(10.0);
    let target = (frame.height() / 42.0).clamp(3.0, 9.0) as usize;
    let ticks: Vec<(f64, String)> = if let Some(t) = en {
        let vals: Vec<_> = t.values().iter().filter(|v| (v.value as f64) >= ny0 && (v.value as f64) <= ny1).collect();
        let every = vals.len().div_ceil(target.max(2)).max(1);
        vals.into_iter().step_by(every).map(|v| (v.value as f64, ellipsize(&v.name, 16))).collect()
    } else {
        let vals = nice_ticks(ny0, ny1, target);
        let labels = tick_labels(&vals);
        vals.into_iter().zip(labels).collect()
    };

    let top_lim = frame.top() + header_h;
    let bot_lim = frame.bottom() - 6.0;
    for (v, text) in ticks {
        let mapped = m.fwd(v);
        let frac = (mapped - y0) / (y1 - y0);
        let sy = frame.bottom() - frac as f32 * frame.height();
        if sy < top_lim || sy > bot_lim {
            continue;
        }
        let (x1, pos, align) = if right {
            (spine_x + 4.0, egui::pos2(spine_x + 6.0, sy), egui::Align2::LEFT_CENTER)
        } else {
            (spine_x - 4.0, egui::pos2(spine_x - 6.0, sy), egui::Align2::RIGHT_CENTER)
        };
        painter.line_segment([egui::pos2(spine_x, sy), egui::pos2(x1, sy)], Stroke::new(1.0, spine_color));
        text_w = text_w.max(painter.text(pos, align, text, tick_font.clone(), text_color).width());
    }
    (text_w + PAD).ceil().clamp(AXIS_WIDTH.0, AXIS_WIDTH.1)
}

/// Labels for evenly spaced ticks, with as many digits as the step needs: a narrow range
/// far from zero (-9.8155, -9.8160, …) gets distinct labels, a round one stays short.
pub(super) fn tick_labels(ticks: &[f64]) -> Vec<String> {
    let step = match ticks {
        [a, .., b] => (b - a) / (ticks.len() - 1) as f64,
        _ => return ticks.iter().map(|v| logcore::fmt_sig(*v, 4)).collect(),
    };
    if !(step.is_finite() && step > 0.0) {
        return ticks.iter().map(|v| logcore::fmt_sig(*v, 4)).collect();
    }
    // The step as m × 10^e, and the digits its mantissa needs (2.5 needs one more than 2
    // or 5): the labels need decimals down to 10^(e - extra), which is negative for steps
    // of 10 and more.
    let e = step.log10().floor() as i32;
    let mantissa = step / 10f64.powi(e);
    let extra = (0..=3)
        .find(|&d| {
            let x = mantissa * 10f64.powi(d);
            (x - x.round()).abs() <= 1e-6 * x
        })
        .unwrap_or(3);
    let decimals = extra - e;
    // With exponents: the significant digits the step needs at the largest value's magnitude.
    let mag = ticks.iter().fold(0.0f64, |m, v| m.max(v.abs())).log10().floor() as i32;
    let sig = (mag - e + extra + 1).clamp(1, 15) as usize;
    let longest = |l: &[String]| l.iter().map(String::len).max().unwrap_or(0);
    let sci = |sig: usize| -> Vec<String> {
        ticks.iter().map(|v| if *v == 0.0 { "0".into() } else { format!("{v:.*e}", sig - 1) }).collect()
    };
    let fixed = |d: usize| -> Vec<String> {
        let zero = |s: &str| s.trim_start_matches('-').chars().all(|c| c == '0' || c == '.');
        ticks.iter().map(|v| format!("{v:.d$}")).map(|s| if zero(&s) { "0".into() } else { s }).collect()
    };
    // Too long for the widest axis (zoomed in very far): rounded to fit, never cut off.
    let fit = |labels: &dyn Fn(usize) -> Vec<String>, digits: usize, least: usize| {
        (least..=digits).rev().map(labels).find(|l| longest(l) <= MAX_LABEL).unwrap_or_else(|| labels(least))
    };
    if decimals <= 12 {
        let d = decimals.max(0) as usize;
        let plain = fixed(d);
        // Plain numbers when short, or no longer than with exponents (a longitude's
        // -45.12385). Each label must say something different.
        let distinct = plain.windows(2).all(|w| w[0] != w[1]);
        if distinct && longest(&plain) <= longest(&sci(sig)).max(8) {
            // (a whole part too long by itself needs exponents)
            let l = fit(&fixed, d, 0);
            if longest(&l) <= MAX_LABEL {
                return l;
            }
        }
    }
    fit(&sci, sig, 1)
}

/// Generate clean 1-2-2.5-5×10^k tick positions spanning `[lo, hi]`.
pub(super) fn nice_ticks(lo: f64, hi: f64, target: usize) -> Vec<f64> {
    if !lo.is_finite() || !hi.is_finite() || hi <= lo || target == 0 {
        return Vec::new();
    }
    let span = hi - lo;
    let raw = span / target as f64;
    let mag = 10.0_f64.powf(raw.log10().floor());
    let norm = raw / mag;
    let step = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    } * mag;
    let start = (lo / step).ceil() * step;
    let mut out = Vec::new();
    let mut v = start;
    let eps = step * 1e-6;
    while v <= hi + eps && out.len() < 32 {
        out.push(if v.abs() < eps { 0.0 } else { v });
        v += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: (f64, f64), b: (f64, f64)) {
        assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{a:?}, not {b:?}");
    }

    #[test]
    fn an_axis_shifts_and_scales() {
        // The data goes up with the pointer, so the values at the edges go down.
        near(shifted((0.0, 10.0), 0.1).unwrap(), (-1.0, 9.0));
        near(scaled((0.0, 10.0), 0.5, 2.0).unwrap(), (2.5, 7.5));
        near(scaled((0.0, 10.0), 0.0, 2.0).unwrap(), (0.0, 5.0));
        near(without_margin(with_margin((-3.0, 7.0))), (-3.0, 7.0));
        let tiny = with_margin(without_margin((-1e-12, 1e-12)));
        assert!((tiny.1 - 1e-12).abs() < 1e-20, "a tiny range isn't widened: {tiny:?}");
        assert_eq!(scaled((1.0, 1.0 + 1e-11), 0.5, 1e3), None, "too far in");
        assert_eq!(scaled((-1e299, 1e299), 0.5, 1e-3), None, "too far out");
    }

    #[test]
    fn held_ranges_follow_their_series() {
        let on = |l: &[(&str, usize)]| -> Vec<(SeriesKey, usize)> {
            l.iter().map(|(e, a)| ((e.as_bytes()[0] as u64, e[1..].to_string()), *a)).collect()
        };
        let held = HeldRanges::from([(1, (2.0, 3.0))]);
        let old = on(&[("a", 0), ("b", 1), ("c", 1)]);
        let after = |new: &[(&str, usize)]| follow_axes(&held, &old, &on(new));
        assert_eq!(after(&[("b", 0), ("c", 0)]), HeldRanges::from([(0, (2.0, 3.0))]), "renumbered");
        assert_eq!(after(&[("a", 0), ("b", 1), ("d", 1)]), held, "one went, one came");
        assert!(after(&[("a", 0)]).is_empty(), "its series went");
        assert!(after(&[("a", 0), ("b", 0), ("c", 0)]).is_empty(), "joined another's");
        // Split: it stays on its axis, whichever series left.
        assert_eq!(after(&[("a", 0), ("b", 2), ("c", 1)]), held, "the first left");
        assert_eq!(after(&[("a", 0), ("b", 1), ("c", 2)]), held, "the last left");
        // The same expression on two axes: the first letter here is the series' id.
        let twins = on(&[("aRoll", 0), ("bRoll", 1)]);
        assert_eq!(follow_axes(&held, &twins, &twins), held);
        let second = follow_axes(&held, &twins, &on(&[("bRoll", 0)]));
        assert_eq!(second, HeldRanges::from([(0, (2.0, 3.0))]), "the second's range, not the first's");
        assert!(follow_axes(&held, &twins, &on(&[("aRoll", 0)])).is_empty());
        assert!(follow_axes(&held, &twins, &on(&[("aRoll", 0), ("bPitch", 1)])).is_empty(), "edited");
    }
}
