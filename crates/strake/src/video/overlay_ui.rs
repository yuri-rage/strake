//! The overlay's controls: the Overlay menu (show it, the HUD, editing, layouts), and editing
//! the layout on the video itself.
//!
//! Editing is a mode the user turns on, so the video carries no controls otherwise. While
//! editing, a panel beside the video lists the widgets in drawing order (the front at the
//! top, the HUD always at the bottom) and sets up the one selected. On the video, widgets are
//! moved by dragging, resized by their handles, and snap to the picture's edges, its center,
//! the broadcast safe areas and each other, with a guide line showing what they snapped to
//! (snap-dragging: Bier and Stone, SIGGRAPH 1986). Every change can be undone.

use super::overlay::{self, clamp_rect, within, Align, GraphSeries, Grid, Item, Kind, Widget, KINDS, MIN_SIZE};
use super::{script, webtools};
use crate::state::{AppState, FieldDrag};
use egui::{
    pos2, vec2, Color32, CursorIcon, Key, KeyboardShortcut, Modifiers, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

/// How near (points on screen) an edge must come to a guide to snap to it.
const SNAP_PX: f32 = 6.0;
/// Undo steps kept.
const UNDO_STEPS: usize = 100;

/// The layout as undo keeps it: the HUD shown, the picture's grid, and the widgets.
type Snapshot = (bool, Grid, Vec<Widget>);

/// Editing's state, kept by the Video pane.
#[derive(Default)]
pub struct EditState {
    pub on: bool,
    /// The groups entered, each in the one before: editing is of the widgets in the last.
    /// Empty for the picture itself. The numbers below are of widgets in it.
    pub inside: Vec<usize>,
    pub selected: Option<usize>,
    /// Others selected with it (Shift+click).
    also: Vec<usize>,
    /// The script editor is open: for the script selected.
    pub script: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The layout as last recorded: a change from it is a step to undo.
    baseline: Option<Snapshot>,
    drag: Option<Drag>,
}

impl EditState {
    /// Steps to undo and to redo.
    pub fn steps(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    /// Select `i` alone, or nothing.
    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i;
        self.also.clear();
    }

    /// Select these, the last of them first in line.
    fn select_all(&mut self, mut sel: Vec<usize>) {
        self.selected = sel.pop();
        self.also = sel;
    }

    /// Add `i` to the selection, or take it out.
    fn toggle(&mut self, i: usize) {
        let mut sel = self.selection();
        match sel.iter().position(|&s| s == i) {
            Some(k) => {
                sel.remove(k);
            }
            None => sel.push(i),
        }
        self.select_all(sel);
    }

    /// What is selected, back to front.
    pub fn selection(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.also.iter().copied().chain(self.selected).collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Go to the widgets in the group `path` leads to (the picture's own for none), with
    /// none of them selected.
    pub fn enter(&mut self, path: Vec<usize>) {
        self.inside = path;
        self.select(None);
        // A drag under way was of a widget elsewhere.
        self.drag = None;
    }

    /// Stop editing.
    pub fn stop(&mut self) {
        self.on = false;
        self.script = false;
        self.enter(Vec::new());
    }
}

/// Leave groups that are no longer there (undone, or hidden), and deselect widgets that
/// aren't.
fn settle(st: &mut AppState) {
    let (all, e) = (&st.settings.video_overlay.widgets, &mut st.video.edit);
    while overlay::list(all, &e.inside).is_none() {
        let mut path = std::mem::take(&mut e.inside);
        path.pop();
        e.enter(path);
    }
    let n = overlay::list(all, &e.inside).map_or(0, <[Widget]>::len);
    let mut sel = e.selection();
    if sel.last().is_some_and(|&i| i >= n) {
        sel.retain(|&i| i < n);
        e.select_all(sel);
    }
}

/// The widgets being edited: the picture's, or those of the group entered.
fn current(st: &mut AppState) -> &mut Vec<Widget> {
    settle(st);
    let all = &mut st.settings.video_overlay.widgets;
    // (settled: the path leads somewhere)
    if overlay::list(all, &st.video.edit.inside).is_none() {
        return all;
    }
    overlay::list_mut(all, &st.video.edit.inside).expect("the group entered")
}

/// The box of the group entered, as a place on the picture (all of it, if none is).
fn current_box(st: &AppState) -> [f32; 4] {
    let r = overlay::area(&st.settings.video_overlay.widgets, &st.video.edit.inside, unit());
    [r.min.x, r.min.y, r.width(), r.height()]
}

fn unit() -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0))
}

/// Whether what is being edited snaps to its grid.
pub fn grid_on(st: &AppState) -> bool {
    let o = &st.settings.video_overlay;
    let group = st.video.edit.inside.split_last().and_then(|(&i, outer)| overlay::list(&o.widgets, outer)?.get(i));
    match group.map(|w| &w.kind) {
        Some(Kind::Group { grid, .. }) => grid.on,
        _ => o.grid.on,
    }
}

/// Snap what is being edited to its grid, or stop. Turned on, it is to be used: the layout
/// opens for editing.
pub fn toggle_grid(st: &mut AppState) {
    let g = current_grid(st);
    g.on ^= true;
    if g.on {
        set_editing(st, true);
    }
}

/// The grid of what is being edited: the picture's, or the group's own.
fn current_grid(st: &mut AppState) -> &mut Grid {
    settle(st);
    let o = &mut st.settings.video_overlay;
    if let Some((&last, outer)) = st.video.edit.inside.split_last() {
        if let Some(Kind::Group { grid, .. }) =
            overlay::list_mut(&mut o.widgets, outer).and_then(|ws| ws.get_mut(last)).map(|w| &mut w.kind)
        {
            return grid;
        }
    }
    &mut o.grid
}

/// Widgets being moved (no handle), or one resized by a handle: which sides move, -1 for the
/// left or top, 1 for the right or bottom, 0 for neither.
#[derive(Clone)]
struct Drag {
    /// Each widget moved, and where it was.
    items: Vec<(usize, [f32; 4])>,
    handle: Option<(i8, i8)>,
    /// The box around them all, at the start: what is moved and snapped.
    start: [f32; 4],
    from: Pos2,
}

/// What to do to a widget, from a menu, a key or the panel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Front,
    Forward,
    Backward,
    Back,
    Duplicate,
    /// Put into a new group.
    Group,
    /// Take a group's widgets out of it.
    Ungroup,
    Hide,
    Delete,
}

/// Apply `op` to widget `i`; the selection follows it. `None` selected after a delete.
pub fn apply(widgets: &mut Vec<Widget>, i: usize, op: Op) -> Option<usize> {
    if i >= widgets.len() {
        return None;
    }
    let last = widgets.len() - 1;
    let to = |widgets: &mut Vec<Widget>, j: usize| {
        let w = widgets.remove(i);
        widgets.insert(j, w);
        Some(j)
    };
    match op {
        Op::Front => to(widgets, last),
        Op::Back => to(widgets, 0),
        Op::Forward => to(widgets, (i + 1).min(last)),
        Op::Backward => to(widgets, i.saturating_sub(1)),
        Op::Duplicate => {
            let mut w = widgets[i].clone();
            w.rect[0] = (w.rect[0] + 0.03).min(1.0 - w.rect[2]);
            w.rect[1] = (w.rect[1] + 0.03).min(1.0 - w.rect[3]);
            widgets.insert(i + 1, w);
            Some(i + 1)
        }
        Op::Group | Op::Ungroup => apply_all(widgets, &[i], op).last().copied(),
        Op::Hide => {
            widgets[i].shown = false;
            None
        }
        Op::Delete => {
            widgets.remove(i);
            None
        }
    }
}

/// Apply `op` to the widgets `sel` (back to front): what is selected after it. The order of
/// several isn't changed.
pub fn apply_all(widgets: &mut Vec<Widget>, sel: &[usize], op: Op) -> Vec<usize> {
    let mut sel = sel.to_vec();
    sel.retain(|&i| i < widgets.len());
    let Some(&front) = sel.last() else { return sel };
    match op {
        Op::Group => {
            // Where the front one was, so it stays over what they were over.
            let rect = clamp_rect(overlay::union(sel.iter().map(|&i| widgets[i].rect)));
            let mut inner: Vec<Widget> = sel.iter().rev().map(|&i| widgets.remove(i)).collect();
            inner.reverse();
            for w in &mut inner {
                w.rect = overlay::into_box(w.rect, rect);
            }
            let at = front + 1 - inner.len();
            let mut g = overlay::new_widget(overlay::GROUP);
            g.rect = rect;
            if let Kind::Group { widgets, .. } = &mut g.kind {
                *widgets = inner;
            }
            widgets.insert(at, g);
            vec![at]
        }
        Op::Ungroup => {
            if sel.len() != 1 || !matches!(widgets[front].kind, Kind::Group { .. }) {
                return sel;
            }
            let g = widgets.remove(front);
            let Kind::Group { widgets: inner, .. } = g.kind else { return Vec::new() };
            let n = inner.len();
            let out = inner.into_iter().map(|mut w| {
                w.rect = overlay::out_of_box(w.rect, g.rect);
                // A hidden group's widgets stay hidden.
                w.shown &= g.shown;
                w
            });
            widgets.splice(front..front, out);
            (front..front + n).filter(|&i| widgets[i].shown).collect()
        }
        Op::Duplicate => {
            // Each copy moves those in front of it along by one.
            sel.iter().enumerate().filter_map(|(k, &i)| apply(widgets, i + k, op)).collect()
        }
        Op::Hide | Op::Delete => {
            for &i in sel.iter().rev() {
                apply(widgets, i, op);
            }
            Vec::new()
        }
        _ if sel.len() == 1 => apply(widgets, front, op).into_iter().collect(),
        _ => sel,
    }
}

/// Where a moved or resized box snaps: its new place, and the guides it lines up with
/// (fractions of the video across and down).
#[derive(Debug, PartialEq)]
pub struct Snapped {
    pub rect: [f32; 4],
    pub guides_x: Vec<f32>,
    pub guides_y: Vec<f32>,
}

/// The lines a box can snap to across (or down), and how near it must come, `tol` unless
/// there is a grid. With `grid` on, its lines alone, from any distance, so a box always
/// lands on it; otherwise the picture's edges and center, the safe areas' edges, and the
/// other widgets' edges and centers.
fn guides(others: &[[f32; 4]], grid: Grid, axis: usize, tol: f32) -> (Vec<f32>, f32) {
    if grid.on {
        return (grid.lines(axis).collect(), f32::INFINITY);
    }
    let (a, g) = (overlay::ACTION_SAFE, overlay::GRAPHICS_SAFE);
    let mut v = vec![0.0, a, g, 0.5, 1.0 - g, 1.0 - a, 1.0];
    for r in others {
        v.extend([r[axis], r[axis] + r[axis + 2] / 2.0, r[axis] + r[axis + 2]]);
    }
    (v, tol)
}

