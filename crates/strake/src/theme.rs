//! Light and dark themes, the theme settings, and font fallbacks.
//!
//! Themes come in families, each with a dark and a light version, so "Follow system" stays
//! within one look: Catppuccin (the default: Mocha for dark, cool slightly blue grays for
//! light), GitHub, Gruvbox, Nord, Dracula and One Dark. Each keeps the background calm so log data (often
//! red/orange/green flight-mode colors) stands out, and has its own series palette, derived
//! from its accents and checked on its plot background (`util::PALETTE`, docs/plot-colors.md).
//! Code that needs a semantic color asks the current visuals (`warn_fg_color`,
//! `error_fg_color`, `hyperlink_color`, [`highlight`]), so it follows the theme.

use egui::{Color32, Stroke, ThemePreference, Visuals};
use std::sync::atomic::{AtomicU8, Ordering};

/// A theme family: a dark and a light version that belong together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThemeFamily {
    #[default]
    Catppuccin,
    GitHub,
    Gruvbox,
    Nord,
    Dracula,
    OneDark,
}

impl ThemeFamily {
    pub const ALL: [ThemeFamily; 6] = [
        ThemeFamily::Catppuccin,
        ThemeFamily::GitHub,
        ThemeFamily::Gruvbox,
        ThemeFamily::Nord,
        ThemeFamily::Dracula,
        ThemeFamily::OneDark,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeFamily::Catppuccin => "Catppuccin",
            ThemeFamily::GitHub => "GitHub",
            ThemeFamily::Gruvbox => "Gruvbox",
            ThemeFamily::Nord => "Nord",
            ThemeFamily::Dracula => "Dracula",
            ThemeFamily::OneDark => "One Dark",
        }
    }

    pub fn visuals(self, dark: bool) -> Visuals {
        match (self, dark) {
            (ThemeFamily::Catppuccin, true) => self::dark(),
            (ThemeFamily::Catppuccin, false) => light(),
            (f, d) => from_chrome(&chrome(f, d), d),
        }
    }

    /// For scripted screenshots: `STRAKE_THEME_FAMILY=onedark` overrides the saved setting.
    pub fn from_env() -> Option<Self> {
        let key = |s: &str| s.to_ascii_lowercase().replace([' ', '-', '_'], "");
        let want = key(&std::env::var("STRAKE_THEME_FAMILY").ok()?);
        Self::ALL.into_iter().find(|f| key(f.label()) == want)
    }
}

/// The family installed, for colors chosen outside the visuals (the series palette).
static FAMILY: AtomicU8 = AtomicU8::new(0);

pub fn family() -> ThemeFamily {
    ThemeFamily::ALL[FAMILY.load(Ordering::Relaxed) as usize % ThemeFamily::ALL.len()]
}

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

/// Install a family's dark and light versions (at startup, and when the setting changes).
pub fn set_family(ctx: &egui::Context, f: ThemeFamily) {
    FAMILY.store(ThemeFamily::ALL.iter().position(|x| *x == f).unwrap_or(0) as u8, Ordering::Relaxed);
    ctx.set_visuals_of(egui::Theme::Dark, f.visuals(true));
    ctx.set_visuals_of(egui::Theme::Light, f.visuals(false));
}

/// Install both themes of `f` and the font fallbacks. Call once at startup.
pub fn install(ctx: &egui::Context, f: ThemeFamily) {
    set_family(ctx, f);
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

    ctx.set_fonts(fonts());
}

/// Strake's fonts: egui's, with proportional text falling back to the monospace font.
pub fn fonts() -> egui::FontDefinitions {
    // egui's proportional font (Ubuntu) lacks arrows and shapes Strake uses (→ ▸ ● ■ ↻ ⟩);
    // its monospace font (Hack) has them, so let proportional text fall back to it.
    let mut fonts = egui::FontDefinitions::default();
    if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        if !prop.iter().any(|f| f == "Hack") {
            // Before egui's emoji fonts, so these symbols come from Hack.
            prop.insert(1.min(prop.len()), "Hack".to_owned());
        }
    }
    fonts
}

