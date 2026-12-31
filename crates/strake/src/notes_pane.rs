//! The Notes pane, and notes drawn on plots.

use crate::notes::{self, Note, Shown, ViewRequest};
use crate::state::AppState;
use egui::{Color32, RichText, Stroke};

/// Your notes amber, those a file brought violet.
pub(crate) fn note_color(dark: bool, mine: bool) -> Color32 {
    match (mine, dark) {
        (true, true) => Color32::from_rgb(255, 196, 64),
        (true, false) => Color32::from_rgb(176, 104, 0),
        (false, true) => Color32::from_rgb(190, 150, 255),
        (false, false) => Color32::from_rgb(112, 64, 200),
    }
}

/// A note's time, or its span and length.
fn when(clock: &crate::clock::Clock, n: &Note, off: f64) -> String {
    if n.is_span() {
        format!("{} – {} ({})", clock.fmt(n.t0 + off), clock.fmt(n.t1 + off), crate::plot::fmt_duration(n.t1 - n.t0))
    } else {
        clock.fmt(n.t0 + off)
    }
}

/// Zoom the plots to a note: a span with a margin, a moment centered at the zoom kept.
pub(crate) fn go_to(st: &mut AppState, n: &Note, off: f64) {
    if n.is_span() {
        let pad = (n.t1 - n.t0) * 0.1;
        st.shared.zoom(Some((n.t0 + off - pad, n.t1 + off + pad)));
        st.shared.cursor_t = Some(n.t0 + off);
    } else {
        st.shared.center_on(n.t0 + off);
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(l) = st.current_log() else {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    };
    let (log, off, live, stem) = (l.id, l.offset(), l.is_live(), l.name.clone());
    let key = st.notes.key(log);
    let clock = st.clock();
    let dark = ui.visuals().dark_mode;
    let shown = st.notes.shown(log);
    let mut add = false;
    // Why nothing can be kept for this log, if so.
    let no_key = key.is_none().then_some(if live {
        "Notes can be added once the live connection ends"
    } else {
        "Notes can't be kept for this log"
    });
    // (wrapped: a narrow pane would cut the row off)
    ui.horizontal_wrapped(|ui| {
        let cant = notes::cant_add(st);
        add = ui
            .add_enabled(cant.is_none(), egui::Button::new("+ Note"))
            .on_hover_text("At the cursor, or across the ruler's A–B when both are set. In a plot: N")
            .on_disabled_hover_text(cant.unwrap_or_default())
            .clicked();
        let no_import = no_key.or(st
            .notes
            .store_error()
            .map(|_| "Your notes file can't be read (see below), so nothing can be added to it"));
        if ui
            .add_enabled(no_import.is_none(), egui::Button::new("Import…"))
            .on_hover_text("Copy the notes in a .notes.json file (Export… makes one) into your notes on this log")
            .on_disabled_hover_text(no_import.unwrap_or_default())
            .clicked()
        {
            import(st, log);
        }
        let no_export = no_key.or(notes::in_range(&shown, None).is_empty().then_some("No notes on this log yet"));
        if ui
            .add_enabled(no_export.is_none(), egui::Button::new("Export…"))
            .on_hover_text(
                "Save this log's notes as a .notes.json file, to share without the log. \
                 Beside a log with its name plus .notes.json, Strake shows them with it",
            )
            .on_disabled_hover_text(no_export.unwrap_or_default())
            .clicked()
        {
            if let (Some(k), Some(out)) = (key, save_as(&stem)) {
                let all = notes::in_range(&shown, None);
                match notes::write_sidecar(&out, &k, &all) {
                    Ok(()) => st.notices.push((format!("Wrote {} notes to {}", all.len(), out.display()), false)),
                    Err(e) => st.notices.push((format!("{e:#}"), true)),
                }
            }
        }
        ui.separator();
        ui.label("Your name:");
        ui.add(egui::TextEdit::singleline(&mut st.settings.note_author).desired_width(110.0).hint_text("optional"))
            .on_hover_text("Written on new notes, and into exported logs with them");
    });
    if add {
        notes::add_here(st);
    }
    if let Some(e) = st.notes.store_error() {
        ui.colored_label(ui.visuals().error_fg_color, format!("Notes are off: {e}"));
    }
    // The note deleted last, to put back.
    if let Some((_, n)) = st.notes.deleted.as_ref().filter(|(id, _)| *id == log) {
        let mut undo = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Deleted “{}”", n.title())).weak());
            undo = ui.button("Undo").on_hover_text("Put the note back").clicked();
        });
        if undo {
            st.notes.undo_delete(&st.logs);
        }
    }
    if key.is_none() {
        let why =
            if live { "Notes can be added once the live connection ends" } else { "Notes can't be kept for this log" };
        ui.label(RichText::new(why).weak());
        return;
    }
    if shown.is_empty() {
        ui.label(
            RichText::new(
                "No notes on this log. Press N in a plot to add one at the cursor, or with the ruler's \
                 A and B set (Shift+click twice), across them.",
            )
            .weak(),
        );
        return;
    }
    let sel = st.notes.selected;
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("notes-list")
        .max_height(ui.available_height() * 0.45)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for s in &shown {
                let n = &s.note;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("▌").color(note_color(dark, s.mine)));
                    ui.label(RichText::new(when(&clock, n, off)).monospace());
                    let mut text = RichText::new(n.title());
                    if !s.mine {
                        text = text.italics();
                    }
                    let r = ui.add(egui::Button::selectable(sel == Some(n.id), text).truncate());
                    let r = if s.mine { r } else { r.on_hover_text("From the log file (read-only)") };
                    if r.clicked() {
                        clicked = Some(n.clone());
                    }
                });
            }
        });
    if let Some(n) = clicked {
        st.notes.select(Some(n.id));
        go_to(st, &n, off);
    }
    let Some(s) = st.notes.selected.and_then(|id| shown.iter().find(|s| s.note.id == id)).cloned() else { return };
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(when(&clock, &s.note, off)).monospace().strong());
        if !s.note.author.is_empty() {
            ui.label(RichText::new(format!("by {}", s.note.author)).weak());
        }
        if !s.mine {
            ui.label(RichText::new("from the log file").italics().color(note_color(dark, false)));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if s.mine {
                if ui.button("Delete").clicked() {
                    st.notes.remove(log, s.note.id);
                }
            } else if ui
                .button("Copy to my notes")
                .on_hover_text("An editable copy, shown instead of this one (the log file is not changed)")
                .clicked()
            {
                st.notes.put(&st.logs[st.current], s.note.clone());
            }
            if ui.button("Go to").on_hover_text("Zoom the plots to it").clicked() {
                go_to(st, &s.note, off);
            }
        });
    });
    // The view kept with it.
    if s.mine || s.note.view.is_some() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Saved view:").weak());
            match &s.note.view {
                Some(v) => {
                    let name = if v.title.trim().is_empty() { "plot" } else { v.title.trim() };
                    if ui.link(name).on_hover_text(format!("Show it in the active plot: {}", v.plot)).clicked() {
                        st.view_request = Some(ViewRequest::Show { log, view: v.clone() });
                    }
                }
                None => {
                    ui.label(RichText::new("none").weak());
                }
            }
            if s.mine {
                let keep = if s.note.view.is_some() { "Replace" } else { "Keep the active plot" };
                if ui
                    .small_button(keep)
                    .on_hover_text("Keep the active plot's series and the time it shows with this note, to show again")
                    .clicked()
                {
                    st.view_request = Some(ViewRequest::Save { log, id: s.note.id });
                }
                if s.note.view.is_some() && ui.small_button("Remove").clicked() {
                    if let Some(n) = st.notes.get_mut(log, s.note.id) {
                        n.view = None;
                    }
                    st.notes.edited(log);
                }
            }
        });
    }
    // The series the text names, to plot.
    let series = {
        let l = &st.logs[st.current];
        notes::series_in(&s.note.text, |f| l.log.has_field(f))
    };
    if !series.is_empty() {
        let mut toggle = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Plot:").weak());
            for e in &series {
                let r = ui.link(RichText::new(e).monospace());
                if r.on_hover_text("Add it to the active plot (click again to take it off)").clicked() {
                    toggle = Some(e.clone());
                }
            }
        });
        if let Some(e) = toggle {
            st.toggle_request = Some(st.spec(log, &e, false));
        }
    }
    // The times the text names, to put the cursor at.
    let times = notes::times_in(&s.note.text);
    if !times.is_empty() {
        let l = &st.logs[st.current];
        let (t0, t1) = (l.log.t_min + off, l.log.t_max + off);
        let shown = st.clock();
        let mut go = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Times:").weak());
            for tt in &times {
                let read = time_of(st, tt, s.note.t0 + off).and_then(|t| {
                    if (t0..=t1).contains(&t) {
                        Ok(t)
                    } else {
                        Err(format!("{} is outside this log", shown.fmt(t)))
                    }
                });
                let label = RichText::new(&tt.text).monospace();
                match read {
                    Ok(t) => {
                        let hover = format!("Put the cursor at {}", shown.fmt_full(t));
                        if ui.link(label).on_hover_text(hover).clicked() {
                            go = Some(t);
                        }
                    }
                    Err(why) => {
                        ui.add_enabled(false, egui::Link::new(label)).on_disabled_hover_text(why);
                    }
                }
            }
        });
        if let Some(t) = go {
            st.shared.center_on(t);
        }
    }
    if s.mine {
        let focus = std::mem::take(&mut st.notes.focus_text);
        let mut changed = false;
        if let Some(n) = st.notes.get_mut(log, s.note.id) {
            let edit = egui::TextEdit::multiline(&mut n.text)
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .hint_text("What happened here. Fields (ATT.Roll), `expressions` and times (12:34) become links");
            let r = egui::ScrollArea::vertical().id_salt("notes-text").show(ui, |ui| ui.add(edit)).inner;
            if focus {
                r.request_focus();
            }
            changed = r.changed();
        }
        if changed {
            st.notes.edited(log);
        }
    } else {
        egui::ScrollArea::vertical().id_salt("notes-text").show(ui, |ui| {
            ui.add(egui::Label::new(&s.note.text).selectable(true).wrap());
        });
    }
}