/// The guide nearest one of `edges`, within `tol`: (how far to move, the guide).
fn nearest(edges: &[f32], guides: &[f32], tol: f32) -> Option<(f32, f32)> {
    let mut best: Option<(f32, f32)> = None;
    for &e in edges {
        for &g in guides {
            let d = g - e;
            if d.abs() <= tol && best.is_none_or(|(b, _)| d.abs() < b.abs()) {
                best = Some((d, g));
            }
        }
    }
    best
}

/// `r` moved: snapped by its edges or center (its edges alone to a grid), each way, to the
/// nearest guide within `tol`.
pub fn snap_move(r: [f32; 4], others: &[[f32; 4]], grid: Grid, tol: Vec2) -> Snapped {
    let mut out = Snapped { rect: r, guides_x: Vec::new(), guides_y: Vec::new() };
    for (axis, t) in [(0, tol.x), (1, tol.y)] {
        let edges = [r[axis], r[axis] + r[axis + 2], r[axis] + r[axis + 2] / 2.0];
        let (guides, t) = guides(others, grid, axis, t);
        if let Some((d, g)) = nearest(&edges[..if grid.on { 2 } else { 3 }], &guides, t) {
            out.rect[axis] += d;
            if axis == 0 { &mut out.guides_x } else { &mut out.guides_y }.push(g);
        }
    }
    out
}

/// `r` resized by `handle`: the sides that move snap to the nearest guide within `tol`.
pub fn snap_resize(r: [f32; 4], handle: (i8, i8), others: &[[f32; 4]], grid: Grid, tol: Vec2) -> Snapped {
    let mut out = Snapped { rect: r, guides_x: Vec::new(), guides_y: Vec::new() };
    for (axis, side, t) in [(0, handle.0, tol.x), (1, handle.1, tol.y)] {
        let (lo, hi) = (r[axis], r[axis] + r[axis + 2]);
        let edge = match side {
            -1 => lo,
            1 => hi,
            _ => continue,
        };
        let (mut guides, t) = guides(others, grid, axis, t);
        // Not one that would leave the box too small, or inside out.
        guides.retain(|g| if side < 0 { hi - g } else { g - lo } >= MIN_SIZE);
        if let Some((d, g)) = nearest(&[edge], &guides, t) {
            let (lo, hi) = if side < 0 { (lo + d, hi) } else { (lo, hi + d) };
            out.rect[axis] = lo;
            out.rect[axis + 2] = hi - lo;
            if axis == 0 { &mut out.guides_x } else { &mut out.guides_y }.push(g);
        }
    }
    out
}

/// The Overlay menu.
pub fn menu(ui: &mut Ui, st: &mut AppState) {
    let o = &mut st.settings.video_overlay;
    ui.checkbox(&mut o.on, "Show the overlay")
        .on_hover_text("Draw the HUD and the widgets over the video, and in exports");
    ui.add_enabled_ui(o.on, |ui| {
        ui.checkbox(&mut o.hud, "HUD").on_hover_text("The HUD's symbology over the whole picture, under the widgets");
    });
    let editing = st.video.edit.on;
    if ui
        .selectable_label(editing, "Edit layout")
        .on_hover_text("Add, move, resize and set up the widgets on the video (Esc ends it)")
        .clicked()
    {
        set_editing(st, !editing);
        ui.close();
    }
    ui.menu_button("Start from", |ui| preset_items(ui, st)).response.on_hover_text("A ready-made layout, to adjust");
    ui.separator();
    if ui
        .button("Save layout…")
        .on_hover_text("Save the HUD setting and the widgets, as a file to load later")
        .clicked()
    {
        save_layout(st);
        ui.close();
    }
    if ui
        .button("Save for WebTools…")
        .on_hover_text("Save a layout ArduPilot's Video Overlay WebTool can open, with the widgets it has a match for")
        .clicked()
    {
        save_for_webtools(st);
        ui.close();
    }
    if ui
        .button("Load layout…")
        .on_hover_text("Replace the layout with a saved one: Strake's, or one from ArduPilot's Video Overlay WebTool")
        .clicked()
    {
        load_layout(st);
        ui.close();
    }
    ui.separator();
    ui.label(RichText::new("HUD symbology (as the HUD pane's)").weak());
    crate::hud::symbology_items(ui, &mut st.settings.hud);
}

fn preset_items(ui: &mut Ui, st: &mut AppState) {
    for (k, (name, what, _, _)) in overlay::presets().iter().enumerate() {
        if ui.button(*name).on_hover_text(*what).clicked() {
            apply_preset(st, k);
            ui.close();
        }
    }
}

/// Replace the layout with preset `k` (undoable), and show it.
pub fn apply_preset(st: &mut AppState, k: usize) {
    let Some((name, _, hud, mut widgets)) = overlay::presets().into_iter().nth(k) else { return };
    if let Some(l) = st.current_log() {
        overlay::fit_to_log(&mut widgets, &l.log);
    }
    let o = &mut st.settings.video_overlay;
    (o.on, o.hud, o.widgets) = (true, hud, widgets);
    st.video.edit.enter(Vec::new());
    st.notices.push((format!("Overlay layout: {name} (Edit layout → Undo brings back the one before)"), false));
}

/// One item per kind of widget; choosing one adds it.
fn add_items(ui: &mut Ui, st: &mut AppState) {
    for (k, (name, what)) in KINDS.iter().enumerate() {
        if ui.button(*name).on_hover_text(*what).clicked() {
            add(st, k);
            ui.close();
        }
    }
}

/// Add a widget of kind `k` (moved along if one is already there) to the group entered, if
/// any, show the overlay, and edit the new widget. A new group is entered, to be filled.
pub fn add(st: &mut AppState, k: usize) {
    let mut w = overlay::new_widget(k);
    allow_own(st, &w.kind);
    if let Some(l) = st.current_log() {
        overlay::fit_to_log(std::slice::from_mut(&mut w), &l.log);
    }
    push(st, w);
}

/// Allow the scripts of a widget Strake made itself.
fn allow_own(st: &mut AppState, k: &Kind) {
    for c in k.scripts(true) {
        st.settings.overlay_scripts.allow(c);
    }
}

/// Allow `code`, which the user has just made of `was` in the editor, in the layout already.
/// `was` is forgotten if nothing uses it (each key typed makes another script), and the
/// layout's others are kept before older ones.
fn allow_edit(st: &mut AppState, was: &str, code: &str) {
    let (e, now) = (&st.video.edit, &st.settings.video_overlay.widgets);
    let ok = &mut st.settings.overlay_scripts;
    let kept = e.undo.iter().chain(&e.redo).chain(&e.baseline).map(|s| &s.2);
    if !kept.chain([now]).flatten().any(|w| w.kind.scripts(true).contains(&was)) {
        ok.forget(was);
    }
    for c in now.iter().flat_map(|w| w.kind.scripts(true)) {
        if ok.has(c) {
            ok.allow(c);
        }
    }
    ok.allow(code);
}

/// Add `w`, placed as on the picture, to what is being edited.
fn push(st: &mut AppState, mut w: Widget) {
    settle(st);
    w.rect = overlay::into_box(w.rect, current_box(st));
    let group = matches!(w.kind, Kind::Group { .. });
    let widgets = current(st);
    while widgets.iter().any(|x| x.shown && x.rect[..2] == w.rect[..2]) && w.rect[1] + w.rect[3] + 0.03 <= 1.0 {
        w.rect[1] += 0.03;
    }
    widgets.push(w);
    let i = widgets.len() - 1;
    st.settings.video_overlay.on = true;
    let e = &mut st.video.edit;
    e.on = true;
    if group {
        let mut path = e.inside.clone();
        path.push(i);
        e.enter(path);
    } else {
        e.select(Some(i));
    }
}

/// `op` on what is selected, in what is being edited.
pub fn act(st: &mut AppState, op: Op) {
    settle(st);
    let sel = st.video.edit.selection();
    let sel = apply_all(current(st), &sel, op);
    let e = &mut st.video.edit;
    e.select_all(sel);
    // The widgets' numbers changed: a drag under way would move another one.
    e.drag = None;
}

/// Open the editor on the picture's script `i`.
pub fn edit_script(st: &mut AppState, i: usize) {
    set_editing(st, true);
    if let Some(w) = st.settings.video_overlay.widgets.get_mut(i) {
        w.shown = true;
    }
    st.video.edit.enter(Vec::new());
    st.video.edit.select(Some(i));
    st.video.edit.script = true;
}

/// Edit the widgets in the picture's group `i`.
pub fn enter_group(st: &mut AppState, i: usize) {
    set_editing(st, true);
    if let Some(w) = st.settings.video_overlay.widgets.get_mut(i) {
        w.shown = true;
    }
    st.video.edit.enter(vec![i]);
}

/// Start or stop editing the layout (editing shows the overlay).
pub fn set_editing(st: &mut AppState, on: bool) {
    if on {
        st.video.edit.on = true;
        st.video.edit.drag = None;
        st.settings.video_overlay.on = true;
    } else {
        st.video.edit.stop();
    }
}

/// Record a change to the layout as a step to undo, once it is finished (not while a widget
/// is dragged or a field typed in).
pub fn track_changes(ctx: &egui::Context, st: &mut AppState) {
    let o = &st.settings.video_overlay;
    let e = &mut st.video.edit;
    let busy = e.drag.is_some() || ctx.text_edit_focused() || ctx.input(|i| i.pointer.any_down());
    match &e.baseline {
        None => e.baseline = Some((o.hud, o.grid, o.widgets.clone())),
        Some((hud, grid, widgets)) if !busy && (*hud != o.hud || *grid != o.grid || *widgets != o.widgets) => {
            let before = e.baseline.replace((o.hud, o.grid, o.widgets.clone())).expect("a baseline");
            e.undo.push(before);
            if e.undo.len() > UNDO_STEPS {
                e.undo.remove(0);
            }
            e.redo.clear();
        }
        Some(_) => {}
    }
}

