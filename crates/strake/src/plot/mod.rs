//! Time-series plot pane: linked time axes, shared cursor, mode bands, event markers,
//! min/max decimation and a secondary (right) axis.

mod axes;
mod legend;
mod markers;
mod peaks;
mod ruler;
mod start;
mod toolbar;

use axes::*;
pub(crate) use legend::NumStyle;
use legend::*;
use markers::*;
pub(crate) use ruler::{click as ruler_mark, Ruler};
pub use start::StartAction;
use toolbar::*;
pub(crate) use toolbar::{apply_preset, apply_view, export_csv, keep_open_menu, screenshot, toolbar_menu};

use crate::plot_zoom::ShowZoomable;
use crate::series_editor::{self as se, EditOutcome, Op, RowEdit, Transform};
use crate::state::{AppState, FieldDrag, SeriesSpec};
use crate::util::{
    auto_param_color, decimate, event_color, mode_color, param_change_color, param_color, series_color, value_at,
};
use egui::{Color32, Id, RichText, Sense, Stroke};
use egui_plot::{GridMark, Line, LineStyle, Plot, PlotPoints, Span, VLine};
use logcore::EnumTable;
use std::sync::Arc;

#[derive(Clone)]
pub struct PlotTab {
    pub id: u64,
    pub title: String,
    pub series: Vec<SeriesSpec>,
    /// The legend row being edited, if any.
    pub edit: Option<RowEdit>,
    /// Last values used in the transform menu, so repeats are one click.
    params: TransformParams,
    /// Fit this plot to its data on the next frame.
    fit: bool,
    /// With `fit`: the time to every plot's data, not just this one's (Fit's view, for a
    /// first series while the time range is Fit's).
    fit_with_others: bool,
    /// Fit only the value axis on the next frame (new data; time zoom kept).
    fit_values: bool,
    /// Continuously fit every Y-axis to the data currently in view.
    auto_y: bool,
    /// Value axes that keep a range of their own: those dragged or scrolled, and with Auto Y
    /// off, every axis as it was shown then. The range is without the plot's margin.
    held: HeldRanges,
    /// Every visible axis' range as last drawn (also without the margin).
    ranges: HeldRanges,
    /// Each series' axis as of the last frame, for `held` to follow an axis renumbered when
    /// another goes.
    on_axes: Vec<(SeriesKey, usize)>,
    /// Every visible axis' values as last shown, panned or zoomed (without the margin).
    shown: HeldRanges,
    /// With Auto Y off: show the first axis at its own range on the next frame, and so every
    /// axis at its own, as the others are drawn against it.
    show_held: bool,
    /// With Auto Y off: axes to fit to the data in view on the next frame.
    refit: Vec<usize>,
    /// The last "Fit all plots" request this plot has acted on (`Shared::fit_gen`).
    fit_gen: u64,
    /// The series as of the last frame, to notice new ones.
    seen: Vec<(String, crate::state::LogId)>,
    /// A screenshot to take: where to save it (and copy it), and the frames left to wait
    /// first (the frame that chose the file may still show the menu).
    png: Option<(Option<std::path::PathBuf>, u8)>,
    /// Each series' points as last drawn: redrawing the same view (hover, cursor moves)
    /// reuses them instead of decimating the data again.
    drawn: Vec<Drawn>,
    /// The width each value axis' text needed when last drawn.
    axis_widths: std::collections::HashMap<usize, f32>,
    /// The "Save as preset" dialog, while open: (group, name, description).
    save_preset: Option<(String, String, String)>,
    /// The series Clear took off, for Undo clear (until a series is added again).
    cleared: Vec<SeriesSpec>,
    /// The title Clear took off with them (it named what they show).
    cleared_title: Option<String>,
    /// Where the plot was last drawn on the screen, for tests that point at a time.
    #[cfg(test)]
    pub(crate) transform: Option<egui_plot::PlotTransform>,
}

/// A series' points as drawn, and what they were made from.
#[derive(Clone)]
struct Drawn {
    data: Arc<crate::state::CachedSeries>,
    /// View (x0, x1), width in pixels, discrete end time, axis mapping (k, b): as bits;
    /// and the filter's hash.
    key: [u64; 8],
    /// Shared with the frame's lines, so a cache hit copies nothing.
    pts: Arc<Vec<[f64; 2]>>,
    /// For Shift+M: the series' name, its value axis' mapping onto the plot's, whether it
    /// holds discrete values (no peaks), and the stretches the filter keeps.
    name: String,
    map: Option<axes::AxisMap>,
    discrete: bool,
    spans: Option<Vec<(f64, f64)>>,
}

#[derive(Clone, Copy)]
struct TransformParams {
    lowpass: f64,
    mavg: u32,
    scale: f64,
    offset: f64,
    /// lpf / hpf cutoff, Hz.
    hz: f64,
    /// shift, seconds.
    shift: f64,
}

impl Default for TransformParams {
    fn default() -> Self {
        TransformParams { lowpass: 0.9, mavg: 10, scale: 1.0, offset: 0.0, hz: 5.0, shift: 0.05 }
    }
}

/// Auto Y for new plots: as last set with the toolbar button (in any plot).
static NEW_AUTO_Y: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Plot options kept between sessions: what new plots start with.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub auto_y: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { auto_y: true }
    }
}

pub fn prefs() -> Prefs {
    Prefs { auto_y: NEW_AUTO_Y.load(std::sync::atomic::Ordering::Relaxed) }
}

pub fn set_prefs(p: &Prefs) {
    NEW_AUTO_Y.store(p.auto_y, std::sync::atomic::Ordering::Relaxed);
}

impl PlotTab {
    /// The sample times nearest `t` (plots' timeline) on either side, among the visible
    /// series as last drawn: the last before it and the first after it.
    pub(crate) fn samples_around(&self, t: f64) -> (Option<f64>, Option<f64>) {
        // A cursor on a sample (or a rounding away from it) is at it, not past it.
        let eps = 1e-9 * t.abs().max(1.0);
        let mut before: Option<f64> = None;
        let mut after: Option<f64> = None;
        for d in &self.drawn {
            let ts = &d.data.time;
            let i = ts.partition_point(|x| *x < t - eps);
            if let Some(&b) = i.checked_sub(1).and_then(|k| ts.get(k)) {
                before = Some(before.map_or(b, |x| x.max(b)));
            }
            let j = ts.partition_point(|x| *x <= t + eps);
            if let Some(&a) = ts.get(j) {
                after = Some(after.map_or(a, |x| x.min(a)));
            }
        }
        (before, after)
    }

    pub fn new(id: u64, title: impl Into<String>) -> Self {
        PlotTab {
            id,
            title: title.into(),
            series: Vec::new(),
            edit: None,
            params: TransformParams::default(),
            fit: false,
            fit_with_others: false,
            fit_values: false,
            auto_y: NEW_AUTO_Y.load(std::sync::atomic::Ordering::Relaxed),
            held: Default::default(),
            ranges: Default::default(),
            on_axes: Vec::new(),
            shown: Default::default(),
            show_held: false,
            refit: Vec::new(),
            fit_gen: 0,
            seen: Vec::new(),
            png: None,
            drawn: Vec::new(),
            axis_widths: Default::default(),
            #[cfg(test)]
            transform: None,
            save_preset: None,
            cleared: Vec::new(),
            cleared_title: None,
        }
    }

    /// Open the "Save as preset" dialog for this plot's series.
    pub fn open_save_preset(&mut self) {
        self.save_preset = Some((crate::presets::USER_GROUP.into(), self.title.clone(), String::new()));
    }

    /// The plot's series as a graph spec (`ATT.DesRoll ATT.Roll BAT.Curr:2`), as presets keep them.
    pub fn graph_spec(&self) -> String {
        crate::presets::spec_of(self.series.iter().map(|s| (s.expr.clone(), axes::axis_is_right(s.axis))))
    }

    /// Remove every series, keeping them for Undo clear. The plot takes its plain title
    /// back ("Plot 2"), since a given one named what the series showed.
    pub fn clear(&mut self) {
        self.cleared = std::mem::take(&mut self.series);
        let plain = format!("Plot {}", self.id);
        self.cleared_title = (self.title != plain).then(|| std::mem::replace(&mut self.title, plain));
        self.edit = None;
    }

    /// Whether Clear's series can be put back: none was added since.
    pub(crate) fn can_undo_clear(&self) -> bool {
        self.series.is_empty() && !self.cleared.is_empty()
    }

    pub(crate) fn undo_clear(&mut self) {
        if self.can_undo_clear() {
            self.series = std::mem::take(&mut self.cleared);
            if let Some(t) = self.cleared_title.take() {
                self.title = t;
            }
            self.edit = None;
        }
    }

    pub(crate) fn auto_y(&self) -> bool {
        self.auto_y
    }

    /// Auto Y for this plot, and for new ones.
    pub(crate) fn set_auto_y(&mut self, on: bool) {
        self.switch_auto_y(on);
        NEW_AUTO_Y.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    /// Auto Y for this plot only. Off, every axis stays as it was last shown; on, they are all
    /// fitted again, those set by hand included.
    fn switch_auto_y(&mut self, on: bool) {
        if on {
            self.held.clear();
        } else if self.auto_y {
            self.held = self.ranges.clone();
        }
        self.auto_y = on;
    }

    /// Before one axis is changed with Auto Y off: the others stay as they are shown, also
    /// when the plot itself was panned or zoomed. (With Auto Y on they go on being fitted.)
    fn hold_others(&mut self) {
        if !self.auto_y {
            self.held.extend(self.shown.iter().map(|(a, r)| (*a, *r)));
            self.show_held = true;
        }
    }

    /// Combine, split or fit one value axis. Only the axes changed are fitted again.
    pub(crate) fn act_on_axis(&mut self, action: AxisAction) {
        self.hold_others();
        let changed = match action {
            AxisAction::Fit(ax) => vec![ax],
            AxisAction::Combine { from, to } => {
                for s in self.series.iter_mut().filter(|s| s.axis == from) {
                    s.axis = to;
                    // (chosen by hand: not moved when its values arrive)
                    s.axis_pending = false;
                }
                vec![from, to]
            }
            AxisAction::Split(ax) => {
                // The first stays, and the others go after the last axis: no other is renumbered.
                let new = self.series.iter().map(|s| s.axis + 1).max().unwrap_or(0);
                let members = self.series.iter_mut().filter(|s| s.axis == ax);
                let mut changed = vec![ax];
                for (k, s) in members.enumerate() {
                    s.axis_pending = false;
                    if k > 0 {
                        s.axis = new + k - 1;
                        changed.push(s.axis);
                    }
                }
                changed
            }
        };
        // The ranges follow the axes renumbered when one has gone.
        let mut used: Vec<usize> = self.series.iter().map(|s| s.axis).collect();
        used.sort_unstable();
        used.dedup();
        compact_axes(&mut self.series);
        for ranges in [&mut self.held, &mut self.ranges, &mut self.shown] {
            let kept = std::mem::take(ranges).into_iter().filter(|(a, _)| !changed.contains(a));
            *ranges = kept.filter_map(|(a, r)| Some((used.binary_search(&a).ok()?, r))).collect();
        }
        if !self.auto_y {
            self.refit = changed.iter().filter_map(|a| used.binary_search(a).ok()).collect();
        }
        self.on_axes = self.series_axes();
    }

    fn series_axes(&self) -> Vec<(SeriesKey, usize)> {
        self.series.iter().map(|s| ((s.id, s.expr.clone()), s.axis)).collect()
    }

    /// The plot's axes, each with its series' names, and how many it has.
    pub(crate) fn axes(&self) -> Vec<(usize, String, usize)> {
        axis_names(self.series.iter().map(|s| (s.axis, s.expr.clone())))
    }

    /// The values at the bottom and top of `axis`, as last drawn.
    #[cfg(test)]
    pub(crate) fn axis_shown(&self, axis: usize) -> (f64, f64) {
        with_margin(self.shown[&axis])
    }

    /// Open an empty "new series" editor (a fresh plot is ready to type into).
    pub fn start_new_series(&mut self) {
        self.edit = Some(RowEdit::new(None, ""));
    }
}

/// What a value axis' right-click menu does to it. Axes are counted from 0 here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AxisAction {
    /// All of `from`'s series onto `to`.
    Combine { from: usize, to: usize },
    /// An axis for each of its series.
    Split(usize),
    /// To the data in view.
    Fit(usize),
}

/// The Axes menu's ways to put a plot's series on value axes.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Arrange {
    Auto,
    Combine,
    Separate,
}

impl Arrange {
    pub(crate) const ALL: [Arrange; 3] = [Arrange::Auto, Arrange::Combine, Arrange::Separate];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Arrange::Auto => "Auto-group by unit & scale",
            Arrange::Combine => "Combine all into one axis",
            Arrange::Separate => "Separate every series",
        }
    }
}

pub(crate) fn arrange_axes(st: &mut AppState, tab: &mut PlotTab, how: Arrange) {
    if how == Arrange::Auto {
        auto_arrange_axes(st, &mut tab.series);
    }
    for (i, s) in tab.series.iter_mut().enumerate() {
        s.axis = match how {
            // (one still being read gets its axis once it has been)
            Arrange::Auto => continue,
            Arrange::Combine => 0,
            Arrange::Separate => i,
        };
        s.axis_pending = false;
    }
    tab.fit_values = true;
}