pub fn apply(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_theme(choice.preference());
}

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Catppuccin Mocha (<https://catppuccin.com/palette>, MIT): the dark theme's colors.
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
    pub const OVERLAY2: Color32 = Color32::from_rgb(147, 153, 178);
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
    // Hints in Overlay2: egui's own weak text (faded Subtext1) fell under 4.5:1 here.
    v.weak_text_color = Some(OVERLAY2);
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
    // Hints and warnings dark enough for 4.5:1 on every light background.
    v.weak_text_color = Some(rgb(98, 103, 114));
    v.warn_fg_color = rgb(150, 85, 0);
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

/// A theme's colors, as `from_chrome` turns into egui visuals.
pub struct Chrome {
    /// Panes.
    pub panel: Color32,
    /// Windows, menus and popups: a step off the panes.
    pub window: Color32,
    /// Plots and text boxes; the series palette is checked against it.
    pub plot: Color32,
    /// Striped rows.
    pub faint: Color32,
    pub border: Color32,
    /// Buttons, and the same hovered and pressed.
    pub widget: Color32,
    pub hover: Color32,
    pub active: Color32,
    pub text: Color32,
    /// Button text, headings.
    pub strong: Color32,
    pub weak: Color32,
    pub selection: Color32,
    pub accent: Color32,
    pub link: Color32,
    pub warn: Color32,
    pub error: Color32,
}

/// The colors of a family other than Catppuccin (whose visuals are hand-set above).
pub fn chrome(f: ThemeFamily, dark: bool) -> Chrome {
    let c = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
    let mk = |v: [u32; 16]| Chrome {
        panel: c(v[0]),
        window: c(v[1]),
        plot: c(v[2]),
        faint: c(v[3]),
        border: c(v[4]),
        widget: c(v[5]),
        hover: c(v[6]),
        active: c(v[7]),
        text: c(v[8]),
        strong: c(v[9]),
        weak: c(v[10]),
        selection: c(v[11]),
        accent: c(v[12]),
        link: c(v[13]),
        warn: c(v[14]),
        error: c(v[15]),
    };
    //  panel     window    plot      faint     border    widget    hover     active
    //  text      strong    weak      selection accent    link      warn      error
    match (f, dark) {
        // GitHub's Primer colors.
        (ThemeFamily::GitHub, true) => mk([
            0x0d1117, 0x161b22, 0x010409, 0x11161d, 0x30363d, 0x21262d, 0x30363d, 0x3d444d, //
            0xd1d7e0, 0xf0f6fc, 0x8d96a0, 0x1c3a5e, 0x58a6ff, 0x4493f8, 0xd29922, 0xf85149,
        ]),
        (ThemeFamily::GitHub, false) => mk([
            0xf6f8fa, 0xffffff, 0xffffff, 0xeff2f5, 0xd0d7de, 0xe7ebef, 0xdde3e9, 0xd0d7de, //
            0x1f2328, 0x1f2328, 0x59636e, 0xc8e1ff, 0x0969da, 0x0969da, 0x946300, 0xd1242f,
        ]),
        // Gruvbox (dark: hard contrast for plots; light: medium).
        (ThemeFamily::Gruvbox, true) => mk([
            0x282828, 0x32302f, 0x1d2021, 0x2e2c2b, 0x504945, 0x3c3836, 0x504945, 0x665c54, //
            0xebdbb2, 0xfbf1c7, 0xa89984, 0x4a4a3c, 0xfabd2f, 0x83a598, 0xfabd2f, 0xfc6a59,
        ]),
        (ThemeFamily::Gruvbox, false) => mk([
            0xfbf1c7, 0xf9f5d7, 0xf9f5d7, 0xf2e5bc, 0xd5c4a1, 0xebdbb2, 0xd5c4a1, 0xbdae93, //
            0x3c3836, 0x282828, 0x70645a, 0xd9d0a8, 0x076678, 0x076678, 0x8d5c10, 0x9d0006,
        ]),
        // Nord: Polar Night dark; light is Snow Storm with Polar Night text, as Nord's
        // docs suggest. Its comment gray, red and link are lifted where they miss the
        // floors in the test below, as are a few colors in the other families.
        (ThemeFamily::Nord, true) => mk([
            0x2e3440, 0x3b4252, 0x272c36, 0x2b303b, 0x434c5e, 0x3b4252, 0x434c5e, 0x4c566a, //
            0xd8dee9, 0xeceff4, 0xa7b0c2, 0x3d4f6b, 0x88c0d0, 0x88c0d0, 0xebcb8b, 0xe8a1a8,
        ]),
        (ThemeFamily::Nord, false) => mk([
            0xe5e9f0, 0xeceff4, 0xeceff4, 0xe4e8ef, 0xc2cad8, 0xd8dee9, 0xcdd4e0, 0xc2cad8, //
            0x2e3440, 0x242933, 0x4c566a, 0xc3d3e8, 0x5e81ac, 0x44638c, 0x7f5f14, 0xa34650,
        ]),
        // Dracula, and its official light version, Alucard.
        (ThemeFamily::Dracula, true) => mk([
            0x282a36, 0x343746, 0x21222c, 0x252631, 0x44475a, 0x343746, 0x44475a, 0x525570, //
            0xf8f8f2, 0xffffff, 0x949fcc, 0x44475a, 0xbd93f9, 0x8be9fd, 0xf1fa8c, 0xff7b7b,
        ]),
        (ThemeFamily::Dracula, false) => mk([
            0xf4f0df, 0xfffbeb, 0xfffbeb, 0xf7f2e1, 0xd8d2bc, 0xebe6d4, 0xe1dcc8, 0xd6d0ba, //
            0x1f1f1f, 0x1f1f1f, 0x635d44, 0xcfcfde, 0x644ac9, 0x036a96, 0x75620f, 0xb8321f,
        ]),
        // Atom's One Dark, and One Light as its light version.
        (ThemeFamily::OneDark, true) => mk([
            0x282c34, 0x2c313a, 0x21252b, 0x252930, 0x3e4451, 0x323842, 0x3e4451, 0x4b5263, //
            0xbcc2cd, 0xd7dae0, 0x969daa, 0x34435e, 0x61afef, 0x61afef, 0xe5c07b, 0xe8838b,
        ]),
        (ThemeFamily::OneDark, false) => mk([
            0xf0f0f1, 0xfafafa, 0xfafafa, 0xf3f3f4, 0xd4d4d6, 0xe5e5e6, 0xdbdbdc, 0xd0d0d2, //
            0x383a42, 0x232428, 0x5f626c, 0xd5e0f8, 0x4078f2, 0x2f62d6, 0x855a01, 0xca1243,
        ]),
        (ThemeFamily::Catppuccin, true) => Chrome {
            panel: mocha::BASE,
            window: Color32::from_rgb(38, 38, 58),
            plot: mocha::CRUST,
            faint: Color32::from_rgb(36, 36, 54),
            border: mocha::SURFACE1,
            widget: mocha::SURFACE0,
            hover: mocha::SURFACE1,
            active: mocha::SURFACE2,
            text: mocha::SUBTEXT1,
            strong: mocha::TEXT,
            weak: self::dark().weak_text_color(),
            selection: Color32::from_rgb(64, 70, 112),
            accent: mocha::LAVENDER,
            link: mocha::BLUE,
            warn: mocha::YELLOW,
            error: mocha::RED,
        },
        (ThemeFamily::Catppuccin, false) => {
            let v = light();
            Chrome {
                panel: v.panel_fill,
                window: v.window_fill,
                plot: v.extreme_bg_color,
                faint: v.faint_bg_color,
                border: v.window_stroke.color,
                widget: v.widgets.inactive.bg_fill,
                hover: v.widgets.hovered.bg_fill,
                active: v.widgets.active.bg_fill,
                text: v.widgets.noninteractive.fg_stroke.color,
                strong: v.widgets.inactive.fg_stroke.color,
                weak: v.weak_text_color(),
                selection: v.selection.bg_fill,
                accent: v.selection.stroke.color,
                link: v.hyperlink_color,
                warn: v.warn_fg_color,
                error: v.error_fg_color,
            }
        }
    }
}

fn from_chrome(c: &Chrome, dark: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = c.panel;
    v.window_fill = c.window;
    v.extreme_bg_color = c.plot;
    v.text_edit_bg_color = Some(c.plot);
    v.faint_bg_color = c.faint;
    v.window_stroke = Stroke::new(1.0, c.border);
    let (shadow, popup) = if dark { (140, 110) } else { (60, 45) };
    v.window_shadow = egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(shadow) };
    v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(popup) };
    v.hyperlink_color = c.link;
    v.warn_fg_color = c.warn;
    v.error_fg_color = c.error;
    v.weak_text_color = Some(c.weak);
    v.selection.bg_fill = c.selection;
    v.selection.stroke = Stroke::new(1.0, c.accent);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = c.panel;
    w.noninteractive.weak_bg_fill = c.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0, c.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text);
    w.inactive.bg_fill = c.widget;
    w.inactive.weak_bg_fill = c.widget;
    w.inactive.fg_stroke = Stroke::new(1.0, c.strong);
    w.hovered.bg_fill = c.hover;
    w.hovered.weak_bg_fill = c.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, c.border);
    w.hovered.fg_stroke = Stroke::new(1.5, c.strong);
    w.active.bg_fill = c.active;
    w.active.weak_bg_fill = c.active;
    w.active.bg_stroke = Stroke::new(1.0, c.accent);
    w.active.fg_stroke = Stroke::new(2.0, c.strong);
    w.open.bg_fill = c.widget;
    w.open.weak_bg_fill = c.widget;
    v
}