fn undo(st: &mut AppState, redo: bool) {
    let o = &mut st.settings.video_overlay;
    let e = &mut st.video.edit;
    let (from, to) = if redo { (&mut e.redo, &mut e.undo) } else { (&mut e.undo, &mut e.redo) };
    let Some((hud, grid, widgets)) = from.pop() else { return };
    // A drag under way could be of another widget now.
    e.drag = None;
    to.push((o.hud, o.grid, std::mem::replace(&mut o.widgets, widgets.clone())));
    (o.hud, o.grid) = (hud, grid);
    e.baseline = Some((hud, grid, widgets));
    settle(st);
}

/// A field dragged from Fields over the video, `video` shown at: dropped on a graph, it
/// becomes a line of it; elsewhere, a Value widget where it was dropped.
pub fn field_drop(ui: &mut Ui, video: Rect, st: &mut AppState) {
    let r = ui.interact(video, ui.scope_id().with("overlay field drop"), Sense::hover());
    let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| video.contains(*p)) else { return };
    let at = ((pos - video.min) / video.size()).to_pos2();
    let graph = overlay::find_at(&st.settings.video_overlay.widgets, unit(), at, &|k| matches!(k, Kind::Graph { .. }));
    if let Some(p) = r.dnd_hover_payload::<FieldDrag>() {
        let accent = ui.visuals().selection.stroke.color;
        let what = if graph.is_some() { "add it to this graph" } else { "show its value here" };
        ui.painter().rect_stroke(video.shrink(1.0), 0.0, Stroke::new(2.0, accent), egui::StrokeKind::Inside);
        let g = ui.painter().layout_no_wrap(
            format!("Drop {} to {what}", p.expr),
            egui::FontId::proportional(13.0),
            Color32::WHITE,
        );
        let tag = Rect::from_min_size(pos + vec2(14.0, 14.0), g.size() + vec2(10.0, 6.0));
        ui.painter().rect_filled(tag, 3.0, accent);
        ui.painter().galley(tag.min + vec2(5.0, 3.0), g, Color32::WHITE);
    }
    if let Some(p) = r.dnd_release_payload::<FieldDrag>() {
        match graph {
            Some(mut path) => {
                let i = path.pop().expect("a graph");
                st.video.edit.enter(path);
                if let Some(Kind::Graph { series, .. }) = current(st).get_mut(i).map(|w| &mut w.kind) {
                    let color = overlay::GRAPH_COLORS[series.len() % overlay::GRAPH_COLORS.len()];
                    series.push(GraphSeries { expr: p.expr.clone(), color });
                }
                st.settings.video_overlay.on = true;
                st.video.edit.select(Some(i));
                st.video.edit.on = true;
            }
            None => {
                // Dropped outside the group being edited: on the picture.
                let [x, y, w, h] = current_box(st);
                if !Rect::from_min_size(pos2(x, y), vec2(w, h)).contains(at) {
                    st.video.edit.enter(Vec::new());
                }
                push(st, overlay::dropped_value(&p.expr, at));
            }
        }
    }
}

/// Editing on the video shown in `video`: every widget's outline, the selected one's
/// handles, moving and resizing with snapping, a menu on right-click, and the keys. In a
/// group (double-click one to enter it), the same for its widgets, in its box.
pub fn edit(ui: &mut Ui, picture: Rect, st: &mut AppState) {
    settle(st);
    // What is being edited: the picture, or the box of the group entered.
    let inside = st.video.edit.inside.clone();
    let video = overlay::area(&st.settings.video_overlay.widgets, &inside, picture);
    let id = ui.scope_id().with(("overlay edit", &inside));
    let size = video.size().max(vec2(1.0, 1.0));
    let tol = vec2(SNAP_PX, SNAP_PX) / size;
    let accent = ui.visuals().selection.stroke.color;
    let painter = ui.painter_at(picture);
    let grid = *current_grid(st);
    if grid.on {
        let line = Stroke::new(1.0, Color32::from_white_alpha(28));
        for x in grid.lines(0) {
            painter.vline(video.left() + x * size.x, video.y_range(), line);
        }
        for y in grid.lines(1) {
            painter.hline(video.x_range(), video.top() + y * size.y, line);
        }
    }
    if inside.is_empty() {
        // The graphics-safe area, faint.
        let safe = video.shrink2(size * overlay::GRAPHICS_SAFE);
        painter.rect_stroke(safe, 0.0, Stroke::new(1.0, Color32::from_white_alpha(40)), egui::StrokeKind::Middle);
    } else {
        // The group's box, dashed, for the picture it stands in for.
        let c = [video.left_top(), video.right_top(), video.right_bottom(), video.left_bottom(), video.left_top()];
        painter.extend(egui::Shape::dashed_line(&c, Stroke::new(1.5, accent), 6.0, 4.0));
    }
    let bg = ui.interact(picture, id.with("video"), Sense::click());
    if bg.clicked() {
        if bg.interact_pointer_pos().is_some_and(|p| !video.contains(p)) {
            leave_group(st);
            return;
        }
        st.video.edit.select(None);
    }
    let mut op: Option<Op> = None;
    let mut enter = None;
    let pointer = ui.ctx().pointer_interact_pos();
    let widgets = overlay::list(&st.settings.video_overlay.widgets, &inside).unwrap_or_default();
    let mut hovered = None;
    let e = &mut st.video.edit;
    for (i, w) in widgets.iter().enumerate() {
        if !w.shown {
            continue;
        }
        let (r, title) = (w.rect_in(video), w.title());
        let is_group = matches!(w.kind, Kind::Group { .. });
        let body = ui.interact(r, id.with(("widget", i)), Sense::click_and_drag());
        body.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Overlay {title}")));
        if body.hovered() {
            hovered = Some(i);
        }
        if body.double_clicked() && is_group {
            enter = Some(i);
        } else if body.clicked() {
            if ui.input(|inp| inp.modifiers.shift) {
                e.toggle(i);
            } else {
                e.select(Some(i));
            }
        } else if (body.drag_started() || body.secondary_clicked()) && !e.selection().contains(&i) {
            // (one of several selected: they are moved, and the menu is for them, together)
            e.select(Some(i));
        }
        if body.drag_started() {
            let from = ui.input(|inp| inp.pointer.press_origin()).or(pointer).unwrap_or(r.center());
            let items: Vec<_> =
                e.selection().into_iter().filter_map(|i| Some((i, widgets.get(i).filter(|w| w.shown)?.rect))).collect();
            let start = overlay::union(items.iter().map(|x| x.1));
            e.drag = Some(Drag { items, handle: None, start, from });
        }
        let several = e.selection().len() > 1;
        body.context_menu(|ui| {
            if is_group && !several && ui.button("Edit its widgets").clicked() {
                enter = Some(i);
                ui.close();
            }
            for (label, o) in [
                ("Bring to front", Op::Front),
                ("Bring forward", Op::Forward),
                ("Send backward", Op::Backward),
                ("Send to back", Op::Back),
                ("Duplicate", Op::Duplicate),
                ("Group", Op::Group),
                ("Ungroup", Op::Ungroup),
                ("Hide", Op::Hide),
                ("Delete", Op::Delete),
            ] {
                let offered = match o {
                    Op::Ungroup => is_group && !several,
                    Op::Front | Op::Forward | Op::Backward | Op::Back => !several,
                    _ => true,
                };
                if offered && ui.button(label).clicked() {
                    op = Some(o);
                    ui.close();
                }
            }
        });
    }
    // The selected widget's handles, over the bodies so they win.
    let handles = [(-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0)];
    let mut handle_rects = Vec::new();
    let one = e.selected.filter(|_| e.also.is_empty());
    if let Some((i, w)) = one.and_then(|i| Some((i, widgets.get(i).filter(|w| w.shown)?))) {
        let (r, title, rect) = (w.rect_in(video), w.title(), w.rect);
        for h in handles {
            let c = pos2(r.center().x + h.0 as f32 * r.width() / 2.0, r.center().y + h.1 as f32 * r.height() / 2.0);
            let hr = Rect::from_center_size(c, vec2(9.0, 9.0));
            let resp = ui.interact(hr.expand(3.0), id.with(("handle", i, h)), Sense::drag());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Resize {title}")));
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(match h {
                    (0, _) => CursorIcon::ResizeVertical,
                    (_, 0) => CursorIcon::ResizeHorizontal,
                    (a, b) if a == b => CursorIcon::ResizeNwSe,
                    _ => CursorIcon::ResizeNeSw,
                });
            }
            if resp.drag_started() {
                let from = ui.input(|inp| inp.pointer.press_origin()).or(pointer).unwrap_or(c);
                e.drag = Some(Drag { items: vec![(i, rect)], handle: Some(h), start: rect, from });
            }
            handle_rects.push(hr);
        }
    }
    // A drag in progress: the box from where it started, moved by the whole drag, snapped
    // (unless Alt is held), and kept inside the picture.
    let mut shown_guides = (Vec::new(), Vec::new());
    let released = ui.input(|i| i.pointer.any_released() || !i.pointer.any_down());
    if let (Some(d), Some(p)) = (e.drag.clone(), pointer) {
        let delta = (p - d.from) / size;
        let others: Vec<[f32; 4]> = widgets
            .iter()
            .enumerate()
            .filter(|(j, w)| w.shown && !d.items.iter().any(|(i, _)| i == j))
            .map(|(_, w)| w.rect)
            .collect();
        let free = ui.input(|i| i.modifiers.alt);
        let [x, y, w, h] = d.start;
        let rect = match d.handle {
            None => {
                let moved = clamp_rect([x + delta.x, y + delta.y, w, h]);
                if free {
                    moved
                } else {
                    let s = snap_move(moved, &others, grid, tol);
                    shown_guides = (s.guides_x, s.guides_y);
                    clamp_rect(s.rect)
                }
            }
            Some((hx, hy)) => {
                let (mut l, mut t, mut rr, mut b) = (x, y, x + w, y + h);
                match hx {
                    -1 => l = within(l + delta.x, 0.0, rr - MIN_SIZE),
                    1 => rr = within(rr + delta.x, l + MIN_SIZE, 1.0),
                    _ => {}
                }
                match hy {
                    -1 => t = within(t + delta.y, 0.0, b - MIN_SIZE),
                    1 => b = within(b + delta.y, t + MIN_SIZE, 1.0),
                    _ => {}
                }
                let resized = [l, t, rr - l, b - t];
                if free {
                    resized
                } else {
                    let s = snap_resize(resized, (hx, hy), &others, grid, tol);
                    shown_guides = (s.guides_x, s.guides_y);
                    clamp_rect(s.rect)
                }
            }
        };
        let widgets = current(st);
        for (i, was) in &d.items {
            if let Some(w) = widgets.get_mut(*i) {
                w.rect = match d.handle {
                    Some(_) => rect,
                    None => clamp_rect([was[0] + rect[0] - x, was[1] + rect[1] - y, was[2], was[3]]),
                };
            }
        }
        if d.handle.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    } else if hovered.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    // Ended with the button up, wherever the pointer is (or if it left the window).
    if released {
        st.video.edit.drag = None;
    }
    // Outlines: every widget faint (so an empty one can be found), the hovered one
    // brighter with its name, the selected one in the accent color with its handles.
    let sel = st.video.edit.selection();
    for (i, w) in current(st).iter().enumerate() {
        if !w.shown {
            continue;
        }
        let r = w.rect_in(video);
        let picked = sel.contains(&i);
        let (stroke, named) = if picked {
            (Stroke::new(2.0, accent), true)
        } else if hovered == Some(i) {
            (Stroke::new(1.0, Color32::from_white_alpha(200)), true)
        } else {
            (Stroke::new(1.0, Color32::from_white_alpha(70)), false)
        };
        painter.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Inside);
        if named {
            let g = painter.layout_no_wrap(w.title(), egui::FontId::proportional(11.0), Color32::WHITE);
            let tag = Rect::from_min_size(r.min - vec2(0.0, g.size().y + 2.0), g.size() + vec2(6.0, 2.0));
            let tag = tag.translate(vec2(0.0, (picture.top() - tag.top()).max(0.0)));
            painter.rect_filled(tag, 2.0, if picked { accent } else { Color32::from_black_alpha(190) });
            painter.galley(tag.min + vec2(3.0, 1.0), g, Color32::WHITE);
        }
    }
    for hr in &handle_rects {
        painter.rect_filled(*hr, 1.0, Color32::WHITE);
        painter.rect_stroke(*hr, 1.0, Stroke::new(1.0, accent), egui::StrokeKind::Inside);
    }
    let guide = Stroke::new(1.0, accent);
    for x in &shown_guides.0 {
        let x = video.left() + x * size.x;
        painter.line_segment([pos2(x, video.top()), pos2(x, video.bottom())], guide);
    }
    for y in &shown_guides.1 {
        let y = video.top() + y * size.y;
        painter.line_segment([pos2(video.left(), y), pos2(video.right(), y)], guide);
    }
    keys(ui, st, size, &mut op);
    if let Some(o) = op {
        act(st, o);
    } else if let Some(i) = enter {
        // (the widget of it that was clicked, selected)
        let at = pointer.map(|p| ((p - picture.min) / picture.size()).to_pos2());
        enter_in(st, i);
        let area = overlay::area(&st.settings.video_overlay.widgets, &st.video.edit.inside, unit());
        let hit = at.and_then(|at| overlay::find_at(current(st), area, at, &|_| true));
        st.video.edit.select(hit.map(|p| p[0]));
    }
}

