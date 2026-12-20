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

/// Advance the cursor by the time since the last frame. Call once a frame.
pub fn tick(ctx: &egui::Context, st: &mut AppState) {
    if !st.playback.playing {
        return;
    }
    let Some((t0, t1)) = st.time_span() else {
        st.playback.playing = false;
        return;
    };
    // A long frame (a load, a dialog) shouldn't jump far ahead.
    let dt = ctx.input(|i| i.unstable_dt).min(0.1) as f64;
    let t = st.shared.cursor_t.filter(|t| (t0..t1).contains(t)).unwrap_or(t0) + dt * st.playback.speed;
    let t = t.min(t1);
    st.shared.cursor_t = Some(t);
    // While playing, ignore hover so moving the mouse doesn't fight the playback cursor.
    st.shared.hover_t = None;
    if t >= t1 {
        st.playback.playing = false;
    }
    // A zoom asked for but not yet drawn is the view (the plots report a placeholder
    // until they have drawn once).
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
    let pb = &mut st.playback;
    egui::ComboBox::from_id_salt("play-speed")
        .width(52.0)
        .selected_text(format!("{}×", pb.speed))
        .show_ui(ui, |ui| {
            for s in SPEEDS {
                ui.selectable_value(&mut pb.speed, s, format!("{s}×"));
            }
        })
        .response
        .on_hover_text("Playback speed");
    let tip = if pb.playing { "Pause (Space)" } else { "Play from the cursor (Space)" };
    let space = ui.ctx().input(|i| i.key_pressed(egui::Key::Space)) && !ui.ctx().egui_wants_keyboard_input();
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
    if !pb.playing {
        button = button.fill(green);
    }
    let resp = ui.add(button).on_hover_text(tip);
    let col = if pb.playing {
        green
    } else if resp.hovered() {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_gray(245)
    };
    let c = resp.rect.center();
    let s = h * 0.22;
    if pb.playing {
        for dx in [-s * 0.6, s * 0.6] {
            let r = egui::Rect::from_center_size(c + egui::vec2(dx, 0.0), egui::vec2(s * 0.55, s * 2.0));
            ui.painter().rect_filled(r, 0.0, col);
        }
    } else {
        let pts = vec![c + egui::vec2(-s * 0.8, -s), c + egui::vec2(s, 0.0), c + egui::vec2(-s * 0.8, s)];
        ui.painter().add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
    }
    if resp.clicked() || space {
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
