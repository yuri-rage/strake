//! XY plot: one or more expressions against another (current against throttle, MAG.MagX
//! against MagY, PWM against RPM), over the plots' time range or the whole log. Each Y
//! sample is paired with X's value at that time (its last sample at or before it), as
//! expressions pair fields. The point at the cursor is marked; click a point to move the
//! cursor to its time.

use crate::plot_zoom::ShowZoomable;
use crate::series_editor::{self as se, EditOutcome, RowEdit};
use crate::state::{AppState, CachedSeries};
use crate::util::{series_color, turbo, PALETTE};
use egui::{Color32, RichText};
use egui_plot::{Plot, PlotPoint, PlotPoints, Points};
use std::sync::Arc;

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
    /// The pairs last built, reused while their inputs stand (every repaint otherwise
    /// resampled and copied up to 60 000 points a series).
    cache: Option<Pairs>,
}

impl XyState {
    /// A custom series renamed: X and Y use the new name.
    pub fn rename_custom(&mut self, old: &str, new: &str) {
        if let Some(x) = expr::rename_name(&self.x, old, new) {
            self.x = x;
            self.cache = None;
        }
        let ys = expr::split_graph_spec(&self.y)
            .into_iter()
            .map(|(e, right)| (expr::rename_name(&e, old, new).unwrap_or(e), right));
        let y = crate::presets::spec_of(ys);
        if y != self.y {
            self.y = y;
            self.cache = None;
        }
    }
}

impl Default for XyState {
    fn default() -> Self {
        XyState {
            x: String::new(),
            y: String::new(),
            edit: None,
            in_range: true,
            by_time: false,
            lines: false,
            cache: None,
        }
    }
}

/// One Y series against X, ready to draw.
struct Paired {
    name: String,
    /// (x, y, timeline time), in time order.
    pts: Vec<[f64; 3]>,
    xy: Vec<PlotPoint>,
    /// `xy` split where the time analyzed has a gap (a filter's hidden time), for
    /// Lines: none joins across it.
    runs: Vec<(usize, usize)>,
    /// The points in 16 bands of the time span, for coloring by time.
    bands: Vec<Vec<PlotPoint>>,
    /// Indices of `pts` in order of x, for finding the point under the pointer.
    by_x: Vec<u32>,
}

/// The pairs of the series they were built from (held, so a reloaded series is new).
struct Pairs {
    x: Arc<CachedSeries>,
    ys: Vec<Arc<CachedSeries>>,
    /// The time analyzed: the plots' range, or with a filter its stretches in it.
    range: Option<Vec<(f64, f64)>>,
    series: Vec<Paired>,
    /// The time span the colors spread over.
    span: (f64, f64),
}

impl Pairs {
    fn build(x: Arc<CachedSeries>, ys: Vec<(String, Arc<CachedSeries>)>, range: Option<Vec<(f64, f64)>>) -> Pairs {
        let mut series: Vec<Paired> = ys
            .iter()
            .map(|(name, y)| {
                let pts = pair(&x, y, range.as_deref());
                let xy = pts.iter().map(|p| PlotPoint::new(p[0], p[1])).collect();
                let mut by_x: Vec<u32> = (0..pts.len() as u32).collect();
                by_x.sort_by(|&a, &b| pts[a as usize][0].total_cmp(&pts[b as usize][0]));
                let runs = match range.as_deref() {
                    Some(spans) => spans
                        .iter()
                        .map(|&(a, b)| (pts.partition_point(|p| p[2] < a), pts.partition_point(|p| p[2] <= b)))
                        .filter(|(i, j)| j > i)
                        .collect(),
                    None => vec![(0, pts.len())],
                };
                Paired { name: name.clone(), pts, xy, runs, bands: Vec::new(), by_x }
            })
            .collect();
        let span = series
            .iter()
            .flat_map(|s| s.pts.iter().map(|p| p[2]))
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), t| (a.min(t), b.max(t)));
        let (ta, tb) = span;
        for s in &mut series {
            s.bands = vec![Vec::new(); 16];
            if tb > ta {
                for p in &s.pts {
                    let k = (((p[2] - ta) / (tb - ta)) * 15.999) as usize;
                    s.bands[k.min(15)].push(PlotPoint::new(p[0], p[1]));
                }
            }
        }
        Pairs { x, ys: ys.into_iter().map(|(_, y)| y).collect(), range, series, span }
    }

    fn built_from(
        &self,
        x: &Arc<CachedSeries>,
        ys: &[(String, Arc<CachedSeries>)],
        range: Option<&[(f64, f64)]>,
    ) -> bool {
        let bits = |r: &[(f64, f64)]| r.iter().map(|(a, b)| (a.to_bits(), b.to_bits())).collect::<Vec<_>>();
        Arc::ptr_eq(&self.x, x)
            && self.range.as_deref().map(bits) == range.map(bits)
            && self.ys.len() == ys.len()
            && self.series.iter().zip(&self.ys).zip(ys).all(|((s, a), (n, b))| s.name == *n && Arc::ptr_eq(a, b))
    }
}

