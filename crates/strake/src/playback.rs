//! Playback: the cursor moves through the log in real time (or faster), and every pane
//! that follows the cursor (map, 3D view, HUD, Rows, values) moves with it. The plots
//! scroll to keep it in view.

use crate::state::AppState;

pub const SPEEDS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0];

pub struct Playback {
    pub playing: bool,
    pub speed: f64,
}

impl Default for Playback {
    fn default() -> Self {
        Playback { playing: false, speed: 1.0 }
    }
}

/// Where the plots should be for the cursor at `t`: unchanged while it is inside the view,
/// else moved on by most of a width so it reads ahead (or centered, if it jumped far).
pub(crate) fn follow(view: (f64, f64), t: f64) -> Option<(f64, f64)> {
    let (a, b) = view;
    let w = b - a;
    if t >= a && t <= b {
        None
    } else if t > b && t < b + w {
        Some((t - 0.1 * w, t + 0.9 * w))
    } else {
        Some((t - w / 2.0, t + w / 2.0))
    }
}

/// The cursor to `t` by hand (keys, the palette, ⏮ and ⏭): a live log stops being followed, and
/// the plots move on, as in playback, when it leaves their view.
pub fn move_cursor(st: &mut AppState, t: f64) {
    st.shared.following = false;
    st.shared.cursor_t = Some(t);
    let Some((t0, t1)) = st.time_span() else { return };
    // A zoom asked for but not yet drawn is the view; one outside the log is the plots'
    // placeholder before they have drawn (as in `tick`).
    let view = st.shared.zoom_to.or(st.shared.view_x).filter(|v| v.1 > t0 && v.0 < t1);
    if let Some(v) = view.and_then(|v| follow(v, t)) {
        st.shared.zoom(Some(v));
    }
}

/// The first note on the log shown that starts after `a` and by `b` (plots' timeline),
/// outside the time a mode filter hides (`kept`): where it starts, and its id.
fn note_between(st: &AppState, kept: Option<&[(f64, f64)]>, a: f64, b: f64) -> Option<(f64, u64)> {
    let l = st.current_log()?;
    let off = l.offset();
    st.notes
        .shown(l.id)
        .iter()
        .map(|s| (s.note.t0 + off, s.note.id))
        .filter(|(t, _)| *t > a && *t <= b && crate::mode_filter::shows(kept, *t))
        .min_by(|x, y| x.0.total_cmp(&y.0))
}

/// Advance the cursor by the time since the last frame. Call once a frame.
pub fn tick(ctx: &egui::Context, st: &mut AppState) {
    // The video's sound, while it plays, is the clock.
    let heard = crate::video::sound_tick(ctx, st);
    // Playing (a recorded log, shown while another is live) and following both move the
    // plots: playing wins, and following stops until ▶ is pressed on a live log again.
    if st.playback.playing {
        st.shared.following = false;
        st.live_clock.reset();
    } else if st.any_live() {
        if let (true, Some(newest)) = (st.shared.following, st.live_newest()) {
            // Moved on smoothly every frame, a little behind the newest data (`LiveClock`).
            let t = st.live_clock.tick(newest, std::time::Instant::now());
            // The width in view is the user's: a wheel zoom changes it and following goes on.
            let w = st.shared.zoom_to.or(st.shared.view_x).map(|v| v.1 - v.0).filter(|w| *w > 0.0).unwrap_or(30.0);
            let want = crate::live::follow_view(t, w);
            let now = st.shared.zoom_to.or(st.shared.view_x);
            if now.is_none_or(|v| (v.0 - want.0).abs() > 1e-9 * w.max(1.0) || (v.1 - want.1).abs() > 1e-9 * w.max(1.0))
            {
                st.shared.zoom(Some(want));
            }
            // The map, 3D view and HUD show it too.
            st.shared.cursor_t = Some(t);
            // Drawn again while the time moves; once caught up with a quiet link, new data
            // asks for a frame itself (the link's thread wakes the window).
            if st.live_clock.moving() {
                ctx.request_repaint();
            }
        } else {
            st.live_clock.reset();
        }
        return;
    }
    if !st.playback.playing {
        return;
    }
    let Some((t0, t1)) = st.time_span() else {
        st.playback.playing = false;
        return;
    };
    // A long frame (a load, a dialog) shouldn't jump far ahead.
    let dt = ctx.input(|i| i.unstable_dt).min(0.1) as f64;
    let from = st.shared.cursor_t.filter(|t| (t0..t1).contains(t)).unwrap_or(t0);
    // The sound's time, when it plays in step: it holds the cursor while a start is about
    // to be heard (allowing for the rounding of converting times there and back).
    let t = heard.filter(|t| *t >= from - 1e-6).map_or(from + dt * st.playback.speed, |t| t.max(from));
    // With a mode filter, the time it hides (in the log the panes show) is skipped; past the
    // last kept stretch, playback ends.
    let kept = st.current_log().and_then(|l| crate::mode_filter::spans(st, l.id));
    let mut t = crate::mode_filter::next_shown(kept.as_deref(), t).unwrap_or(t1).min(t1);
    // Stopping at the first note passed, selected to read.
    if let Some((at, id)) = st.settings.pause_at_notes.then(|| note_between(st, kept.as_deref(), from, t)).flatten() {
        t = at;
        st.playback.playing = false;
        st.notes.select(Some(id));
    }
    st.shared.cursor_t = Some(t);
    // While playing, ignore hover so moving the mouse doesn't fight the playback cursor.
    st.shared.hover_t = None;
    if t >= t1 {
        st.playback.playing = false;
    }
    // A zoom asked for but not yet drawn is the view. A view outside the log is the
    // plots' placeholder before they have drawn: not one to follow.
    let view = st.shared.zoom_to.or(st.shared.view_x).filter(|v| v.1 > t0 && v.0 < t1);
    if let Some(v) = view.and_then(|v| follow(v, t)) {
        st.shared.zoom(Some(v));
    }
    ctx.request_repaint();
}

