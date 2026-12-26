//! Preferences dialog: application-level settings kept separate from the per-log Info pane.

use crate::state::{AppState, DialectStatus};
use egui::{RichText, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum PrefSection {
    #[default]
    Appearance,
    Definitions,
    Storage,
    Connections,
    Updates,
}

impl PrefSection {
    const ALL: [PrefSection; 5] = [
        PrefSection::Appearance,
        PrefSection::Definitions,
        PrefSection::Storage,
        PrefSection::Connections,
        PrefSection::Updates,
    ];

    fn label(self) -> &'static str {
        match self {
            PrefSection::Appearance => "Appearance",
            PrefSection::Definitions => "Definitions",
            PrefSection::Storage => "Storage",
            PrefSection::Connections => "Connections",
            PrefSection::Updates => "Updates",
        }
    }
}

#[derive(Default)]
pub struct PrefsState {
    pub open: bool,
    pub section: PrefSection,
}

impl PrefsState {
    pub fn open_section(&mut self, section: PrefSection) {
        self.open = true;
        self.section = section;
    }
}

fn section_heading(ui: &mut Ui, s: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(s).strong());
    ui.add_space(2.0);
}

pub fn window(ctx: &egui::Context, prefs: &mut PrefsState, st: &mut AppState) {
    if !prefs.open {
        return;
    }
    let body_h = 380.0_f32.min((ctx.content_rect().height() * 0.68).max(200.0));
    let closed = crate::dialog::modal(ctx, "preferences", "Preferences", 560.0, |ui| {
        let sections: Vec<(PrefSection, &str, &str)> = PrefSection::ALL.iter().map(|s| (*s, s.label(), "")).collect();
        crate::util::segmented_value(ui, &mut prefs.section, &sections);
        ui.add_space(6.0);
        // Fixed scroll area height so switching tabs never resizes or shifts the dialog.
        egui::ScrollArea::vertical()
            .id_salt(("prefs-body", prefs.section as u8))
            .min_scrolled_height(body_h)
            .max_height(body_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match prefs.section {
                    PrefSection::Appearance => {
                        section_heading(ui, "Theme");
                        ui.horizontal_wrapped(|ui| {
                            for t in crate::theme::ThemeChoice::ALL {
                                if ui.radio_value(&mut st.settings.theme, t, t.label()).clicked() {
                                    crate::theme::apply(ui.ctx(), t);
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Colors:");
                            for f in crate::theme::ThemeFamily::ALL {
                                if ui.radio_value(&mut st.settings.theme_family, f, f.label()).clicked() {
                                    crate::theme::set_family(ui.ctx(), f);
                                }
                            }
                        })
                        .response
                        .on_hover_text(
                            "Each has a dark and a light version, and its own plot colors, checked for \
                             contrast and color-blind readers. Series keep their place in the palette \
                             when you switch.",
                        );
                        ui.add_space(8.0);
                        section_heading(ui, "Vehicle");
                        vehicle_color_ui(ui, st);
                        ui.add_space(8.0);
                        section_heading(ui, "Units");
                        units_ui(ui, st);
                    }
                    PrefSection::Definitions => {
                        section_heading(ui, "MAVLink definitions (for .tlog)");
                        dialect_ui(ui, st);
                        ui.add_space(8.0);
                        section_heading(ui, "Names for discrete log values");
                        log_enums_ui(ui, st);
                    }
                    PrefSection::Storage => {
                        section_heading(ui, "Cache");
                        storage_ui(ui, st);
                    }
                    PrefSection::Connections => {
                        section_heading(ui, "Log downloads");
                        let dir = crate::live::download_dir(st);
                        if crate::live::download_options(ui, &mut st.settings, dir.as_deref()) {
                            crate::live::choose_download_dir(st);
                        }
                        ui.add_space(8.0);
                        section_heading(ui, "Trusted certificates (wss://)");
                        trusted_certs_ui(ui, st);
                    }
                    PrefSection::Updates => {
                        section_heading(ui, "App updates");
                        app_updates_ui(ui, st);
                    }
                }
            });
    });
    if closed {
        prefs.open = false;
    }
}

/// Units for the numbers strake works out (HUD, Info, map and 3D labels, Log finder).
fn units_ui(ui: &mut Ui, st: &mut AppState) {
    use crate::units::{Length, Speed, Units};
    let u = &mut st.settings.units;
    // A preset, highlighted while the units match it.
    let names: Vec<(&str, &str)> = Units::PRESETS.iter().map(|(n, _)| (*n, "")).collect();
    let now = Units::PRESETS.iter().position(|(_, p)| p == u);
    if let Some(i) = crate::util::segmented(ui, now, &names) {
        *u = Units::PRESETS[i].1;
    }
    egui::Grid::new("prefs-units").num_columns(2).show(ui, |ui| {
        ui.label("Altitude and distance");
        ui.horizontal_wrapped(|ui| {
            for l in Length::ALL {
                ui.radio_value(&mut u.length, l, l.label());
            }
        });
        ui.end_row();
        ui.label("Speed");
        ui.horizontal(|ui| {
            for s in Speed::ALL {
                ui.radio_value(&mut u.speed, s, s.symbol());
            }
        });
        ui.end_row();
    });
    ui.label(
        RichText::new(
            "For the HUD, Info, map and 3D view labels and Log finder; climb rate is in ft/min with feet. Log \
             fields stay as logged in plots, Rows and exports: convert one with feet(), knots(), kmh() or mph() \
             in its expression, or from its right-click menu.",
        )
        .weak()
        .small(),
    );
}

/// The vehicle's color on the map and in the 3D view.
fn vehicle_color_ui(ui: &mut Ui, st: &mut AppState) {
    ui.horizontal(|ui| {
        ui.label("Color on the map and in the 3D view");
        egui::color_picker::color_edit_button_srgb(ui, &mut st.settings.vehicle_color);
        hex_color_edit(ui, &mut st.settings.vehicle_color);
        let default = crate::vehicle_icon::DEFAULT_COLOR;
        if ui
            .add_enabled(st.settings.vehicle_color != default, egui::Button::new("Reset"))
            .on_hover_text("Back to the default, lime yellow")
            .clicked()
        {
            st.settings.vehicle_color = default;
        }
    });
    ui.label(
        RichText::new(
            "Darker shades of it mark the sides and underside of the 3D model; a light color shows best on imagery.",
        )
        .weak()
        .small(),
    );
}

/// A hex field beside a color button: `#ebfe16`, `ebfe16` or the short `#ebf`. The text
/// being typed is kept while the field has focus, and the color changes as soon as it
/// parses; otherwise the field shows the color.
fn hex_color_edit(ui: &mut Ui, color: &mut [u8; 3]) {
    let id = ui.make_persistent_id("hex_color");
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| to_hex(*color));
    let valid = parse_hex(&text).is_some();
    let edit = egui::TextEdit::singleline(&mut text).desired_width(64.0).font(egui::TextStyle::Monospace);
    let resp = ui
        .add(if valid { edit } else { edit.text_color(ui.visuals().error_fg_color) })
        .on_hover_text("Hex color: #rrggbb or #rgb");
    if resp.changed() {
        if let Some(c) = parse_hex(&text) {
            *color = c;
        }
    }
    if resp.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

/// `#rrggbb`, lowercase.
fn to_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// `#rrggbb` or `#rgb`, the `#` optional, any case, spaces around ignored.
fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    // (from_str_radix alone takes a leading `+`: "#+a+b+c")
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize, n: usize| u8::from_str_radix(&s[i..i + n], 16).ok();
    match s.len() {
        6 => Some([digit(0, 2)?, digit(2, 2)?, digit(4, 2)?]),
        3 => Some([digit(0, 1)? * 17, digit(1, 1)? * 17, digit(2, 1)? * 17]),
        _ => None,
    }
}