/// A series evaluated for drawing: its index in `PlotTab::series`, the data (or why it
/// failed) and its log's name.
type Evaluated = (usize, Result<Arc<crate::state::CachedSeries>, String>, String);

/// Previous expressions kept per series for "Undo".
const HISTORY: usize = 10;

/// A change to `tab.series`, applied after drawing (rows are referred to by index).
enum Action {
    Remove(usize),
    /// Replace the row's expression, remembering the old one.
    SetExpr(usize, String),
    /// Move the row to another Y-axis group.
    SetAxis(usize, usize),
    Undo(usize),
}

const LINK: &str = "time-axis-link";

/// The time in the plot's hover label: `t=12.345` elapsed, or the wall clock.
fn hover_time(clock: &crate::clock::Clock, t: f64) -> String {
    if clock.is_wall() {
        clock.fmt(t)
    } else {
        format!("t={:.3}", clock.elapsed(t))
    }
}

pub fn ui(ui: &mut egui::Ui, tab: &mut PlotTab, st: &mut AppState) {
    if st.logs.is_empty() {
        // (nothing in the toolbar works without a log)
        tab.edit = None;
        start::no_log(ui, tab, st);
        return;
    }
    // Wraps in a narrow pane: a row wider than the pane would widen everything below it,
    // pushing the plot's right part out of view.
    ui.horizontal_wrapped(|ui| {
        if ui.button("+ Add series").on_hover_text("Type an expression, e.g. ATT.DesRoll - ATT.Roll").clicked() {
            tab.start_new_series();
        }
        let presets = ui.menu_button(menu_label("Presets"), |ui| presets_menu(ui, st, tab)).response;
        paint_caret(ui, &presets);
        // One Fit, for every plot: their time axes are linked, so fitting one plot's time
        // fits all of them anyway. Double-click fits time to just this plot's data.
        if ui
            .add_enabled(st.time_span().is_some(), egui::Button::new("Fit"))
            .on_hover_text(format!(
                "Undo zoom and pan: every plot shows all the data plotted, its values fitted ({}).\n\
                 Double-click a plot to fit the time to just its own data.",
                ui.ctx().format_shortcut(&crate::app::FIT_ALL)
            ))
            .clicked()
        {
            st.fit_plots_to_data();
        }
        let mut auto_y = tab.auto_y;
        if ui
            .checkbox(&mut auto_y, "Auto Y")
            .on_hover_text(
                "Continuously fit every Y-axis to the data in view (Shift+wheel or a box zoom turns it off; \
                 an axis you drag or scroll keeps the range you give it). \
                 New plots start as last set here.",
            )
            .changed()
        {
            tab.set_auto_y(auto_y);
        }
        // Menus are plain buttons with a popup: a disabled scope around a menu button would
        // be a block of its own, wrapping on its own instead of with the row.
        toolbar_menu(ui, tab.series.len() >= 2, "Axes", |ui| {
            for how in Arrange::ALL {
                let mut b = ui.button(how.label());
                if how == Arrange::Auto {
                    b = b.on_hover_text("Group series onto left/right Y-axes by unit and scale");
                }
                if b.clicked() {
                    arrange_axes(st, tab, how);
                    ui.close();
                }
            }
        });
        if !tab.series.is_empty() {
            tab.cleared.clear(); // a series added since: Undo clear no longer applies
            tab.cleared_title = None;
        }
        if tab.series.is_empty() && !tab.cleared.is_empty() {
            let n = tab.cleared.len();
            if ui.button("Undo clear").on_hover_text(format!("Put back the {n} series Clear removed")).clicked() {
                tab.undo_clear();
            }
        } else if ui.button("Clear").on_hover_text("Remove all series (Undo clear puts them back)").clicked() {
            tab.clear();
        }
        // Screenshot exports, it doesn't change the plot: at the far right, apart from the
        // controls, with the how-to (while shown) in the room between. When the row has no
        // room left for it, it wraps like the rest (right-aligned in too little room, it
        // would be drawn over the buttons before it).
        let shot = |ui: &mut egui::Ui, tab: &mut PlotTab| {
            if ui
                .add_enabled(!tab.series.is_empty(), egui::Button::new("Screenshot"))
                .on_hover_text("Copy the plot and its legend to the clipboard, and save it as a PNG")
                .clicked()
            {
                screenshot(tab);
            }
        };
        let need =
            egui::WidgetText::from("Screenshot").into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x
                + 2.0 * ui.spacing().button_padding.x
                + ui.spacing().item_spacing.x;
        if ui.available_size_before_wrap().x < need {
            shot(ui, tab);
        } else {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                shot(ui, tab);
                if !tab.series.is_empty() {
                    crate::util::hint_line(ui, "plot-legend", "Click a series to edit it · right-click for transforms");
                }
            });
        }
    });
    save_preset_dialog(ui.ctx(), st, tab);
    // The row being edited may have gone (Clear, closed log).
    if tab.edit.as_ref().is_some_and(|e| e.row.is_some_and(|r| r >= tab.series.len())) {
        tab.edit = None;
    }

    // A PNG shows the legend and the plot, not the toolbar.
    let content_top = ui.cursor().top();

    // Evaluate series
    let multi = st.logs.len() > 1;
    let t_cursor = st.shared.time();
    let clock = st.clock();
    let mut evaluated = Vec::new();
    for (i, s) in tab.series.iter().enumerate() {
        let Some(l) = st.log_mut(s.log) else { continue };
        // A shifted log says so wherever its name shows (legend, hover, spectrum).
        let lname = match l.offset() {
            0.0 => l.name.clone(),
            off => format!("{} {}{} s", l.name, if off > 0.0 { "+" } else { "" }, logcore::fmt_num(off)),
        };
        // Fields not read from the log yet are read on a worker: this frame shows the row
        // without them.
        if !l.ready(&s.expr, ui.ctx()) {
            evaluated.push((i, Err(READING.to_string()), lname));
            continue;
        }
        match l.series(&s.expr) {
            Ok(cs) => evaluated.push((i, Ok(cs), lname)),
            Err(e) => evaluated.push((i, Err(e), lname)),
        }
    }
    let is_reading = |r: &Result<Arc<crate::state::CachedSeries>, String>| matches!(r, Err(e) if e == READING);
    if crate::timing::on() && !evaluated.is_empty() {
        crate::timing::plot_drawn(evaluated.iter().any(|(_, r, _)| is_reading(r)));
    }
    // Series added while their values were still being read get their axis now. One that
    // failed to evaluate keeps axis 0, and is not moved should it be edited later. In the
    // legend's order, whichever is read first: each waits for the ones above it.
    let arrived: Vec<usize> = evaluated
        .iter()
        .take_while(|(_, r, _)| !is_reading(r))
        .filter(|(i, _, _)| tab.series[*i].axis_pending)
        .map(|(i, _, _)| *i)
        .collect();
    for i in arrived {
        if evaluated.iter().any(|(k, r, _)| *k == i && r.is_err()) {
            tab.series[i].axis_pending = false;
            continue;
        }
        let others: Vec<SeriesSpec> =
            tab.series.iter().enumerate().filter(|(k, s)| *k != i && !s.axis_pending).map(|(_, s)| s.clone()).collect();
        // (no longer pending first: a pending series' values are not looked at)
        tab.series[i].axis_pending = false;
        tab.series[i].axis = choose_axis(st, &others, &tab.series[i]);
    }
    // Names for discrete values (GPS fix type, mode reason, EKF flags…), per evaluated series.
    let enums: Vec<Option<Arc<EnumTable>>> = evaluated
        .iter()
        .map(|(i, _, _)| {
            let s = &tab.series[*i];
            st.log(s.log).and_then(|l| st.log_enums.for_expr(&l.log, &s.expr))
        })
        .collect();
    // Where each series' log ends: a discrete value holds until then.
    let log_ends: Vec<f64> = evaluated
        .iter()
        .map(|(i, _, _)| st.log(tab.series[*i].log).map_or(f64::NAN, |l| l.log.t_max + l.offset()))
        .collect();
    // With a filter: the time it keeps of each series' log (on the plots' timeline).
    let filter = st.shared.filter.clone();
    let filter_key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        filter.key().hash(&mut h);
        h.finish()
    };
    let mode_spans: Vec<Option<Vec<(f64, f64)>>> =
        evaluated.iter().map(|(i, _, _)| crate::time_filter::spans(st, tab.series[*i].log)).collect();
    let dark = ui.visuals().dark_mode;
    let dashed = repeats(&tab.series, dark);
    let active_axes: Vec<usize> = {
        let mut axes: Vec<usize> = tab.series.iter().map(|s| s.axis).collect();
        axes.sort_unstable();
        axes.dedup();
        axes
    };
    let axis_units: std::collections::HashMap<usize, String> = {
        let mut by_ax: std::collections::HashMap<usize, Vec<String>> = std::collections::HashMap::new();
        for (i, r, _) in &evaluated {
            if let Ok(cs) = r {
                if let Some(u) = cs.unit.as_deref().filter(|u| !u.is_empty()) {
                    let list = by_ax.entry(tab.series[*i].axis).or_default();
                    if list.len() < 2 && !list.iter().any(|x| x == u) {
                        list.push(u.to_string());
                    }
                }
            }
        }
        by_ax.into_iter().map(|(ax, us)| (ax, us.join(" / "))).collect()
    };
    let axis_menu_items: Vec<(usize, String)> = active_axes
        .iter()
        .map(|&ax| {
            let side = if axis_is_right(ax) { "right" } else { "left" };
            let label = match axis_units.get(&ax).filter(|u| !u.is_empty()) {
                Some(u) => format!("Axis {} ({side}, {u})", ax + 1),
                None => format!("Axis {} ({side})", ax + 1),
            };
            (ax, label)
        })
        .collect();
    // A lone series has no other axis to go to.
    let can_move = tab.series.len() >= 2;

    // Legend: one row per series in its color, with the value at the cursor and
    // min / max / mean over the visible time range (the whole log when zoomed out).
    // Each row is also the series' editor: click the expression to edit it.
    let mut action: Option<Action> = None;
    let mut outcome = EditOutcome::Editing;
    // A requested range is what this frame will show.
    let view = st.shared.zoom_to.or(st.shared.view_x);
    // Each series' statistics over the view, once a frame: the legend, the auto-fit value
    // range and the flat-data check all read them.
    let view_stats: Vec<Option<crate::util::Stats>> = {
        let (t0, t1) = view.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
        evaluated
            .iter()
            .zip(&mode_spans)
            .map(|((_, r, _), spans)| {
                let cs = r.as_ref().ok()?;
                match spans {
                    // With a filter, over the kept stretches in view only.
                    Some(s) => cs.stats.query_spans(&cs.time, &cs.values, &crate::time_filter::clip(s, (t0, t1))),
                    None => cs.stats.query_time(&cs.time, &cs.values, t0, t1),
                }
            })
            .collect()
    };
    // Each series' value at the cursor.
    let cursor_vals: Vec<Option<f64>> = evaluated
        .iter()
        .map(|(_, r, _)| {
            let cs = r.as_ref().ok()?;
            t_cursor.and_then(|t| value_at(&cs.time, &cs.values, t))
        })
        .collect();
    // The cursor in time the filter hides: those values are shown dimmed.
    let cursor_hidden: Vec<bool> =
        mode_spans.iter().map(|s| t_cursor.is_some_and(|t| !crate::time_filter::shows(s.as_deref(), t))).collect();
    // A row's numbers share its decimals; the columns line up on the decimal point. The
    // widths come from min, max and mean only, so the cursor column doesn't jitter as it moves.
    let styles: Vec<NumStyle> = view_stats
        .iter()
        .zip(&cursor_vals)
        .map(|(vst, cv)| match vst {
            Some(st) => NumStyle::for_magnitude(st.min.abs().max(st.max.abs())),
            None => NumStyle::for_magnitude(cv.map_or(0.0, f64::abs)),
        })
        .collect();
    let none = || ("—".to_string(), String::new());
    let mut base = ColWidth::default();
    base.fit(&none());
    for (vst, style) in view_stats.iter().zip(&styles) {
        if let Some(st) = vst {
            for v in [st.min, st.max, st.mean] {
                base.fit(&style.split(v));
            }
        }
    }
    let t_head = match t_cursor {
        Some(t) if clock.is_wall() => clock.axis_label(t, 0.01),
        Some(t) => format!("t={:.2} s", clock.elapsed(t)),
        None => "cursor".into(),
    };
    let heads = ["min", "max", "mean", t_head.as_str()];
    let cols = heads.map(|h| base.with_heading(h));
    let current_log = st.current_id();
    if !evaluated.is_empty() || tab.edit.is_some() {
        // Many series (e.g. all RC channels) scroll instead of squeezing the plot.
        let max_h = (ui.available_height() * 0.3).max(60.0);
        let edit_width = (ui.available_width() * 0.45).clamp(160.0, 520.0);
        // Scrolls sideways too: a long value (bitmask flags) must not widen the pane and
        // push the plot's right axis out of view.
        egui::ScrollArea::both().id_salt(("legend-scroll", tab.id)).max_height(max_h).show(ui, |ui| {
            egui::Grid::new(("legend", tab.id)).num_columns(8).spacing([6.0, 1.0]).show(ui, |ui| {
                // Fixed-width, right-aligned monospace numbers: nothing shifts as values change.
                // Left/right axis badges sit in their own columns so field names never shift.
                // The cursor column is last, so its unit (and the time) can vary freely.
                ui.label("");
                ui.label("");
                ui.label("");
                ui.label("");
                for (h, w) in heads.iter().zip(&cols).take(3) {
                    ui.label(RichText::new(w.heading(h)).monospace().weak())
                        .on_hover_text("Over the time range in view: zoom or pan to change it");
                }
                ui.label(RichText::new(cols[3].heading(heads[3])).monospace().weak());
                ui.end_row();

                let others: Vec<(usize, String, crate::state::LogId)> =
                    tab.series.iter().enumerate().map(|(i, s)| (i, s.expr.clone(), s.log)).collect();
                for (k, (((i, r, lname), en), vst)) in evaluated.iter().zip(&enums).zip(&view_stats).enumerate() {
                    let i = *i;
                    let style = styles[k];
                    let s = &mut tab.series[i];
                    let color = if r.is_err() {
                        ui.visuals().error_fg_color
                    } else if s.visible {
                        series_color(s.color, ui.visuals().dark_mode)
                    } else {
                        Color32::GRAY
                    };
                    let cell = |ui: &mut egui::Ui, text: String| mono_cell(ui, text, color);

                    // Swatch: show / hide.
                    if swatch(ui, series_color(s.color, ui.visuals().dark_mode), s.visible, dashed[i])
                        .on_hover_text("Show / hide")
                        .clicked()
                    {
                        s.visible = !s.visible;
                    }

                    let editing = tab.edit.as_ref().is_some_and(|e| e.row == Some(i));
                    let axis = s.axis;
                    let show_badge = !editing;
                    let on_right = axis_is_right(axis);
                    let badge_tip = || {
                        let side = if on_right { "right" } else { "left" };
                        let unit_suffix = axis_units
                            .get(&axis)
                            .filter(|u| !u.is_empty())
                            .map(|u| format!(", {u}"))
                            .unwrap_or_default();
                        let click = if can_move { " — click to move to next axis" } else { "" };
                        format!("Axis {} ({side}{unit_suffix}){click}", axis + 1)
                    };
                    let next_axis = || {
                        let count = active_axes.len().max(2);
                        let cur_pos = active_axes.iter().position(|&a| a == axis).unwrap_or(0);
                        if active_axes.len() < 2 {
                            1 - axis.min(1)
                        } else {
                            active_axes[(cur_pos + 1) % count]
                        }
                    };

                    // Col 2: left-axis badge slot.
                    if show_badge && !on_right {
                        if axis_badge(ui, axis, can_move, color).on_hover_text(badge_tip()).clicked() {
                            action = Some(Action::SetAxis(i, next_axis()));
                        }
                    } else {
                        let _ = ui.allocate_exact_size(BADGE, Sense::hover());
                    }

                    // Col 3: field name or expression editor.
                    if editing {
                        let edit = tab.edit.as_mut().unwrap();
                        let log = st.log(s.log).map(|l| l.log.clone());
                        let id = Id::unique(("series-edit", tab.id, i));
                        outcome = se::editor(
                            ui,
                            id,
                            edit,
                            log.as_deref(),
                            edit_width,
                            series_color(s.color, ui.visuals().dark_mode),
                        );
                    } else {
                        let mut name = if multi { format!("{} [{}]", s.expr, lname) } else { s.expr.clone() };
                        // What the servo outputs in it drive: `RCOU.C1 (Motor1)` for a bare
                        // output; listed in the tooltip for one inside an expression. Custom series are
                        // expanded first, so one standing for RCOU.C1 is labeled too.
                        let parsed = crate::custom::parse(&s.expr).ok();
                        let servos = match (st.log(s.log), &parsed) {
                            (Some(l), Some(p)) => crate::diagnostics::servo_functions_in(&l.log, p),
                            _ => Vec::new(),
                        };
                        if let ([one], Some(expr::Expr::Field(..))) = (servos.as_slice(), &parsed) {
                            if let Some((_, func)) = one.split_once(": ") {
                                name = format!("{name} ({func})");
                            }
                        }
                        let tip = if servos.is_empty() {
                            "Click to edit · right-click: transforms and options".to_string()
                        } else {
                            format!("{}\nClick to edit · right-click: transforms and options", servos.join("\n"))
                        };
                        if let Err(e) = r {
                            name = format!("{name}: {e}");
                        }
                        let resp = ui
                            .add(egui::Button::new(RichText::new(name).color(color).monospace()).frame(false))
                            .on_hover_cursor(egui::CursorIcon::Text)
                            .on_hover_text(tip);
                        if resp.clicked() {
                            tab.edit = Some(RowEdit::new(Some(i), s.expr.clone()));
                        }
                        if resp.clicked() || resp.secondary_clicked() {
                            crate::util::learn(ui.ctx(), "plot-legend");
                        }
                        // Built only while the menu is open.
                        resp.context_menu(|ui| {
                            let others: Vec<&str> = others
                                .iter()
                                .filter(|(j, _, l)| *j != i && *l == s.log)
                                .map(|(_, e, _)| e.as_str())
                                .collect();
                            let unit = r.as_ref().ok().and_then(|c| c.unit.as_deref());
                            let to = RowTargets { others: &others, unit, axes: &axis_menu_items };
                            row_menu(ui, i, s, &to, &mut tab.params, &mut tab.edit, &mut action)
                        });
                    }

                    // Col 4: right-axis badge slot.
                    if show_badge && on_right {
                        if axis_badge(ui, axis, can_move, color).on_hover_text(badge_tip()).clicked() {
                            action = Some(Action::SetAxis(i, next_axis()));
                        }
                    } else {
                        let _ = ui.allocate_exact_size(BADGE, Sense::hover());
                    }

                    if let Ok(cs) = r {
                        match vst {
                            Some(st) => {
                                let _ = cell(ui, cols[0].pad(&style.split(st.min)));
                                let _ = cell(ui, cols[1].pad(&style.split(st.max)));
                                cell(ui, cols[2].pad(&style.split(st.mean))).on_hover_text(format!(
                                    "Standard deviation {}\n{} samples in view{}",
                                    logcore::fmt_sig(st.std, 5),
                                    st.n,
                                    if mode_spans[k].is_some() { ", in the filtered time" } else { "" }
                                ));
                            }
                            None => {
                                for w in &cols[..3] {
                                    let _ = cell(ui, w.pad(&none()));
                                }
                            }
                        }
                        let unit = cs.unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default();
                        let num = |v: f64| cols[3].pad(&style.split(v));
                        // At a cursor in time the filter hides: dimmed, and said why.
                        let hidden = cursor_hidden[k];
                        let at = |ui: &mut egui::Ui, text: String| {
                            if hidden {
                                mono_cell(ui, text, color.gamma_multiply(0.45))
                                    .on_hover_text("The filter hides the time at the cursor")
                            } else {
                                cell(ui, text)
                            }
                        };
                        match (cursor_vals[k], en) {
                            (Some(v), Some(t)) => {
                                // The value's name (or the set flags) after the number.
                                let name = t.label(v).map(|n| format!(" {}", ellipsize(&n, 32))).unwrap_or_default();
                                let r = at(ui, format!("{}{unit}{name}", num(v)));
                                if !hidden {
                                    flags_tip(r, t, v);
                                }
                            }
                            (Some(v), None) => {
                                let _ = at(ui, format!("{}{unit}", num(v)));
                            }
                            (None, _) => {
                                let _ = cell(ui, cols[3].pad(&none()));
                            }
                        }
                    }
                    ui.end_row();
                    if editing {
                        edit_error_row(ui, tab.edit.as_ref());
                    }
                }

                // New series being typed ("+ Add series").
                if tab.edit.as_ref().is_some_and(|e| e.row.is_none()) {
                    let color = ui.visuals().strong_text_color();
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::hover());
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "+",
                        egui::FontId::monospace(13.0),
                        color,
                    );
                    ui.label("");
                    let log = current_log.and_then(|id| st.log(id)).map(|l| l.log.clone());
                    let id = Id::unique(("series-edit", tab.id, "new"));
                    outcome = se::editor(ui, id, tab.edit.as_mut().unwrap(), log.as_deref(), edit_width, color);
                    ui.end_row();
                    edit_error_row(ui, tab.edit.as_ref());
                }
            });
        });
    }
    // Multi-Y-axis layout and linear mapping of every secondary axis onto the primary axis.
    let visible_axes: Vec<usize> = {
        let mut axes: Vec<usize> = evaluated
            .iter()
            .filter_map(|(i, r, _)| {
                let s = &tab.series[*i];
                (s.visible && r.is_ok()).then_some(s.axis)
            })
            .collect();
        axes.sort_unstable();
        axes.dedup();
        axes
    };
    let primary_axis = visible_axes.first().copied().unwrap_or(0);
    let axis_enum_for = |ax: usize| -> Option<Arc<EnumTable>> {
        let mut shared: Option<&Arc<EnumTable>> = None;
        let mut ok = true;
        let mut any = false;
        for ((i, r, _), en) in evaluated.iter().zip(&enums) {
            let s = &tab.series[*i];
            if !s.visible || r.is_err() || s.axis != ax {
                continue;
            }
            any = true;
            match (en, shared) {
                (Some(t), None) if !t.bitmask => shared = Some(t),
                (Some(t), Some(u)) if t.name == u.name => {}
                _ => ok = false,
            }
        }
        (ok && any).then(|| shared.cloned()).flatten()
    };
    let axis_color_for = |ax: usize| -> Option<Color32> {
        let mut color: Option<Color32> = None;
        for (i, r, _) in &evaluated {
            let s = &tab.series[*i];
            if !s.visible || r.is_err() || s.axis != ax {
                continue;
            }
            let c = series_color(s.color, dark);
            match color {
                None => color = Some(c),
                Some(prev) if prev == c => {}
                Some(_) => return None,
            }
        }
        color
    };

    // The log whose modes and markers are drawn, and its offset on the timeline.
    let (log0, off0, id0) = match tab.series.first().and_then(|s| st.log(s.log)).or(st.logs.get(st.current)) {
        Some(l) => (Some(l.log.clone()), l.offset(), Some(l.id)),
        None => (None, 0.0, None),
    };
    let pixels = ui.available_width() as usize;
    let axis_enum = axis_enum_for(primary_axis);
    let left_axes: Vec<usize> = if visible_axes.is_empty() {
        vec![0]
    } else {
        visible_axes.iter().copied().filter(|&ax| !axis_is_right(ax)).collect()
    };
    let right_axes: Vec<usize> = visible_axes.iter().copied().filter(|&ax| axis_is_right(ax)).collect();
    let axis_widths = std::mem::take(&mut tab.axis_widths);
    let axis_width = |ax: usize| -> f32 {
        if let Some(t) = axis_enum_for(ax) {
            let longest = t.values().iter().map(|v| v.name.chars().count()).max().unwrap_or(4);
            (longest as f32 * 6.5 + 16.0).clamp(56.0, 160.0)
        } else {
            axis_widths.get(&ax).copied().unwrap_or(AXIS_WIDTH.0)
        }
    };
    let show_modes = st.settings.show_modes;
    // Markers annotate data: a plot without any keeps clear.
    let has_series = !tab.series.is_empty();
    let show_events = has_series && st.settings.show_events;
    let show_text = has_series && st.settings.show_text_markers;
    let show_params = has_series && st.settings.show_param_markers;
    let zoom_to = st.shared.zoom_to;
    let mut zoom_used = false;
    // New content is fitted: a plot's first series, or all of them replaced (a preset, an
    // edit of its only series). A series added beside others keeps the plot's scales, as
    // they were set (Auto Y still follows what is in view). Time is fitted too unless the
    // time range has been chosen (zoomed, panned) since the last Fit, and as Fit does, to
    // every plot's data: the time axes are linked.
    let sig: Vec<(String, crate::state::LogId)> = tab.series.iter().map(|s| (s.expr.clone(), s.log)).collect();
    if sig != tab.seen {
        let added = sig.iter().any(|x| !tab.seen.contains(x));
        let kept = tab.seen.iter().any(|x| sig.contains(x));
        if added && !kept {
            if !st.shared.view_set {
                tab.fit = true;
                tab.fit_with_others = true;
            } else {
                tab.fit_values = true;
            }
        }
        tab.seen = sig;
    }
    // "Fit all plots": time comes from its `zoom_to` (or, for a plot in a background tab,
    // from the linked axis once it is shown); the values are fitted here.
    if tab.fit_gen != st.shared.fit_gen {
        tab.fit_gen = st.shared.fit_gen;
        tab.fit_values = true;
    }
    // This plot's data, for Fit, per log.
    st.shared.plot_spans.retain(|(id, ..)| *id != tab.id);
    for ((i, r, _), spans) in evaluated.iter().zip(&mode_spans) {
        let Ok(cs) = r else { continue };
        let (Some(&a), Some(&b), true) = (cs.time.first(), cs.time.last(), tab.series[*i].visible) else { continue };
        // With a filter, from the first kept stretch to the last.
        let Some((a, b)) = (match spans {
            Some(s) => crate::time_filter::extent(s, (a, b)),
            None => Some((a, b)),
        }) else {
            continue;
        };
        let Some(key) = st.log(tab.series[*i].log).map(|l| l.key()) else { continue };
        let spans = &mut st.shared.plot_spans;
        match spans.iter_mut().find(|(id, k, _)| *id == tab.id && *k == key) {
            Some((.., s)) => *s = (s.0.min(a), s.1.max(b)),
            None => spans.push((tab.id, key, (a, b))),
        }
    }
    // A fit waits for series still being read: it would fit without them, and the plot,
    // its content already seen, would not fit again when they arrive.
    let reading = evaluated.iter().any(|(_, r, _)| is_reading(r));
    // A first series' time fit waits for its data; a time range chosen meanwhile (a zoom, a
    // pan, a view shown) wins, and only the values are fitted.
    if tab.fit_with_others && st.shared.view_set {
        tab.fit = false;
        tab.fit_with_others = false;
        tab.fit_values = true;
    }
    let fit_values = !reading && std::mem::take(&mut tab.fit_values);
    // Fit: time to this plot's data (or to the request's range), values to what is shown.
    let own_span = || {
        evaluated
            .iter()
            .zip(&mode_spans)
            .filter(|((i, _, _), _)| tab.series[*i].visible)
            .filter_map(|((_, r, _), spans)| {
                let cs = r.as_ref().ok()?;
                let span = (*cs.time.first()?, *cs.time.last()?);
                match spans {
                    Some(s) => crate::time_filter::extent(s, span),
                    None => Some(span),
                }
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    };
    // The time scale under the plot, as the mouse has used it since the last frame.
    let scale_id = Id::unique(("time-scale", tab.id));
    let scale = ui.ctx().read_response(scale_id);
    // Double-clicked: only the time is fitted, to this plot's data (the log, when it has none).
    let fit_time = if scale.as_ref().is_some_and(|r| r.double_clicked()) {
        own_span().or(log0.as_ref().map(|l| (l.t_min + off0, l.t_max + off0))).filter(|(a, b)| b > a)
    } else {
        None
    };
    let fit_x = if !reading && std::mem::take(&mut tab.fit) { own_span().or(Some((f64::NAN, f64::NAN))) } else { None };
    // (`min`/`max` pass over this plot's NaN when it has no data)
    // (kept, as the fit is, while series are being read)
    let fit_x = match fit_x {
        Some(own) if std::mem::take(&mut tab.fit_with_others) => {
            st.plotted_span(Some(tab.id)).map(|o| (own.0.min(o.0), own.1.max(o.1))).or(Some(own))
        }
        f => f,
    };
    // Fitting lets go of the ranges set by hand.
    if fit_values || fit_x.is_some() {
        tab.held.clear();
        tab.show_held = false;
        tab.refit.clear();
    }
    let on_axes = tab.series_axes();
    if on_axes != tab.on_axes {
        tab.held = follow_axes(&tab.held, &tab.on_axes, &on_axes);
        tab.on_axes = on_axes;
    }
    // An axis' data: in view, or all of it.
    let data_range = |ax: usize, in_view: bool| -> Option<(f64, f64)> {
        let on_axis = || {
            let all = evaluated.iter().zip(&view_stats);
            all.filter_map(|((i, r, _), vst)| {
                let s = &tab.series[*i];
                (s.visible && s.axis == ax).then_some((r.as_ref().ok()?, vst))
            })
        };
        let union = |a: (f64, f64), b: (f64, f64)| (a.0.min(b.0), a.1.max(b.1));
        let finite = |r: &(f64, f64)| r.0.is_finite() && r.1.is_finite();
        let all = || on_axis().map(|(cs, _)| (cs.min, cs.max)).filter(finite).reduce(union);
        let seen = || on_axis().filter_map(|(_, st)| st.as_ref().map(|s| (s.min, s.max))).filter(finite).reduce(union);
        let range = if in_view && view.is_some() { seen().or_else(all) } else { all() };
        range.map(widen_range)
    };
    for ax in std::mem::take(&mut tab.refit) {
        if let Some(r) = data_range(ax, true).filter(|_| !tab.auto_y) {
            tab.held.insert(ax, r);
        }
    }
    let ranges: HeldRanges = visible_axes
        .iter()
        .filter_map(|&ax| Some((ax, tab.held.get(&ax).copied().or_else(|| data_range(ax, tab.auto_y))?)))
        .collect();
    // The plot is drawn in its first axis' units; the others are mapped onto that axis.
    let primary_range = ranges.get(&primary_axis).copied();
    let mut axis_maps: std::collections::HashMap<usize, AxisMap> = std::collections::HashMap::new();
    if let Some(base) = primary_range {
        for (&ax, &range) in ranges.iter().filter(|(ax, _)| **ax != primary_axis) {
            axis_maps.insert(ax, AxisMap::onto(range, base));
        }
    }
    let (cursor_color, cursor_width) = if st.playback.playing {
        (if dark { Color32::from_rgb(56, 224, 110) } else { Color32::from_rgb(16, 150, 60) }, 2.0)
    } else {
        (if dark { Color32::from_rgb(245, 90, 90) } else { Color32::from_rgb(205, 45, 45) }, 1.8)
    };
    // Mode names, painted over the plot after it is shown. As plot items they would count
    // toward the automatic y range, which then grows every frame to fit them.
    let mut mode_labels: Vec<ModeBand> = Vec::new();
    let cursor_t = st.shared.cursor_t;
    // Following live data: a live log's series are drawn up to the time shown (the live
    // clock's), so each sample appears as the clock reaches it rather than in snapshots.
    let horizon = if st.following_live() { cursor_t } else { None };
    let live_logs: Vec<crate::state::LogId> = st.logs.iter().filter(|l| l.is_live()).map(|l| l.id).collect();
    let series_name = |s: &SeriesSpec, lname: &str| {
        if multi {
            format!("{} [{}]", s.expr, lname)
        } else {
            s.expr.clone()
        }
    };
    // Each series' name on the plot, made unique ("ATT.Roll (2)") when the same expression
    // is plotted twice: the hover label finds its series by name.
    let names = unique_names(evaluated.iter().map(|(i, _, l)| series_name(&tab.series[*i], l)));
    // Hover labels for secondary-axis series show their own units, not the primary axis'.
    let series_maps: std::collections::HashMap<String, AxisMap> = evaluated
        .iter()
        .zip(&names)
        .filter_map(|((i, _, _), n)| Some((n.clone(), axis_maps.get(&tab.series[*i].axis).copied()?)))
        .collect();
    let named: std::collections::HashMap<String, Arc<EnumTable>> = evaluated
        .iter()
        .zip(&enums)
        .zip(&names)
        .filter_map(|(((_, _, _), en), n)| Some((n.clone(), en.clone()?)))
        .collect();

    let mut plot = Plot::new(("plot", tab.id));
    // Flat data in view (a constant, or a discrete value that doesn't change) has no height;
    // egui_plot would then size the value axis like the time axis (±170 for 340 s). Give it
    // the same margin as a degenerate secondary-axis range instead.
    if let Some((lo, hi)) = visible_y_range(&evaluated, &view_stats, &tab.series, &axis_maps) {
        if hi - lo <= 1e-9 * hi.abs().max(1.0) {
            let pad = 1.0_f64.max(hi.abs() * 0.1);
            plot = plot.include_y(lo - pad).include_y(hi + pad);
        }
    }
    if let Some(t) = axis_enum.clone() {
        plot = plot.y_grid_spacer(move |g| enum_grid(&t, g.bounds));
    }
    // An empty plot spans the log, so its time axis and mode bands still show.
    if let (true, Some(l)) = (tab.series.is_empty(), &log0) {
        if l.t_max > l.t_min {
            // With no data the value range has no height; give it one.
            plot = plot.include_x(l.t_min + off0).include_x(l.t_max + off0).include_y(0.0).include_y(1.0);
        }
    }
    // It has no values to scale.
    let blank = tab.series.is_empty();
    if blank {
        plot = plot.y_grid_spacer(|_| Vec::new());
    }
    let plot = plot
        .link_axis(Id::unique(LINK), [true, false])
        .link_cursor(Id::unique(LINK), [true, false])
        .allow_scroll(false)
        .allow_zoom(false)
        .allow_drag([true, !tab.auto_y])
        // (dragging the time scale pans, as dragging a value axis shifts it)
        .allow_axis_zoom_drag(false)
        .show_axes([true, false])
        .x_grid_spacer({
            let c = clock.clone();
            move |g| c.grid(g)
        })
        .x_axis_formatter({
            let c = clock.clone();
            move |mark, _| c.axis_label(mark.value, mark.step_size)
        })
        .label_formatter({
            let clock = clock.clone();
            move |pos| match pos {
                egui_plot::HoverPosition::NearDataPoint { plot_name, position, .. } => {
                    let y = match series_maps.get(*plot_name) {
                        Some(m) => m.inv(position.y),
                        None => position.y,
                    };
                    let name =
                        named.get(*plot_name).and_then(|t| t.label(y)).map(|n| format!("  {n}")).unwrap_or_default();
                    Some(format!("{plot_name}\n{}  {}{name}", hover_time(&clock, position.x), logcore::fmt_sig(y, 5)))
                }
                egui_plot::HoverPosition::Elsewhere { position } => Some(hover_time(&clock, position.x)),
            }
        });

    let mut disable_auto_y = false;
    let show_y = primary_range.filter(|_| std::mem::take(&mut tab.show_held)).map(with_margin);
    // The value axes answer the mouse, unless the plot is empty.
    let axis_sense = if blank { Sense::hover() } else { Sense::click_and_drag() };
    // The user panned in time this frame (see `Shared::following`).
    let mut panned = false;
    // The user zoomed in time this frame (the wheel).
    let mut zoomed = false;
    let mut old_drawn = std::mem::take(&mut tab.drawn);
    let mut new_drawn: Vec<Drawn> = Vec::with_capacity(old_drawn.len());
    // The ruler's table goes between the plot and the footer.
    let ruler = st.shared.ruler;
    type RulerRow = (String, Color32, Arc<crate::state::CachedSeries>, Option<Vec<(f64, f64)>>);
    let ruler_rows: Vec<RulerRow> = match ruler {
        Some(_) => evaluated
            .iter()
            .zip(&names)
            .zip(&mode_spans)
            .filter(|(((i, _, _), _), _)| tab.series[*i].visible)
            .filter_map(|(((i, r, _), n), spans)| {
                let cs = r.as_ref().ok()?.clone();
                Some((n.clone(), series_color(tab.series[*i].color, dark), cs, spans.clone()))
            })
            .collect(),
        None => Vec::new(),
    };
    let ruler_h = if ruler.is_some() { ruler::table_height(ui, ruler_rows.len()) } else { 0.0 };
    let total_h = (ui.available_height() - FOOTER_H - ruler_h).max(80.0);
    let right_total_w: f32 = right_axes.iter().map(|&ax| axis_width(ax)).sum();
    let mut left_strips: Vec<(usize, egui::Response)> = Vec::with_capacity(left_axes.len());
    let mut right_strips: Vec<(usize, egui::Response)> = Vec::with_capacity(right_axes.len());
    let resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for &ax in left_axes.iter().rev() {
                let (_, strip) = ui.allocate_exact_size(egui::vec2(axis_width(ax), total_h), axis_sense);
                left_strips.push((ax, strip));
            }
            let plot_w = (ui.available_width() - right_total_w).max(80.0);
            let pr = plot.width(plot_w).height(total_h).show_zoomable(ui, |pu| {
                if let Some((a, b)) = zoom_to {
                    pu.set_plot_bounds_x(a..=b);
                    zoom_used = true;
                }
                if fit_values && fit_x.is_none() {
                    pu.set_auto_bounds(egui::Vec2b::new(false, true));
                }
                if let Some((a, b)) = fit_x {
                    if a.is_finite() && b.is_finite() && b > a {
                        pu.set_plot_bounds_x(a..=b);
                        pu.set_auto_bounds(egui::Vec2b::new(false, true));
                    } else {
                        pu.set_auto_bounds(egui::Vec2b::new(true, true));
                    }
                } else if tab.auto_y {
                    if let Some((l0, l1)) = primary_range {
                        let (lo, hi) = with_margin((l0, l1));
                        pu.set_plot_bounds_y(lo..=hi);
                    }
                } else if let Some((lo, hi)) = show_y {
                    pu.set_plot_bounds_y(lo..=hi);
                }
                if let Some((a, b)) = fit_time {
                    pu.set_plot_bounds_x(a..=b);
                }
                // Wheel zooms time (around the pointer); shift+wheel zooms the value axis;
                // horizontal (trackpad) scrolling pans in time. On the time scale under the plot
                // the same, but shift+wheel zooms time too: there are no values there.
                let on_scale = scale.as_ref().is_some_and(|r| r.hovered());
                let dragged = scale.as_ref().filter(|r| r.dragged_by(egui::PointerButton::Primary));
                if let Some(dx) = dragged.map(|r| r.drag_delta().x).filter(|dx| *dx != 0.0) {
                    let sec_per_px = pu.transform().dvalue_dpos()[0] as f32;
                    pu.translate_bounds(egui::vec2(-dx * sec_per_px, 0.0));
                    panned = true;
                }
                if pu.response().hovered() || on_scale {
                    let (scroll, shift) = pu.ctx().input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
                    if shift && on_scale {
                        let d = scroll.x + scroll.y;
                        if d != 0.0 {
                            pu.zoom_bounds_around_hovered(egui::vec2((d * 0.003).exp(), 1.0));
                            zoomed = true;
                        }
                    } else if shift {
                        // Shift+wheel arrives as horizontal scrolling on some systems (egui and
                        // Linux both turn it sideways), so take either direction.
                        let d = scroll.x + scroll.y;
                        if d != 0.0 {
                            disable_auto_y = true;
                            pu.zoom_bounds_around_hovered(egui::vec2(1.0, (d * 0.003).exp()));
                        }
                    } else if scroll.y != 0.0 {
                        pu.zoom_bounds_around_hovered(egui::vec2((scroll.y * 0.003).exp(), 1.0));
                        zoomed = true;
                    }
                    if scroll.x != 0.0 && !shift {
                        // translate_bounds takes plot units: scale the swipe by seconds per pixel.
                        let sec_per_px = pu.transform().dvalue_dpos()[0] as f32;
                        pu.translate_bounds(egui::vec2(-scroll.x * sec_per_px, 0.0));
                        panned = true;
                    }
                }
                // The plot's bounds are last frame's until a range set this frame (Fit, Fit
                // all, a zoom request) is applied after this closure: draw, decimate and fit
                // the values for the range being set, or the first frame after Fit all shows
                // values fitted to the old view, and stays so until the next repaint.
                let b = pu.plot_bounds();
                let asked = fit_x.filter(|(a, b)| a.is_finite() && b.is_finite() && b > a).or(fit_time).or(zoom_to);
                let (x0, x1) = asked.unwrap_or((b.min()[0], b.max()[0]));
                if asked.is_some() {
                    // One more frame to settle on the new bounds without waiting for input.
                    pu.ctx().request_repaint();
                }

                if let Some(log) = &log0 {
                    if show_modes {
                        for (k, m) in log.modes.iter().enumerate() {
                            let start = m.time + off0;
                            let end = log.modes.get(k + 1).map(|n| n.time).unwrap_or(log.t_max) + off0;
                            if end < x0 || start > x1 {
                                continue;
                            }
                            let c = mode_color(&m.name, dark);
                            // Faint enough that series of any color stay clear over it: the
                            // strip along the top (below) carries the mode's color.
                            pu.add(
                                Span::new("", start..=end)
                                    .fill(c.gamma_multiply(if dark { 0.05 } else { 0.035 }))
                                    .border_width(0.0),
                            );
                            mode_labels.push(ModeBand {
                                shown: (start.max(x0), end.min(x1)),
                                whole: (start, end),
                                name: m.name.clone(),
                                color: c,
                            });
                        }
                    }
                }
                // Time the filter hides (for the log the mode bands show), shaded.
                if let Some(log) = &log0 {
                    if let Some(kept) = crate::time_filter::of_log(&filter, log) {
                        let kept = crate::time_filter::shifted(&kept, off0);
                        let shade = Color32::from_black_alpha(if dark { 90 } else { 30 });
                        // Only what is in view, a pixel at a time (a condition that
                        // flickers can leave tens of thousands of gaps).
                        let px = (x1 - x0) / pu.response().rect.width().max(1.0) as f64;
                        let range = ((log.t_min + off0).max(x0), (log.t_max + off0).min(x1));
                        let gaps = crate::time_filter::gaps(&kept, range);
                        for (a, b) in crate::time_filter::to_pixels(&gaps, px) {
                            pu.add(Span::new("", a..=b).fill(shade).border_width(0.0));
                        }
                    }
                }
                for (((((i, r, _), en), end), name), spans) in
                    evaluated.iter().zip(&enums).zip(&log_ends).zip(&names).zip(&mode_spans)
                {
                    let Ok(cs) = r else { continue };
                    let s = &tab.series[*i];
                    if !s.visible {
                        continue;
                    }
                    let map = axis_maps.get(&s.axis).copied();
                    let discrete_end = if en.is_some() { *end } else { f64::NAN };
                    let cut = horizon.filter(|_| live_logs.contains(&s.log));
                    // The finished points, for a view that stays put; following live data,
                    // the view slides every frame, so only the costly part (decimating) is
                    // kept, over a window that moves in steps of a sixteenth of the view, and
                    // the rest is done again each frame on those few points.
                    let (key, finished) = match cut {
                        None => (
                            [
                                x0.to_bits(),
                                x1.to_bits(),
                                pixels as u64,
                                discrete_end.to_bits(),
                                map.map_or(0, |m| m.k.to_bits()),
                                map.map_or(0, |m| m.b.to_bits()),
                                filter_key,
                                0,
                            ],
                            true,
                        ),
                        Some(_) => {
                            let (xa, xb) = live_window(x0, x1);
                            ([xa.to_bits(), xb.to_bits(), pixels as u64, 0, 0, 0, 0, 1], false)
                        }
                    };
                    let reuse = old_drawn.iter().position(|d| Arc::ptr_eq(&d.data, cs) && d.key == key);
                    let kept = match reuse {
                        Some(k) => old_drawn.swap_remove(k).pts,
                        None => Arc::new(match cut {
                            Some(_) => {
                                let (xa, xb) = live_window(x0, x1);
                                let px = (pixels as f64 * (xb - xa) / (x1 - x0).max(1e-9)).ceil() as usize;
                                crate::util::decimate_aligned(&cs.time, &cs.values, xa, xb, px)
                            }
                            None => decimate(&cs.time, &cs.values, x0, x1, pixels),
                        }),
                    };
                    new_drawn.push(Drawn {
                        data: cs.clone(),
                        key,
                        pts: kept.clone(),
                        name: name.clone(),
                        map,
                        discrete: en.is_some(),
                        spans: spans.clone(),
                    });
                    let pts = if finished && reuse.is_some() {
                        kept
                    } else {
                        let mut pts = match cut {
                            Some(h) => trim_live(&kept, x0, x1, h),
                            None => Arc::unwrap_or_clone(kept),
                        };
                        if en.is_some() {
                            // A discrete value holds until the next sample (or the end of
                            // the log): draw steps, not slopes.
                            pts = steps(pts);
                            if let Some(&[t, v]) = pts.last() {
                                let end = cut.map_or(*end, |h| end.min(h));
                                if end.is_finite() && end > t {
                                    pts.push([end.min(x1.max(t)), v]);
                                }
                            }
                        } else {
                            pts = crate::util::break_gaps(pts);
                        }
                        if let Some(spans) = spans {
                            pts = crate::util::keep_spans(&pts, spans, en.is_some());
                        }
                        if let Some(m) = map {
                            pts.iter_mut().for_each(|p| p[1] = m.fwd(p[1]));
                        }
                        let pts = Arc::new(pts);
                        if finished {
                            new_drawn.last_mut().expect("just pushed").pts = pts.clone();
                        }
                        pts
                    };
                    // egui_plot 0.39's dense-data "band" renderer can turn step vertices or long
                    // gaps into thick filled polygons, so draw plain polylines.
                    for run in crate::util::gap_runs(&pts) {
                        let line = Line::new(name.clone(), PlotPoints::from(run.to_vec()))
                            .color(series_color(s.color, dark))
                            .width(1.25)
                            .allow_band(false);
                        pu.add(if dashed[*i] { line.style(LineStyle::Dashed { length: 8.0 }) } else { line });
                    }
                }
                if let Some(t) = cursor_t {
                    pu.add(VLine::new("cursor", t).stroke(Stroke::new(cursor_width, cursor_color)));
                }
                (x0, x1, b.min()[1], b.max()[1], pu.pointer_coordinate())
            });
            // A box chose the values shown too: Auto Y stops, as for Shift+wheel.
            disable_auto_y |= crate::plot_zoom::box_zoomed(ui.ctx(), pr.response.id);
            for &ax in &right_axes {
                let (_, strip) = ui.allocate_exact_size(egui::vec2(axis_width(ax), total_h), axis_sense);
                right_strips.push((ax, strip));
            }
            pr
        })
        .inner;
    if let Some(r) = ruler {
        let rows: Vec<_> = ruler_rows.iter().map(|(n, c, cs, s)| (n.clone(), *c, cs.as_ref(), s.as_deref())).collect();
        if ruler::table(ui, r, &rows, &clock, dark) {
            st.shared.ruler = None;
        }
    }
    let content_bottom = ui.min_rect().bottom();
    // Before the footer: its Fit all is a new request, not the one just applied.
    st.shared.zoom_used |= zoom_used;
    footer(ui, st);

    tab.drawn = new_drawn;
    tab.ranges = ranges;
    if disable_auto_y && tab.auto_y {
        // (every axis stays as it was shown, as in `switch_auto_y`)
        tab.held = tab.ranges.clone();
        tab.auto_y = false;
        // The toolbar's checkbox, drawn above, shows it at once (a box let go brings no
        // other frame).
        ui.ctx().request_repaint();
    }
    #[cfg(test)]
    {
        tab.transform = Some(resp.transform);
    }
    let (x0, x1, y0, y1, pointer) = resp.inner;
    // Panning, or a box zoom, looks back in time: a live log stops being followed. A wheel
    // zoom only changes how much is shown, and following goes on at the new width.
    let r = &resp.response;
    if panned || r.dragged_by(egui::PointerButton::Primary) || r.dragged_by(egui::PointerButton::Secondary) {
        st.shared.following = false;
    }
    // The time range chosen by hand: a first series added later keeps it.
    if panned || zoomed || fit_time.is_some() || r.dragged() || r.double_clicked() {
        st.shared.view_set = true;
    }
    let frame = *resp.transform.frame();
    let time_scale = egui::Rect::from_x_y_ranges(frame.x_range(), frame.bottom()..=frame.top() + total_h);
    ui.interact(time_scale, scale_id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
        .on_hover_text("Time: scroll to scale it, drag to shift it, double-click to fit it to this plot's data");
    // (egui's own double-click on the plot fits it)
    if r.double_clicked() {
        tab.held.clear();
        ui.ctx().request_repaint();
    }
    let map_of = |ax: usize| axis_maps.get(&ax).copied().unwrap_or(AxisMap { k: 1.0, b: 0.0 });
    let mut set_axis: Option<(usize, AxisMove)> = None;
    let mut axis_action: Option<AxisAction> = None;
    let axis_labels: Vec<(usize, String, usize)> =
        axis_names(evaluated.iter().map(|(i, _, l)| (tab.series[*i].axis, series_name(&tab.series[*i], l))))
            .into_iter()
            .map(|(ax, names, n)| match axis_units.get(&ax).filter(|u| !u.is_empty()) {
                Some(u) => (ax, format!("Axis {}: {names} ({u})", ax + 1), n),
                None => (ax, format!("Axis {}: {names}", ax + 1), n),
            })
            .collect();
    for (ax, strip) in left_strips.into_iter().chain(right_strips).filter(|_| !blank) {
        let m = map_of(ax);
        let unit = axis_units.get(&ax).map(String::as_str).unwrap_or("");
        let label = if unit.is_empty() { format!("{}", ax + 1) } else { format!("{} · {unit}", ax + 1) };
        let ax_enum = axis_enum_for(ax);
        let color = axis_color_for(ax);
        let w = draw_y_axis(ui, strip.rect, frame, y0, y1, m, &label, color, ax_enum.as_deref(), axis_is_right(ax));
        // (named values' width comes from their names)
        if ax_enum.is_none() {
            tab.axis_widths.insert(ax, w);
        }
        if let Some(how) = axis_move(ui, &strip, frame) {
            set_axis = Some((ax, how));
        }
        strip.context_menu(|ui| axis_menu(ui, ax, &axis_labels, &mut axis_action));
        strip.on_hover_cursor(egui::CursorIcon::ResizeVertical).on_hover_text(format!(
            "Axis {}: scroll to scale it, drag to shift it, double-click to fit it to the data in view.\n\
             Right-click to combine it with another or split it.",
            ax + 1
        ));
    }
    let b = resp.transform.bounds();
    let bounds = (b.min()[1], b.max()[1]);
    tab.shown = tab.ranges.keys().map(|&a| (a, without_margin(map_of(a).shown(bounds)))).collect();
    if let Some((ax, how)) = set_axis {
        let now = tab.shown.get(&ax).copied().map(with_margin);
        let to = match how {
            AxisMove::Shift(f) => now.and_then(|r| shifted(r, f)),
            AxisMove::Scale(at, f) => now.and_then(|r| scaled(r, at, f)),
            AxisMove::Fit => {
                axis_action = Some(AxisAction::Fit(ax));
                None
            }
        };
        if let Some(to) = to {
            tab.hold_others();
            tab.held.insert(ax, without_margin(to));
            ui.ctx().request_repaint();
        }
    }
    if let Some(a) = axis_action {
        tab.act_on_axis(a);
        ui.ctx().request_repaint();
    }
    if tab.axis_widths != axis_widths {
        ui.ctx().request_repaint();
    }
    let painter = ui.painter_at(frame);
    let mut preset = None;
    if blank && tab.edit.is_none() {
        preset = start::empty_plot(ui, frame, st);
    }
    // Each mode band: a strip of its color along the top (2 px apart from the next, so
    // neighbors stay apart), and its name under it in the text color (colored text at this
    // size is too faint to read on the dark theme). A name is drawn only when it fits inside
    // its own visible band without overlapping the previous one, so a short mode never
    // overwrites a long one after it.
    let mut last_right = f32::NEG_INFINITY;
    let text = ui.visuals().text_color();
    // The strip and the name under it can be clicked: the plots zoom to that segment.
    let hover = resp.response.hover_pos();
    let mut mode_hit: Option<((f64, f64), String)> = None;
    for ModeBand { shown: (t0, t1), whole, name, color: c } in mode_labels {
        let x_start = resp.transform.position_from_point_x(t0);
        let x_end = resp.transform.position_from_point_x(t1);
        let strip = egui::Rect::from_x_y_ranges(
            x_start.max(frame.left())..=(x_end - 2.0).min(frame.right()),
            frame.top()..=frame.top() + MODE_STRIP,
        );
        let zone = egui::Rect::from_x_y_ranges(strip.x_range(), frame.top()..=frame.top() + MODE_ZONE);
        let hit = hover.is_some_and(|p| zone.contains(p));
        if hit {
            mode_hit = Some((whole, name.clone()));
        }
        if strip.width() > 0.0 {
            painter.rect_filled(if hit { strip.with_max_y(strip.max.y + 2.0) } else { strip }, 0.0, c);
        }
        let galley = painter.layout_no_wrap(name, egui::FontId::proportional(11.0), text);
        let w = galley.size().x;
        if !mode_label_fits(x_start, x_end, w, last_right) {
            continue;
        }
        let x = x_start + 4.0;
        painter.galley(egui::pos2(x, frame.top() + MODE_STRIP + 2.0), galley, text);
        last_right = x + w;
    }
    if let Some(r) = ruler {
        ruler::draw(&painter, &resp.transform, r, dark);
    }
    let mut badge_click: Option<f64> = None;
    // Events (and text messages, when shown): faint dotted lines with labels below the
    // mode names.
    if let Some(log) = &log0 {
        let mut marks: Vec<Mark> = Vec::new();
        // The rows in view, found by binary search (both lists are in time order).
        if show_events {
            let ev = &log.events;
            let a = ev.partition_point(|e| e.time + off0 < x0);
            let b = ev.partition_point(|e| logcore::at_or_before(e.time + off0, x1));
            for e in &ev[a..b.max(a)] {
                let text = st.log_enums.event_desc(log, e);
                marks.push(Mark { time: e.time + off0, text, color: event_color(e.kind, dark) });
            }
        }
        if show_text {
            let c = ui.visuals().weak_text_color();
            let tx = &log.text;
            let a = tx.partition_point(|m| m.time + off0 < x0);
            let b = tx.partition_point(|m| logcore::at_or_before(m.time + off0, x1));
            let shown = &tx[a..b.max(a)];
            // At most about 2000, spread over the whole view (not the first 2000 in it).
            let stride = shown.len().div_ceil(2000).max(1);
            for m in shown.iter().step_by(stride) {
                marks.push(Mark { time: m.time + off0, text: m.text.as_str().into(), color: c });
            }
        }
        marks.sort_by(|a, b| a.time.total_cmp(&b.time));
        let hit = draw_marks(ui, &painter, &resp.transform, frame, &marks, resp.response.hover_pos());
        if let Some(g) = hit {
            if resp.response.clicked() {
                badge_click = Some(g[0].time);
            }
            resp.response.clone().on_hover_ui_at_pointer(|ui| {
                ui.label(RichText::new("Click to put the cursor here").small().weak());
                for m in g.iter().take(30) {
                    ui.label(RichText::new(format!("{}  {}", clock.fmt(m.time), m.text)).monospace().color(m.color));
                }
                if g.len() > 30 {
                    ui.label(format!("… and {} more (see Events & messages)", g.len() - 30));
                }
            });
        }
    }
    // Notes: spans shaded, moments as lines, labeled along the bottom.
    let notes0 = id0.map(|id| st.notes.shown(id)).unwrap_or_default();
    if !notes0.is_empty() {
        let bottom = frame.bottom() - if show_params { PARAM_BADGE_H } else { 0.0 } - 2.0;
        let hit = crate::notes_pane::draw_on_plot(
            ui,
            &painter,
            &resp.transform,
            frame,
            bottom,
            &notes0,
            off0,
            st.notes.selected,
            resp.response.hover_pos(),
        );
        if let Some(i) = hit {
            let s = &notes0[i];
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if resp.response.clicked() {
                badge_click = Some(s.note.t0 + off0);
                // The Notes pane lists the current log's notes: show this plot's log there.
                if let Some(i) = id0.and_then(|id| st.logs.iter().position(|l| l.id == id)) {
                    st.current = i;
                }
                st.notes.select(Some(s.note.id));
                st.show_pane = Some("Notes");
            }
            resp.response.clone().on_hover_ui_at_pointer(|ui| crate::notes_pane::tooltip(ui, &clock, s, off0));
        }
    }
    // Parameter changes: a dashed line and a "P" badge at the bottom, grouped when close
    // together on screen; hovering a badge lists its changes.
    if let (true, Some(log)) = (show_params, &log0) {
        let pc = &log.param_changes;
        let a = pc.partition_point(|c| c.time + off0 < x0);
        let b = pc.partition_point(|c| logcore::at_or_before(c.time + off0, x1));
        let changes: Vec<&logcore::ParamChange> = pc[a..b.max(a)].iter().collect();
        // A change joins the previous group if its badge would overlap that group's
        // (badges grow with the count, about 6 px per character).
        let mut groups: Vec<(f32, Vec<&logcore::ParamChange>)> = Vec::new();
        for c in changes {
            let x = resp.transform.position_from_point_x(c.time + off0);
            match groups.last_mut() {
                Some((gx, g)) if x - *gx < 10.0 + 6.0 * (1 + g.len().to_string().len()) as f32 => g.push(c),
                _ => groups.push((x, vec![c])),
            }
        }
        let hover = resp.response.hover_pos();
        let mut hovered: Option<&Vec<&logcore::ParamChange>> = None;
        for (x, g) in &groups {
            // In color if a person made any of the changes, gray if all are automatic.
            let user = g.iter().any(|c| !c.automatic);
            let c = if user { param_color(dark) } else { auto_param_color(dark) };
            let (a, b) = (egui::pos2(*x, frame.top()), egui::pos2(*x, frame.bottom() - 16.0));
            painter.add(egui::Shape::dashed_line(
                &[a, b],
                Stroke::new(1.0, c.gamma_multiply(if user { 0.5 } else { 0.18 })),
                4.0,
                4.0,
            ));
            let label = if g.len() > 1 { format!("P{}", g.len()) } else { "P".into() };
            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(10.0), c);
            let rect = egui::Align2::CENTER_BOTTOM
                .anchor_size(egui::pos2(*x, frame.bottom() - 2.0), galley.size())
                .expand2(egui::vec2(3.0, 1.0));
            painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color.gamma_multiply(0.9));
            painter.rect_stroke(rect, 3.0, Stroke::new(1.0, c), egui::StrokeKind::Inside);
            painter.galley(rect.min + egui::vec2(3.0, 1.0), galley, c);
            if hover.is_some_and(|h| rect.expand(3.0).contains(h)) {
                hovered = Some(g);
            }
        }
        if let Some(g) = hovered {
            // Changes a person made first, so the reason a badge is in color always shows.
            let mut g: Vec<&logcore::ParamChange> = g.clone();
            g.sort_by_key(|c| c.automatic);
            // Clicking a badge puts the cursor exactly on its (first listed) change.
            if resp.response.clicked() {
                badge_click = Some(g[0].time + off0);
            }
            resp.response.clone().on_hover_ui_at_pointer(|ui| {
                ui.label(RichText::new("Click to put the cursor here").small().weak());
                for c in g.iter().take(30) {
                    let auto = if c.automatic { "  (automatic)" } else { "" };
                    ui.label(
                        RichText::new(format!(
                            "{}  {}: {} → {}{auto}",
                            clock.fmt(c.time + off0),
                            c.name,
                            logcore::fmt_num(c.old),
                            logcore::fmt_num(c.new)
                        ))
                        .monospace()
                        .color(param_change_color(c, dark)),
                    );
                }
                if g.len() > 30 {
                    ui.label(format!("… and {} more (see Events & messages)", g.len() - 30));
                }
            });
        }
    }
    if st.shared.view_x.replace((x0, x1)) != Some((x0, x1)) {
        // Panes drawn before this one that show the same time follow next frame.
        ui.ctx().request_repaint();
    }
    let sources = evaluated
        .iter()
        .zip(&names)
        .filter(|((i, r, _), _)| tab.series[*i].visible && r.is_ok())
        .map(|((i, _, _), name)| {
            let s = &tab.series[*i];
            crate::spectrum::Source { log: s.log, expr: s.expr.clone(), name: name.clone(), color: s.color }
        })
        .collect();
    st.plot_sources.insert(tab.id, sources);
    if let Some((path, wait)) = tab.png.take() {
        if wait > 0 {
            tab.png = Some((path, wait - 1));
            ui.ctx().request_repaint();
        } else {
            let r = ui.max_rect();
            let rect = egui::Rect::from_x_y_ranges(r.x_range(), content_top..=content_bottom);
            crate::plot_export::capture(st, rect, path, true);
        }
    }
    if resp.response.hovered() && !st.playback.playing {
        st.shared.set_hover(pointer.map(|p| p.x));
    }
    if resp.response.hovered() {
        st.shared.hover_plot_next = Some(tab.id);
    }
    // Shift+M: the plot under the mouse answers, else the active plot.
    let mine = match st.shared.hover_plot {
        Some(id) => id == tab.id,
        None => st.shared.active_plot == Some(tab.id),
    };
    if st.shared.peak_asked.is_some() && mine {
        st.shared.peak_asked = None;
        let on = if resp.response.hovered() { pointer } else { None };
        ruler_at_peak(st, tab, (x0, x1), on);
    }
    // A press anywhere in this plot's pane (toolbar, legend or plot) makes it the active
    // plot. Not hovering: passing over a plot on the way to the Fields pane would change
    // where the next field goes.
    if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(ui.max_rect()) {
        st.shared.active_plot = Some(tab.id);
    }
    if let Some(((a, b), name)) = &mode_hit {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        resp.response.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(format!("{name}  {} – {} ({})", clock.fmt(*a), clock.fmt(*b), fmt_duration(b - a)));
            ui.label(RichText::new("Click to zoom the plots to it").small().weak());
        });
    }
    let shift = ui.input(|i| i.modifiers.shift);
    if let (true, Some((span, _)), false) = (resp.response.clicked(), &mode_hit, shift) {
        st.shared.zoom(Some(*span));
    } else if resp.response.clicked() {
        if ui.input(|i| i.modifiers.shift) {
            if let Some(p) = pointer {
                ruler::click(&mut st.shared.ruler, p.x);
            }
        } else {
            st.shared.cursor_t = badge_click.or(pointer.map(|p| p.x));
        }
    }
    // Esc clears the ruler (once, whichever plot sees it first), unless typing.
    if st.shared.ruler.is_some()
        && !ui.ctx().egui_wants_keyboard_input()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        st.shared.ruler = None;
    }
    if let Some(p) = resp.response.dnd_release_payload::<FieldDrag>() {
        let spec = st.spec(p.log, &p.expr, false);
        push_series(st, tab, spec);
        st.shared.active_plot = Some(tab.id);
    }
    // Changes are applied only now: `evaluated` holds indices into `tab.series`. One change
    // per frame, so an edit and a menu action can't act on shifted row indices.
    if action.is_none() {
        finish_edit(st, tab, outcome);
    }
    match action {
        Some(Action::Remove(i)) => {
            tab.series.remove(i);
            compact_axes(&mut tab.series);
            tab.edit = None;
        }
        Some(Action::SetExpr(i, e)) => set_expr(&mut tab.series[i], e),
        Some(Action::SetAxis(i, ax)) => {
            if let Some(s) = tab.series.get_mut(i) {
                s.axis = ax;
                // (chosen by hand: not moved when its values arrive)
                s.axis_pending = false;
            }
            compact_axes(&mut tab.series);
            tab.fit_values = true;
        }
        Some(Action::Undo(i)) => {
            let s = &mut tab.series[i];
            if let Some(prev) = s.history.pop() {
                s.expr = prev;
            }
        }
        None => {}
    }
    if let Some((name, spec)) = preset {
        apply_preset(st, tab, name, &spec, false);
        ui.ctx().request_repaint();
    }
}

