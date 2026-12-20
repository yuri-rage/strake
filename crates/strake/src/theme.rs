//! Light and dark themes, the theme setting, and font fallbacks.
//!
//! Dark is based on Catppuccin Mocha; light uses cool, slightly blue grays. Both keep the
//! background calm so log data (often red/orange/green flight-mode colors) stands out. Code that needs a semantic color asks the
//! current visuals (`warn_fg_color`, `error_fg_color`, `hyperlink_color`), so it follows the theme.

use egui::{Color32, Stroke, ThemePreference, Visuals};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThemeChoice {
    /// Follow the operating system's light/dark setting.
    #[default]
    System,
    Dark,
    Light,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::System, ThemeChoice::Dark, ThemeChoice::Light];

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::System => "Follow system",
            ThemeChoice::Dark => "Dark",
            ThemeChoice::Light => "Light",
        }
    }

    fn preference(self) -> ThemePreference {
        match self {
            ThemeChoice::System => ThemePreference::System,
            ThemeChoice::Dark => ThemePreference::Dark,
            ThemeChoice::Light => ThemePreference::Light,
        }
    }

    /// For scripted screenshots: `STRAKE_THEME=dark|light|system` overrides the saved setting.
    pub fn from_env() -> Option<Self> {
        match std::env::var("STRAKE_THEME").ok()?.to_ascii_lowercase().as_str() {
            "dark" => Some(ThemeChoice::Dark),
            "light" => Some(ThemeChoice::Light),
            "system" => Some(ThemeChoice::System),
            _ => None,
        }
    }
}