fn dialect_ui(ui: &mut Ui, st: &mut AppState) {
    ui.label(format!("In use: {} — {} messages", st.dialect_source.describe(), st.dialect.message_count()));
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        match &st.dialect_status {
            DialectStatus::Idle | DialectStatus::UpToDate | DialectStatus::Error(_) => {
                if st.dialect_source.version().is_some() && ui.button("Check for updates").clicked() {
                    st.check_dialect_updates();
                }
            }
            DialectStatus::Checking => {
                ui.spinner();
                ui.label("Checking ArduPilot/mavlink…");
            }
            DialectStatus::Installing => {
                ui.spinner();
                ui.label("Downloading…");
            }
            DialectStatus::Available(v) => {
                let v = v.clone();
                ui.label(format!("Update available: {} ({})", v.short(), v.date));
                if ui.button("Update").clicked() {
                    st.install_dialect(v);
                }
            }
        }
        if ui
            .button("Use custom folder…")
            .on_hover_text("A folder containing ardupilotmega.xml and its includes")
            .clicked()
        {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                st.set_custom_dialect_dir(Some(d));
            }
        }
        if st.settings.custom_dialect_dir.is_some() && ui.button("Stop using custom folder").clicked() {
            st.set_custom_dialect_dir(None);
        }
    });
    match &st.dialect_status {
        DialectStatus::UpToDate => {
            ui.label(RichText::new("Up to date").weak());
        }
        DialectStatus::Error(e) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("Update check failed: {e}"));
        }
        _ => {}
    }
    ui.checkbox(&mut st.settings.check_dialect_updates, "Check for new definitions at startup");
}