/// The names made unique in order: a repeat gets " (2)", " (3)"…, skipping any number
/// that would match a name already taken.
fn unique_names(names: impl Iterator<Item = String>) -> Vec<String> {
    let names: Vec<String> = names.collect();
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(names.len());
    for (k, n) in names.iter().enumerate() {
        // A later series' own name is reserved for it, so a repeat never takes it first.
        let later = |c: &str| names[k + 1..].iter().any(|m| m == c);
        let mut name = n.clone();
        let mut i = 1;
        while taken.contains(&name) || (i > 1 && later(&name)) {
            i += 1;
            name = format!("{n} ({i})");
        }
        taken.insert(name.clone());
        out.push(name);
    }
    out
}

/// The window a live log's series is decimated over while the view `x0..x1` slides along:
/// a little wider than the view, its ends on a grid of a sixteenth of its width, so it
/// changes only when the view has moved that far.
fn live_window(x0: f64, x1: f64) -> (f64, f64) {
    let q = ((x1 - x0) / 16.0).max(1e-9);
    ((x0 / q).floor() * q - q, (x1 / q).ceil() * q + q)
}

/// The decimated points `pts` (in time order) for the view `x0..x1`, up to the time shown
/// `h`: one point either side of the view so lines reach its edges, none after `h`.
fn trim_live(pts: &[[f64; 2]], x0: f64, x1: f64, h: f64) -> Vec<[f64; 2]> {
    let a = pts.partition_point(|p| p[0] < x0).saturating_sub(1);
    let mut b = pts.partition_point(|p| p[0] <= x1.min(h));
    if b < pts.len() && pts[b][0] <= h {
        b += 1;
    }
    pts[a..b.max(a)].to_vec()
}