/// Enter group `i` of what is being edited.
fn enter_in(st: &mut AppState, i: usize) {
    if let Some(w) = current(st).get_mut(i) {
        w.shown = true;
    }
    let mut path = st.video.edit.inside.clone();
    path.push(i);
    st.video.edit.enter(path);
}

/// Leave the group entered, for what it is in; it is selected there.
fn leave_group(st: &mut AppState) {
    let mut path = st.video.edit.inside.clone();
    let group = path.pop();
    st.video.edit.enter(path);
    st.video.edit.select(group);
}

/// Editing's shortcuts, as the tooltips write them (Ctrl on Windows and Linux, ⌘ on a Mac).
pub(crate) const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
pub(crate) const REDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
pub(crate) const REDO_Y: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
pub(crate) const TO_FRONT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::CloseBracket);
pub(crate) const FORWARD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::CloseBracket);
pub(crate) const BACKWARD: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::OpenBracket);
pub(crate) const TO_BACK: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::OpenBracket);
pub(crate) const DUPLICATE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);
pub(crate) const GROUP: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::G);
pub(crate) const UNGROUP: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::G);

/// Editing's keys, unless a field is being typed in, a menu or a dropdown is open, or a
/// dialog is up (as of last frame): theirs then.
fn keys(ui: &Ui, st: &mut AppState, size: Vec2, op: &mut Option<Op>) {
    let ctx = ui.ctx();
    if ctx.text_edit_focused() || ctx.any_popup_open() || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return;
    }
    // Shift first: a shortcut matches with Shift held too, so Ctrl+Z would take Ctrl+Shift+Z.
    let (redo_k, undo_k, redo_y) =
        ui.input_mut(|i| (i.consume_shortcut(&REDO), i.consume_shortcut(&UNDO), i.consume_shortcut(&REDO_Y)));
    if undo_k {
        undo(st, false);
    }
    if redo_k || redo_y {
        undo(st, true);
    }
    settle(st);
    let sel = st.video.edit.selection();
    if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        if !sel.is_empty() {
            st.video.edit.select(None);
        } else if !st.video.edit.inside.is_empty() {
            leave_group(st);
        } else {
            set_editing(st, false);
        }
        return;
    }
    if sel.is_empty() {
        return;
    }
    ui.input_mut(|inp| {
        let found = [
            (TO_FRONT, Op::Front),
            (TO_BACK, Op::Back),
            (FORWARD, Op::Forward),
            (BACKWARD, Op::Backward),
            (DUPLICATE, Op::Duplicate),
            (UNGROUP, Op::Ungroup),
            (GROUP, Op::Group),
            (KeyboardShortcut::new(Modifiers::NONE, Key::Delete), Op::Delete),
            (KeyboardShortcut::new(Modifiers::NONE, Key::Backspace), Op::Delete),
        ]
        .into_iter()
        .find(|(k, _)| inp.consume_shortcut(k));
        if let Some((_, o)) = found {
            *op = Some(o);
        }
    });
    // Arrows nudge a pixel's worth (ten with Shift).
    let mut d = Vec2::ZERO;
    ui.input_mut(|inp| {
        // (Shift first, as above)
        for (m, step) in [(Modifiers::SHIFT, 10.0), (Modifiers::NONE, 1.0)] {
            for (k, v) in [
                (Key::ArrowLeft, vec2(-1.0, 0.0)),
                (Key::ArrowRight, vec2(1.0, 0.0)),
                (Key::ArrowUp, vec2(0.0, -1.0)),
                (Key::ArrowDown, vec2(0.0, 1.0)),
            ] {
                if inp.consume_key(m, k) {
                    d += v * step;
                }
            }
        }
    });
    if d != Vec2::ZERO {
        // Moved together, as far as the first of them to reach an edge.
        let widgets = current(st);
        let [x, y, w, h] = overlay::union(sel.iter().map(|&i| widgets[i].rect));
        let to = clamp_rect([x + d.x / size.x, y + d.y / size.y, w, h]);
        for i in sel {
            let [wx, wy, ww, wh] = widgets[i].rect;
            widgets[i].rect = clamp_rect([wx + to[0] - x, wy + to[1] - y, ww, wh]);
        }
    }
}

/// The editing panel's top row, kept in view: Add, Undo, Redo, Done.
pub fn panel_header(ui: &mut Ui, st: &mut AppState) {
    ui.horizontal_wrapped(|ui| {
        crate::plot::toolbar_menu(ui, true, "Add", |ui| add_items(ui, st)).on_hover_text("Add a widget");
        let (can_undo, can_redo) = (!st.video.edit.undo.is_empty(), !st.video.edit.redo.is_empty());
        let key = |k| ui.ctx().format_shortcut(k);
        let (undo_tip, redo_tip) = (format!("Undo the last change ({})", key(&UNDO)), format!("Redo ({})", key(&REDO)));
        if ui.add_enabled(can_undo, egui::Button::new("Undo")).on_hover_text(undo_tip).clicked() {
            undo(st, false);
        }
        if ui.add_enabled(can_redo, egui::Button::new("Redo")).on_hover_text(redo_tip).clicked() {
            undo(st, true);
        }
        if ui.button("Done").on_hover_text("Stop editing (Esc)").clicked() {
            set_editing(st, false);
        }
    });
    if !st.video.edit.inside.is_empty() {
        let leave = ui.button("Leave the group").on_hover_text("Back to what the group is in (Esc)");
        if leave.clicked() {
            leave_group(st);
        }
    }
    grid_options(ui, current_grid(st));
}

/// The grid: on or off, and its columns and rows.
fn grid_options(ui: &mut Ui, g: &mut Grid) {
    ui.horizontal(|ui| {
        ui.checkbox(&mut g.on, "Snap to grid").on_hover_text(
            "Moved and resized widgets land on a grid, instead of snapping to the picture and each other (hold Alt \
             to place one freely)",
        );
        if g.on {
            ui.add(egui::DragValue::new(&mut g.columns).range(1..=Grid::MAX)).on_hover_text("Columns");
            ui.label("×");
            ui.add(egui::DragValue::new(&mut g.rows).range(1..=Grid::MAX)).on_hover_text("Rows");
        }
    });
}

/// The rest of the panel beside the video while editing: the layers, and the selected
/// widget's options.
pub fn panel(ui: &mut Ui, st: &mut AppState, src: Option<&overlay::Source>) {
    // The layers scroll on their own past a few, so the options below stay in view.
    egui::ScrollArea::vertical().id_salt("overlay layers").max_height(190.0).show(ui, |ui| layers(ui, st));
    ui.separator();
    let sel = st.video.edit.selection();
    match sel[..] {
        [] => {
            ui.label(
                RichText::new(
                    "Click a widget, here or on the video, to set it up. Drag widgets on the video to move them, and \
                     their handles to resize them; they snap to the edges, the center, the safe area and each other, \
                     or to the grid (hold Alt not to). Drop a field from Fields on the video to show its value, or on a graph to \
                     add it there. Shift+click selects several, to move or group together; double-click a group \
                     to edit the widgets in it.",
                )
                .weak(),
            );
        }
        [i] => {
            let mut op = None;
            let mut w = current(st)[i].clone();
            let is_group = matches!(w.kind, Kind::Group { .. });
            inspector(ui, &mut w, src, &mut op);
            if let Kind::Script { code, options, .. } = &mut w.kind {
                script_options(ui, st, code, options, src);
            }
            current(st)[i] = w;
            if let Some(o) = op {
                act(st, o);
            } else if is_group && ui.button("Edit its widgets").on_hover_text("Or double-click the group").clicked() {
                enter_in(st, i);
            }
        }
        _ => {
            ui.strong(format!("{} widgets selected", sel.len()));
            let mut op = None;
            ui.horizontal_wrapped(|ui| {
                for (label, o, key) in [
                    ("Group", Op::Group, Some(GROUP)),
                    ("Duplicate", Op::Duplicate, Some(DUPLICATE)),
                    ("Hide", Op::Hide, None),
                    ("Delete", Op::Delete, None),
                ] {
                    let b = ui.button(label);
                    let b = match key {
                        Some(k) => b.on_hover_text(ui.ctx().format_shortcut(&k)),
                        None => b,
                    };
                    if b.clicked() {
                        op = Some(o);
                    }
                }
            });
            if let Some(o) = op {
                act(st, o);
            }
        }
    }
}

