//! XY plot: one or more expressions against another (current against throttle, MAG.MagX
//! against MagY, PWM against RPM), over the plots' time range or the whole log. Each Y
//! sample is paired with X's value at that time (its last sample at or before it), as
//! expressions pair fields. The point at the cursor is marked; click a point to move the
//! cursor to its time.

use crate::series_editor::{self as se, EditOutcome, RowEdit};
use crate::state::{AppState, CachedSeries};
use crate::util::{series_color, turbo, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{Plot, PlotPoints, Points};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    X,
    Y,
}

pub struct XyState {
    /// The X expression, and the Y ones as a graph spec (`BAT.Curr RCOU.C3`).
    x: String,
    y: String,
    /// The expression being edited.
    edit: Option<(Which, RowEdit)>,
    /// Only samples in the plots' time range.
    in_range: bool,
    /// Color points by time (blue early, red late) instead of by series.
    by_time: bool,
    /// Lines between consecutive points, as well as the points.
    lines: bool,
}

impl Default for XyState {
    fn default() -> Self {
        XyState { x: String::new(), y: String::new(), edit: None, in_range: true, by_time: false, lines: false }
    }
}

/// Points beyond this many per series are thinned evenly (every k-th): a scatter of more
/// can't be told apart on screen, and drawing it would slow every frame.
const MAX_POINTS: usize = 60_000;

/// One Y series against X: (x, y, timeline time) for each Y sample in `range` where both
/// are numbers, thinned to [`MAX_POINTS`].
fn pair(x: &CachedSeries, y: &CachedSeries, range: Option<(f64, f64)>) -> Vec<[f64; 3]> {
    let (t0, t1) = range.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let i0 = y.time.partition_point(|t| t.total_cmp(&t0).is_lt());
    let i1 = y.time.partition_point(|&t| logcore::at_or_before(t, t1)).max(i0);
    let times = &y.time[i0..i1];
    let xs = expr::resample(&x.time, &x.values, times);
    let pts: Vec<[f64; 3]> = times
        .iter()
        .zip(&y.values[i0..i1])
        .zip(xs)
        .filter(|((t, v), xv)| t.is_finite() && v.is_finite() && xv.is_finite())
        .map(|((&t, &v), xv)| [xv, v, t])
        .collect();
    let k = pts.len().div_ceil(MAX_POINTS).max(1);
    if k == 1 {
        pts
    } else {
        pts.into_iter().step_by(k).collect()
    }
}

/// The expression row: a label to click, or the editor while editing.
fn expr_row(ui: &mut egui::Ui, xs: &mut XyState, which: Which, log: Option<&logcore::Log>) {
    let (label, hint) = match which {
        Which::X => ("X", "click to choose, e.g. RCOU.C3"),
        Which::Y => ("Y", "click to choose one or more, e.g. BAT.Curr ESC[0].Curr"),
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).strong().monospace());
        let text = match which {
            Which::X => &mut xs.x,
            Which::Y => &mut xs.y,
        };
        match &mut xs.edit {
            Some((w, e)) if *w == which => {
                let id = egui::Id::unique(("xy-edit", label));
                let w = ui.available_width().min(480.0);
                match se::editor(ui, id, e, log, w, ui.visuals().strong_text_color()) {
                    EditOutcome::Apply { text: t, .. } => {
                        *text = t.trim().to_string();
                        xs.edit = None;
                    }
                    EditOutcome::Cancel => xs.edit = None,
                    EditOutcome::Editing => {}
                }
            }
            _ => {
                let shown =
                    if text.is_empty() { RichText::new(hint).weak() } else { RichText::new(&*text).monospace() };
                if ui.add(egui::Button::selectable(false, shown)).on_hover_text("Click to edit").clicked() {
                    xs.edit = Some((which, RowEdit::new(Some(0), text.clone())));
                }
            }
        }
    });
}