/// A time a note's text names, on the plots' timeline: read on the plots' clock (as the
/// note's own time is shown), or the one its prefix names; a time of day on the day nearest
/// the note (`near`).
fn time_of(st: &AppState, tt: &notes::TextTime, near: f64) -> Result<f64, String> {
    use crate::clock::ClockMode;
    let clock = tt.clock.map_or_else(|| st.clock(), |m| st.clock_for(m));
    if tt.clock.is_some_and(|m| matches!(m, ClockMode::Utc | ClockMode::Local)) && !clock.is_wall() {
        return Err("This log has no GPS time, so no wall-clock times".into());
    }
    clock.parse_time(&tt.time, near, None)
}

fn save_as(stem: &str) -> Option<std::path::PathBuf> {
    crate::dialogs::dialog(crate::dialogs::Dir::Save)
        .set_file_name(format!("{stem}.notes.json"))
        .add_filter("Strake notes", &["json"])
        .save_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
}

/// Copy a notes file's notes into yours on `log`, if they are for its flight.
fn import(st: &mut AppState, log: crate::state::LogId) {
    let Some(path) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
        .add_filter("Strake notes", &["json"])
        .pick_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
    else {
        return;
    };
    let file = match notes::read_sidecar(&path) {
        Ok(f) => f,
        Err(e) => return st.notices.push((format!("{e:#}"), true)),
    };
    let Some(key) = st.notes.key(log) else { return };
    if !file.key.matches(&key) {
        return st.notices.push((format!("{} holds notes on another flight", path.display()), true));
    }
    let have: Vec<u64> = st.notes.shown(log).iter().filter(|s| s.mine).map(|s| s.note.id).collect();
    let Some(l) = st.logs.iter().find(|l| l.id == log) else { return };
    let mut added = 0;
    for n in file.notes.into_iter().filter(|n| !have.contains(&n.id)) {
        added += st.notes.put(l, n) as usize;
    }
    st.notices.push((format!("Copied {added} notes into yours"), false));
}