/// Points beyond this many per series are thinned evenly (every k-th): a scatter of more
/// can't be told apart on screen, and drawing it would slow every frame.
const MAX_POINTS: usize = 60_000;

/// One Y series against X: (x, y, timeline time) for each Y sample in `range` (spans; none:
/// all) where both are numbers, thinned to [`MAX_POINTS`].
fn pair(x: &CachedSeries, y: &CachedSeries, range: Option<&[(f64, f64)]>) -> Vec<[f64; 3]> {
    let all = [(f64::NEG_INFINITY, f64::INFINITY)];
    let mut pts: Vec<[f64; 3]> = Vec::new();
    for &(t0, t1) in range.unwrap_or(&all) {
        let i0 = y.time.partition_point(|t| t.total_cmp(&t0).is_lt());
        let i1 = y.time.partition_point(|&t| logcore::at_or_before(t, t1)).max(i0);
        let times = &y.time[i0..i1];
        let xs = expr::resample(&x.time, &x.values, times);
        pts.extend(
            times
                .iter()
                .zip(&y.values[i0..i1])
                .zip(xs)
                .filter(|((t, v), xv)| t.is_finite() && v.is_finite() && xv.is_finite())
                .map(|((&t, &v), xv)| [xv, v, t]),
        );
    }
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

/// The unit all of `ys` are in, for their axis; None when they differ.
fn shared_unit(ys: &[(String, Arc<CachedSeries>)]) -> Option<String> {
    let unit = ys.first()?.1.unit.clone();
    ys.iter().all(|(_, s)| s.unit == unit).then_some(unit).flatten()
}

impl XyState {
    /// The X expression and the Y graph spec, as `set` takes them.
    pub fn exprs(&self) -> (&str, &str) {
        (&self.x, &self.y)
    }

    /// Swap X and the first Y. An editor open on either closes: it holds the old text.
    fn swap(&mut self) {
        let ys = expr::split_graph_spec(&self.y);
        let Some((first, _)) = ys.first() else { return };
        let rest = ys[1..].iter().map(|(e, _)| (e.clone(), false));
        self.y = crate::presets::spec_of(std::iter::once((self.x.clone(), false)).chain(rest));
        self.x = first.clone();
        self.edit = None;
    }

    /// Set the expressions (for screenshot runs).
    pub fn set(&mut self, x: &str, y: &str) {
        (self.x, self.y) = (x.trim().to_string(), y.trim().to_string());
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(lid) = st.current_id() else {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    };
    let mut xs = std::mem::take(&mut st.xy);
    let log = st.current_log().map(|l| l.log.clone());
    expr_row(ui, &mut xs, Which::X, log.as_deref());
    expr_row(ui, &mut xs, Which::Y, log.as_deref());
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut xs.in_range, "Plot range only")
            .on_hover_text("Only samples in the time range the plots show, and in the time their filter keeps (flight modes, condition)");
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
            .on_disabled_hover_text("Plot two or more of this log's series in the active plot first")
            .clicked()
        {
            xs.x = from_plot[0].clone();
            xs.y = crate::presets::spec_of(from_plot[1..].iter().map(|e| (e.clone(), false)));
            xs.edit = None;
        }
        if ui.button("Swap").on_hover_text("Swap X and the first Y").clicked() {
            xs.swap();
        }
    });

    let dark = ui.visuals().dark_mode;
    // With a filter, the plots' range is its stretches in it.
    // With no range in the plots yet, the filter still applies (over the whole log).
    let kept = crate::time_filter::spans(st, lid);
    let range = match (xs.in_range, st.shared.view_x) {
        (false, _) => None,
        (true, Some(r)) => Some(crate::time_filter::within(kept.as_deref(), r)),
        (true, None) => kept,
    };
    let mut err: Option<String> = None;
    let ctx = ui.ctx().clone();
    let l = st.log_mut(lid).expect("current log");
    // Fields not read from the log yet are read on a worker: the plot waits for them. Each
    // expression is asked, so all are read at once.
    let ys_spec = expr::split_graph_spec(&xs.y);
    let reading = std::iter::once(&xs.x)
        .chain(ys_spec.iter().map(|(e, _)| e))
        .filter(|e| !e.is_empty())
        .filter(|e| !l.ready(e, &ctx))
        .count()
        > 0;
    if reading {
        ui.add_space(8.0);
        ui.label(RichText::new(crate::plot::READING).weak());
        st.xy = xs;
        return;
    }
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
    let mut ys: Vec<(String, Arc<CachedSeries>)> = Vec::new();
    for (e, _) in ys_spec {
        match (l.series(&e), &xser) {
            (Ok(y), Some(_)) => ys.push((e, y)),
            (Ok(_), None) => {}
            (Err(er), _) => err = Some(format!("Y {e}: {er}")),
        }
    }
    if let Some(e) = &err {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    let Some(xser) = xser.filter(|_| !ys.is_empty()) else {
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Choose an X expression and one or more Y expressions, or plot them (X first) and click From plot.",
            )
            .weak(),
        );
        xs.cache = None;
        st.xy = xs;
        return;
    };
    let y_unit = shared_unit(&ys);
    if !xs.cache.as_ref().is_some_and(|c| c.built_from(&xser, &ys, range.as_deref())) {
        xs.cache = Some(Pairs::build(xser.clone(), ys, range));
    }
    let pairs = xs.cache.as_ref().expect("built");
    let color = |k: usize| series_color(PALETTE[k % PALETTE.len()], dark);
    let x_unit = xser.unit.clone();
    let n: usize = pairs.series.iter().map(|s| s.pts.len()).sum();
    ui.label(RichText::new(format!("{n} points")).small().weak());

    let clock = st.clock();
    let cursor = st.shared.time();
    let axis = |e: &str, u: Option<&String>| match u {
        Some(u) if !u.is_empty() => format!("{e} [{u}]"),
        _ => e.to_string(),
    };
    let y_label = if pairs.series.len() == 1 {
        axis(&pairs.series[0].name, y_unit.as_ref())
    } else {
        y_unit.clone().unwrap_or_default()
    };
    let (ta, tb) = pairs.span;
    let (by_time, lines) = (xs.by_time, xs.lines);
    let strong = ui_strong(dark);
    let resp = Plot::new("xy-plot")
        .x_axis_label(axis(&xs.x, x_unit.as_ref()))
        .y_axis_label(y_label)
        .legend(egui_plot::Legend::default())
        .show_zoomable(ui, |pu| {
            for (k, s) in pairs.series.iter().enumerate() {
                let c = color(k);
                if lines {
                    for &(i, j) in &s.runs {
                        pu.line(
                            egui_plot::Line::new(s.name.clone(), PlotPoints::Borrowed(&s.xy[i..j]))
                                .color(c.gamma_multiply(0.5))
                                .width(1.0)
                                .allow_band(false),
                        );
                    }
                }
                if by_time && tb > ta {
                    // In 16 bands of time, each its own color.
                    for (b, pts) in s.bands.iter().enumerate().filter(|(_, b)| !b.is_empty()) {
                        pu.points(
                            Points::new(s.name.clone(), PlotPoints::Borrowed(pts))
                                .color(turbo(b as f64 / 15.0))
                                .radius(1.5),
                        );
                    }
                } else {
                    pu.points(Points::new(s.name.clone(), PlotPoints::Borrowed(&s.xy)).color(c).radius(1.5));
                }
                // The cursor's point: the last sample at or before it (under the series' name,
                // so the legend has one entry for both).
                if let Some(t) = cursor {
                    let i = s.pts.partition_point(|p| logcore::at_or_before(p[2], t));
                    if let Some(p) = i.checked_sub(1).map(|i| s.pts[i]) {
                        pu.points(
                            Points::new(s.name.clone(), vec![[p[0], p[1]]])
                                .shape(egui_plot::MarkerShape::Circle)
                                .filled(false)
                                .radius(6.0)
                                .color(strong),
                        );
                    }
                }
            }
        });
    // The point nearest the pointer, within 10 px: its time on hover, the cursor on a click.
    // Only points within 10 px in x are measured (found by the x order).
    if let Some(hp) = resp.response.hover_pos() {
        let tr = &resp.transform;
        let x_at = |px: f32| tr.value_from_position(egui::pos2(px, hp.y)).x;
        let (xa, xb) = (x_at(hp.x - 10.0), x_at(hp.x + 10.0));
        let (xa, xb) = (xa.min(xb), xa.max(xb));
        let near = pairs
            .series
            .iter()
            .flat_map(|s| {
                let lo = s.by_x.partition_point(|&i| s.pts[i as usize][0] < xa);
                let hi = s.by_x.partition_point(|&i| s.pts[i as usize][0] <= xb);
                s.by_x[lo..hi.max(lo)].iter().map(move |&i| (&s.name, &s.pts[i as usize]))
            })
            .map(|(name, p)| (name, p, tr.position_from_point(&PlotPoint::new(p[0], p[1])).distance_sq(hp)))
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

/// The XY plot's options kept between sessions (its expressions are not).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub in_range: bool,
    pub by_time: bool,
    pub lines: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        XyState::default().prefs()
    }
}