/// A row of the layers list being dragged to another place.
#[derive(Clone, Copy)]
struct LayerDrag(usize);

/// The widgets in drawing order, the front at the top and the HUD always at the bottom:
/// each shown or hidden by its checkbox, selected by a click, and dragged to reorder.
fn layers(ui: &mut Ui, st: &mut AppState) {
    settle(st);
    let inside = st.video.edit.inside.clone();
    let of = inside.split_last().and_then(|(&g, outer)| {
        overlay::list(&st.settings.video_overlay.widgets, outer).and_then(|ws| ws.get(g)).map(Widget::title)
    });
    let of = of.map_or("Layers".to_string(), |g| format!("Layers of {g}"));
    ui.label(RichText::new(format!("{of} (the front at the top)")).weak());
    let n = current(st).len();
    let mut enter = None;
    let dragging = egui::DragAndDrop::payload::<LayerDrag>(ui.ctx()).map(|p| p.0);
    let released = ui.input(|i| i.pointer.any_released());
    let pointer = ui.ctx().pointer_hover_pos();
    let mut moved: Option<(usize, usize)> = None;
    let accent = ui.visuals().selection.stroke.color;
    for i in (0..n).rev() {
        let sel = st.video.edit.selection().contains(&i);
        let row = ui.horizontal(|ui| {
            let w = &mut current(st)[i];
            let is_group = matches!(w.kind, Kind::Group { .. });
            let title = w.title();
            let shown = w.shown;
            ui.checkbox(&mut w.shown, "")
                .on_hover_text("Shown")
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, shown, format!("Show {title}")));
            let lab = ui
                .add(egui::Button::selectable(sel, title).sense(Sense::click_and_drag()))
                .on_hover_text("Click to set it up; drag to put it in front of or behind others");
            if lab.double_clicked() && is_group {
                enter = Some(i);
            } else if lab.clicked() {
                if ui.input(|inp| inp.modifiers.shift) {
                    st.video.edit.toggle(i);
                } else {
                    st.video.edit.select(Some(i));
                }
            }
            lab.dnd_set_drag_payload(LayerDrag(i));
        });
        let r = row.response.rect;
        if let (Some(from), Some(p)) = (dragging, pointer) {
            if r.contains(p) && from != i {
                // Over the row's top half: in front of it; its bottom half: behind it.
                let in_front = p.y < r.center().y;
                let y = if in_front { r.top() } else { r.bottom() };
                ui.painter().hline(r.x_range(), y, Stroke::new(2.0, accent));
                if released {
                    moved = Some((from, if in_front { i + 1 } else { i }));
                }
            }
        }
    }
    if inside.is_empty() {
        let o = &mut st.settings.video_overlay;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(o.on, |ui| {
                ui.checkbox(&mut o.hud, "HUD")
                    .on_hover_text("The HUD's symbology over the whole picture, always under the widgets");
            });
            ui.label(RichText::new("under the widgets").weak());
        });
    }
    if let Some((from, to)) = moved.filter(|&(from, _)| from < n) {
        let widgets = current(st);
        let w = widgets.remove(from);
        let to = if to > from { to - 1 } else { to }.min(widgets.len());
        widgets.insert(to, w);
        st.video.edit.select(Some(to));
    } else if let Some(i) = enter {
        enter_in(st, i);
    }
}

/// A script's options, as controls; and its editor's button. A script not allowed to run
/// has none until it is: they are the script's own to say.
fn script_options(
    ui: &mut Ui,
    st: &mut AppState,
    code: &str,
    options: &mut script::Options,
    src: Option<&overlay::Source>,
) {
    ui.add_space(4.0);
    ui.label(RichText::new("Script").weak());
    if !st.settings.overlay_scripts.has(code) {
        ui.label("This script came with a layout, and hasn't run. Read it, then allow it if you trust it.");
        if ui.button("Review script…").clicked() {
            st.video.edit.script = true;
        }
        return;
    }
    if ui.button("Edit script…").on_hover_text("The script that draws it, in a window").clicked() {
        st.video.edit.script = true;
    }
    let program = script::program(code, options);
    for (name, given) in &program.options {
        let mut v = options.get(name).filter(|v| v.like(given)).unwrap_or(given).clone();
        let changed = ui
            .horizontal(|ui| match &mut v {
                script::Value::Yes(b) => ui.checkbox(b, name).changed(),
                script::Value::Number(n) => {
                    let l = ui.label(name);
                    ui.add(egui::DragValue::new(n).speed(0.1)).labelled_by(l.id).changed()
                }
                script::Value::Text(s) => {
                    let l = ui.label(name);
                    // A color, if it was given as one.
                    if let (Some(_), Some(mut c)) = (given.color(), script::Value::Text(s.clone()).color()) {
                        let r = ui.color_edit_button_srgb(&mut c).labelled_by(l.id);
                        *s = format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
                        return r.changed();
                    }
                    ui.add(egui::TextEdit::singleline(s).desired_width(180.0)).labelled_by(l.id).changed()
                }
            })
            .inner;
        if changed {
            if v == *given {
                options.remove(name);
            } else {
                options.insert(name.clone(), v);
            }
        }
    }
    if !options.is_empty() && ui.button("Reset options").on_hover_text("As the script gives them").clicked() {
        options.clear();
    }
    let err = ui.visuals().error_fg_color;
    if let Some(e) = program.problem() {
        ui.colored_label(err, e);
    }
    for f in &program.fields {
        if let Some(e) = src.and_then(|s| s.error(f)) {
            ui.colored_label(err, format!("{f}: {e}"));
        }
    }
}

/// The script editor, for the script selected: a window, so the video shows each change. A
/// script not allowed yet is shown to be read, with the button that allows it.
pub fn script_window(ctx: &egui::Context, st: &mut AppState) {
    if !st.video.edit.script {
        return;
    }
    settle(st);
    let one = if let [i] = st.video.edit.selection()[..] { Some((i, current(st)[i].clone())) } else { None };
    let Some((i, mut w)) = one.filter(|(_, w)| matches!(w.kind, Kind::Script { .. })) else {
        // Something else selected: closed, not to open again by itself.
        st.video.edit.script = false;
        return;
    };
    let title = w.title();
    let Kind::Script { name, code, options } = &mut w.kind else { return };
    let was = (name.clone(), code.clone(), options.clone());
    let allowed = st.settings.overlay_scripts.has(code);
    let (mut open, mut allow, mut example) = (true, false, false);
    egui::Window::new(format!("Script: {title}"))
        .id(egui::Id::unique("overlay script"))
        .open(&mut open)
        .default_size([600.0, 480.0])
        .show(ctx, |ui| {
            if allowed {
                ui.horizontal(|ui| {
                    crate::plot::toolbar_menu(ui, true, "Start from", |ui| {
                        for (n, what, c) in script::EXAMPLES {
                            if ui.button(n).on_hover_text(what).clicked() {
                                (*name, *code) = (n.into(), c.into());
                                options.clear();
                                example = true;
                                ui.close();
                            }
                        }
                    })
                    .on_hover_text("Replace the script with an example");
                    ui.label(RichText::new("The calls it can use are in the manual (3D view, HUD and video).").weak());
                });
                if let Some(e) = script::program(code, options).problem() {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
            } else {
                ui.label(
                    "This script came with a layout. It can read this log and draw in its box; it can't reach your \
                     files, the network or other programs. Allow it only if you trust where it came from.",
                );
                allow = ui.button("Allow this script to run").clicked();
            }
            ui.separator();
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                let edit = |t| egui::TextEdit::multiline(t).code_editor().desired_width(f32::INFINITY).desired_rows(24);
                let r = if allowed {
                    ui.add(edit(code).char_limit(script::MAX_CODE))
                } else {
                    // To read and copy, not to change.
                    let mut text = code.as_str();
                    ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY))
                };
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, "The script"));
            });
        });
    st.video.edit.script = open;
    // Allowed by the button, or changed here by the user's own hand.
    let changed = (&was.0, &was.1, &was.2) != (&*name, &*code, &*options);
    let code = code.clone();
    if example {
        if let Some(l) = st.current_log() {
            overlay::fit_to_log(std::slice::from_mut(&mut w), &l.log);
        }
    }
    // (an example picked again may read other fields now, for another log)
    if changed || example {
        current(st)[i] = w;
    }
    if allow {
        st.settings.overlay_scripts.allow(&code);
    } else if allowed && code != was.1 {
        allow_edit(st, &was.1, &code);
    }
}

/// The selected widget's options: its order first (in front of or behind the others), then
/// what it shows, how it looks and where it is.
fn inspector(ui: &mut Ui, w: &mut Widget, src: Option<&overlay::Source>, op: &mut Option<Op>) {
    ui.strong(w.title());
    ui.label(RichText::new(KINDS[w.kind.index()].1).weak());
    ui.horizontal_wrapped(|ui| {
        for (label, o, keys) in [
            ("To front", Op::Front, TO_FRONT),
            ("Forward", Op::Forward, FORWARD),
            ("Backward", Op::Backward, BACKWARD),
            ("To back", Op::Back, TO_BACK),
        ] {
            if ui.button(label).on_hover_text(ui.ctx().format_shortcut(&keys)).clicked() {
                *op = Some(o);
            }
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Duplicate").on_hover_text(ui.ctx().format_shortcut(&DUPLICATE)).clicked() {
            *op = Some(Op::Duplicate);
        }
        if matches!(w.kind, Kind::Group { .. })
            && ui.button("Ungroup").on_hover_text(ui.ctx().format_shortcut(&UNGROUP)).clicked()
        {
            *op = Some(Op::Ungroup);
        }
        if ui.button("Delete").on_hover_text("Delete").clicked() {
            *op = Some(Op::Delete);
        }
    });
    ui.separator();
    kind_options(ui, w, src);
    ui.add_space(4.0);
    ui.label(RichText::new("Look").weak());
    style_options(ui, w);
    ui.add_space(4.0);
    ui.label(RichText::new("Place, in percent of the picture (or of the group it is in)").weak());
    place_options(ui, w);
}