/// Points joined by horizontal-then-vertical segments.
fn steps(pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    let mut out = Vec::with_capacity(pts.len() * 2);
    for w in pts.windows(2) {
        out.push(w[0]);
        out.push([w[1][0], w[0][1]]);
    }
    out.extend(pts.last());
    out
}

fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

/// Parse a graph spec and add its series, returning an error message if any part is invalid.
pub fn add_spec(st: &mut AppState, tab: &mut PlotTab, spec: &str) -> Option<String> {
    let Some(log) = st.current_id() else {
        return Some("no log loaded".into());
    };
    let parts = expr::split_graph_spec(spec);
    let mut errs = Vec::new();
    for (e, right) in parts {
        if let Err(err) = crate::custom::parse(&e) {
            errs.push(format!("{e}: {err}"));
            continue;
        }
        let mut s = st.spec(log, &e, right);
        s.color = free_color(&tab.series);
        tab.series.push(s);
    }
    (!errs.is_empty()).then(|| errs.join("; "))
}

/// Add a graph spec typed by the user. Its series are grouped onto axes by unit and scale,
/// as fields clicked are, unless it says which go on the right (`BAT.Curr:2`): then it is
/// taken as written, as a preset's is.
pub fn add_typed_spec(st: &mut AppState, tab: &mut PlotTab, spec: &str) -> Option<String> {
    let new = tab.series.len();
    let err = add_spec(st, tab, spec);
    let added = tab.series.split_off(new);
    let as_written = added.iter().any(|s| s.axis != 0);
    for s in added {
        if as_written {
            tab.series.push(s);
        } else {
            push_series(st, tab, s);
        }
    }
    err
}