impl XyState {
    /// Set the expressions (for screenshot runs).
    pub fn set(&mut self, x: &str, y: &str) {
        (self.x, self.y) = (x.trim().to_string(), y.trim().to_string());
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(lid) = st.current_id() else {
        ui.label("No log loaded");
        return;
    };
    let mut xs = std::mem::take(&mut st.xy);
    let log = st.current_log().map(|l| l.log.clone());
    expr_row(ui, &mut xs, Which::X, log.as_deref());
    expr_row(ui, &mut xs, Which::Y, log.as_deref());
    ui.horizontal(|ui| {
        ui.checkbox(&mut xs.in_range, "Plots' range").on_hover_text("Only samples in the time range the plots show");
        ui.checkbox(&mut xs.by_time, "Color by time").on_hover_text("Blue at the start of the range, red at its end");
        ui.checkbox(&mut xs.lines, "Lines").on_hover_text("Join consecutive samples");
        let from_plot: Vec<String> = st
            .shared
            .active_plot
            .and_then(|id| st.plot_sources.get(&id))
            .map(|v| v.iter().filter(|s| s.log == lid).map(|s| s.expr.clone()).collect())
            .unwrap_or_default();
        if ui
            .add_enabled(from_plot.len() >= 2, egui::Button::new("From plot"))
            .on_hover_text("The active plot's first series as X, the others as Y")
            .clicked()
        {
            xs.x = from_plot[0].clone();
            xs.y = crate::presets::spec_of(from_plot[1..].iter().map(|e| (e.clone(), false)));
            xs.edit = None;
        }
        if ui.button("Swap").on_hover_text("Swap X and the first Y").clicked() {
            let ys = expr::split_graph_spec(&xs.y);
            if let Some((first, _)) = ys.first() {
                let rest = ys[1..].iter().map(|(e, _)| (e.clone(), false));
                let y = crate::presets::spec_of(std::iter::once((xs.x.clone(), false)).chain(rest));
                xs.x = first.clone();
                xs.y = y;
            }
        }
    });

    let dark = ui.visuals().dark_mode;
    let range = if xs.in_range { st.shared.view_x } else { None };
    let mut err: Option<String> = None;
    let l = st.log_mut(lid).expect("current log");
    let xser = if xs.x.is_empty() {
        None
    } else {
        match l.series(&xs.x) {
            Ok(s) => Some(s),
            Err(e) => {
                err = Some(format!("X: {e}"));
                None
            }
        }
    };
    // (name, color, points)
    let mut series: Vec<(String, Color32, Vec<[f64; 3]>)> = Vec::new();
    let mut y_unit: Option<String> = None;
    for (k, (e, _)) in expr::split_graph_spec(&xs.y).into_iter().enumerate() {
        match (l.series(&e), &xser) {
            (Ok(ys), Some(xser)) => {
                y_unit = y_unit.or(ys.unit.clone());
                let c = series_color(PALETTE[k % PALETTE.len()], dark);
                series.push((e, c, pair(xser, &ys, range)));
            }
            (Ok(_), None) => {}
            (Err(er), _) => err = Some(format!("Y {e}: {er}")),
        }
    }
    if let Some(e) = &err {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    if xser.is_none() || series.is_empty() {
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Choose an X expression and one or more Y expressions, or plot them (X first) and click From plot.",
            )
            .weak(),
        );
        st.xy = xs;
        return;
    }
    let x_unit = xser.as_ref().and_then(|s| s.unit.clone());
    let n: usize = series.iter().map(|s| s.2.len()).sum();
    ui.label(RichText::new(format!("{n} points")).small().weak());