fn log_enums_ui(ui: &mut Ui, st: &mut AppState) {
    ui.label(
        "Fields like GPS.Status, MODE.Rsn or XKF4.SS show names (RTK_FIXED, RC_COMMAND, …) at the \
         cursor, in tooltips and on the value axis. DataFlash names come from ArduPilot's log \
         metadata; telemetry logs use the MAVLink definitions above.",
    );
    ui.add_space(2.0);
    let source = match &st.log_enums.source {
        crate::discrete::TableSource::Bundled => "bundled with Strake".to_string(),
        crate::discrete::TableSource::Downloaded(d) => format!("downloaded {d}"),
    };
    ui.label(format!("{} named DataFlash fields, {source}.", st.log_enums.field_count()));
    ui.horizontal_wrapped(|ui| {
        let busy = st.log_enums_busy;
        if ui
            .add_enabled(!busy, egui::Button::new("Update from ardupilot.org"))
            .on_hover_text("Download the current tables from autotest.ardupilot.org (all vehicles)")
            .clicked()
        {
            st.update_log_enums();
        }
        if busy {
            ui.spinner();
        }
    });
}

/// The cache's limit, and what it holds.
fn storage_ui(ui: &mut Ui, st: &mut AppState) {
    use crate::cache::{MB, MIN_LIMIT_MB};
    let (usage, trimming) = crate::cache::usage(std::time::Duration::from_secs(5));
    if trimming {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    ui.horizontal(|ui| {
        let label = ui.label("Keep the cache under");
        let limit = &mut st.settings.cache_limit_mb;
        let r = ui
            .add(egui::DragValue::new(limit).range(MIN_LIMIT_MB..=100_000).speed(10.0).suffix(" MB"))
            .labelled_by(label.id);
        // Typed or stepped at once; dragged, when let go.
        if (r.changed() && !r.dragged()) || r.drag_stopped() {
            crate::cache::set_limit(*limit);
        }
    });
    let mb = |b: u64| format!("{} MB", (b + MB / 2) / MB);
    match usage {
        Some(u) => {
            ui.label(format!(
                "In use: {} (terrain and imagery {}, map tiles {}, parameter descriptions {})",
                mb(u.total()),
                mb(u.terrain),
                mb(u.tiles),
                mb(u.params)
            ));
            if u.tiles_cleared_next {
                ui.label("The map tiles are cleared the next time Strake starts.");
            }
        }
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Measuring…");
            });
        }
    }
    ui.label(
        RichText::new(
            "Map and 3D view tiles and parameter descriptions are downloaded once and kept in the cache \
             folder, counted by the space they take on the disk. Over the limit, the least recently used terrain and imagery are deleted; the map tiles are \
             cleared at the next start once they hold a quarter of it.",
        )
        .weak()
        .small(),
    );
}

/// The self-signed certificates trusted for `wss://` links, each with Remove.
fn trusted_certs_ui(ui: &mut Ui, st: &mut AppState) {
    if st.settings.trusted_certs.is_empty() {
        crate::dialog::note(
            ui,
            "None. When a wss:// server sends a certificate that no certificate authority signed \
             (a bridge's self-signed one), Strake asks whether to trust it.",
        );
        return;
    }
    let mut remove = None;
    egui::Grid::new("trusted-certs").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
        for (i, (host, fingerprint)) in st.settings.trusted_certs.iter().enumerate() {
            ui.label(host);
            ui.label(RichText::new(fingerprint).monospace().small()).on_hover_text("SHA-256 fingerprint");
            if ui.button("Remove").on_hover_text("Stop trusting this certificate").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        st.settings.trusted_certs.remove(i);
    }
}

fn app_updates_ui(ui: &mut Ui, st: &mut AppState) {
    use crate::updates::UpdateStatus;
    ui.label(format!("Current version: {}", env!("STRAKE_BUILD_VERSION")));
    ui.checkbox(&mut st.settings.check_app_updates, "Check for new releases on startup");
    ui.add_space(2.0);
    let checking = matches!(st.app_update, UpdateStatus::Checking);
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!checking, egui::Button::new("Check now")).clicked() {
            st.check_app_updates(true);
        }
        match &st.app_update {
            UpdateStatus::Idle => {}
            UpdateStatus::Checking => {
                ui.spinner();
                ui.label("Checking…");
            }
            UpdateStatus::UpToDate => {
                ui.label("Up to date");
            }
            UpdateStatus::Available(rel) => {
                ui.label(RichText::new(format!("{} available", rel.tag)).color(ui.visuals().warn_fg_color));
                // Opening it leaves a dismissed top-bar notice dismissed.
                ui.hyperlink_to("Open release page", &rel.url);
            }
            UpdateStatus::Error(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse_and_print() {
        assert_eq!(parse_hex("#ebfe16"), Some([235, 254, 22]));
        assert_eq!(parse_hex(" EBFE16 "), Some([235, 254, 22]));
        assert_eq!(parse_hex("#fd0"), Some([255, 221, 0]));
        for bad in ["", "#", "#ebfe1", "#ebfe167", "#gggggg", "#ébf", "#+a+b+c", "+ab"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
        assert_eq!(to_hex([235, 254, 22]), "#ebfe16");
        assert_eq!(parse_hex(&to_hex([1, 2, 3])), Some([1, 2, 3]));
    }
}