/// Put a series back at `row` (or at the end, if the plot has fewer rows now).
pub fn restore_series(tab: &mut PlotTab, row: usize, spec: SeriesSpec) {
    let row = row.min(tab.series.len());
    tab.series.insert(row, spec);
    if let Some(e) = tab.edit.as_mut().and_then(|e| e.row.as_mut()) {
        if *e >= row {
            *e += 1;
        }
    }
    compact_axes(&mut tab.series);
}

/// Remove a closed log's series from a plot: an edit in progress stays on its row (or ends,
/// if its row went), and the axes are renumbered without the gaps.
pub fn remove_log(tab: &mut PlotTab, log: crate::state::LogId) {
    remove_series(tab, |s| s.log == log);
    tab.cleared.retain(|s| s.log != log);
}

/// Remove the series matching `gone`, keeping the legend row being edited on the same
/// series (or closing its editor when that one goes) and the axes compact. Returns whether
/// any was removed.
pub fn remove_series(tab: &mut PlotTab, gone: impl Fn(&SeriesSpec) -> bool) -> bool {
    let keep: Vec<bool> = tab.series.iter().map(|s| !gone(s)).collect();
    if keep.iter().all(|k| *k) {
        return false;
    }
    if let Some(e) = &mut tab.edit {
        if let Some(r) = e.row {
            if keep.get(r) == Some(&true) {
                e.row = Some(keep[..r].iter().filter(|k| **k).count());
            } else {
                tab.edit = None;
            }
        }
    }
    let mut k = keep.iter();
    tab.series.retain(|_| *k.next().unwrap_or(&true));
    compact_axes(&mut tab.series);
    tab.drawn.clear();
    true
}

