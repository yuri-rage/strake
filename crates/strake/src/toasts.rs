//! Notices as toasts: small cards in the bottom-right corner, drawn over the panes so the
//! layout never moves. Information fades after a few seconds and errors stay longer; hovering
//! a toast keeps it. Every notice is also kept in the session history (Help → Notices this
//! session); the menu bar counts the ones not seen there yet.

use crate::state::{AppState, DialectStatus};
use egui::{Align2, RichText};

const INFO_SECS: f64 = 6.0;
const ERROR_SECS: f64 = 15.0;
const FADE_SECS: f64 = 0.8;
const MAX_SHOWN: usize = 5;
const TEXT_WIDTH: f32 = 420.0;

/// A notice from this session, kept for the Info tab.
pub struct Notice {
    pub text: String,
    pub is_err: bool,
    /// Seconds since the app started.
    pub at: f64,
}

struct Toast {
    text: String,
    is_err: bool,
    expires: f64,
}

#[derive(Default)]
pub struct Toasts {
    live: Vec<Toast>,
}

impl Toasts {
    /// Move new notices from `st.notices` into the history and onto the screen, then draw.
    pub fn show(&mut self, ctx: &egui::Context, st: &mut AppState) {
        let now = ctx.input(|i| i.time);
        for (text, is_err) in st.notices.drain(..) {
            let life = if is_err { ERROR_SECS } else { INFO_SECS };
            self.live.push(Toast { text: text.clone(), is_err, expires: now + life });
            st.notice_log.push(Notice { text, is_err, at: now });
        }
        self.live.retain(|t| t.expires > now);
        let dialect_offer = match &st.dialect_status {
            DialectStatus::Available(v) if st.settings.dismissed_dialect.as_deref() != Some(&v.sha) => Some(v.clone()),
            _ => None,
        };
        if self.live.is_empty() && dialect_offer.is_none() {
            return;
        }

        let mut dismiss = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                // Oldest first, so the newest sits nearest the corner.
                let first = self.live.len().saturating_sub(MAX_SHOWN);
                for (i, t) in self.live.iter_mut().enumerate().skip(first) {
                    let left = t.expires - now;
                    let resp = ui
                        .scope(|ui| {
                            ui.multiply_opacity((left / FADE_SECS).clamp(0.0, 1.0) as f32);
                            card(ui, |ui| {
                                let c = if t.is_err { ui.visuals().error_fg_color } else { ui.visuals().text_color() };
                                // Wrap the text short of the full width, so "×" always fits beside it.
                                ui.scope(|ui| {
                                    ui.set_max_width(TEXT_WIDTH);
                                    ui.label(RichText::new(&t.text).color(c));
                                });
                                if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                                    dismiss = Some(i);
                                }
                            })
                        })
                        .inner;
                    // Hovering keeps a toast up (and fully visible).
                    if resp.contains_pointer() {
                        t.expires = t.expires.max(now + 2.0);
                    }
                }
                if let Some(v) = dialect_offer {
                    card(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Newer MAVLink definitions are available ({} from {}).",
                                    v.short(),
                                    v.date
                                ))
                                .color(ui.visuals().hyperlink_color),
                            );
                            ui.horizontal(|ui| {
                                if ui.button("Update").clicked() {
                                    st.install_dialect(v.clone());
                                }
                                if ui.button("Not now").clicked() {
                                    st.settings.dismissed_dialect = Some(v.sha.clone());
                                }
                            });
                        });
                    });
                }
            });
        if let Some(i) = dismiss {
            self.live.remove(i);
        }
        // Wake up for the next fade or expiry even if nothing else happens.
        if let Some(next) = self.live.iter().map(|t| t.expires - now).reduce(f64::min) {
            let wait = if next <= FADE_SECS { 1.0 / 30.0 } else { next - FADE_SECS };
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.0)));
        }
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    egui::Frame::popup(ui.style())
        .show(ui, |ui| {
            ui.horizontal_top(|ui| add(ui));
        })
        .response
}

/// The menu bar's count of notices not yet seen in the history (nothing when there are
/// none), in the error color when one is an error. True when clicked: open the history.
pub fn unseen_badge(ui: &mut egui::Ui, unseen: &[Notice]) -> bool {
    if unseen.is_empty() {
        return false;
    }
    let errors = unseen.iter().filter(|n| n.is_err).count();
    let n = unseen.len();
    let text = match (n, errors) {
        (1, 1) => "1 error".to_string(),
        (_, 0) => format!("{n} notice{}", if n == 1 { "" } else { "s" }),
        (_, e) => format!("{n} notices, {e} error{}", if e == 1 { "" } else { "s" }),
    };
    let color = if errors > 0 { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() };
    let latest = &unseen[n - 1].text;
    ui.add(egui::Button::new(RichText::new(text).color(color).small()).frame(false))
        .on_hover_text(format!("Latest: {latest}\nClick for this session's notices"))
        .clicked()
}

/// Help → Notices this session: the notices shown so far, which close on their own.
pub fn history_window(ctx: &egui::Context, open: &mut bool, st: &AppState) {
    if !*open {
        return;
    }
    let title = format!("Notices this session ({})", st.notice_log.len());
    if crate::dialog::modal(ctx, "notice-history", &title, 560.0, |ui| {
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| history_ui(ui, st));
    }) {
        *open = false;
    }
}

/// The session's notices, newest first.
pub fn history_ui(ui: &mut egui::Ui, st: &AppState) {
    if st.notice_log.is_empty() {
        ui.label(RichText::new("None yet").weak());
        return;
    }
    egui::Grid::new("notice-history").num_columns(2).striped(true).show(ui, |ui| {
        for n in st.notice_log.iter().rev() {
            let s = n.at as u64;
            ui.label(RichText::new(format!("+{:02}:{:02}", s / 60, s % 60)).monospace().weak())
                .on_hover_text("Time since Strake started");
            let c = if n.is_err { ui.visuals().error_fg_color } else { ui.visuals().text_color() };
            ui.label(RichText::new(&n.text).color(c));
            ui.end_row();
        }
    });
}
