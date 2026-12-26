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
use crate::state::{AppState, FieldDrag};
use egui::{
    pos2, vec2, Color32, CursorIcon, Key, KeyboardShortcut, Modifiers, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

/// How near (points on screen) an edge must come to a guide to snap to it.
const SNAP_PX: f32 = 6.0;
/// Undo steps kept.
const UNDO_STEPS: usize = 100;

/// The layout as undo keeps it: the HUD shown, and the widgets.
type Snapshot = (bool, Vec<Widget>);

/// Editing's state, kept by the Video pane.
#[derive(Default)]
pub struct EditState {
    pub on: bool,
    pub selected: Option<usize>,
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
}

/// A widget being moved (no handle) or resized by a handle: which sides move, -1 for the
/// left or top, 1 for the right or bottom, 0 for neither.
#[derive(Clone, Copy)]
struct Drag {
    i: usize,
    handle: Option<(i8, i8)>,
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
    if ui.button("Load layout…").on_hover_text("Replace the layout with a saved one").clicked() {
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
    st.video.edit.selected = None;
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

/// Add a widget of kind `k` (moved along if one is already there), show the overlay, and
/// edit the new widget.
pub fn add(st: &mut AppState, k: usize) {
    let mut w = overlay::new_widget(k);
    if let Some(l) = st.current_log() {
        overlay::fit_to_log(std::slice::from_mut(&mut w), &l.log);
    }
    push(st, w);
}

fn push(st: &mut AppState, mut w: Widget) {
    let o = &mut st.settings.video_overlay;
    while o.widgets.iter().any(|x| x.shown && x.rect[..2] == w.rect[..2]) && w.rect[1] + w.rect[3] + 0.03 <= 1.0 {
        w.rect[1] += 0.03;
    }
    o.widgets.push(w);
    o.on = true;
    st.video.edit.selected = Some(o.widgets.len() - 1);
    st.video.edit.on = true;
}

/// Start or stop editing the layout (editing shows the overlay).
pub fn set_editing(st: &mut AppState, on: bool) {
    st.video.edit.on = on;
    st.video.edit.drag = None;
    if on {
        st.settings.video_overlay.on = true;
    } else {
        st.video.edit.selected = None;
    }
}

/// Record a change to the layout as a step to undo, once it is finished (not while a widget
/// is dragged or a field typed in).
pub fn track_changes(ctx: &egui::Context, st: &mut AppState) {
    let o = &st.settings.video_overlay;
    let e = &mut st.video.edit;
    let busy = e.drag.is_some() || ctx.text_edit_focused() || ctx.input(|i| i.pointer.any_down());
    match &e.baseline {
        None => e.baseline = Some((o.hud, o.widgets.clone())),
        Some((hud, widgets)) if !busy && (*hud != o.hud || *widgets != o.widgets) => {
            let before = e.baseline.replace((o.hud, o.widgets.clone())).expect("a baseline");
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
    let Some((hud, widgets)) = from.pop() else { return };
    // A drag under way could be of another widget now.
    e.drag = None;
    to.push((o.hud, std::mem::replace(&mut o.widgets, widgets.clone())));
    o.hud = hud;
    e.baseline = Some((hud, widgets));
    e.selected = e.selected.filter(|&i| i < o.widgets.len());
}

/// A field dragged from Fields over the video, `video` shown at: dropped on a graph, it
/// becomes a line of it; elsewhere, a Value widget where it was dropped.
pub fn field_drop(ui: &mut Ui, video: Rect, st: &mut AppState) {
    let r = ui.interact(video, ui.scope_id().with("overlay field drop"), Sense::hover());
    let Some(pos) = ui.ctx().pointer_hover_pos().filter(|p| video.contains(*p)) else { return };
    let at = ((pos - video.min) / video.size()).to_pos2();
    let unit = Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0));
    let graph = st
        .settings
        .video_overlay
        .widgets
        .iter()
        .rposition(|w| w.shown && matches!(w.kind, Kind::Graph { .. }) && w.rect_in(unit).contains(at));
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
            Some(i) => {
                if let Kind::Graph { series, .. } = &mut st.settings.video_overlay.widgets[i].kind {
                    let color = overlay::GRAPH_COLORS[series.len() % overlay::GRAPH_COLORS.len()];
                    series.push(GraphSeries { expr: p.expr.clone(), color });
                }
                st.settings.video_overlay.on = true;
                st.video.edit.selected = Some(i);
                st.video.edit.on = true;
            }
            None => push(st, overlay::dropped_value(&p.expr, at)),
        }
    }
}

/// Editing on the video shown in `video`: every widget's outline, the selected one's
/// handles, moving and resizing with snapping, a menu on right-click, and the keys.
pub fn edit(ui: &mut Ui, video: Rect, st: &mut AppState) {
    let id = ui.scope_id().with("overlay edit");
    let size = video.size().max(vec2(1.0, 1.0));
    let tol = vec2(SNAP_PX, SNAP_PX) / size;
    let accent = ui.visuals().selection.stroke.color;
    let painter = ui.painter_at(video);
    // The graphics-safe area, faint.
    let grid = st.settings.video_overlay.grid;
    if grid.on {
        let line = Stroke::new(1.0, Color32::from_white_alpha(28));
        for x in grid.lines(0) {
            painter.vline(video.left() + x * size.x, video.y_range(), line);
        }
        for y in grid.lines(1) {
            painter.hline(video.x_range(), video.top() + y * size.y, line);
        }
    }
    let safe = video.shrink2(size * overlay::GRAPHICS_SAFE);
    painter.rect_stroke(safe, 0.0, Stroke::new(1.0, Color32::from_white_alpha(40)), egui::StrokeKind::Middle);
    let bg = ui.interact(video, id.with("video"), Sense::click());
    if bg.clicked() {
        st.video.edit.selected = None;
    }
    let mut op: Option<(usize, Op)> = None;
    let pointer = ui.ctx().pointer_interact_pos();
    let n = st.settings.video_overlay.widgets.len();
    let mut hovered = None;
    for i in 0..n {
        let w = &st.settings.video_overlay.widgets[i];
        if !w.shown {
            continue;
        }
        let (r, title, rect) = (w.rect_in(video), w.title(), w.rect);
        let body = ui.interact(r, id.with(("widget", i)), Sense::click_and_drag());
        body.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Overlay {title}")));
        if body.hovered() {
            hovered = Some(i);
        }
        if body.clicked() || body.drag_started() || body.secondary_clicked() {
            st.video.edit.selected = Some(i);
        }
        if body.drag_started() {
            let from = ui.input(|inp| inp.pointer.press_origin()).or(pointer).unwrap_or(r.center());
            st.video.edit.drag = Some(Drag { i, handle: None, start: rect, from });
        }
        body.context_menu(|ui| {
            for (label, o) in [
                ("Bring to front", Op::Front),
                ("Bring forward", Op::Forward),
                ("Send backward", Op::Backward),
                ("Send to back", Op::Back),
                ("Duplicate", Op::Duplicate),
                ("Hide", Op::Hide),
                ("Delete", Op::Delete),
            ] {
                if ui.button(label).clicked() {
                    op = Some((i, o));
                    ui.close();
                }
            }
        });
    }
    // The selected widget's handles, over the bodies so they win.
    let handles = [(-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0)];
    let mut handle_rects = Vec::new();
    let selected =
        st.video.edit.selected.filter(|&i| st.settings.video_overlay.widgets.get(i).is_some_and(|w| w.shown));
    if let Some(i) = selected {
        let w = &st.settings.video_overlay.widgets[i];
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
                st.video.edit.drag = Some(Drag { i, handle: Some(h), start: rect, from });
            }
            handle_rects.push(hr);
        }
    }
    // A drag in progress: the box from where it started, moved by the whole drag, snapped
    // (unless Alt is held), and kept inside the picture.
    let mut shown_guides = (Vec::new(), Vec::new());
    let released = ui.input(|i| i.pointer.any_released() || !i.pointer.any_down());
    if let (Some(d), Some(p)) = (st.video.edit.drag, pointer) {
        let delta = (p - d.from) / size;
        let others: Vec<[f32; 4]> = st
            .settings
            .video_overlay
            .widgets
            .iter()
            .enumerate()
            .filter(|(j, w)| *j != d.i && w.shown)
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
        if let Some(w) = st.settings.video_overlay.widgets.get_mut(d.i) {
            w.rect = rect;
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
    let sel = st.video.edit.selected;
    for (i, w) in st.settings.video_overlay.widgets.iter().enumerate() {
        if !w.shown {
            continue;
        }
        let r = w.rect_in(video);
        let (stroke, named) = if sel == Some(i) {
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
            let tag = tag.translate(vec2(0.0, (video.top() - tag.top()).max(0.0)));
            painter.rect_filled(tag, 2.0, if sel == Some(i) { accent } else { Color32::from_black_alpha(190) });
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
    if let Some((i, o)) = op {
        st.video.edit.selected = apply(&mut st.settings.video_overlay.widgets, i, o);
        // The widgets' numbers changed: a drag under way would move another one.
        st.video.edit.drag = None;
    }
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

/// Editing's keys, unless a field is being typed in, a menu or a dropdown is open, or a
/// dialog is up (as of last frame): theirs then.
fn keys(ui: &Ui, st: &mut AppState, size: Vec2, op: &mut Option<(usize, Op)>) {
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
    let sel = st.video.edit.selected.filter(|&i| i < st.settings.video_overlay.widgets.len());
    if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        if sel.is_some() {
            st.video.edit.selected = None;
        } else {
            set_editing(st, false);
        }
        return;
    }
    let Some(i) = sel else { return };
    ui.input_mut(|inp| {
        let found = [
            (TO_FRONT, Op::Front),
            (TO_BACK, Op::Back),
            (FORWARD, Op::Forward),
            (BACKWARD, Op::Backward),
            (DUPLICATE, Op::Duplicate),
            (KeyboardShortcut::new(Modifiers::NONE, Key::Delete), Op::Delete),
            (KeyboardShortcut::new(Modifiers::NONE, Key::Backspace), Op::Delete),
        ]
        .into_iter()
        .find(|(k, _)| inp.consume_shortcut(k));
        if let Some((_, o)) = found {
            *op = Some((i, o));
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
        let w = &mut st.settings.video_overlay.widgets[i];
        let [x, y, ww, h] = w.rect;
        w.rect = clamp_rect([x + d.x / size.x, y + d.y / size.y, ww, h]);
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
    grid_options(ui, &mut st.settings.video_overlay.grid);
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
    let sel = st.video.edit.selected.filter(|&i| i < st.settings.video_overlay.widgets.len());
    match sel {
        None => {
            ui.label(
                RichText::new(
                    "Click a widget, here or on the video, to set it up. Drag widgets on the video to move them, and \
                     their handles to resize them; they snap to the edges, the center, the safe area and each other, \
                     or to the grid (hold Alt not to). Drop a field from Fields on the video to show its value, or on a graph to \
                     add it there.",
                )
                .weak(),
            );
        }
        Some(i) => {
            let mut op = None;
            inspector(ui, &mut st.settings.video_overlay.widgets[i], src, &mut op);
            if let Some(o) = op {
                st.video.edit.selected = apply(&mut st.settings.video_overlay.widgets, i, o);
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
    ui.label(RichText::new("Layers (the front at the top)").weak());
    let n = st.settings.video_overlay.widgets.len();
    let dragging = egui::DragAndDrop::payload::<LayerDrag>(ui.ctx()).map(|p| p.0);
    let released = ui.input(|i| i.pointer.any_released());
    let pointer = ui.ctx().pointer_hover_pos();
    let mut moved: Option<(usize, usize)> = None;
    let accent = ui.visuals().selection.stroke.color;
    for i in (0..n).rev() {
        let sel = st.video.edit.selected == Some(i);
        let row = ui.horizontal(|ui| {
            let w = &mut st.settings.video_overlay.widgets[i];
            let title = w.title();
            let shown = w.shown;
            ui.checkbox(&mut w.shown, "")
                .on_hover_text("Shown")
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, shown, format!("Show {title}")));
            let lab = ui
                .add(egui::Button::selectable(sel, title).sense(Sense::click_and_drag()))
                .on_hover_text("Click to set it up; drag to put it in front of or behind others");
            if lab.clicked() {
                st.video.edit.selected = Some(i);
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
    let o = &mut st.settings.video_overlay;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(o.on, |ui| {
            ui.checkbox(&mut o.hud, "HUD")
                .on_hover_text("The HUD's symbology over the whole picture, always under the widgets");
        });
        ui.label(RichText::new("under the widgets").weak());
    });
    if let Some((from, to)) = moved {
        let w = o.widgets.remove(from);
        let to = if to > from { to - 1 } else { to }.min(o.widgets.len());
        o.widgets.insert(to, w);
        st.video.edit.selected = Some(to);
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
    ui.label(RichText::new("Place, in percent of the picture").weak());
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
        if !matches!(w.kind, Kind::PlotValues) {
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
    if !matches!(w.kind, Kind::Map) {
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

pub fn load_layout(st: &mut AppState) {
    let Some(path) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
        .add_filter("Overlay layout", &["json"])
        .pick_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
    else {
        return;
    };
    match read_layout(&path) {
        Ok(layout) => {
            st.settings.video_overlay = layout;
            st.video.edit.selected = None;
        }
        Err(e) => st.notices.push((format!("Couldn't load {}: {e}", path.display()), true)),
    }
}

fn read_layout(path: &std::path::Path) -> Result<overlay::Settings, String> {
    let s = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let f: LayoutFile = serde_json::from_str(&s).map_err(|e| format!("not an overlay layout ({e})"))?;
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
        assert_eq!(read_layout(&path).unwrap(), overlay::Settings { on: true, hud: false, widgets, grid });
        std::fs::write(&path, "{\"something\": 1}").unwrap();
        assert!(read_layout(&path).unwrap_err().starts_with("not an overlay layout"));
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
}