/// Install both themes and the font fallbacks. Call once at startup.
pub fn install(ctx: &egui::Context) {
    ctx.set_visuals_of(egui::Theme::Dark, dark());
    ctx.set_visuals_of(egui::Theme::Light, light());
    // Text sizes: egui's small text (9 pt) is hard to read and its headings (18 pt) loud
    // beside 12.5 pt body text; notes and dialog titles sit closer to the body here.
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        ctx.style_mut_of(theme, |s| {
            use egui::{FontFamily::Proportional, FontId, TextStyle};
            s.text_styles.insert(TextStyle::Small, FontId::new(11.0, Proportional));
            s.text_styles.insert(TextStyle::Heading, FontId::new(16.0, Proportional));
            s.spacing.window_margin = egui::Margin::same(10);
        });
    }

    // egui's proportional font (Ubuntu) lacks arrows and shapes Strake uses (→ ▸ ● ■ ↻ ⟩);
    // its monospace font (Hack) has them, so let proportional text fall back to it.
    let mut fonts = egui::FontDefinitions::default();
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        if !prop.iter().any(|f| f == "Hack") {
            // Before egui's emoji fonts, so these symbols come from Hack.
            prop.insert(1.min(prop.len()), "Hack".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_theme(choice.preference());
}

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Catppuccin Mocha (https://catppuccin.com/palette, MIT): the dark theme's colors.
#[allow(dead_code)]
pub mod mocha {
    use egui::Color32;
    pub const CRUST: Color32 = Color32::from_rgb(17, 17, 27);
    pub const MANTLE: Color32 = Color32::from_rgb(24, 24, 37);
    pub const BASE: Color32 = Color32::from_rgb(30, 30, 46);
    pub const SURFACE0: Color32 = Color32::from_rgb(49, 50, 68);
    pub const SURFACE1: Color32 = Color32::from_rgb(69, 71, 90);
    pub const SURFACE2: Color32 = Color32::from_rgb(88, 91, 112);
    pub const OVERLAY0: Color32 = Color32::from_rgb(108, 112, 134);
    pub const OVERLAY1: Color32 = Color32::from_rgb(127, 132, 156);
    pub const SUBTEXT0: Color32 = Color32::from_rgb(166, 173, 200);
    pub const SUBTEXT1: Color32 = Color32::from_rgb(186, 194, 222);
    pub const TEXT: Color32 = Color32::from_rgb(205, 214, 244);
    pub const LAVENDER: Color32 = Color32::from_rgb(180, 190, 254);
    pub const BLUE: Color32 = Color32::from_rgb(137, 180, 250);
    pub const SAPPHIRE: Color32 = Color32::from_rgb(116, 199, 236);
    pub const TEAL: Color32 = Color32::from_rgb(148, 226, 213);
    pub const GREEN: Color32 = Color32::from_rgb(166, 227, 161);
    pub const YELLOW: Color32 = Color32::from_rgb(249, 226, 175);
    pub const PEACH: Color32 = Color32::from_rgb(250, 179, 135);
    pub const MAROON: Color32 = Color32::from_rgb(235, 160, 172);
    pub const RED: Color32 = Color32::from_rgb(243, 139, 168);
    pub const MAUVE: Color32 = Color32::from_rgb(203, 166, 247);
    pub const PINK: Color32 = Color32::from_rgb(245, 194, 231);
}

fn dark() -> Visuals {
    use mocha::*;
    let mut v = Visuals::dark();
    v.panel_fill = BASE;
    // Windows, menus and popups sit above the panes: a step lighter than Base, with an
    // edge and a shadow, so they don't sink into what they cover.
    v.window_fill = Color32::from_rgb(38, 38, 58);
    v.extreme_bg_color = CRUST;
    v.faint_bg_color = Color32::from_rgb(36, 36, 54); // between Base and Surface0, for striped rows
    v.window_stroke = Stroke::new(1.0, SURFACE1);
    v.window_shadow = egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(110) };
    v.hyperlink_color = BLUE;
    v.warn_fg_color = YELLOW;
    v.error_fg_color = RED;
    v.selection.bg_fill = Color32::from_rgb(64, 70, 112); // Lavender over Base
    v.selection.stroke = Stroke::new(1.0, LAVENDER);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BASE;
    w.noninteractive.weak_bg_fill = BASE;
    w.noninteractive.bg_stroke = Stroke::new(1.0, SURFACE0);
    w.noninteractive.fg_stroke = Stroke::new(1.0, SUBTEXT1);
    w.inactive.bg_fill = SURFACE0;
    w.inactive.weak_bg_fill = SURFACE0;
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.hovered.bg_fill = SURFACE1;
    w.hovered.weak_bg_fill = SURFACE1;
    w.hovered.bg_stroke = Stroke::new(1.0, OVERLAY0);
    w.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    w.active.bg_fill = SURFACE2;
    w.active.weak_bg_fill = SURFACE2;
    w.active.bg_stroke = Stroke::new(1.0, LAVENDER);
    w.active.fg_stroke = Stroke::new(2.0, TEXT);
    w.open.bg_fill = SURFACE0;
    w.open.weak_bg_fill = SURFACE0;
    v
}

fn light() -> Visuals {
    let mut v = Visuals::light();
    v.panel_fill = rgb(244, 245, 248);
    v.window_fill = rgb(255, 255, 255);
    v.extreme_bg_color = rgb(255, 255, 255);
    v.faint_bg_color = rgb(236, 238, 242);
    v.window_stroke = Stroke::new(1.0, rgb(184, 190, 200));
    v.window_shadow = egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(60) };
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(45) };
    v.hyperlink_color = rgb(0, 95, 190);
    v.warn_fg_color = rgb(170, 100, 0);
    v.error_fg_color = rgb(195, 35, 35);
    v.selection.bg_fill = rgb(170, 205, 245);
    v.selection.stroke = Stroke::new(1.0, rgb(20, 60, 120));

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = rgb(244, 245, 248);
    w.noninteractive.weak_bg_fill = rgb(244, 245, 248);
    w.noninteractive.bg_stroke = Stroke::new(1.0, rgb(210, 214, 221));
    w.noninteractive.fg_stroke = Stroke::new(1.0, rgb(60, 64, 72));
    w.inactive.bg_fill = rgb(226, 229, 235);
    w.inactive.weak_bg_fill = rgb(228, 231, 237);
    w.inactive.fg_stroke = Stroke::new(1.0, rgb(40, 44, 52));
    w.hovered.bg_fill = rgb(214, 219, 228);
    w.hovered.weak_bg_fill = rgb(216, 221, 230);
    w.hovered.bg_stroke = Stroke::new(1.0, rgb(150, 160, 178));
    w.active.bg_fill = rgb(200, 207, 220);
    w.active.weak_bg_fill = rgb(202, 209, 222);
    w.open.bg_fill = rgb(232, 235, 240);
    w.open.weak_bg_fill = rgb(232, 235, 240);
    v
}
