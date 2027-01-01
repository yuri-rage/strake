//! The dock layout: where each pane goes, the standard arrangement, and saving it between
//! sessions.

use crate::app::Tab;
use crate::plot::PlotTab;
use egui_dock::{DockState, NodeIndex};

/// Where a pane lives in the default layout; reopened panes go back to their area.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Area {
    /// The Fields pane: full height at the right edge, like Mission Planner.
    Side,
    Center,
    Right,
    Bottom,
}

impl Tab {
    pub(crate) fn area(&self) -> Area {
        match self {
            Tab::Browser => Area::Side,
            Tab::Plot(_) => Area::Center,
            Tab::Map | Tab::View3D | Tab::Xy | Tab::Hud | Tab::Video => Area::Right,
            Tab::Params
            | Tab::Messages
            | Tab::Mission
            | Tab::Rows
            | Tab::Info
            | Tab::Spectrum
            | Tab::PidReview
            | Tab::MagFit
            | Tab::AirspeedFit
            | Tab::SysId
            | Tab::AnalyticTune
            | Tab::LogFinder
            | Tab::Notes => Area::Bottom,
        }
    }
}

/// The Fields pane keeps a width in pixels, so a bigger window goes to the plots and map.
/// It fits the current log's names unless its separator was dragged: that width then holds
/// until a log with other names comes up.
#[derive(Default)]
pub(crate) struct FieldsWidth {
    /// The split holding the pane and the fraction set there last frame, to notice a drag.
    pub(crate) set: Option<(NodeIndex, f32)>,
    /// A width chosen by dragging.
    pub(crate) user: Option<f32>,
    /// The content width the choice was made against.
    pub(crate) content: f32,
}

pub(crate) const LAYOUT_KEY: &str = "layout";
pub(crate) const EXTRA_PANES_KEY: &str = "extra_panes";
pub(crate) const WORKSPACE_KEY: &str = "workspace";

/// The single-instance panes (everything except `Tab::Plot`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Pane {
    Browser,
    Map,
    View3D,
    Params,
    Messages,
    Mission,
    Rows,
    Xy,
    Hud,
    Video,
    Info,
    Spectrum,
    PidReview,
    MagFit,
    AirspeedFit,
    SysId,
    AnalyticTune,
    LogFinder,
    Notes,
}

impl Pane {
    #[cfg(test)]
    pub(crate) const ALL: [Pane; 19] = [
        Pane::Browser,
        Pane::Map,
        Pane::View3D,
        Pane::Params,
        Pane::Messages,
        Pane::Mission,
        Pane::Rows,
        Pane::Xy,
        Pane::Hud,
        Pane::Video,
        Pane::Info,
        Pane::Spectrum,
        Pane::PidReview,
        Pane::MagFit,
        Pane::AirspeedFit,
        Pane::SysId,
        Pane::AnalyticTune,
        Pane::LogFinder,
        Pane::Notes,
    ];

    pub(crate) fn from_tab(tab: &Tab) -> Option<Self> {
        match tab {
            Tab::Browser => Some(Pane::Browser),
            Tab::Plot(_) => None,
            Tab::Map => Some(Pane::Map),
            Tab::View3D => Some(Pane::View3D),
            Tab::Params => Some(Pane::Params),
            Tab::Messages => Some(Pane::Messages),
            Tab::Mission => Some(Pane::Mission),
            Tab::Rows => Some(Pane::Rows),
            Tab::Xy => Some(Pane::Xy),
            Tab::Hud => Some(Pane::Hud),
            Tab::Video => Some(Pane::Video),
            Tab::Info => Some(Pane::Info),
            Tab::Spectrum => Some(Pane::Spectrum),
            Tab::PidReview => Some(Pane::PidReview),
            Tab::MagFit => Some(Pane::MagFit),
            Tab::AirspeedFit => Some(Pane::AirspeedFit),
            Tab::SysId => Some(Pane::SysId),
            Tab::AnalyticTune => Some(Pane::AnalyticTune),
            Tab::LogFinder => Some(Pane::LogFinder),
            Tab::Notes => Some(Pane::Notes),
        }
    }