/// A labeled single-line field.
fn text_field(ui: &mut Ui, label: &str, text: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(180.0)).labelled_by(l.id);
    });
}

/// An expression's field, with why it can't be shown under it.
fn expr_field(ui: &mut Ui, label: &str, expr: &mut String, src: Option<&overlay::Source>) {
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.add(egui::TextEdit::singleline(expr).hint_text("GPS.Spd, or an expression").desired_width(180.0))
            .labelled_by(l.id)
            .on_hover_text("A field (MESSAGE.Field) or any expression the plots take");
    });
    if let Some(e) = src.and_then(|s| s.error(expr)) {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
}

fn kind_options(ui: &mut Ui, w: &mut Widget, src: Option<&overlay::Source>) {
    match &mut w.kind {
        Kind::Flight { item, label } => {
            ui.horizontal(|ui| {
                let l = ui.label("Shows");
                let before = *item;
                egui::ComboBox::from_id_salt("overlay flight item")
                    .selected_text(item.name())
                    .show_ui(ui, |ui| {
                        for it in Item::ALL {
                            ui.selectable_value(item, it, it.name());
                        }
                    })
                    .response
                    .labelled_by(l.id);
                // The label follows the item, unless it was changed from the item's own.
                if *item != before && (label.is_empty() || label == before.label()) {
                    *label = item.label().to_string();
                }
            });
            text_field(ui, "Label", label, "none");
        }
        Kind::Time => {
            ui.label(RichText::new("Written as the Time setting chooses (the status bar, or Preferences).").weak());
        }
        Kind::Battery | Kind::Map => {}
        Kind::Sticks { mode } => {
            ui.horizontal(|ui| {
                for m in crate::sticks::StickMode::ALL {
                    ui.radio_value(mode, m, m.label()).on_hover_text(m.describe());
                }
            });
        }
        Kind::Group { name, .. } | Kind::Script { name, .. } => text_field(ui, "Name", name, "none"),
        Kind::PlotValues => {
            ui.label(RichText::new("Click a plot to make it the active one.").weak());
        }
        Kind::Value { label, expr, decimals } => {
            text_field(ui, "Label", label, "none");
            expr_field(ui, "Value", expr, src);
            ui.horizontal(|ui| {
                let mut auto = decimals.is_none();
                if ui.checkbox(&mut auto, "Decimals as the plots").changed() {
                    *decimals = if auto { None } else { Some(1) };
                }
                if let Some(d) = decimals {
                    ui.add(egui::DragValue::new(d).range(0..=6)).on_hover_text("Decimal places");
                }
            });
        }
        Kind::Graph { title, series, seconds } => {
            text_field(ui, "Title", title, "none");
            ui.horizontal(|ui| {
                let l = ui.label("Shows the last");
                ui.add(egui::DragValue::new(seconds).range(1.0..=3600.0).speed(0.5).suffix(" s")).labelled_by(l.id);
            });
            let mut remove = None;
            for (k, s) in series.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let l = ui.label(format!("Line {}", k + 1));
                    ui.color_edit_button_srgb(&mut s.color).on_hover_text("The line's color");
                    ui.add(egui::TextEdit::singleline(&mut s.expr).hint_text("GPS.Spd").desired_width(130.0))
                        .labelled_by(l.id)
                        .on_hover_text("A field (MESSAGE.Field) or any expression the plots take");
                    if ui.small_button("×").on_hover_text("Remove this line").clicked() {
                        remove = Some(k);
                    }
                });
                if let Some(e) = src.and_then(|src| src.error(&s.expr)) {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
            }
            if let Some(k) = remove {
                series.remove(k);
            }
            if ui.button("Add a line").on_hover_text("Or drop a field from Fields on the graph").clicked() {
                let color = overlay::GRAPH_COLORS[series.len() % overlay::GRAPH_COLORS.len()];
                series.push(GraphSeries { expr: String::new(), color });
            }
        }
        Kind::Messages { lines, seconds } => {
            ui.horizontal(|ui| {
                let l = ui.label("Up to");
                ui.add(egui::DragValue::new(lines).range(1..=20).suffix(" lines")).labelled_by(l.id);
                let l = ui.label("from the last");
                ui.add(egui::DragValue::new(seconds).range(1.0..=600.0).suffix(" s")).labelled_by(l.id);
            });
        }
        Kind::Text { text } => {
            let l = ui.label("Text");
            ui.add(egui::TextEdit::multiline(text).desired_rows(2).desired_width(240.0))
                .labelled_by(l.id)
                .on_hover_text(
                    "{BARO.Alt} writes in a value, {BARO.Alt:1} with 1 decimal; any expression the plots take",
                );
            let errors: Vec<String> = overlay::template(text)
                .into_iter()
                .filter_map(|p| match p {
                    overlay::Part::Value { expr, .. } => {
                        src.and_then(|s| s.error(expr)).map(|e| format!("{expr}: {e}"))
                    }
                    overlay::Part::Text(_) => None,
                })
                .collect();
            for e in errors {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    }
}

fn style_options(ui: &mut Ui, w: &mut Widget) {
    ui.horizontal(|ui| {
        // Plot values are written in their series' colors.
        if !matches!(w.kind, Kind::PlotValues | Kind::Group { .. } | Kind::Script { .. }) {
            let mut own = w.color.is_some();
            if ui.checkbox(&mut own, "Color").on_hover_text("Off: near white").changed() {
                w.color = own.then_some([255, 214, 10]);
            }
            if let Some(c) = &mut w.color {
                ui.color_edit_button_srgb(c);
            }
        }
        ui.checkbox(&mut w.background, "Dark box").on_hover_text("A dark box behind it, so it reads over any picture");
    });
    if !matches!(w.kind, Kind::Map | Kind::Group { .. } | Kind::Script { .. } | Kind::Sticks { .. }) {
        ui.horizontal(|ui| {
            ui.label("Text");
            for a in Align::ALL {
                ui.radio_value(&mut w.align, a, a.label());
            }
        });
    }
}

/// Its place and size, in percent of the picture, for exact placement.
fn place_options(ui: &mut Ui, w: &mut Widget) {
    let mut pct = w.rect.map(|v| v * 100.0);
    let mut changed = false;
    egui::Grid::new("overlay place").num_columns(4).show(ui, |ui| {
        for (k, name) in ["Left", "Top", "Width", "Height"].iter().enumerate() {
            let l = ui.label(*name);
            let lo = if k >= 2 { MIN_SIZE * 100.0 } else { 0.0 };
            changed |= ui
                .add(egui::DragValue::new(&mut pct[k]).range(lo..=100.0).speed(0.2).max_decimals(1).suffix("%"))
                .labelled_by(l.id)
                .changed();
            if k % 2 == 1 {
                ui.end_row();
            }
        }
    });
    // Only when changed: the round trip through percent isn't exact.
    if changed {
        w.rect = clamp_rect(pct.map(|v| v / 100.0));
    }
}

/// A layout file: the HUD setting, the widgets, the grid, and what wrote them.
#[derive(serde::Serialize, serde::Deserialize)]
struct LayoutFile {
    strake_video_overlay: u32,
    #[serde(default = "yes")]
    hud: bool,
    widgets: serde_json::Value,
    #[serde(default)]
    grid: Grid,
}

fn yes() -> bool {
    true
}

pub fn save_layout(st: &mut AppState) {
    let Some(path) = crate::plot_export::save_dialog("video overlay", "Overlay layout", "json") else { return };
    let o = &st.settings.video_overlay;
    let r = serde_json::to_value(&o.widgets)
        .map(|widgets| LayoutFile { strake_video_overlay: 1, hud: o.hud, widgets, grid: o.grid })
        .and_then(|f| serde_json::to_string_pretty(&f))
        .map_err(|e| e.to_string())
        .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()));
    match r {
        Ok(()) => st.notices.push((format!("Overlay layout saved: {}", path.display()), false)),
        Err(e) => st.notices.push((format!("Couldn't save the overlay layout: {e}"), true)),
    }
}

/// Save the layout for WebTools' Video Overlay; the notice names what was left out or changed.
pub fn save_for_webtools(st: &mut AppState) {
    let log = st.current_log().map(|l| l.log.clone());
    let made = webtools::write(&st.settings.video_overlay, log.as_deref(), st.settings.clock);
    let (file, left) = match made {
        Ok(m) => m,
        Err(e) => {
            st.notices.push((format!("Nothing to save for WebTools: {e}"), true));
            return;
        }
    };
    let Some(path) = crate::plot_export::save_dialog("VideoOverlay", "WebTools overlay layout", "json") else { return };
    let r = serde_json::to_vec_pretty(&file)
        .map_err(|e| e.to_string())
        .and_then(|s| crate::util::write_atomic(&path, &s).map_err(|e| e.to_string()));
    st.notices.push(match r {
        Ok(()) if left.is_empty() => (format!("Saved for WebTools: {}", path.display()), false),
        Ok(()) => (
            format!(
                "Saved for WebTools: {}. Left out or changed, as WebTools has no match: {}.",
                path.display(),
                left.join(", ")
            ),
            false,
        ),
        Err(e) => (format!("Couldn't save the layout for WebTools: {e}"), true),
    });
}

pub fn load_layout(st: &mut AppState) {
    let Some(path) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
        .add_filter("Overlay layout", &["json"])
        .pick_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
    else {
        return;
    };
    if let Err(e) = open_layout(st, &path) {
        st.notices.push((format!("Couldn't load {}: {e}", path.display()), true));
    }
}

/// Open the layout file `path`: Strake's own, or one WebTools' Video Overlay saved.
fn open_layout(st: &mut AppState, path: &std::path::Path) -> Result<(), String> {
    let v = read_json(path)?;
    if webtools::is(&v) {
        return open_webtools(st, &v);
    }
    let layout = read_layout(v)?;
    let n = unallowed(st, &layout.widgets, true);
    if n > 0 {
        let (it, is) = if n == 1 { ("a script", "It doesn't") } else { ("scripts", "They don't") };
        st.notices.push((
            format!(
                "This layout has {it}. {is} run until you review and allow it: Edit layout, select the \
                         widget, Review script…"
            ),
            false,
        ));
    }
    st.settings.video_overlay = layout;
    st.video.edit.enter(Vec::new());
    Ok(())
}