/// ▶ / ⏸ and the speed, for the menu bar (laid out right to left).
pub fn controls(ui: &mut egui::Ui, st: &mut AppState) {
    let Some((t0, t1)) = st.time_span() else { return };
    // While a log is live, the button follows its newest data instead of playing.
    // While the log the panes show is live, the button follows its newest data instead of
    // playing. On a recorded log beside it, it plays as ever.
    let live = st.current_log().is_some_and(|l| l.is_live());
    let pb = &mut st.playback;
    if !live {
        egui::ComboBox::from_id_salt("play-speed")
            .width(52.0)
            .selected_text(format!("{}×", pb.speed))
            // Open while Pause at notes is ticked; a speed closes it.
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                for s in SPEEDS {
                    if ui.selectable_value(&mut pb.speed, s, format!("{s}×")).clicked() {
                        ui.close();
                    }
                }
                ui.separator();
                ui.checkbox(&mut st.settings.pause_at_notes, "Pause at notes")
                    .on_hover_text("Stop at the start of each note on the log shown, and select it in Notes");
            })
            .response
            .on_hover_text("Playback speed");
    }
    let on = if live { st.shared.following } else { pb.playing };
    let tip = match (live, on) {
        (true, true) => "Stop following the live data (Space)",
        (true, false) => "Follow the live data (Space)",
        (false, true) => "Pause (Space)",
        (false, false) => "Play from the cursor (Space)",
    };
    let space = ui.ctx().input(|i| i.key_pressed(egui::Key::Space)) && !ui.ctx().egui_wants_keyboard_input();
    // ⏭ (right of ▶, drawn first as the bar runs right to left) and ⏮ (left of it).
    let to_end = !live && skip_button(ui, true, "To the end (End)").clicked();
    // The icon is drawn: the fonts have ▶ but not ⏸.
    // Green, so it stands out among the menu bar's plain buttons: a filled green button with
    // a white triangle to start, green bars on a plain button while playing.
    let h = ui.spacing().interact_size.y;
    let green = if ui.visuals().dark_mode {
        egui::Color32::from_rgb(46, 160, 80)
    } else {
        egui::Color32::from_rgb(30, 140, 60)
    };
    let mut button = egui::Button::new("").min_size(egui::vec2(h * 1.4, h));
    if !on {
        button = button.fill(green);
    }
    let resp = ui.add(button).on_hover_text(tip);
    let col = if on {
        green
    } else if resp.hovered() {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_gray(245)
    };
    let c = resp.rect.center();
    let s = h * 0.22;
    if on {
        for dx in [-s * 0.6, s * 0.6] {
            let r = egui::Rect::from_center_size(c + egui::vec2(dx, 0.0), egui::vec2(s * 0.55, s * 2.0));
            ui.painter().rect_filled(r, 0.0, col);
        }
    } else {
        let pts = vec![c + egui::vec2(-s * 0.8, -s), c + egui::vec2(s, 0.0), c + egui::vec2(-s * 0.8, s)];
        ui.painter().add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
    }
    if (resp.clicked() || space) && live {
        st.shared.following = !on;
        st.playback.playing = false;
    } else if resp.clicked() || space {
        pb.playing = !pb.playing;
        // At the end: start over.
        if pb.playing && st.shared.cursor_t.is_some_and(|t| t >= t1) {
            st.shared.cursor_t = Some(t0);
        }
        // From the start of what the plots show, if there is no cursor.
        if pb.playing && st.shared.cursor_t.is_none() {
            st.shared.cursor_t = Some(st.shared.view_x.map_or(t0, |v| v.0.max(t0)));
        }
    }
    if !live && skip_button(ui, false, "To the start (Home)").clicked() {
        move_cursor(st, t0);
    }
    if to_end {
        move_cursor(st, t1);
    }
}

/// ⏮ or ⏭ (`to_end`), drawn, as the fonts lack them; plain, so only ▶ stands out.
fn skip_button(ui: &mut egui::Ui, to_end: bool, tip: &str) -> egui::Response {
    let h = ui.spacing().interact_size.y;
    let s = h * 0.22;
    let resp = ui.add(egui::Button::new("").min_size(egui::vec2(h * 1.2, h))).on_hover_text(tip);
    let col = ui.style().interact(&resp).fg_stroke.color;
    let c = resp.rect.center();
    // Drawn as ⏮; mirrored for ⏭.
    let x = if to_end { -1.0 } else { 1.0 };
    let bar = egui::Rect::from_center_size(c + egui::vec2(-s * 0.9 * x, 0.0), egui::vec2(s * 0.35, s * 2.0));
    ui.painter().rect_filled(bar, 0.0, col);
    let pts = vec![c + egui::vec2(s * 0.9 * x, -s), c + egui::vec2(-s * 0.6 * x, 0.0), c + egui::vec2(s * 0.9 * x, s)];
    // The same winding as ⏮, for the fill's edge smoothing.
    let pts = if to_end { pts.into_iter().rev().collect() } else { pts };
    ui.painter().add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plots_follow_the_cursor() {
        assert_eq!(follow((0.0, 10.0), 5.0), None);
        // Just past the right edge: the view moves on, the cursor near its left.
        assert_eq!(follow((0.0, 10.0), 11.0), Some((10.0, 20.0)));
        // Far away (a jump): centered.
        assert_eq!(follow((0.0, 10.0), 50.0), Some((45.0, 55.0)));
        assert_eq!(follow((0.0, 10.0), -3.0), Some((-8.0, 2.0)));
    }
}
