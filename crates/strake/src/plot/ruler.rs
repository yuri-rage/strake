//! The A/B ruler: two times marked on every plot (Shift+click A, then B), and a table of
//! what each series does between them: its values at A and B, the change and its rate,
//! and min / max / mean in between.

use super::*;

/// The marked times on the plots' timeline: A, and B once it is set.
pub(crate) type Ruler = Option<(f64, Option<f64>)>;

/// A Shift+click at `t`, or M at the cursor: sets A, then B, then starts over at A.
pub(crate) fn click(r: &mut Ruler, t: f64) {
    *r = match *r {
        Some((a, None)) => Some((a, Some(t))),
        _ => Some((t, None)),
    };
}

fn ruler_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(240, 200, 90)
    } else {
        Color32::from_rgb(170, 110, 0)
    }
}

/// The ruler on a plot: the span between A and B shaded, a dashed line at each with its
/// letter at the top.
pub(super) fn draw(painter: &egui::Painter, transform: &egui_plot::PlotTransform, r: (f64, Option<f64>), dark: bool) {
    let frame = *transform.frame();
    let c = ruler_color(dark);
    let x = |t: f64| transform.position_from_point_x(t);
    if let (a, Some(b)) = r {
        let (l, rr) = (x(a.min(b)).max(frame.left()), x(a.max(b)).min(frame.right()));
        if rr > l {
            let span = egui::Rect::from_x_y_ranges(l..=rr, frame.y_range());
            painter.rect_filled(span, 0.0, c.gamma_multiply(0.08));
        }
    }
    for (t, label) in [(Some(r.0), "A"), (r.1, "B")] {
        let Some(t) = t else { continue };
        let px = x(t);
        if !(frame.left()..=frame.right()).contains(&px) {
            continue;
        }
        painter.add(egui::Shape::dashed_line(
            &[egui::pos2(px, frame.top()), egui::pos2(px, frame.bottom())],
            Stroke::new(1.2, c),
            6.0,
            4.0,
        ));
        let galley = painter.layout_no_wrap(label.into(), egui::FontId::monospace(11.0), Color32::BLACK);
        let rect = egui::Align2::CENTER_TOP
            .anchor_size(egui::pos2(px, frame.top() + 20.0), galley.size())
            .expand2(egui::vec2(3.0, 1.0));
        painter.rect_filled(rect, 3.0, c);
        painter.galley(rect.min + egui::vec2(3.0, 1.0), galley, Color32::BLACK);
    }
}

/// Height of the table [`table`] draws for `rows` series.
pub(super) fn table_height(ui: &egui::Ui, rows: usize) -> f32 {
    let row = ui.text_style_height(&egui::TextStyle::Monospace).max(ui.spacing().interact_size.y);
    (rows as f32 + 2.0) * (row + ui.spacing().item_spacing.y) + 16.0
}

/// What one series does between A and B.
#[derive(Debug, PartialEq)]
pub(super) struct Between {
    pub a: Option<f64>,
    pub b: Option<f64>,
    pub stats: Option<crate::util::Stats>,
}

/// With a mode filter (`spans`), min / max / mean cover only its stretches between A and
/// B; the values at A and B, and the change and its rate over the time elapsed, don't
/// change.
pub(super) fn between(
    cs: &crate::state::CachedSeries,
    (a, b): (f64, Option<f64>),
    spans: Option<&[(f64, f64)]>,
) -> Between {
    let stats = b.and_then(|b| {
        let range = (a.min(b), a.max(b));
        match spans {
            Some(s) => cs.stats.query_spans(&cs.time, &cs.values, &crate::mode_filter::clip(s, range)),
            None => cs.stats.query_time(&cs.time, &cs.values, range.0, range.1),
        }
    });
    Between { a: value_at(&cs.time, &cs.values, a), b: b.and_then(|b| value_at(&cs.time, &cs.values, b)), stats }
}

/// A series in the ruler's table: its name, color, samples and kept stretches (a mode
/// filter's, on the plots' timeline).
pub(super) type Row<'a> = (String, Color32, &'a crate::state::CachedSeries, Option<&'a [(f64, f64)]>);

