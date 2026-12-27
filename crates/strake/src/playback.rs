//! Playback: the cursor moves through the log in real time (or faster), and every pane
//! that follows the cursor (map, 3D view, HUD, Rows, values) moves with it. The plots
//! scroll to keep it in view. It runs forward (▶, Space) or backward (◀, Shift+Space).

use crate::state::AppState;

pub const SPEEDS: [f64; 8] = [0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0];

pub struct Playback {
    pub playing: bool,
    /// Playing backward (◀); kept while paused, but each start sets it.
    pub reverse: bool,
    pub speed: f64,
}

impl Default for Playback {
    fn default() -> Self {
        Playback { playing: false, reverse: false, speed: 1.0 }
    }
}

/// Where the plots should be for the cursor at `t`: unchanged while it is inside the view,
/// else moved on by most of a width so it reads ahead (or centered, if it jumped far).
/// Moved on to the left for a cursor just past the left edge (playing backward).
pub(crate) fn follow(view: (f64, f64), t: f64) -> Option<(f64, f64)> {
    let (a, b) = view;
    let w = b - a;
    if t >= a && t <= b {
        None
    } else if t > b && t < b + w {
        Some((t - 0.1 * w, t + 0.9 * w))
    } else if t < a && t > a - w {
        Some((t - 0.9 * w, t + 0.1 * w))
    } else {
        Some((t - w / 2.0, t + w / 2.0))
    }
}

/// ▶ (`reverse` false) or ◀ pressed, or Shift+Space (as ◀): pauses playback going that way,
/// else plays that way (also when playing the other way).
pub fn toggle(st: &mut AppState, reverse: bool) {
    if st.playback.playing && st.playback.reverse == reverse {
        st.playback.playing = false;
    } else {
        start(st, reverse);
    }
}