    pub(crate) fn into_tab(self) -> Tab {
        match self {
            Pane::Browser => Tab::Browser,
            Pane::Map => Tab::Map,
            Pane::View3D => Tab::View3D,
            Pane::Params => Tab::Params,
            Pane::Messages => Tab::Messages,
            Pane::Mission => Tab::Mission,
            Pane::Rows => Tab::Rows,
            Pane::Xy => Tab::Xy,
            Pane::Hud => Tab::Hud,
            Pane::Video => Tab::Video,
            Pane::Info => Tab::Info,
            Pane::Spectrum => Tab::Spectrum,
            Pane::PidReview => Tab::PidReview,
            Pane::MagFit => Tab::MagFit,
            Pane::AirspeedFit => Tab::AirspeedFit,
            Pane::SysId => Tab::SysId,
            Pane::AnalyticTune => Tab::AnalyticTune,
            Pane::LogFinder => Tab::LogFinder,
            Pane::Notes => Tab::Notes,
        }
    }
}

/// A pane as saved between sessions. A plot keeps only its place: its series belong to
/// that session's logs, and a title chosen for them would not fit the next session's.
/// (`id` and `title` are still written so older settings files keep their layout.)
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum SavedTab {
    Browser,
    Plot { id: u64, title: String },
    Map,
    View3D,
    Params,
    Messages,
    Mission,
    Rows,
    Xy,
    Hud,
    Video,
    Info,
    Spectrum,
    PidReview,
    MagFit,
    AirspeedFit,
    SysId,
    AnalyticTune,
    LogFinder,
    Notes,
}

pub(crate) fn save_layout(dock: &DockState<Tab>) -> DockState<SavedTab> {
    dock.map_tabs(saved_tab)
}

/// One pane as saved.
pub(crate) fn saved_tab(t: &Tab) -> SavedTab {
    match t {
        Tab::Browser => SavedTab::Browser,
        Tab::Plot(p) => SavedTab::Plot { id: p.id, title: p.title.clone() },
        Tab::Map => SavedTab::Map,
        Tab::View3D => SavedTab::View3D,
        Tab::Params => SavedTab::Params,
        Tab::Messages => SavedTab::Messages,
        Tab::Mission => SavedTab::Mission,
        Tab::Rows => SavedTab::Rows,
        Tab::Xy => SavedTab::Xy,
        Tab::Hud => SavedTab::Hud,
        Tab::Video => SavedTab::Video,
        Tab::Info => SavedTab::Info,
        Tab::Spectrum => SavedTab::Spectrum,
        Tab::PidReview => SavedTab::PidReview,
        Tab::MagFit => SavedTab::MagFit,
        Tab::AirspeedFit => SavedTab::AirspeedFit,
        Tab::SysId => SavedTab::SysId,
        Tab::AnalyticTune => SavedTab::AnalyticTune,
        Tab::LogFinder => SavedTab::LogFinder,
        Tab::Notes => SavedTab::Notes,
    }
}

/// A saved pane other than a plot (None for a plot, which needs its id and contents).
pub(crate) fn pane_of(t: &SavedTab) -> Option<Tab> {
    Some(match t {
        SavedTab::Plot { .. } => return None,
        SavedTab::Browser => Tab::Browser,
        SavedTab::Map => Tab::Map,
        SavedTab::View3D => Tab::View3D,
        SavedTab::Params => Tab::Params,
        SavedTab::Messages => Tab::Messages,
        SavedTab::Mission => Tab::Mission,
        SavedTab::Rows => Tab::Rows,
        SavedTab::Xy => Tab::Xy,
        SavedTab::Hud => Tab::Hud,
        SavedTab::Video => Tab::Video,
        SavedTab::Info => Tab::Info,
        SavedTab::Spectrum => Tab::Spectrum,
        SavedTab::PidReview => Tab::PidReview,
        SavedTab::MagFit => Tab::MagFit,
        SavedTab::AirspeedFit => Tab::AirspeedFit,
        SavedTab::SysId => Tab::SysId,
        SavedTab::AnalyticTune => Tab::AnalyticTune,
        SavedTab::LogFinder => Tab::LogFinder,
        SavedTab::Notes => Tab::Notes,
    })
}