/// The ruler's table, under the plot: one row per series shown. Returns true when its ×
/// was clicked.
pub(super) fn table(
    ui: &mut egui::Ui,
    r: (f64, Option<f64>),
    rows: &[Row<'_>],
    clock: &crate::clock::Clock,
    dark: bool,
) -> bool {
    let mut clear = false;
    let c = ruler_color(dark);
    egui::Frame::group(ui.style()).fill(c.gamma_multiply(0.06)).stroke(Stroke::new(1.0, c.gamma_multiply(0.45))).show(
        ui,
        |ui| {
            // As wide as the plot, with the × in its top-right corner.
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    clear = ui.small_button("×").on_hover_text("Clear the ruler (Esc)").clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(RichText::new("RULER").strong().monospace().color(c));
                        let mut head = format!("A {}", clock.fmt(r.0));
                        match r.1 {
                            Some(b) => {
                                head.push_str(&format!("   B {}   Δt {} s", clock.fmt(b), logcore::fmt_sig(b - r.0, 6)))
                            }
                            None => head.push_str("   Shift+click to set B"),
                        }
                        ui.label(RichText::new(head).strong().monospace().color(c));
                        // The mode filter hides time between A and B: say what it changes.
                        let hidden = r
                            .1
                            .is_some_and(|b| rows.iter().any(|row| crate::mode_filter::hides_between(row.3, r.0, b)));
                        if hidden {
                            ui.label(RichText::new("min / max / mean: filtered modes only").weak()).on_hover_text(
                                "The mode filter hides time between A and B. Min, max and mean cover only the \
                                 modes shown; at A, at B, Δ and Δ / s are as logged, over the time elapsed.",
                            );
                        }
                    });
                });
            });
            const W: usize = 11;
            let num = |v: Option<f64>| match v {
                Some(v) if v.is_finite() => format!("{:>W$}", logcore::fmt_sig(v, 5)),
                _ => format!("{:>W$}", "—"),
            };
            // Wider than a narrow plot: it scrolls sideways.
            egui::ScrollArea::horizontal().id_salt("ruler-scroll").show(ui, |ui| {
                egui::Grid::new("ruler-table").spacing(egui::vec2(10.0, 2.0)).show(ui, |ui| {
                    ui.label("");
                    for h in ["at A", "at B", "Δ", "Δ / s", "min", "max", "mean"] {
                        ui.label(RichText::new(format!("{h:>W$}")).monospace().weak());
                    }
                    ui.end_row();
                    for (name, color, cs, spans) in rows {
                        let bt = between(cs, r, *spans);
                        let delta = bt.a.zip(bt.b).map(|(a, b)| b - a);
                        let dt = r.1.map(|b| b - r.0).filter(|dt| *dt != 0.0);
                        ui.label(RichText::new(ellipsize(name, 28)).monospace().color(*color)).on_hover_text(name);
                        for v in [bt.a, bt.b, delta, delta.zip(dt).map(|(d, t)| d / t)] {
                            ui.label(RichText::new(num(v)).monospace());
                        }
                        let s = bt.stats.as_ref();
                        for v in [s.map(|s| s.min), s.map(|s| s.max), s.map(|s| s.mean)] {
                            ui.label(RichText::new(num(v)).monospace());
                        }
                        ui.end_row();
                    }
                });
            });
        },
    );
    clear
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_set_a_then_b_then_start_over() {
        let mut r = None;
        click(&mut r, 5.0);
        assert_eq!(r, Some((5.0, None)));
        click(&mut r, 2.0);
        assert_eq!(r, Some((5.0, Some(2.0))));
        click(&mut r, 9.0);
        assert_eq!(r, Some((9.0, None)));
    }

    #[test]
    fn between_a_and_b_in_either_order() {
        let v = vec![0.0, 1.0, 4.0, 9.0, 16.0];
        let cs = crate::state::CachedSeries {
            time: vec![0.0, 1.0, 2.0, 3.0, 4.0],
            values: v.clone(),
            min: 0.0,
            max: 16.0,
            unit: None,
            stats: crate::util::RangeStats::new(&v),
        };
        let bt = between(&cs, (3.0, Some(1.0)), None);
        assert_eq!((bt.a, bt.b), (Some(9.0), Some(1.0)));
        let s = bt.stats.unwrap();
        assert_eq!((s.min, s.max, s.n), (1.0, 9.0, 3));
        // A mode filter keeping 0.5..=1.5 and 2.5..=3.5: min / max / mean of 1 and 9 only;
        // the values at A and B are as logged.
        let f = between(&cs, (0.0, Some(4.0)), Some(&[(0.5, 1.5), (2.5, 3.5)]));
        assert_eq!((f.a, f.b), (Some(0.0), Some(16.0)));
        let s = f.stats.unwrap();
        assert_eq!((s.min, s.max, s.mean, s.n), (1.0, 9.0, 5.0, 2));
        // Only A: its value, nothing between.
        let bt = between(&cs, (2.5, None), None);
        assert_eq!((bt.a, bt.b, bt.stats.is_none()), (Some(4.0), None, true));
    }
}