/// Open what WebTools saved: a layout, or one widget to add to the layout there is. Its
/// widgets are Strake's own now, so their scripts are allowed; the notice names those that
/// couldn't be.
fn open_webtools(st: &mut AppState, v: &serde_json::Value) -> Result<(), String> {
    let (file, left) = webtools::read(v)?;
    let ready = |st: &mut AppState, widgets: &mut [Widget]| {
        for w in widgets.iter() {
            allow_own(st, &w.kind);
        }
        if let Some(l) = st.current_log() {
            overlay::fit_to_log(widgets, &l.log);
        }
    };
    let what = match file {
        webtools::File::Layout(mut layout) => {
            ready(st, &mut layout.widgets);
            st.settings.video_overlay = layout;
            st.video.edit.enter(Vec::new());
            "WebTools layout opened"
        }
        webtools::File::Widget(mut w) => {
            ready(st, std::slice::from_mut(&mut w));
            push(st, *w);
            "WebTools widget added"
        }
    };
    let note = match left.len() {
        0 => format!("{what}, with Strake's own widgets in place of WebTools'."),
        n => format!(
            "{what}. {n} of its widgets {} a script of someone's own, which Strake can't run. {} marked in place: {}.",
            if n == 1 { "is drawn by" } else { "are each drawn by" },
            if n == 1 { "It is" } else { "They are" },
            left.join(", ")
        ),
    };
    st.notices.push((note, false));
    Ok(())
}

fn read_json(path: &std::path::Path) -> Result<serde_json::Value, String> {
    let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&s).map_err(|e| format!("not an overlay layout ({e})"))
}

/// How many of `widgets`' scripts the user hasn't allowed to run; with `hidden`, those of
/// hidden widgets too.
pub fn unallowed(st: &AppState, widgets: &[Widget], hidden: bool) -> usize {
    let ok = &st.settings.overlay_scripts;
    let widgets = widgets.iter().filter(|w| hidden || w.shown);
    widgets.flat_map(|w| w.kind.scripts(hidden)).filter(|c| !ok.has(c)).count()
}