    let clock = st.clock();
    let cursor = st.shared.time();
    let axis = |e: &str, u: Option<&String>| match u {
        Some(u) if !u.is_empty() => format!("{e} [{u}]"),
        _ => e.to_string(),
    };
    let y_label =
        if series.len() == 1 { axis(&series[0].0, y_unit.as_ref()) } else { y_unit.clone().unwrap_or_default() };
    // The time span the colors spread over.
    let (ta, tb) = series
        .iter()
        .flat_map(|s| s.2.iter().map(|p| p[2]))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| (a.min(t), b.max(t)));
    let resp = Plot::new("xy-plot")
        .x_axis_label(axis(&xs.x, x_unit.as_ref()))
        .y_axis_label(y_label)
        .legend(egui_plot::Legend::default())
        .show(ui, |pu| {
            for (name, c, pts) in &series {
                if xs.lines {
                    pu.line(
                        egui_plot::Line::new(
                            name.clone(),
                            PlotPoints::from(pts.iter().map(|p| [p[0], p[1]]).collect::<Vec<_>>()),
                        )
                        .color(c.gamma_multiply(0.5))
                        .width(1.0)
                        .allow_band(false),
                    );
                }
                if xs.by_time && tb > ta {
                    // In 16 bands of time, each its own color.
                    let mut bands: Vec<Vec<[f64; 2]>> = vec![Vec::new(); 16];
                    for p in pts {
                        let k = (((p[2] - ta) / (tb - ta)) * 15.999) as usize;
                        bands[k.min(15)].push([p[0], p[1]]);
                    }
                    for (k, b) in bands.into_iter().enumerate().filter(|(_, b)| !b.is_empty()) {
                        pu.points(Points::new(name.clone(), b).color(turbo(k as f64 / 15.0)).radius(1.5));
                    }
                } else {
                    let p: Vec<[f64; 2]> = pts.iter().map(|p| [p[0], p[1]]).collect();
                    pu.points(Points::new(name.clone(), p).color(*c).radius(1.5));
                }
                // The cursor's point: the last sample at or before it (under the series' name,
                // so the legend has one entry for both).
                if let Some(t) = cursor {
                    let i = pts.partition_point(|p| logcore::at_or_before(p[2], t));
                    if let Some(p) = i.checked_sub(1).map(|i| pts[i]) {
                        pu.points(
                            Points::new(name.clone(), vec![[p[0], p[1]]])
                                .shape(egui_plot::MarkerShape::Circle)
                                .filled(false)
                                .radius(6.0)
                                .color(ui_strong(dark)),
                        );
                    }
                }
            }
        });
    // The point nearest the pointer, within 10 px: its time on hover, the cursor on a click.
    if let Some(hp) = resp.response.hover_pos() {
        let tr = &resp.transform;
        let near = series
            .iter()
            .flat_map(|(name, _, pts)| pts.iter().map(move |p| (name, p)))
            .map(|(name, p)| (name, p, tr.position_from_point(&egui_plot::PlotPoint::new(p[0], p[1])).distance_sq(hp)))
            .filter(|(_, _, d)| *d < 100.0)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((name, p, _)) = near {
            st.shared.set_hover(Some(p[2]));
            if resp.response.clicked() {
                st.shared.cursor_t = Some(p[2]);
            }
            resp.response.clone().on_hover_text_at_pointer(format!(
                "{name}\nX {}  Y {}\n{}",
                logcore::fmt_sig(p[0], 5),
                logcore::fmt_sig(p[1], 5),
                clock.fmt(p[2])
            ));
        }
    }
    st.xy = xs;
}

fn ui_strong(dark: bool) -> Color32 {
    if dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs(time: &[f64], values: &[f64]) -> CachedSeries {
        CachedSeries {
            time: time.to_vec(),
            values: values.to_vec(),
            min: 0.0,
            max: 0.0,
            unit: None,
            stats: crate::util::RangeStats::new(values),
        }
    }

    #[test]
    fn y_samples_take_x_at_their_time() {
        let x = cs(&[0.0, 2.0, 4.0], &[10.0, 20.0, 30.0]);
        let y = cs(&[-1.0, 1.0, 2.0, 3.0, 5.0], &[1.0, 2.0, f64::NAN, 4.0, 5.0]);
        // Before X's first sample there is no X; a NaN Y is left out.
        assert_eq!(pair(&x, &y, None), [[10.0, 2.0, 1.0], [20.0, 4.0, 3.0], [30.0, 5.0, 5.0]]);
        assert_eq!(pair(&x, &y, Some((2.0, 4.0))), [[20.0, 4.0, 3.0]]);
    }

    #[test]
    fn many_points_are_thinned() {
        let n = MAX_POINTS * 3 + 1;
        let t: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let p = pair(&cs(&t, &t), &cs(&t, &t), None);
        assert!(p.len() <= MAX_POINTS && p.len() > MAX_POINTS / 2);
    }
}