impl XyState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs { in_range: self.in_range, by_time: self.by_time, lines: self.lines }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.in_range = p.in_range;
        self.by_time = p.by_time;
        self.lines = p.lines;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn renaming_a_custom_series_renames_it_in_x_and_y() {
        let mut xs =
            super::XyState { x: "RollErr * 2".into(), y: "abs(RollErr) BAT.Curr:2".into(), ..Default::default() };
        xs.rename_custom("RollErr", "RollError");
        assert_eq!(xs.x, "RollError * 2");
        assert_eq!(xs.y, "abs(RollError) BAT.Curr:2");
    }

    use super::*;

    /// The Y axis names a unit only when it is every series' unit.
    #[test]
    fn the_y_axis_has_a_unit_only_if_shared() {
        let s = |unit: Option<&str>| {
            let mut c = cs(&[0.0], &[1.0]);
            c.unit = unit.map(str::to_string);
            ("y".to_string(), Arc::new(c))
        };
        assert_eq!(shared_unit(&[s(Some("A")), s(Some("A"))]).as_deref(), Some("A"));
        assert_eq!(shared_unit(&[s(Some("A")), s(Some("V"))]), None);
        assert_eq!(shared_unit(&[s(Some("A")), s(None)]), None);
        assert_eq!(shared_unit(&[]), None);
    }

    /// Swap closes an open editor: applied after, it would put its old text back.
    #[test]
    fn swap_closes_the_editor() {
        let mut xs = XyState { x: "BAT.Curr".into(), y: "BAT.Volt GPS.Spd".into(), ..Default::default() };
        xs.edit = Some((Which::X, RowEdit::new(Some(0), xs.x.clone())));
        xs.swap();
        assert_eq!(xs.exprs(), ("BAT.Volt", "BAT.Curr GPS.Spd"));
        assert!(xs.edit.is_none());
    }

    /// The pairs are built once and reused while their series and range stand; their x
    /// order and time bands hold every point.
    #[test]
    fn pairs_cached_and_indexed() {
        let t: Vec<f64> = (0..100).map(|i| i as f64).collect();
        let x = Arc::new(cs(&t, &t.iter().map(|v| (v * 0.7).sin()).collect::<Vec<_>>()));
        let y = Arc::new(cs(&t, &t.iter().map(|v| v * 2.0).collect::<Vec<_>>()));
        let ys = vec![("Y".to_string(), y.clone())];
        let p = Pairs::build(x.clone(), ys.clone(), Some(vec![(10.0, 59.0)]));
        let s = &p.series[0];
        assert_eq!(s.pts.len(), 50);
        assert!(s.by_x.windows(2).all(|w| s.pts[w[0] as usize][0] <= s.pts[w[1] as usize][0]));
        assert_eq!(s.bands.iter().map(Vec::len).sum::<usize>(), 50);
        assert_eq!(p.span, (10.0, 59.0));
        assert!(p.built_from(&x, &ys, Some(&[(10.0, 59.0)])));
        assert!(!p.built_from(&x, &ys, Some(&[(10.0, 60.0)])), "range moved");
        assert!(!p.built_from(&x, &[("Y".into(), Arc::new(cs(&t, &t)))], Some(&[(10.0, 59.0)])), "reloaded");
        assert!(!p.built_from(&y, &ys, Some(&[(10.0, 59.0)])), "other X");
        // A filter's stretches: only their samples, and a new filter rebuilds.
        let f = Pairs::build(x.clone(), ys.clone(), Some(vec![(10.0, 19.0), (40.0, 49.0)]));
        assert_eq!(f.series[0].pts.len(), 20);
        assert!(f.series[0].pts.iter().all(|p| (10.0..=19.0).contains(&p[2]) || (40.0..=49.0).contains(&p[2])));
        assert!(!f.built_from(&x, &ys, Some(&[(10.0, 59.0)])), "filter changed");
        // Lines break between the stretches.
        assert_eq!(f.series[0].runs, [(0, 10), (10, 20)]);
    }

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
        assert_eq!(pair(&x, &y, Some(&[(2.0, 4.0)])), [[20.0, 4.0, 3.0]]);
    }

    #[test]
    fn many_points_are_thinned() {
        let n = MAX_POINTS * 3 + 1;
        let t: Vec<f64> = (0..n).map(|i| i as f64).collect();
        let p = pair(&cs(&t, &t), &cs(&t, &t), None);
        assert!(p.len() <= MAX_POINTS && p.len() > MAX_POINTS / 2);
    }
}