fn read_layout(v: serde_json::Value) -> Result<overlay::Settings, String> {
    let f: LayoutFile = serde_json::from_value(v).map_err(|e| format!("not an overlay layout ({e})"))?;
    if f.strake_video_overlay != 1 {
        return Err(format!("a layout of a later version ({}); this Strake reads version 1", f.strake_video_overlay));
    }
    // Read as the settings read them: widgets of kinds this version lacks are left out.
    let o: overlay::Settings = serde_json::from_value(serde_json::json!({ "widgets": f.widgets }))
        .map_err(|e| format!("not an overlay layout ({e})"))?;
    Ok(overlay::Settings { on: true, hud: f.hud, grid: f.grid, ..o })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_layout_loads() {
        let dir = std::env::temp_dir().join(format!("strake-overlay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layout.json");
        let widgets: Vec<Widget> = (0..KINDS.len()).map(overlay::new_widget).collect();
        let grid = Grid { on: true, columns: 16, rows: 9 };
        let file =
            LayoutFile { strake_video_overlay: 1, hud: false, widgets: serde_json::to_value(&widgets).unwrap(), grid };
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        assert_eq!(
            read_layout(read_json(&path).unwrap()).unwrap(),
            overlay::Settings { on: true, hud: false, widgets, grid }
        );
        std::fs::write(&path, "{\"something\": 1}").unwrap();
        assert!(read_layout(read_json(&path).unwrap()).unwrap_err().starts_with("not an overlay layout"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn names(ws: &[Widget]) -> Vec<String> {
        ws.iter().map(|w| w.title()).collect()
    }

    /// A widget deleted (Delete) while it is dragged: the drag ends with it, and the widget
    /// that takes its number stays where it is.
    #[test]
    fn deleting_a_dragged_widget_leaves_the_others() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), crate::state::Settings::default());
        st.settings.video_overlay.widgets = (0..3).map(overlay::new_widget).collect();
        let before = st.settings.video_overlay.widgets.clone();
        set_editing(&mut st, true);
        let video = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 450.0));
        let at = before[1].rect_in(video).center();
        let button = |pressed, pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let key = egui::Event::Key {
            key: Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let there = at + vec2(150.0, 90.0);
        let moved = |p| egui::Event::PointerMoved(p);
        for events in [
            vec![moved(at)],
            vec![moved(at)],
            vec![button(true, at)],
            vec![moved(there)],
            vec![moved(there)],
            vec![key],
            vec![moved(there + vec2(5.0, 5.0))],
            vec![button(false, there)],
        ] {
            let input = egui::RawInput { screen_rect: Some(video), events, ..Default::default() };
            ctx.run_ui(input, |ui| edit(ui, video, &mut st)).textures_delta.clear();
        }
        assert_eq!(st.settings.video_overlay.widgets, [before[0].clone(), before[2].clone()]);
    }

    /// Order: to the front and back, a step forward and back; the selection follows.
    #[test]
    fn widgets_move_in_front_and_behind() {
        let mut ws: Vec<Widget> = (0..4).map(overlay::new_widget).collect();
        let n0 = names(&ws);
        assert_eq!(apply(&mut ws, 0, Op::Front), Some(3));
        assert_eq!(names(&ws), [n0[1].clone(), n0[2].clone(), n0[3].clone(), n0[0].clone()]);
        assert_eq!(apply(&mut ws, 3, Op::Back), Some(0));
        assert_eq!(names(&ws), n0);
        assert_eq!(apply(&mut ws, 1, Op::Forward), Some(2));
        assert_eq!(apply(&mut ws, 2, Op::Backward), Some(1));
        assert_eq!(names(&ws), n0);
        assert_eq!(apply(&mut ws, 3, Op::Forward), Some(3), "the front stays the front");
        assert_eq!(apply(&mut ws, 1, Op::Duplicate), Some(2));
        assert_eq!(ws.len(), 5);
        assert_eq!(apply(&mut ws, 2, Op::Delete), None);
        assert_eq!(names(&ws), n0);
    }

    /// A box moved near the center snaps its center there; near another's edge, its edge;
    /// a resized box snaps only the side that moves. Beyond the tolerance, nothing snaps.
    #[test]
    fn boxes_snap_to_guides() {
        let tol = vec2(0.01, 0.01);
        let s = snap_move([0.396, 0.7, 0.2, 0.05], &[], Grid::default(), tol);
        assert!((s.rect[0] - 0.4).abs() < 1e-6, "centered: {:?}", s.rect);
        assert_eq!(s.guides_x, [0.5]);
        assert!(s.guides_y.is_empty());
        let other = [0.6, 0.2, 0.2, 0.1];
        let s = snap_move([0.1, 0.305, 0.2, 0.05], &[other], Grid::default(), tol);
        assert!((s.rect[1] - 0.3).abs() < 1e-6, "under the other: {:?}", s.rect);
        assert_eq!(s.guides_y, [0.3]);
        let s = snap_resize([0.1, 0.1, 0.843, 0.1], (1, 0), &[], Grid::default(), tol);
        assert!((s.rect[0] - 0.1).abs() < 1e-6 && (s.rect[2] - 0.85).abs() < 1e-6, "to the safe edge: {:?}", s.rect);
        assert_eq!(s.guides_x, [0.95]);
        let s = snap_move([0.37, 0.37, 0.2, 0.05], &[], Grid::default(), tol);
        assert_eq!(s.rect, [0.37, 0.37, 0.2, 0.05], "nothing near");
    }

    /// With the grid on, a box lands on the nearest grid line from any distance, by
    /// whichever edge is nearer, and is never resized to nothing.
    #[test]
    fn boxes_snap_to_the_grid() {
        let tol = vec2(0.01, 0.01);
        let grid = Grid { on: true, columns: 10, rows: 4 };
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
        // Its right edge is nearer a column than its left one, and its bottom nearer a row.
        let s = snap_move([0.33, 0.13, 0.25, 0.1], &[[0.34, 0.14, 0.1, 0.1]], grid, tol);
        assert!(near(s.rect, [0.35, 0.15, 0.25, 0.1]), "{:?}", s.rect);
        assert_eq!(s.guides_y, [0.25]);
        // A box as wide as the columns stays on them at both sides, up to the picture's edge.
        let s = snap_move([0.78, 0.7, 0.2, 0.25], &[], grid, tol);
        assert!(near(s.rect, [0.8, 0.75, 0.2, 0.25]), "{:?}", s.rect);
        let s = snap_resize([0.1, 0.25, 0.27, 0.3], (1, 1), &[], grid, tol);
        assert!(near(s.rect, [0.1, 0.25, 0.3, 0.25]), "{:?}", s.rect);
        // Dragged almost shut: the next line out, not the one it starts at.
        let s = snap_resize([0.1, 0.25, 0.02, 0.25], (1, 0), &[], grid, tol);
        assert!(near(s.rect, [0.1, 0.25, 0.1, 0.25]), "{:?}", s.rect);
        for g in [Grid { columns: 0, ..grid }, Grid { columns: 255, ..grid }] {
            assert!(g.lines(0).all(f32::is_finite) && g.lines(0).count() >= 2, "a layout file's odd grid");
        }
    }

    /// Grouped, widgets keep their places and take the front one's layer; ungrouped, they
    /// are as they were. Several are duplicated and deleted together.
    #[test]
    fn widgets_are_grouped_and_ungrouped() {
        let mut ws: Vec<Widget> = (0..5).map(overlay::new_widget).collect();
        let was = ws.clone();
        assert_eq!(apply_all(&mut ws, &[1, 3], Op::Group), [2]);
        assert_eq!(ws.len(), 4);
        assert_eq!(
            [&ws[0], &ws[1], &ws[3]].map(|w| w.title()),
            [&was[0], &was[2], &was[4]].map(|w| w.title()),
            "the group is where the front one was"
        );
        let Kind::Group { widgets, .. } = &ws[2].kind else { panic!("a group") };
        assert_eq!(names(widgets), names(&[was[1].clone(), was[3].clone()]));
        assert_eq!(apply_all(&mut ws, &[2], Op::Ungroup), [2, 3]);
        assert_eq!(names(&ws), names(&[0, 2, 1, 3, 4].map(|i| was[i].clone())));
        for (w, i) in [(&ws[2], 1), (&ws[3], 3)] {
            assert!(w.rect.iter().zip(was[i].rect).all(|(a, b)| (a - b).abs() < 1e-5), "{:?}", w.rect);
        }
        assert_eq!(apply_all(&mut ws, &[0], Op::Ungroup), [0], "not a group: nothing done");
        assert_eq!(apply_all(&mut ws, &[0, 2], Op::Duplicate), [1, 4]);
        assert_eq!(ws.len(), 7);
        assert_eq!(apply_all(&mut ws, &[1, 4, 99], Op::Delete), [0usize; 0]);
        assert_eq!(names(&ws), names(&[0, 2, 1, 3, 4].map(|i| was[i].clone())));
    }

    /// Editing in a group is of its widgets; undoing the group, or hiding it, leaves it.
    #[test]
    fn a_group_is_entered_and_left() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), crate::state::Settings::default());
        st.settings.video_overlay.widgets.clear();
        set_editing(&mut st, true);
        track_changes(&ctx, &mut st);
        add(&mut st, overlay::GROUP);
        assert_eq!(st.video.edit.inside, [0], "a new group is entered");
        track_changes(&ctx, &mut st);
        add(&mut st, 1);
        track_changes(&ctx, &mut st);
        let ws = &st.settings.video_overlay.widgets;
        assert_eq!((ws.len(), overlay::list(ws, &[0]).unwrap().len()), (1, 1), "added to the group");
        assert_eq!(st.video.edit.selection(), [0]);
        current_grid(&mut st).on = true;
        assert!(!st.settings.video_overlay.grid.on, "a group has a grid of its own");
        track_changes(&ctx, &mut st);
        leave_group(&mut st);
        assert_eq!((st.video.edit.inside.len(), st.video.edit.selection()), (0, vec![0]));
        enter_group(&mut st, 0);
        for _ in 0..3 {
            undo(&mut st, false);
        }
        assert!(st.settings.video_overlay.widgets.is_empty() && st.video.edit.inside.is_empty());
        undo(&mut st, true);
        enter_group(&mut st, 0);
        st.settings.video_overlay.widgets[0].shown = false;
        assert_eq!(current(&mut st).len(), 1, "the picture's again");
        assert!(st.video.edit.inside.is_empty());
    }

    /// Two selected are dragged together, and keep their places to each other at the edge.
    #[test]
    fn several_are_dragged_together() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), crate::state::Settings::default());
        st.settings.video_overlay.widgets = (0..2).map(overlay::new_widget).collect();
        let was = st.settings.video_overlay.widgets.clone();
        set_editing(&mut st, true);
        st.video.edit.select_all(vec![0, 1]);
        let video = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 450.0));
        let at = was[1].rect_in(video).center();
        let button = |pressed, pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let there = at + vec2(130.0, -300.0);
        let moved = egui::Event::PointerMoved;
        for events in [
            vec![moved(at)],
            vec![moved(at)],
            vec![button(true, at)],
            vec![moved(there)],
            vec![moved(there)],
            vec![button(false, there)],
        ] {
            let input = egui::RawInput { screen_rect: Some(video), events, ..Default::default() };
            ctx.run_ui(input, |ui| edit(ui, video, &mut st)).textures_delta.clear();
        }
        let now = &st.settings.video_overlay.widgets;
        assert!(now[0].rect[0] > was[0].rect[0] + 0.1, "moved: {:?}", now[0].rect);
        assert!(now[0].rect[1].abs() < 1e-6, "to the top: {:?}", now[0].rect);
        for k in 0..2 {
            let apart = |ws: &[Widget]| ws[1].rect[k] - ws[0].rect[k];
            assert!((apart(now) - apart(&was)).abs() < 1e-5);
        }
    }

    /// A layout from a file brings its scripts, in groups too, but not leave to run them:
    /// that is the user's to give, whatever the file says. One Strake adds is allowed.
    #[test]
    fn a_loaded_script_waits_to_be_allowed() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx, crate::state::Settings::default());
        let code = "const v = field('GPS.Spd'); function draw() {}";
        let json = serde_json::json!({
            "strake_video_overlay": 1, "overlay_scripts": [code], "allowed": true,
            "widgets": [{ "kind": { "type": "Group", "name": "", "widgets": [
                { "allowed": true, "kind": { "type": "Script", "name": "S", "code": code, "allowed": true } }
            ] } }],
        });
        let path = std::env::temp_dir().join(format!("strake-overlay-script-{}.json", std::process::id()));
        std::fs::write(&path, json.to_string()).unwrap();
        let layout = read_layout(read_json(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(layout.widgets[0].kind.scripts(true), [code]);
        assert_eq!(unallowed(&st, &layout.widgets, true), 1);
        let reads = |st: &AppState| layout.widgets[0].kind.exprs(&|c| st.settings.overlay_scripts.has(c)).len();
        assert_eq!(reads(&st), 0, "not run, even to ask what it reads");
        st.settings.overlay_scripts.allow(code);
        assert_eq!((unallowed(&st, &layout.widgets, true), reads(&st)), (0, 1));
        add(&mut st, overlay::SCRIPT);
        let own = st.settings.video_overlay.widgets.clone();
        assert_eq!((own.len(), unallowed(&st, &own, true)), (1, 0));
    }

    fn script(code: &str) -> Widget {
        let kind = Kind::Script { name: "S".into(), code: code.into(), options: Default::default() };
        Widget { kind, ..overlay::new_widget(overlay::SCRIPT) }
    }

    /// Typing in one script, however long, takes leave from no other; and each text that can
    /// come back by undo is still allowed.
    #[test]
    fn editing_a_script_keeps_the_others_allowed() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), crate::state::Settings::default());
        st.settings.video_overlay.widgets = vec![script("mine 0"), script("other")];
        for c in ["elsewhere", "other", "mine 0"] {
            st.settings.overlay_scripts.allow(c);
        }
        track_changes(&ctx, &mut st);
        for k in 0..1200 {
            let (was, code) = (format!("mine {k}"), format!("mine {}", k + 1));
            st.settings.video_overlay.widgets[0] = script(&code);
            allow_edit(&mut st, &was, &code);
            if k == 700 {
                track_changes(&ctx, &mut st);
            }
        }
        for c in ["elsewhere", "other", "mine 0", "mine 701", "mine 1200"] {
            assert!(st.settings.overlay_scripts.has(c), "{c}");
        }
        assert!(!st.settings.overlay_scripts.has("mine 5"));
    }

    /// Hidden, or in a hidden group, a script isn't drawn: an export has nothing to say of it.
    #[test]
    fn hidden_scripts_are_not_waited_for() {
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        let mut ws = vec![script("a"), script("b")];
        ws[0].shown = false;
        assert_eq!((unallowed(&st, &ws, true), unallowed(&st, &ws, false)), (2, 1));
        apply_all(&mut ws, &[0, 1], Op::Group);
        assert_eq!(unallowed(&st, &ws, false), 1);
        ws[0].shown = false;
        assert_eq!((unallowed(&st, &ws, true), unallowed(&st, &ws, false)), (2, 0));
        st.settings.overlay_scripts.allow("a");
        assert_eq!(unallowed(&st, &ws, true), 1);
    }

    /// The editor closes when something else is selected, and stays closed.
    #[test]
    fn the_script_editor_closes_with_its_selection() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), crate::state::Settings::default());
        st.settings.video_overlay.widgets = vec![script("a"), overlay::new_widget(1)];
        edit_script(&mut st, 0);
        script_window(&ctx, &mut st);
        assert!(st.video.edit.script, "open for the script");
        for sel in [vec![1], vec![], vec![0, 1]] {
            st.video.edit.script = true;
            st.video.edit.select_all(sel);
            script_window(&ctx, &mut st);
            assert!(!st.video.edit.script);
        }
    }

    /// The picture's grid is undone as a group's is, and the palette's command is for the one
    /// being edited.
    #[test]
    fn grids_are_undone_and_toggled_where_editing_is() {
        let ctx = egui::Context::default();
        let mut st = AppState::new(ctx.clone(), crate::state::Settings::default());
        track_changes(&ctx, &mut st);
        toggle_grid(&mut st);
        track_changes(&ctx, &mut st);
        assert!(st.settings.video_overlay.grid.on && st.video.edit.on);
        undo(&mut st, false);
        assert!(!st.settings.video_overlay.grid.on);
        undo(&mut st, true);
        assert!(st.settings.video_overlay.grid.on);
        add(&mut st, overlay::GROUP);
        assert!(!grid_on(&st), "the group's");
        toggle_grid(&mut st);
        assert!(grid_on(&st) && st.settings.video_overlay.grid.on);
        toggle_grid(&mut st);
        assert!(!grid_on(&st) && st.settings.video_overlay.grid.on, "the picture's as it was");
    }

    /// A WebTools layout opens in place of the one there is, a widget saved by itself beside
    /// what there is; a file of another tool changes nothing.
    #[test]
    fn webtools_files_are_opened() {
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        st.settings.video_overlay.widgets = vec![overlay::new_widget(1)];
        let path = std::env::temp_dir().join(format!("strake-webtools-{}.json", std::process::id()));
        let open = |st: &mut AppState, v: serde_json::Value| {
            std::fs::write(&path, v.to_string()).unwrap();
            let r = open_layout(st, &path);
            std::fs::remove_file(&path).unwrap();
            r
        };
        let custom = serde_json::json!({ "x": "0", "y": "0", "w": "2", "h": "2", "type": "WidgetSandBoxVideoOverlay",
            "options": { "about": { "name": "Winch" }, "sandbox": "while (true) {}" } });
        let header = |tool: &str| serde_json::json!({ "tool": tool, "version": 1 });
        open(&mut st, serde_json::json!({ "header": header("videoOverlay"), "widget": custom })).unwrap();
        assert_eq!(st.settings.video_overlay.widgets.len(), 2, "added");
        assert!(st.notices.last().unwrap().0.contains("Winch"));
        assert!(open(&mut st, serde_json::json!({ "header": header("other"), "widgets": {} })).is_err());
        assert_eq!(st.settings.video_overlay.widgets.len(), 2);
        let layout = serde_json::json!({ "header": header("videoOverlay"), "grid": { "columns": 8, "rows": 8 },
            "widgets": { "0": custom } });
        open(&mut st, layout).unwrap();
        let o = &st.settings.video_overlay;
        assert_eq!((o.widgets.len(), o.grid.on, o.grid.columns), (1, true, 8));
        assert_eq!(unallowed(&st, &o.widgets, true), 0);
    }
}