/// Play forward or backward from the cursor. At the end going forward, or at the start going
/// backward, it starts over from the other end. Without a cursor, from the edge of what the
/// plots show that it moves away from.
pub fn start(st: &mut AppState, reverse: bool) {
    let Some((t0, t1)) = st.time_span() else { return };
    st.playback.playing = true;
    st.playback.reverse = reverse;
    // A view outside the log is the plots' placeholder before they have drawn (as in `tick`).
    let view = st.shared.view_x.filter(|v| v.1 > t0 && v.0 < t1);
    let c = &mut st.shared.cursor_t;
    if reverse {
        if c.is_some_and(|t| t <= t0) {
            *c = Some(t1);
        }
        if c.is_none() {
            *c = Some(view.map_or(t1, |v| v.1.min(t1)));
        }
    } else {
        if c.is_some_and(|t| t >= t1) {
            *c = Some(t0);
        }
        if c.is_none() {
            *c = Some(view.map_or(t0, |v| v.0.max(t0)));
        }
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

/// The first note on the log shown that playback passes going from `from` to `to` (plots'
/// timeline; backward when `to` is before `from`), outside the time a filter hides
/// (`kept`): where it starts, and its id. A note starting at `from` itself is not passed:
/// playback paused there before.
fn note_between(st: &AppState, kept: Option<&[(f64, f64)]>, from: f64, to: f64) -> Option<(f64, u64)> {
    let l = st.current_log()?;
    let off = l.offset();
    let passed = |t: f64| if to >= from { t > from && t <= to } else { t < from && t >= to };
    st.notes
        .shown(l.id)
        .iter()
        .map(|s| (s.note.t0 + off, s.note.id))
        .filter(|(t, _)| passed(*t) && crate::time_filter::shows(kept, *t))
        .min_by(|x, y| (x.0 - from).abs().total_cmp(&(y.0 - from).abs()))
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
    let reverse = st.playback.reverse;
    let from = st.shared.cursor_t.filter(|t| (t0..=t1).contains(t)).unwrap_or(if reverse { t1 } else { t0 });
    // With a filter, the time it hides (in the log the panes show) is skipped; past the
    // last kept stretch (the first, going backward), playback ends.
    let kept = st.current_log().and_then(|l| crate::time_filter::spans(st, l.id));
    let mut t = if reverse {
        // No sound backward (`sound_tick`): the frame's time alone.
        let t = from - dt * st.playback.speed;
        crate::time_filter::prev_shown(kept.as_deref(), t).unwrap_or(t0).max(t0)
    } else {
        // The sound's time, when it plays in step: it holds the cursor while a start is
        // about to be heard (allowing for the rounding of converting times there and back).
        let t = heard.filter(|t| *t >= from - 1e-6).map_or(from + dt * st.playback.speed, |t| t.max(from));
        crate::time_filter::next_shown(kept.as_deref(), t).unwrap_or(t1).min(t1)
    };
    // Stopping at the first note passed, selected to read.
    if let Some((at, id)) = st.settings.pause_at_notes.then(|| note_between(st, kept.as_deref(), from, t)).flatten() {
        t = at;
        st.playback.playing = false;
        st.notes.select(Some(id));
    }
    st.shared.cursor_t = Some(t);
    // While playing, ignore hover so moving the mouse doesn't fight the playback cursor.
    st.shared.hover_t = None;
    if (reverse && t <= t0) || (!reverse && t >= t1) {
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

/// ◀, ▶ / ⏸ and the speed, for the menu bar (laid out right to left).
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
    let forward = if live { st.shared.following } else { pb.playing && !pb.reverse };
    let backward = !live && pb.playing && pb.reverse;
    let tip = match (live, forward) {
        (true, true) => "Stop following the live data (Space)",
        (true, false) => "Follow the live data (Space)",
        (false, true) => "Pause (Space)",
        (false, false) if backward => "Play forward from the cursor",
        (false, false) => "Play from the cursor (Space)",
    };
    // Space pauses whichever way it plays, else plays forward; Shift+Space does what ◀ does.
    // Not with Ctrl, Alt or Cmd held: those are shortcuts of their own.
    let space = crate::util::bare_keys_free(ui.ctx())
        .then(|| {
            ui.ctx().input(|i| {
                let m = i.modifiers;
                (i.key_pressed(egui::Key::Space) && !m.ctrl && !m.alt && !m.command).then_some(m.shift)
            })
        })
        .flatten();
    // ⏭ (right of ▶, drawn first as the bar runs right to left), then ◀ and ⏮ left of it.
    let to_end = !live && skip_button(ui, true, "To the end (End)").clicked();
    // Green, so it stands out among the menu bar's plain buttons: a filled green button with
    // a white triangle to start, green bars on a plain button while playing.
    let green = if ui.visuals().dark_mode {
        egui::Color32::from_rgb(46, 160, 80)
    } else {
        egui::Color32::from_rgb(30, 140, 60)
    };
    let play = play_button(ui, false, forward, green, tip);
    if live {
        // A live log has no backward: Shift+Space does nothing.
        if play.clicked() || space == Some(false) {
            st.shared.following = !forward;
            st.playback.playing = false;
        }
        return;
    }
    let tip = if backward { "Pause (Space)" } else { "Play backward from the cursor (Shift+Space)" };
    let back = play_button(ui, true, backward, green, tip);
    match space {
        Some(true) => toggle(st, true),
        Some(false) if st.playback.playing => st.playback.playing = false,
        Some(false) => start(st, false),
        None => {}
    }
    if play.clicked() {
        toggle(st, false);
    }
    if back.clicked() {
        toggle(st, true);
    }
    if skip_button(ui, false, "To the start (Home)").clicked() {
        move_cursor(st, t0);
    }
    if to_end {
        move_cursor(st, t1);
    }
}

/// ▶, or ◀ (`reverse`), drawn, as the fonts lack ⏸; bars while playing (`on`). ▶ is filled
/// green to start; ◀ is plain, so only ▶ stands out, with green bars while it plays.
fn play_button(ui: &mut egui::Ui, reverse: bool, on: bool, green: egui::Color32, tip: &str) -> egui::Response {
    let h = ui.spacing().interact_size.y;
    let mut button = egui::Button::new("").min_size(egui::vec2(h * if reverse { 1.2 } else { 1.4 }, h));
    if !on && !reverse {
        button = button.fill(green);
    }
    let resp = ui.add(button).on_hover_text(tip);
    let col = if on {
        green
    } else if reverse {
        ui.style().interact(&resp).fg_stroke.color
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
        let x = if reverse { -1.0 } else { 1.0 };
        let pts = vec![c + egui::vec2(-s * 0.8 * x, -s), c + egui::vec2(s * x, 0.0), c + egui::vec2(-s * 0.8 * x, s)];
        // The same winding either way, for the fill's edge smoothing.
        let pts = if reverse { pts.into_iter().rev().collect() } else { pts };
        ui.painter().add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
    }
    resp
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
        // Just past the left edge (playing backward): moved on to the left.
        assert_eq!(follow((0.0, 10.0), -1.0), Some((-10.0, 0.0)));
        assert_eq!(follow((0.0, 10.0), -13.0), Some((-18.0, -8.0)));
    }

    /// Without a cursor, playback starts at the edge of the view, but not at a view outside
    /// the log (the plots' placeholder before they have drawn).
    #[test]
    fn a_start_without_a_cursor_stays_in_the_log() {
        let dir = std::env::temp_dir().join(format!("strake-playstart-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "time,a\n100,1\n105,2\n110,3\n").unwrap();
        let mut st = AppState::new(egui::Context::default(), crate::state::Settings::default());
        st.open(path);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while (st.logs.is_empty() || !st.loading.is_empty()) && std::time::Instant::now() < until {
            st.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let (t0, t1) = st.time_span().unwrap();
        for reverse in [false, true] {
            st.shared.cursor_t = None;
            st.shared.view_x = Some((t1 + 100.0, t1 + 101.0));
            start(&mut st, reverse);
            assert_eq!(st.shared.cursor_t, Some(if reverse { t1 } else { t0 }), "reverse {reverse}");
        }
        st.shared.cursor_t = None;
        st.shared.view_x = Some((t0 + 2.0, t0 + 8.0));
        start(&mut st, true);
        assert_eq!(st.shared.cursor_t, Some(t0 + 8.0), "from the view's right edge");
        let _ = std::fs::remove_dir_all(dir);
    }
}