/// The color for what should stand out but isn't a problem: a value that isn't the default,
/// an edit, an update. The theme's blue (its accent is as yellow as the warnings in Gruvbox),
/// or a stronger one where that is too close to the theme's text or, to color-blind readers,
/// its red (checked in the test below).
pub fn highlight(v: &Visuals) -> Color32 {
    let link = v.hyperlink_color;
    let stronger = [
        (mocha::BLUE, rgb(90, 165, 255)),
        (chrome(ThemeFamily::Nord, true).link, rgb(120, 194, 224)),
        (chrome(ThemeFamily::Dracula, true).link, rgb(110, 225, 255)),
    ];
    stronger.into_iter().find(|(l, _)| *l == link).map_or(link, |(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text on every background a family paints: body text 7:1 (WCAG AAA); links, warnings
    /// and errors 4.5:1 (AA); text on the selection 4.5:1; weak text (hints) 4.5:1.
    #[test]
    fn every_family_meets_text_contrast() {
        use crate::color_check::{de, de_all, lin as lin3};
        fn lin(v: u8) -> f64 {
            let v = v as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        let lum = |c: Color32| 0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b());
        let cr = |a: Color32, b: Color32| {
            // A translucent color as it lands on the background (Color32 is premultiplied).
            let t = a.a() as f32 / 255.0;
            let mix = |f: u8, g: u8| (f as f32 + g as f32 * (1.0 - t)).round().min(255.0) as u8;
            let a = Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()));
            let (x, y) = (lum(a), lum(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        let rgb = |c: Color32| [c.r(), c.g(), c.b()];
        for f in ThemeFamily::ALL {
            for dark in [true, false] {
                let c = chrome(f, dark);
                for (what, fg, floor) in [
                    ("text", c.text, 7.0),
                    ("weak", c.weak, 4.5),
                    ("link", c.link, 4.5),
                    ("warn", c.warn, 4.5),
                    ("error", c.error, 4.5),
                ] {
                    for bg in [c.panel, c.window, c.plot, c.faint] {
                        let r = cr(fg, bg);
                        assert!(r >= floor, "{f:?} dark={dark}: {what} {fg:?} on {bg:?} is {r:.2}:1");
                    }
                }
                // Highlighted text, and a badge's text on its fill, stand out from text and warnings.
                let v = f.visuals(dark);
                let h = highlight(&v);
                let badge = cr(v.panel_fill, h);
                assert!(badge >= 4.5, "{f:?} dark={dark}: a badge's text is {badge:.2}:1");
                // As far apart as the series palettes' colors are (docs/plot-colors.md), the
                // smaller floor also with simulated protanopia and deuteranopia.
                for (what, c) in [("text", c.text), ("warnings", c.warn), ("errors", c.error)] {
                    let normal = de(lin3(rgb(h)), lin3(rgb(c)));
                    let all = de_all(rgb(h), rgb(c));
                    assert!(normal >= 12.9, "{f:?} dark={dark}: highlights look like {what}: {normal:.1}");
                    assert!(all >= 8.0, "{f:?} dark={dark}: color-blind, highlights look like {what}: {all:.1}");
                }
                for bg in [c.panel, c.window, c.plot, c.faint] {
                    assert!(cr(h, bg) >= 4.5, "{f:?} dark={dark}: highlight on {bg:?}");
                }
                assert!(cr(c.strong, c.widget) >= 7.0, "{f:?} dark={dark}: button text");
                assert!(cr(c.text, c.selection) >= 4.5, "{f:?} dark={dark}: text on the selection");
            }
        }
    }

    /// Non-ASCII characters in the string and char literals of `src` (comments skipped).
    fn literal_chars(src: &str) -> std::collections::BTreeSet<char> {
        let mut out = std::collections::BTreeSet::new();
        let mut it = src.chars().peekable();
        let mut prev = ' ';
        while let Some(c) = it.next() {
            match c {
                '/' if it.peek() == Some(&'/') => {
                    for c in it.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                '"' => {
                    while let Some(c) = it.next() {
                        match c {
                            '\\' => {
                                it.next();
                            }
                            '"' => break,
                            c if !c.is_ascii() => {
                                out.insert(c);
                            }
                            _ => {}
                        }
                    }
                }
                // A char literal ('x'), not a lifetime ('a) or a word's apostrophe.
                '\'' if !prev.is_alphanumeric() => {
                    let mut look = it.clone();
                    if let (Some(ch), Some('\'')) = (look.next(), look.next()) {
                        if !ch.is_ascii() {
                            out.insert(ch);
                        }
                    }
                }
                _ => {}
            }
            prev = c;
        }
        out
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Every symbol in the UI's text has a glyph in the installed fonts: one without shows
    /// as a hollow box (as ⚠ did).
    #[test]
    fn ui_text_symbols_have_glyphs() {
        let mut files = Vec::new();
        rust_files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let mut chars = std::collections::BTreeSet::new();
        for f in &files {
            chars.extend(literal_chars(&std::fs::read_to_string(f).unwrap()));
        }
        assert!(chars.contains(&'→'), "the scan finds symbols: {chars:?}");
        // And those egui's own widgets draw: the color picker's copy button, a warning sign
        // (from egui's emoji fonts, its `monochrome_emoji_fonts` feature).
        chars.extend(['📋', '⚠']);
        let ctx = egui::Context::default();
        super::install(&ctx, Default::default());
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let missing: Vec<char> = ctx.fonts_mut(|f| {
            chars.iter().copied().filter(|&c| !f.has_glyph(&egui::FontId::proportional(12.0), c)).collect()
        });
        assert!(missing.is_empty(), "no glyph for {missing:?}");
    }
}