/// Add a series to `tab`, automatically assigning it to a matching or new Y-axis when
/// `spec.axis == 0` (i.e. not explicitly pinned via `:2`).
pub fn push_series(st: &mut AppState, tab: &mut PlotTab, mut spec: SeriesSpec) {
    if spec.axis == 0 {
        choose_axis_when_read(st, &tab.series, &mut spec);
    }
    spec.color = free_color(&tab.series);
    tab.series.push(spec);
}

/// What a legend row shows while its series' fields are read from the log.
pub(crate) const READING: &str = "reading…";

/// Choose `spec`'s Y axis among `existing`'s now if its values have been read; otherwise
/// once they have, when the plot is next drawn (they are read on a worker meanwhile). It
/// also waits for any of `existing` still being read, to be grouped with them.
pub(crate) fn choose_axis_when_read(st: &mut AppState, existing: &[SeriesSpec], spec: &mut SeriesSpec) {
    let ctx = st.ctx.clone();
    let reading = |s: &SeriesSpec| st.log(s.log).is_some_and(|l| !l.ready(&s.expr, &ctx));
    let waiting = existing.iter().any(|s| s.axis_pending || reading(s));
    match st.log(spec.log) {
        Some(l) if !l.ready(&spec.expr, &ctx) || waiting => spec.axis_pending = true,
        _ => spec.axis = choose_axis(st, existing, spec),
    }
}