/// The saved layout as panes, with the id for the next new plot; `None` if it holds no
/// panes. Every layout gets a plot: one is added if none was saved.
pub(crate) fn restore_layout(saved: &DockState<SavedTab>) -> Option<(DockState<Tab>, u64)> {
    let mut plots = 0;
    let mut dock = saved.map_tabs(|t| {
        pane_of(t).unwrap_or_else(|| {
            // Numbered afresh, in layout order.
            plots += 1;
            Tab::Plot(Box::new(PlotTab::new(plots, format!("Plot {plots}"))))
        })
    });
    dock.iter_all_tabs().next()?;
    // Plots were numbered 1..=plots above.
    if plots == 0 {
        place_tab(&mut dock, Tab::Plot(Box::new(PlotTab::new(1, "Plot 1"))));
        plots = 1;
    }
    Some((dock, plots + 1))
}

/// One-click workspace arrangements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Workspace {
    Review,
    Tuning,
    Triage,
    Plots,
    Video,
}

impl Workspace {
    pub(crate) const ALL: [Workspace; 5] =
        [Workspace::Review, Workspace::Tuning, Workspace::Triage, Workspace::Plots, Workspace::Video];

    /// Plots the workspace lays out: empty ones are added up to this many.
    pub(crate) fn min_plots(self) -> usize {
        match self {
            Workspace::Plots => 4,
            _ => 1,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Workspace::Review => "Review (default)",
            Workspace::Tuning => "Tuning / Analysis",
            Workspace::Triage => "Triage",
            Workspace::Plots => "Plots (2×2)",
            Workspace::Video => "Video review",
        }
    }

    pub(crate) fn hint(self) -> &'static str {
        match self {
            Workspace::Review => "Plots, Map / 3D view / HUD, Fields, and Messages / Parameters / Info",
            Workspace::Tuning => "Plots above a tall analysis tool pane, with Parameters, Info, and Fields",
            Workspace::Triage => "Log finder side-by-side with Info, Events & messages, and Plots",
            Workspace::Plots => "Four plots in a grid (more share the last), with Fields",
            Workspace::Video => "Video above the plots, with Map, 3D view and HUD beside it, and Fields",
        }
    }

    pub(crate) fn contains(self, pane: Pane) -> bool {
        match self {
            Workspace::Review => {
                matches!(
                    pane,
                    Pane::Browser | Pane::Map | Pane::View3D | Pane::Hud | Pane::Messages | Pane::Params | Pane::Info
                )
            }
            Workspace::Tuning => matches!(pane, Pane::Browser | Pane::Spectrum | Pane::Params | Pane::Info),
            Workspace::Triage => matches!(pane, Pane::LogFinder | Pane::Info | Pane::Messages),
            Workspace::Plots => matches!(pane, Pane::Browser),
            Workspace::Video => matches!(pane, Pane::Browser | Pane::Video | Pane::Map | Pane::View3D | Pane::Hud),
        }
    }
}

/// Build the dock layout for the Tuning / Analysis workspace focused on `tool`, plus any
/// user-added `extra` panes. `MAGFit` includes `Map` beside it for compass checks.
pub(crate) fn tuning_layout(tool: Tab, plots: Vec<PlotTab>, extra: &[Pane]) -> DockState<Tab> {
    let mut dock = tuning_panes(tool, plots);
    for &pane in extra {
        if dock.find_tab_from(|t| Pane::from_tab(t) == Some(pane)).is_none() {
            place_tab(&mut dock, pane.into_tab());
        }
    }
    for (_, leaf) in dock.iter_leaves_mut() {
        let _ = leaf.set_active_tab(0);
    }
    dock
}

