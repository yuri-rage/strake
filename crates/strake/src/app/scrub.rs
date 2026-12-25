//! The cursor moved from the keyboard: ←/→ to the previous or next sample of the active
//! plot, with Shift by a second, with Alt (Option on macOS) by ten; Home and End to the start
//! and end of the logs. Each is in the command palette too.
//!
//! The keys are read after the panes, so a pane that uses arrows (the video overlay's
//! editor) keeps them, and only when nothing else would take them: not while typing, while
//! a control has keyboard focus, or while a menu, the palette or a dialog is open. Help is
//! a window beside the panes, not a dialog: the keys work while it is open, as Space does.

use super::App;
use egui::{Key, KeyboardShortcut, Modifiers};

/// Where the cursor goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Scrub {
    /// To the previous (back) or next sample of the active plot's visible series.
    Sample {
        back: bool,
    },
    /// By this many seconds (negative: back).
    By(f64),
    Start,
    End,
}

/// With nothing plotted to step through, a sample step moves this far.
const NO_SAMPLES_STEP: f64 = 0.1;

/// Each key and what it does, the most specific first: egui ignores an extra Shift or Alt when
/// matching, so Alt+← would also match Shift+← and a bare ←.
pub(super) const KEYS: [(KeyboardShortcut, Scrub, &str); 8] = [
    (KeyboardShortcut::new(Modifiers::ALT, Key::ArrowLeft), Scrub::By(-10.0), "Cursor back 10 s"),
    (KeyboardShortcut::new(Modifiers::ALT, Key::ArrowRight), Scrub::By(10.0), "Cursor forward 10 s"),
    (KeyboardShortcut::new(Modifiers::SHIFT, Key::ArrowLeft), Scrub::By(-1.0), "Cursor back 1 s"),
    (KeyboardShortcut::new(Modifiers::SHIFT, Key::ArrowRight), Scrub::By(1.0), "Cursor forward 1 s"),
    (KeyboardShortcut::new(Modifiers::NONE, Key::ArrowLeft), Scrub::Sample { back: true }, "Cursor back a sample"),
    (KeyboardShortcut::new(Modifiers::NONE, Key::ArrowRight), Scrub::Sample { back: false }, "Cursor forward a sample"),
    (KeyboardShortcut::new(Modifiers::NONE, Key::Home), Scrub::Start, "Cursor to the start"),
    (KeyboardShortcut::new(Modifiers::NONE, Key::End), Scrub::End, "Cursor to the end"),
];

impl App {
    /// The keys above, once a frame, after the panes.
    pub(super) fn scrub_keys(&mut self, ctx: &egui::Context) {
        let busy = ctx.egui_wants_keyboard_input()
            || ctx.memory(|m| m.focused().is_some())
            || ctx.any_popup_open()
            || self.palette.open
            // Preferences, log download and the other dialogs (as of last frame).
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.prefs.open;
        if busy || self.st.logs.is_empty() {
            return;
        }
        let found = ctx.input_mut(|i| KEYS.iter().find(|(k, _, _)| i.consume_shortcut(k)).map(|(_, s, _)| *s));
        if let Some(s) = found {
            self.scrub(s);
            ctx.request_repaint();
        }
    }

    /// Move the cursor (see [`Scrub`]); without one, from the start of what the plots show.
    pub(super) fn scrub(&mut self, s: Scrub) {
        let Some((t0, t1)) = self.st.time_span() else { return };
        let from = self.st.shared.cursor_t.or(self.st.shared.view_x.map(|v| v.0.max(t0))).unwrap_or(t0);
        let t = match s {
            Scrub::Start => t0,
            Scrub::End => t1,
            Scrub::By(d) => from + d,
            Scrub::Sample { back } => {
                let around =
                    self.st.shared.active_plot.and_then(|id| self.plot_mut(id)).map(|p| p.samples_around(from));
                let near = around.and_then(|(before, after)| if back { before } else { after });
                near.unwrap_or(if back { from - NO_SAMPLES_STEP } else { from + NO_SAMPLES_STEP })
            }
        };
        crate::playback::move_cursor(&mut self.st, t.clamp(t0, t1));
    }
}