/// Draw notes on a plot: each a label along the bottom (above `label_bottom`) at its start,
/// in up to [`LABEL_ROWS`] rows. Only the selected note, and the one whose label is under
/// the pointer, also show where they are: a moment as a line, a span shaded between its
/// edges. Returns the note under the pointer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_on_plot(
    ui: &egui::Ui,
    painter: &egui::Painter,
    tr: &egui_plot::PlotTransform,
    frame: egui::Rect,
    label_bottom: f32,
    shown: &[Shown],
    off: f64,
    selected: Option<u64>,
    hover: Option<egui::Pos2>,
) -> Option<usize> {
    let dark = ui.visuals().dark_mode;
    let font = egui::FontId::proportional(11.0);
    let text_color = ui.visuals().text_color();
    // Labels first (placed, not drawn), to know which is under the pointer.
    let mut labels: Vec<(usize, egui::Rect, std::sync::Arc<egui::Galley>)> = Vec::new();
    let mut row_right = [f32::NEG_INFINITY; LABEL_ROWS];
    for (i, s) in shown.iter().enumerate() {
        let n = &s.note;
        let (x0, x1) = (tr.position_from_point_x(n.t0 + off), tr.position_from_point_x(n.t1 + off));
        if !(x0.is_finite() && x1.is_finite()) || x1 < frame.left() || x0 > frame.right() {
            continue;
        }
        let x = x0.max(frame.left());
        let Some(row) = (0..LABEL_ROWS).find(|&r| x >= row_right[r] + 4.0) else { continue };
        let title: String = if n.title().chars().count() > 28 {
            format!("{}…", n.title().chars().take(27).collect::<String>())
        } else {
            n.title().to_string()
        };
        let galley = painter.layout_no_wrap(title, font.clone(), text_color);
        let h = galley.size().y + 2.0;
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, label_bottom - (row as f32 + 1.0) * (h + 2.0)),
            galley.size() + egui::vec2(8.0, 2.0),
        );
        row_right[row] = rect.right();
        labels.push((i, rect, galley));
    }
    let hit = labels.iter().rev().find(|(_, r, _)| hover.is_some_and(|h| r.contains(h))).map(|(i, _, _)| *i);
    // Where the selected and hovered notes are.
    for (i, s) in shown.iter().enumerate() {
        let n = &s.note;
        let sel = selected == Some(n.id);
        if !sel && hit != Some(i) {
            continue;
        }
        let c = note_color(dark, s.mine);
        let (x0, x1) = (tr.position_from_point_x(n.t0 + off), tr.position_from_point_x(n.t1 + off));
        if !(x0.is_finite() && x1.is_finite()) {
            continue;
        }
        let edge = Stroke::new(if sel { 1.5 } else { 1.0 }, c.gamma_multiply(if sel { 0.8 } else { 0.5 }));
        let vline = |x: f32| {
            if (frame.left()..=frame.right()).contains(&x) {
                painter.line_segment([egui::pos2(x, frame.top()), egui::pos2(x, frame.bottom())], edge);
            }
        };
        if n.is_span() {
            let r = egui::Rect::from_x_y_ranges(x0.max(frame.left())..=x1.min(frame.right()), frame.y_range());
            if r.width() > 0.0 {
                painter.rect_filled(r, 0.0, c.gamma_multiply(if sel { 0.12 } else { 0.07 }));
            }
            vline(x1);
        }
        vline(x0);
    }
    let bg = ui.visuals().extreme_bg_color.gamma_multiply(0.9);
    for (i, rect, galley) in labels {
        let s = &shown[i];
        let c = note_color(dark, s.mine);
        let strong = selected == Some(s.note.id) || hit == Some(i);
        painter.rect_filled(rect, 2.0, bg);
        painter.rect_stroke(rect, 2.0, Stroke::new(if strong { 2.0 } else { 1.0 }, c), egui::StrokeKind::Inside);
        // A tick at the note's start, joining its label to the plot's bottom edge.
        painter.line_segment([rect.left_bottom(), egui::pos2(rect.left(), label_bottom + 2.0)], Stroke::new(2.0, c));
        painter.galley(rect.min + egui::vec2(4.0, 1.0), galley, text_color);
    }
    hit
}

/// Rows of note labels along a plot's bottom: a label goes in the lowest with room, and is
/// left out when none has (the Notes pane lists every note).
const LABEL_ROWS: usize = 3;

/// The tooltip of a note on a plot.
pub(crate) fn tooltip(ui: &mut egui::Ui, clock: &crate::clock::Clock, s: &Shown, off: f64) {
    let dark = ui.visuals().dark_mode;
    ui.label(RichText::new(when(clock, &s.note, off)).monospace().color(note_color(dark, s.mine)));
    ui.set_max_width(360.0);
    ui.label(&s.note.text);
    let mut by = String::new();
    if !s.note.author.is_empty() {
        by = format!("by {}", s.note.author);
    }
    if !s.mine {
        by = if by.is_empty() { "From the log file".into() } else { format!("{by}, from the log file") };
    }
    if !by.is_empty() {
        ui.label(RichText::new(by).small().weak());
    }
    ui.label(RichText::new("Click to put the cursor here and show it in Notes").small().weak());
}