fn tuning_panes(tool: Tab, plots: Vec<PlotTab>) -> DockState<Tab> {
    let mut dock = DockState::new(plots.into_iter().map(|p| Tab::Plot(Box::new(p))).collect());
    let tree = dock.main_surface_mut();
    let [main, _fields] = tree.split_right(NodeIndex::root(), 0.82, vec![Tab::Browser]);
    let (split, bottom) = if matches!(tool, Tab::MagFit) {
        (0.36, vec![tool, Tab::Map, Tab::Params, Tab::Info])
    } else {
        (0.40, vec![tool, Tab::Params, Tab::Info])
    };
    let [_plots, _bottom] = tree.split_below(main, split, bottom);
    dock
}

/// Build the dock layout for `ws` with the given `plots`, plus any user-added `extra` panes
/// that the workspace doesn't already include, each in its usual area. Sizes are the
/// workspace's own; each tab group shows its first tab, the workspace's.
pub(crate) fn workspace_layout(ws: Workspace, plots: Vec<PlotTab>, extra: &[Pane]) -> DockState<Tab> {
    let mut dock = workspace_panes(ws, plots);
    for &pane in extra {
        if dock.find_tab_from(|t| Pane::from_tab(t) == Some(pane)).is_none() {
            place_tab(&mut dock, pane.into_tab());
        }
    }
    for (_, leaf) in dock.iter_leaves_mut() {
        let _ = leaf.set_active_tab(0);
    }
    dock
}

fn workspace_panes(ws: Workspace, plots: Vec<PlotTab>) -> DockState<Tab> {
    match ws {
        Workspace::Review => default_layout(plots),
        Workspace::Tuning => tuning_panes(Tab::Spectrum, plots),
        Workspace::Triage => {
            let mut dock = DockState::new(vec![Tab::LogFinder]);
            let mut right = vec![Tab::Info, Tab::Messages];
            right.extend(plots.into_iter().map(|p| Tab::Plot(Box::new(p))));
            let tree = dock.main_surface_mut();
            let _ = tree.split_right(NodeIndex::root(), 0.55, right);
            dock
        }
        Workspace::Plots => {
            // The first three plots get a cell each, left to right and down; the rest share
            // the fourth.
            let mut tabs: Vec<Tab> = plots.into_iter().map(|p| Tab::Plot(Box::new(p))).collect();
            let rest = tabs.split_off(tabs.len().min(3));
            let mut tabs = tabs.into_iter();
            let mut dock = DockState::new(tabs.next().into_iter().collect());
            let tree = dock.main_surface_mut();
            let [grid, _fields] = tree.split_right(NodeIndex::root(), 0.82, vec![Tab::Browser]);
            let (top_right, bottom_left) = (tabs.next(), tabs.next());
            let [top, bottom] = match bottom_left {
                Some(t) => tree.split_below(grid, 0.5, vec![t]),
                None => [grid, grid],
            };
            if let Some(t) = top_right {
                let _ = tree.split_right(top, 0.5, vec![t]);
            }
            if !rest.is_empty() && bottom != top {
                let _ = tree.split_right(bottom, 0.5, rest);
            }
            dock
        }
        Workspace::Video => {
            let mut dock = DockState::new(vec![Tab::Video]);
            let tree = dock.main_surface_mut();
            let [main, _fields] = tree.split_right(NodeIndex::root(), 0.82, vec![Tab::Browser]);
            let plots: Vec<Tab> = plots.into_iter().map(|p| Tab::Plot(Box::new(p))).collect();
            let video = if plots.is_empty() { main } else { tree.split_below(main, 0.58, plots)[0] };
            let _ = tree.split_right(video, 0.62, vec![Tab::Map, Tab::View3D, Tab::Hud]);
            dock
        }
    }
}

