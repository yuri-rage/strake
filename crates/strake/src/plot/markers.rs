//! Event, message and parameter markers along the top of a plot.

use super::*;

/// An event or text message drawn on a plot.
#[derive(Clone)]
pub(super) struct Mark<'a> {
    pub(super) time: f64,
    /// Borrowed from the log where it can be: a chatty log puts thousands of these on a
    /// plot every frame.
    pub(super) text: std::borrow::Cow<'a, str>,
    pub(super) color: Color32,
}

/// Draw event marks: a faint dotted line each, and a short label in one of a few rows
/// below the mode names. A label goes in the first row with room; when no row has room
/// the event joins the label before it, shown as "+n". Returns the events under the
/// pointer (a label, or a line within a few pixels).
pub(super) fn draw_marks<'a>(
    ui: &egui::Ui,
    painter: &egui::Painter,
    tr: &egui_plot::PlotTransform,
    frame: egui::Rect,
    marks: &[Mark<'a>],
    hover: Option<egui::Pos2>,
) -> Option<Vec<Mark<'a>>> {
    const ROWS: usize = 3;
    const ROW_H: f32 = 14.0;
    const MAX_CHARS: usize = 24;
    let font = egui::FontId::proportional(10.0);
    let top = frame.top() + 18.0; // under the mode names
    let short = |s: &str| {
        if s.chars().count() > MAX_CHARS {
            format!("{}…", s.chars().take(MAX_CHARS - 1).collect::<String>())
        } else {
            s.to_string()
        }
    };
    // (row, x, members)
    let mut groups: Vec<(usize, f32, Vec<usize>)> = Vec::new();
    let mut row_right = [f32::NEG_INFINITY; ROWS];
    let label_of = |g: &(usize, f32, Vec<usize>)| {
        let first = &marks[g.2[0]];
        if g.2.len() > 1 {
            format!("{} +{}", short(&first.text), g.2.len() - 1)
        } else {
            short(&first.text)
        }
    };
    let width = |text: &str| painter.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x;
    // A group's label is its first mark's text and " +n": measure the text once per group
    // and the count from digit widths, not by laying out a label for every mark merged in.
    let (plus_w, digit_w) = (width(" +"), width("0"));
    let count_w = |n: usize| plus_w + digit_w * (n.max(1).ilog10() + 1) as f32;
    let mut text_w = 0.0;
    for (k, m) in marks.iter().enumerate() {
        let x = tr.position_from_point_x(m.time);
        if !x.is_finite() {
            continue; // a degenerate time range (no width) places nothing
        }
        match (0..ROWS).find(|&r| x >= row_right[r] + 3.0) {
            Some(r) => {
                groups.push((r, x, vec![k]));
                text_w = width(&short(&m.text)) + 6.0;
                row_right[r] = x + text_w;
            }
            None => {
                // A row is full only after a label was placed; nothing to join otherwise.
                let Some(g) = groups.last_mut() else { continue };
                g.2.push(k);
                row_right[g.0] = row_right[g.0].max(g.1 + text_w + count_w(g.2.len() - 1));
            }
        }
    }
    // Lines first, so labels sit on top of them. One line per couple of pixels is all
    // that shows; with many (a chatty log's text messages) solid lines are far cheaper to
    // draw than dotted ones.
    let mut xs: Vec<(f32, Color32)> = Vec::new();
    for m in marks {
        let x = tr.position_from_point_x(m.time);
        if x.is_finite() && xs.last().is_none_or(|(px, _)| x - px >= 2.0) {
            xs.push((x, m.color));
        }
    }
    let dotted = xs.len() <= 150;
    for (x, c) in xs {
        let (a, b) = (egui::pos2(x, top), egui::pos2(x, frame.bottom()));
        if dotted {
            painter.add(egui::Shape::dashed_line(&[a, b], Stroke::new(1.0, c.gamma_multiply(0.3)), 2.0, 3.0));
        } else {
            painter.line_segment([a, b], Stroke::new(1.0, c.gamma_multiply(0.15)));
        }
    }
    let bg = ui.visuals().extreme_bg_color.gamma_multiply(0.85);
    let mut hit: Option<Vec<Mark<'a>>> = None;
    for g in &groups {
        let c = marks[g.2[0]].color;
        let galley = painter.layout_no_wrap(label_of(g), font.clone(), c);
        let rect =
            egui::Rect::from_min_size(egui::pos2(g.1, top + g.0 as f32 * ROW_H), galley.size() + egui::vec2(6.0, 2.0));
        painter.rect_filled(rect, 2.0, bg);
        // A short tick joins the label to its line.
        painter.line_segment([rect.left_top(), rect.left_bottom()], Stroke::new(2.0, c));
        painter.galley(rect.min + egui::vec2(4.0, 1.0), galley, c);
        if hover.is_some_and(|h| rect.contains(h)) {
            hit = Some(g.2.iter().map(|&k| marks[k].clone()).collect());
        }
    }
    if hit.is_none() {
        // Not over the parameter badges along the bottom: they have their own tooltip.
        if let Some(h) = hover.filter(|h| h.y > top && h.y < frame.bottom() - PARAM_BADGE_H) {
            let near: Vec<Mark> =
                marks.iter().filter(|m| (tr.position_from_point_x(m.time) - h.x).abs() <= 3.0).cloned().collect();
            if !near.is_empty() {
                hit = Some(near);
            }
        }
    }
    hit
}

/// Height of the strip along a plot's bottom edge that holds parameter-change badges.
pub(super) const PARAM_BADGE_H: f32 = 18.0;