/// The color for a series joining `series`: the first palette color none of them uses, so
/// a removed series' color is free again; with all eight in use, the one used least
/// (earliest first), drawn dashed. Colors stored in any theme's version count as one.
pub(crate) fn free_color(series: &[SeriesSpec]) -> Color32 {
    // By slot: a color stored in any theme's version counts as its slot.
    let slot = crate::util::palette_slot;
    let uses = |c: Color32| series.iter().filter(|s| slot(s.color).is_some() && slot(s.color) == slot(c)).count();
    use crate::util::PALETTE;
    PALETTE.iter().copied().min_by_key(|&c| uses(c)).unwrap_or(PALETTE[0])
}

/// Which series repeat the color of one before them in the plot (past the palette's eight,
/// or picked twice): those are drawn dashed, so a repeat is never taken for the first.
/// Hidden series count, so hiding one doesn't restyle the rest.
fn repeats(series: &[SeriesSpec], dark: bool) -> Vec<bool> {
    let mut seen = std::collections::HashSet::new();
    series.iter().map(|s| !seen.insert(series_color(s.color, dark))).collect()
}

/// A mode band in view: the part shown, the whole segment, its name and color.
struct ModeBand {
    shown: (f64, f64),
    whole: (f64, f64),
    name: String,
    color: Color32,
}

/// One stretch of a flight mode, in log time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModeSegment {
    pub name: String,
    pub start: f64,
    pub end: f64,
}

/// The log's flight modes as segments, each to the next change (the last to the log's end).
pub(crate) fn mode_segments(log: &logcore::Log) -> Vec<ModeSegment> {
    log.modes
        .iter()
        .enumerate()
        .map(|(k, m)| ModeSegment {
            name: m.name.clone(),
            start: m.time,
            end: log.modes.get(k + 1).map_or(log.t_max, |n| n.time),
        })
        .filter(|g| g.end > g.start)
        .collect()
}

/// A length of time for people: `45 s`, `3:05`, `1:02:30`.
pub(crate) fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{}:{:02}", s / 60, s % 60),
        _ => format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
    }
}

/// Height of the top band, strip and name, that a click on zooms to the mode.
const MODE_ZONE: f32 = MODE_STRIP + 16.0;

/// Height of the strip of a mode's color along the top of its band.
const MODE_STRIP: f32 = 3.0;

/// Whether a flight-mode label of width `text_w` fits inside `[x_start, x_end]` without
/// overlapping the previous label ending at `last_right`.
/// Labels are drawn 4 px into their band, so starting the band at or after `last_right`
/// leaves at least a 4 px gap.
fn mode_label_fits(x_start: f32, x_end: f32, text_w: f32, last_right: f32) -> bool {
    x_end - x_start >= text_w + 8.0 && x_start >= last_right
}