/// The standard layout around the given plots. Split fractions are the left/top side's share.
pub(crate) fn default_layout(plots: Vec<PlotTab>) -> DockState<Tab> {
    let mut dock = DockState::new(plots.into_iter().map(|p| Tab::Plot(Box::new(p))).collect());
    let tree = dock.main_surface_mut();
    let [center, _fields] = tree.split_right(NodeIndex::root(), 0.82, vec![Tab::Browser]);
    let [_plots, _bottom] = tree.split_below(center, 0.62, vec![Tab::Messages, Tab::Params, Tab::Info]);
    let [_plots, _right] = tree.split_right(_plots, 0.6, vec![Tab::Map, Tab::View3D, Tab::Hud]);
    dock
}

/// Open `tab` in its usual area: beside a tab of the same area if one is open, else in a
/// new split next to the plots (or wherever space remains). The new tab becomes active.
pub(crate) fn place_tab(dock: &mut DockState<Tab>, tab: Tab) {
    let area = tab.area();
    let plot_id = if let Tab::Plot(p) = &tab { Some(p.id) } else { None };
    let kind = std::mem::discriminant(&tab);
    if let Some(path) = dock.find_tab_from(|t| t.area() == area) {
        dock[path.surface][path.node].append_tab(tab);
    } else {
        let main = dock.main_surface_mut();
        let find = |main: &egui_dock::Tree<Tab>, a: Area| main.find_tab_from(|t| t.area() == a).map(|(n, _)| n);
        if main.is_empty() {
            main.push_to_focused_leaf(tab);
        } else {
            let center = find(main, Area::Center);
            let _ = match (area, center) {
                (Area::Side, _) => main.split_right(NodeIndex::root(), 0.82, vec![tab]),
                (Area::Right, Some(c)) => main.split_right(c, 0.6, vec![tab]),
                (Area::Bottom, Some(c)) => main.split_below(c, 0.62, vec![tab]),
                (Area::Right, None) => main.split_right(NodeIndex::root(), 0.6, vec![tab]),
                (Area::Bottom, None) => main.split_below(NodeIndex::root(), 0.62, vec![tab]),
                (Area::Center, _) => {
                    if let Some(r) = find(main, Area::Right) {
                        main.split_left(r, 0.6, vec![tab])
                    } else if let Some(b) = find(main, Area::Bottom) {
                        main.split_above(b, 0.62, vec![tab])
                    } else {
                        main.split_left(NodeIndex::root(), 0.82, vec![tab])
                    }
                }
            };
        }
    }
    let path = dock.find_tab_from(|t| match (plot_id, t) {
        (Some(id), Tab::Plot(p)) => p.id == id,
        (None, t) => std::mem::discriminant(t) == kind,
        _ => false,
    });
    if let Some(path) = path {
        let _ = dock.set_active_tab(path);
        dock.set_focused_node_and_surface(egui_dock::NodePath::new(path.surface, path.node));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_dock::{Node, NodeIndex, Tree};

    fn node_of(dock: &DockState<Tab>, pred: impl Fn(&Tab) -> bool) -> NodeIndex {
        let p = dock.find_tab_from(pred).expect("tab not found");
        assert!(p.surface.is_main());
        p.node
    }

    /// How `a` sits relative to `b`: "left", "right", "above", "below" or "same".
    fn relation(tree: &Tree<Tab>, a: NodeIndex, b: NodeIndex) -> &'static str {
        if a == b {
            return "same";
        }
        let ancestors = |mut n: NodeIndex| {
            let mut v = vec![n];
            while let Some(p) = n.parent() {
                v.push(p);
                n = p;
            }
            v
        };
        let (aa, bb) = (ancestors(a), ancestors(b));
        let lca = *aa.iter().find(|n| bb.contains(n)).unwrap();
        // The child of the common ancestor on a's side tells which side a is on.
        let a_first = aa.contains(&lca.left());
        match &tree[lca] {
            Node::Horizontal(_) => {
                if a_first {
                    "left"
                } else {
                    "right"
                }
            }
            Node::Vertical(_) => {
                if a_first {
                    "above"
                } else {
                    "below"
                }
            }
            _ => unreachable!("common ancestor is a split"),
        }
    }

    fn is(kind: fn() -> Tab) -> impl Fn(&Tab) -> bool {
        let d = std::mem::discriminant(&kind());
        move |t| std::mem::discriminant(t) == d
    }

    fn is_plot(t: &Tab) -> bool {
        matches!(t, Tab::Plot(_))
    }

    fn rel(dock: &DockState<Tab>, a: fn() -> Tab) -> &'static str {
        relation(dock.main_surface(), node_of(dock, is(a)), node_of(dock, is_plot))
    }

    fn close(dock: &mut DockState<Tab>, pred: impl Fn(&Tab) -> bool) {
        while let Some(p) = dock.find_tab_from(&pred) {
            dock.remove_tab(p);
        }
    }

    #[test]
    fn default_layout_areas() {
        let dock = default_layout(vec![PlotTab::new(1, "Plot 1")]);
        assert_eq!(rel(&dock, || Tab::Browser), "right");
        assert_eq!(rel(&dock, || Tab::Map), "right");
        assert_eq!(rel(&dock, || Tab::View3D), "right");
        assert_eq!(rel(&dock, || Tab::Hud), "right");
        assert_eq!(rel(&dock, || Tab::Params), "below");
        assert_eq!(rel(&dock, || Tab::Info), "below");
    }

    #[test]
    fn reopened_panes_return_to_their_area() {
        let mut dock = default_layout(vec![PlotTab::new(1, "Plot 1")]);
        // Fields: closed, then reopened on the right edge.
        close(&mut dock, is(|| Tab::Browser));
        place_tab(&mut dock, Tab::Browser);
        assert_eq!(rel(&dock, || Tab::Browser), "right");
        // Whole right area closed: Map comes back right of the plots, 3D joins it.
        close(&mut dock, |t| matches!(t, Tab::Map | Tab::View3D));
        place_tab(&mut dock, Tab::Map);
        assert_eq!(rel(&dock, || Tab::Map), "right");
        place_tab(&mut dock, Tab::View3D);
        assert_eq!(node_of(&dock, is(|| Tab::View3D)), node_of(&dock, is(|| Tab::Map)));
        // Whole bottom area closed: Parameters comes back below the plots.
        close(&mut dock, |t| matches!(t, Tab::Params | Tab::Messages | Tab::Info));
        place_tab(&mut dock, Tab::Params);
        assert_eq!(rel(&dock, || Tab::Params), "below");
        // All plots closed: a reopened plot sits left of the map, and others join it.
        close(&mut dock, is_plot);
        place_tab(&mut dock, Tab::Plot(Box::new(PlotTab::new(3, "Plot 3"))));
        assert_eq!(rel(&dock, || Tab::Map), "right");
        place_tab(&mut dock, Tab::Plot(Box::new(PlotTab::new(4, "Plot 4"))));
        let p3 = node_of(&dock, |t| matches!(t, Tab::Plot(p) if p.id == 3));
        assert_eq!(node_of(&dock, |t| matches!(t, Tab::Plot(p) if p.id == 4)), p3);
    }

    #[test]
    fn layout_survives_a_save() {
        let mut dock = default_layout(vec![PlotTab::new(3, "Attitude"), PlotTab::new(7, "Plot 7")]);
        close(&mut dock, is(|| Tab::View3D));
        // Through eframe's own encoding (RON), as the app stores it.
        #[derive(Default)]
        struct Mem(std::collections::HashMap<String, String>);
        impl eframe::Storage for Mem {
            fn get_string(&self, key: &str) -> Option<String> {
                self.0.get(key).cloned()
            }
            fn set_string(&mut self, key: &str, value: String) {
                self.0.insert(key.into(), value);
            }
            fn remove_string(&mut self, key: &str) {
                self.0.remove(key);
            }
            fn flush(&mut self) {}
        }
        let mut mem = Mem::default();
        eframe::set_value(&mut mem, LAYOUT_KEY, &save_layout(&dock));
        let saved: DockState<SavedTab> = eframe::get_value(&mem, LAYOUT_KEY).expect("layout decodes");
        let (back, next) = restore_layout(&saved).unwrap();
        assert_eq!(next, 3);
        assert_eq!(rel(&back, || Tab::Browser), "right");
        assert_eq!(rel(&back, || Tab::Map), "right");
        assert_eq!(rel(&back, || Tab::Params), "below");
        assert!(back.find_tab_from(is(|| Tab::View3D)).is_none());
        let titles: Vec<String> = back
            .iter_all_tabs()
            .filter_map(|(_, t)| if let Tab::Plot(p) = t { Some(p.title.clone()) } else { None })
            .collect();
        assert_eq!(titles, ["Plot 1", "Plot 2"], "numbered afresh, not the old session's titles");
        // No plot saved: one is added. Nothing saved: no layout.
        close(&mut dock, is_plot);
        let (back, next) = restore_layout(&save_layout(&dock)).unwrap();
        assert_eq!((back.iter_all_tabs().filter(|(_, t)| is_plot(t)).count(), next), (1, 2));
        close(&mut dock, |_| true);
        assert!(restore_layout(&save_layout(&dock)).is_none());
    }

    #[test]
    fn rebuilds_from_nothing() {
        let mut dock = default_layout(vec![PlotTab::new(1, "Plot 1")]);
        close(&mut dock, |_| true);
        assert!(dock.main_surface().is_empty());
        place_tab(&mut dock, Tab::Info);
        place_tab(&mut dock, Tab::Plot(Box::new(PlotTab::new(2, "Plot 2"))));
        place_tab(&mut dock, Tab::Browser);
        place_tab(&mut dock, Tab::Map);
        assert_eq!(rel(&dock, || Tab::Info), "below");
        assert_eq!(rel(&dock, || Tab::Browser), "right");
        assert_eq!(rel(&dock, || Tab::Map), "right");
    }

    #[test]
    fn workspace_contains_matches_workspace_panes() {
        for ws in Workspace::ALL {
            let dock = workspace_panes(ws, vec![]);
            for pane in Pane::ALL {
                let present = dock.find_tab_from(|t| Pane::from_tab(t) == Some(pane)).is_some();
                assert_eq!(ws.contains(pane), present, "{ws:?} / {pane:?}");
            }
        }
    }

    #[test]
    fn workspace_layouts_preserve_plots_and_primary_pane() {
        let cases = [
            (Workspace::Review, is(|| Tab::Map)),
            (Workspace::Tuning, is(|| Tab::Spectrum)),
            (Workspace::Triage, is(|| Tab::LogFinder)),
            (Workspace::Plots, is(|| Tab::Browser)),
            (Workspace::Video, is(|| Tab::Video)),
        ];
        for (ws, check) in cases {
            let dock = workspace_layout(ws, vec![PlotTab::new(1, "Keep")], &[]);
            assert!(dock.find_tab_from(|t| matches!(t, Tab::Plot(p) if p.title == "Keep")).is_some(), "{ws:?}");
            assert!(dock.find_tab_from(check).is_some(), "{ws:?}");
        }
        // Curated workspaces exclude unrelated panes.
        for ws in [Workspace::Tuning, Workspace::Triage] {
            let dock = workspace_layout(ws, vec![PlotTab::new(1, "P")], &[]);
            assert!(dock.find_tab_from(is(|| Tab::Map)).is_none(), "{ws:?} should not have Map");
            assert!(dock.find_tab_from(is(|| Tab::View3D)).is_none(), "{ws:?} should not have View3D");
        }
        let triage = workspace_layout(Workspace::Triage, vec![PlotTab::new(1, "P")], &[]);
        assert!(triage.find_tab_from(is(|| Tab::Browser)).is_none());
    }

    #[test]
    fn tuning_layout_focuses_requested_tool() {
        let dock = tuning_layout(Tab::AirspeedFit, vec![PlotTab::new(1, "P")], &[]);
        let (_, leaf) =
            dock.iter_leaves().find(|(_, l)| l.tabs().iter().any(|t| matches!(t, Tab::AirspeedFit))).unwrap();
        assert!(matches!(leaf.tabs()[leaf.active.0], Tab::AirspeedFit));
        assert!(dock.find_tab_from(is(|| Tab::Map)).is_none());

        let dock = tuning_layout(Tab::MagFit, vec![PlotTab::new(1, "P")], &[]);
        let (_, leaf) = dock.iter_leaves().find(|(_, l)| l.tabs().iter().any(|t| matches!(t, Tab::MagFit))).unwrap();
        assert!(matches!(leaf.tabs()[leaf.active.0], Tab::MagFit));
        assert!(dock.find_tab_from(is(|| Tab::Map)).is_some());
    }

    #[test]
    fn workspace_keeps_other_open_panes_behind_its_own() {
        let extra = [Pane::Hud, Pane::LogFinder, Pane::Spectrum, Pane::Browser];
        let dock = workspace_layout(Workspace::Tuning, vec![PlotTab::new(1, "P")], &extra);
        for t in [|| Tab::Hud, || Tab::LogFinder, || Tab::Browser] {
            assert!(dock.find_tab_from(is(t)).is_some());
        }
        assert!(dock.find_tab_from(is(|| Tab::Map)).is_none());
        assert!(dock.find_tab_from(is(|| Tab::View3D)).is_none());
        // One Spectrum, still in front of its group (Log finder joined that group behind it).
        assert_eq!(dock.iter_all_tabs().filter(|(_, t)| matches!(t, Tab::Spectrum)).count(), 1);
        let (_, leaf) = dock.iter_leaves().find(|(_, l)| l.tabs().iter().any(|t| matches!(t, Tab::LogFinder))).unwrap();
        assert!(matches!(leaf.tabs()[leaf.active.0], Tab::Spectrum));
    }

    #[test]
    fn plots_workspace_is_a_grid() {
        let plots = |n: u64| (1..=n).map(|i| PlotTab::new(i, format!("P{i}"))).collect::<Vec<_>>();
        // Each leaf's plot titles, in the tree's order.
        let leaves = |dock: &DockState<Tab>| -> Vec<Vec<String>> {
            dock.iter_leaves()
                .map(|(_, l)| {
                    l.tabs()
                        .iter()
                        .filter_map(|t| if let Tab::Plot(p) = t { Some(p.title.clone()) } else { None })
                        .collect::<Vec<_>>()
                })
                .filter(|v: &Vec<String>| !v.is_empty())
                .collect()
        };
        let dock = workspace_layout(Workspace::Plots, plots(5), &[]);
        let mut cells = leaves(&dock);
        cells.sort();
        assert_eq!(cells, [vec!["P1"], vec!["P2"], vec!["P3"], vec!["P4", "P5"]]);
        let tree = dock.main_surface();
        let at = |title: &'static str| node_of(&dock, move |t| matches!(t, Tab::Plot(p) if p.title == title));
        assert_eq!(relation(tree, at("P1"), at("P2")), "left");
        assert_eq!(relation(tree, at("P1"), at("P3")), "above");
        assert_eq!(relation(tree, at("P3"), at("P4")), "left");
        assert_eq!(relation(tree, at("P2"), at("P4")), "above");
        assert_eq!(relation(tree, at("P1"), node_of(&dock, is(|| Tab::Browser))), "left");
        // Fewer plots: no empty cells.
        assert_eq!(leaves(&workspace_layout(Workspace::Plots, plots(2), &[])).len(), 2);
        assert_eq!(dock.iter_leaves().filter(|(_, l)| l.tabs().is_empty()).count(), 0);
    }
}