/// Shift+M on `tab`: the next A/B ruler mark (as M) at the peak or trough nearest the pointer
/// (`on`, plot coordinates; else the cursor), on the series nearest the pointer (else the
/// first one shown). The cursor moves there too, so the values shown are the peak's; the
/// turn it is already on is passed over, so pressing again moves on.
fn ruler_at_peak(st: &mut crate::state::AppState, tab: &PlotTab, view: (f64, f64), on: Option<egui_plot::PlotPoint>) {
    let cursor = st.shared.cursor_t;
    let Some(at) = on.map(|p| p.x).or(cursor) else {
        st.notices.push(("Point at a plot, or place the cursor, to find a peak near it".into(), false));
        return;
    };
    let value_at = |d: &Drawn, x: f64| {
        let ts = &d.data.time;
        let i = ts.partition_point(|&t| t < x);
        let near = [i.checked_sub(1), Some(i)]
            .into_iter()
            .flatten()
            .filter(|&k| k < ts.len())
            .min_by(|&a, &b| (ts[a] - x).abs().total_cmp(&(ts[b] - x).abs()))?;
        let v = *d.data.values.get(near)?;
        Some(d.map.map_or(v, |m| m.fwd(v)))
    };
    let shown = || tab.drawn.iter().filter(|d| !d.discrete);
    // Under the pointer, the series nearest it; else (no pointer, or no series with a value
    // at its time) the first.
    let near = on.and_then(|p| {
        shown()
            .filter_map(|d| value_at(d, p.x).filter(|y| y.is_finite()).map(|y| (d, (y - p.y).abs())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(d, _)| d)
    });
    let d = near.or_else(|| shown().next());
    let Some(d) = d else {
        st.notices.push(("No series in this plot has peaks to find (discrete values have none)".into(), false));
        return;
    };
    let on_cursor = |x: f64| cursor.is_some_and(|c| (x - c).abs() <= 1e-9 * c.abs().max(1.0));
    let keep = |x: f64| !on_cursor(x) && crate::time_filter::shows(d.spans.as_deref(), x);
    match peaks::nearest(&d.data.time, &d.data.values, view, at, keep) {
        Some(t) => {
            st.shared.cursor_t = Some(t);
            ruler::click(&mut st.shared.ruler, t);
        }
        None => st.notices.push((format!("No peak or trough in view on {}", d.name), false)),
    }
}

/// The tooltip of a discrete value at the cursor: its name and meaning, or for a bitmask
/// (EKF status, arming checks…) every flag the table names, set or not, so a flag that is
/// missing shows as plainly as one that is set.
fn flags_tip(r: egui::Response, t: &EnumTable, v: f64) {
    let Some((flags, rest)) = t.flag_states(v) else {
        r.on_hover_text(t.describe(v));
        return;
    };
    r.on_hover_ui(|ui| {
        ui.label(RichText::new(format!("{} (bitmask) = {}", t.name, logcore::fmt_num(v))).strong());
        let mut lines: Vec<(bool, String)> = flags
            .iter()
            .map(|(on, e)| {
                let text =
                    if e.description.is_empty() { e.name.clone() } else { format!("{}: {}", e.name, e.description) };
                (*on, text)
            })
            .collect();
        if rest != 0 {
            lines.push((true, format!("also set, not named: 0x{rest:X}")));
        }
        crate::util::bit_lines(ui, &lines);
    });
}

#[cfg(test)]
mod tests {
    /// A bitmask's tooltip wraps long flag descriptions (gimbal flags run to 350 characters)
    /// to the tooltip's width, rather than growing as wide as the longest.
    #[test]
    fn flag_lines_wrap_to_the_tooltip_width() {
        for name in ["GIMBAL_DEVICE_FLAGS", "MAV_SYS_STATUS_SENSOR"] {
            let t = tlog::Dialect::bundled().enum_table(name).unwrap().clone();
            let size = std::rc::Rc::new(std::cell::Cell::new(egui::Vec2::ZERO));
            let out = size.clone();
            let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(3000.0, 3000.0)).build_ui(move |ui| {
                ui.ctx().set_fonts(crate::theme::fonts());
                ui.set_max_width(ui.spacing().tooltip_width);
                let (flags, _) = t.flag_states(5.0).unwrap();
                let lines: Vec<(bool, String)> =
                    flags.iter().map(|(on, e)| (*on, format!("{}: {}", e.name, e.description))).collect();
                let r = ui.scope(|ui| crate::util::bit_lines(ui, &lines));
                out.set(r.response.rect.size());
            });
            h.run();
            let width = h.ctx.global_style().spacing.tooltip_width;
            assert!(size.get().x <= width + 1.0, "{name}: {:?} wider than {width}", size.get());
        }
    }

    #[test]
    fn a_repeated_color_is_dashed() {
        use crate::util::PALETTE;
        let spec = |c| crate::state::SeriesSpec {
            id: 0,
            log: crate::state::LogId::default(),
            expr: "ATT.Roll".into(),
            axis: 0,
            color: c,
            visible: true,
            history: vec![],
            axis_pending: false,
        };
        // Nine series: the ninth repeats the first color. A first color stored in the
        // other theme's version is the same color.
        let mut s: Vec<_> = PALETTE.iter().map(|&c| spec(c)).collect();
        s.push(spec(PALETTE[0]));
        let r = super::repeats(&s, true);
        assert_eq!(r.iter().filter(|&&d| d).count(), 1);
        assert!(r[8]);
        assert_eq!(super::repeats(&s, false), r);
    }

    /// A removed series' color is free again: adding and removing a second series over and
    /// over never gives it a repeat (dashed) color.
    #[test]
    fn a_sliding_live_view_keeps_its_window_and_stops_at_the_time_shown() {
        // The window moves only in steps, and always covers the view.
        let (a, b) = super::live_window(100.0, 130.0);
        assert_eq!(super::live_window(100.5, 130.5), (a, b));
        assert!(a < 100.0 && b > 130.0);
        let pts: Vec<[f64; 2]> = (0..400).map(|i| [90.0 + i as f64 * 0.1, i as f64]).collect();
        let t = super::trim_live(&pts, 100.0, 130.0, 120.0);
        assert!(t[0][0] < 100.0 && t[1][0] >= 100.0, "a point before the view");
        assert!(t.last().unwrap()[0] <= 120.0 && t.last().unwrap()[0] > 119.8, "up to the time shown");
        let t = super::trim_live(&pts, 100.0, 110.0, 120.0);
        assert!(t.last().unwrap()[0] > 110.0 && t.last().unwrap()[0] < 110.2, "a point past the view");
    }

    #[test]
    fn colors_come_back_when_series_go() {
        use crate::util::PALETTE;
        let spec = |c| crate::state::SeriesSpec {
            id: 0,
            log: crate::state::LogId::default(),
            expr: "ATT.Roll".into(),
            axis: 0,
            color: c,
            visible: true,
            history: vec![],
            axis_pending: false,
        };
        let mut s = vec![spec(super::free_color(&[]))];
        assert_eq!(s[0].color, PALETTE[0]);
        for _ in 0..20 {
            let c = super::free_color(&s);
            assert_eq!(c, PALETTE[1]);
            s.push(spec(c));
            assert!(!super::repeats(&s, true).iter().any(|&d| d));
            s.pop();
        }
        // A gap is filled first: removing the second of three frees its color.
        let mut s: Vec<_> = PALETTE[..3].iter().map(|&c| spec(c)).collect();
        s.remove(1);
        assert_eq!(super::free_color(&s), PALETTE[1]);
        // All eight in use: the ninth repeats the first, and is dashed.
        let mut s: Vec<_> = PALETTE.iter().map(|&c| spec(c)).collect();
        s.push(spec(super::free_color(&s)));
        assert_eq!(s[8].color, PALETTE[0]);
        assert!(super::repeats(&s, true)[8]);
    }

    #[test]
    fn repeated_series_get_numbered_names() {
        let u = |v: &[&str]| super::unique_names(v.iter().map(|s| s.to_string()));
        assert_eq!(u(&["ATT.Roll", "ATT.Pitch"]), ["ATT.Roll", "ATT.Pitch"]);
        assert_eq!(u(&["ATT.Roll", "ATT.Roll", "ATT.Roll"]), ["ATT.Roll", "ATT.Roll (2)", "ATT.Roll (3)"]);
        // A series really called "ATT.Roll (2)" keeps that name; the repeat moves on.
        assert_eq!(u(&["ATT.Roll", "ATT.Roll", "ATT.Roll (2)"]), ["ATT.Roll", "ATT.Roll (3)", "ATT.Roll (2)"]);
        assert_eq!(u(&["ATT.Roll (2)", "ATT.Roll", "ATT.Roll"]), ["ATT.Roll (2)", "ATT.Roll", "ATT.Roll (3)"]);
    }

    use super::*;

    fn meta(min: f64, max: f64, unit: Option<&str>, discrete: bool) -> SeriesMeta {
        SeriesMeta { min, max, unit: unit.map(str::to_string), discrete }
    }

    #[test]
    fn choose_axis_groups_multiple_units_and_caps_auto_axes() {
        let spd = meta(0.0, 20.0, Some("m/s"), false);
        let alt = meta(100.0, 200.0, Some("m"), false);
        let baro_alt = meta(95.0, 195.0, Some("m"), false);
        let crs = meta(0.0, 360.0, Some("deg"), false);
        let volt = meta(14.0, 16.8, Some("V"), false);
        let curr = meta(0.0, 40.0, Some("A"), false);

        let axes = arrange_axes_meta(&[spd, alt, baro_alt, crs, volt, curr]);
        assert_eq!(axes, vec![0, 1, 1, 2, 3, 0]);
    }

    #[test]
    fn choose_axis_detects_scale_dc_offset_and_discrete() {
        // Compatible scales stay on one axis.
        let same = arrange_axes_meta(&[meta(-30.0, 30.0, Some("deg"), false), meta(-15.0, 20.0, Some("deg"), false)]);
        assert_eq!(same, vec![0, 0]);

        // Centered scale mismatch splits cleanly.
        let centered = arrange_axes_meta(&[
            meta(-30.0, 30.0, None, false),
            meta(-1.0, 1.0, None, false),
            meta(-25.0, 25.0, None, false),
        ]);
        assert_eq!(centered, vec![0, 1, 0]);

        // DC offset mismatch splits cleanly.
        let offset = arrange_axes_meta(&[meta(0.0, 100.0, None, false), meta(101_200.0, 101_300.0, None, false)]);
        assert_eq!(offset, vec![0, 1]);

        // Discrete + continuous splits cleanly.
        let disc = arrange_axes_meta(&[meta(100.0, 300.0, Some("m"), false), meta(0.0, 6.0, None, true)]);
        assert_eq!(disc, vec![0, 1]);
    }

    /// Clear gives the plot its plain title back; Undo clear restores the one it had.
    #[test]
    fn clear_takes_the_title_and_undo_puts_it_back() {
        let mk = || SeriesSpec {
            id: 0,
            log: 1,
            expr: "RATE.R".into(),
            axis: 0,
            color: Color32::WHITE,
            visible: true,
            history: Vec::new(),
            axis_pending: false,
        };
        let mut tab = PlotTab::new(4, "PID review: Roll");
        tab.series.push(mk());
        tab.clear();
        assert_eq!(tab.title, "Plot 4");
        tab.undo_clear();
        assert_eq!((tab.title.as_str(), tab.series.len()), ("PID review: Roll", 1));

        // A plain title stays as it is.
        let mut tab = PlotTab::new(2, "Plot 2");
        tab.series.push(mk());
        tab.clear();
        tab.undo_clear();
        assert_eq!(tab.title, "Plot 2");
    }

    #[test]
    fn compact_axes_removes_gaps() {
        let mk = |axis| SeriesSpec {
            id: 0,
            log: 1,
            expr: "x".into(),
            axis,
            color: Color32::WHITE,
            visible: true,
            history: Vec::new(),
            axis_pending: false,
        };
        let mut s = vec![mk(0), mk(3), mk(5), mk(3)];
        compact_axes(&mut s);
        assert_eq!(s.iter().map(|x| x.axis).collect::<Vec<_>>(), vec![0, 1, 2, 1]);
    }

    #[test]
    fn closing_a_log_keeps_the_edit_on_its_row() {
        let mk = |log, axis| SeriesSpec {
            id: 0,
            log,
            expr: format!("x{log}"),
            axis,
            color: Color32::WHITE,
            visible: true,
            history: Vec::new(),
            axis_pending: false,
        };
        let mut tab = PlotTab::new(1, "p");
        tab.series = vec![mk(1, 0), mk(2, 1), mk(1, 2), mk(2, 3)];
        tab.edit = Some(crate::series_editor::RowEdit::new(Some(3), "x2"));
        remove_log(&mut tab, 1);
        assert_eq!(tab.series.iter().map(|s| (s.log, s.axis)).collect::<Vec<_>>(), [(2, 0), (2, 1)]);
        assert_eq!(tab.edit.as_ref().and_then(|e| e.row), Some(1));
        remove_log(&mut tab, 2);
        assert!(tab.series.is_empty() && tab.edit.is_none());
    }

    #[test]
    fn tick_labels_are_distinct_and_short() {
        let distinct = |lo: f64, hi: f64| {
            let t = nice_ticks(lo, hi, 6);
            let l = tick_labels(&t);
            let mut u = l.clone();
            u.dedup();
            assert_eq!(u.len(), l.len(), "{l:?}");
            l
        };
        assert_eq!(distinct(-9.8188, -9.8159), ["-9.8185", "-9.8180", "-9.8175", "-9.8170", "-9.8165", "-9.8160"]);
        assert_eq!(distinct(0.0, 20.0), ["0", "5", "10", "15", "20"]);
        assert_eq!(distinct(-1.0, 1.0), ["-1.0", "-0.5", "0", "0.5", "1.0"]);
        assert_eq!(distinct(0.0, 1.0)[1], "0.2");
        assert_eq!(tick_labels(&nice_ticks(0.0, 0.1, 4))[1], "0.025", "2.5 steps get their extra digit");
        // Longer than usual, but still shorter than with exponents (-4.512385e1).
        assert_eq!(distinct(-45.12402, -45.12373)[0], "-45.12400");
        assert_eq!(distinct(1e9, 1e9 + 1.0)[1], "1000000000.2");
        // Zoomed in past what the axis has room for: rounded, not cut off.
        for (lo, hi) in [
            (-45.124020001, -45.12402),
            (1e9, 1e9 + 1e-3),
            (1e12, 1e12 + 1.0),
            (-1e11 - 10.0, -1e11),
            (-1.0e-9 - 1e-20, -1.0e-9),
        ] {
            let l = tick_labels(&nice_ticks(lo, hi, 6));
            assert!(l.len() > 1 && l.iter().all(|s| s.len() <= MAX_LABEL), "{l:?}");
            assert!(l.iter().all(|s| (s.parse::<f64>().unwrap() / lo - 1.0).abs() < 1e-5), "{l:?}");
        }
        distinct(1.0e-9, 5.0e-9);
        // Tiny steps don't collapse to "0", and big ones keep to the axis' width.
        let tiny = distinct(1.0e-12, 1.5e-12);
        assert!(tiny.iter().all(|s| s.contains('e') && s.len() <= 8), "{tiny:?}");
        let huge = distinct(0.0, 1.0e10);
        assert!(huge.iter().all(|s| s.len() <= 8), "{huge:?}");
        assert_eq!(huge[1], "2.0e9", "two digits, as 1.0e10 needs");
        assert_eq!(distinct(0.0, 2000.0), ["0", "500", "1000", "1500", "2000"]);
        assert_eq!(distinct(1.0e6, 1.5e6)[1], "1100000", "fits, so stays plain");
    }

    #[test]
    fn mode_segments_run_to_the_next_change() {
        let mut log = logcore::Log::new(logcore::LogFormat::DataFlashBin);
        let change = |time: f64, name: &str| logcore::ModeChange { time, num: 0, name: name.into(), reason: None };
        log.modes = vec![change(1.0, "STABILIZE"), change(5.0, "LOITER"), change(5.0, "AUTO")];
        log.t_max = 20.0;
        let segs = super::mode_segments(&log);
        let got: Vec<(&str, f64, f64)> = segs.iter().map(|g| (g.name.as_str(), g.start, g.end)).collect();
        assert_eq!(got, [("STABILIZE", 1.0, 5.0), ("AUTO", 5.0, 20.0)], "a mode left at once has no segment");
        assert_eq!(super::fmt_duration(45.4), "45 s");
        assert_eq!(super::fmt_duration(185.0), "3:05");
        assert_eq!(super::fmt_duration(3750.0), "1:02:30");
    }

    #[test]
    fn mode_label_must_fit_its_own_band() {
        // Short 3 px mode does not get a label, so the following long mode is not occluded.
        assert!(!mode_label_fits(100.0, 103.0, 40.0, f32::NEG_INFINITY));
        assert!(mode_label_fits(103.0, 503.0, 40.0, f32::NEG_INFINITY));
        // A label wide enough for its band is still skipped if it overlaps the previous one.
        assert!(!mode_label_fits(120.0, 300.0, 40.0, 150.0));
        assert!(mode_label_fits(160.0, 300.0, 40.0, 150.0));
    }

    #[test]
    fn nice_ticks_picks_round_steps() {
        assert_eq!(nice_ticks(0.0, 20.0, 5), vec![0.0, 5.0, 10.0, 15.0, 20.0]);
        assert_eq!(nice_ticks(100.0, 200.0, 5), vec![100.0, 120.0, 140.0, 160.0, 180.0, 200.0]);
    }

    /// Auto-grouping while a series is still being read leaves its axis to be chosen once
    /// it has been; putting it on an axis by hand settles it.
    #[test]
    fn auto_grouping_leaves_a_series_being_read_for_later() {
        let mk = |axis, axis_pending| SeriesSpec {
            id: 0,
            log: 1,
            expr: "x".into(),
            axis,
            color: Color32::WHITE,
            visible: true,
            history: Vec::new(),
            axis_pending,
        };
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        let mut tab = PlotTab::new(1, "p");
        tab.series = vec![mk(0, false), mk(0, true)];
        arrange_axes(&mut st, &mut tab, Arrange::Auto);
        assert!(tab.series[1].axis_pending, "still to be chosen");
        arrange_axes(&mut st, &mut tab, Arrange::Separate);
        assert!(!tab.series[1].axis_pending && tab.series[1].axis == 1);
    }
}
