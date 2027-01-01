//! Small shared helpers: colors, decimation, vehicle track extraction.

use egui::Color32;
use logcore::Log;

/// Series colors on dark backgrounds. New series are given these, in this order;
/// `series_color` swaps in the light-theme counterpart.
///
/// Designed, not picked: each is a Catppuccin accent's hue (blue, peach, teal, yellow, pink,
/// green, mauve, red), with its lightness and chroma set so that, on each theme's plot
/// background, all eight sit in the lightness band for lines, keep a chroma that reads as a
/// color, clear 3:1 (4.35:1 on dark), and stay apart under normal and color-blind (protan,
/// deutan) vision: ΔE (OKLab ×100) ≥ 12.9 between any two on dark and ≥ 17 on light, and
/// neighbors in this order ≥ 12.9 under color-blind simulation (the target is 8). A ninth series repeats the
/// palette dashed (see `plot`). The derivation and its checks: `docs/plot-colors.md`.
pub const PALETTE: [Color32; 8] = [
    Color32::from_rgb(0x45, 0x7b, 0xe4), // blue
    Color32::from_rgb(0xcb, 0x5a, 0x02), // peach
    Color32::from_rgb(0x06, 0xae, 0xab), // teal
    Color32::from_rgb(0xbd, 0x91, 0x06), // yellow
    Color32::from_rgb(0xbc, 0x51, 0xa6), // pink
    Color32::from_rgb(0x4e, 0xb2, 0x4a), // green
    Color32::from_rgb(0xa5, 0x7e, 0xf3), // mauve
    Color32::from_rgb(0xed, 0x64, 0x7e), // red
];

/// The same colors for light backgrounds.
const PALETTE_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x01, 0x59, 0xd3),
    Color32::from_rgb(0xae, 0x41, 0x03),
    Color32::from_rgb(0x01, 0xa2, 0x92),
    Color32::from_rgb(0xb6, 0x8b, 0x05),
    Color32::from_rgb(0xa8, 0x02, 0x91),
    Color32::from_rgb(0x02, 0x79, 0x05),
    Color32::from_rgb(0xaf, 0x56, 0xfe),
    Color32::from_rgb(0xfd, 0x31, 0x85),
];

// The other theme families' palettes, by the same method from their own accents
// (`scripts/derive-palette.py`, which prints these; docs/plot-colors.md).
/// github dark: color-blind neighbors 17.6; closest pairs peach/yellow 14.0, pink/mauve 14.2, peach/red 14.2 (on #010409).
const GITHUB_DARK: [Color32; 8] = [
    Color32::from_rgb(0x00, 0x82, 0xd4), // blue
    Color32::from_rgb(0xe2, 0x7f, 0x00), // peach
    Color32::from_rgb(0x00, 0xb1, 0xb3), // teal
    Color32::from_rgb(0x92, 0x7d, 0x00), // yellow
    Color32::from_rgb(0xcb, 0x5d, 0xb0), // pink
    Color32::from_rgb(0x6e, 0xb1, 0x34), // green
    Color32::from_rgb(0x95, 0x7f, 0xf5), // mauve
    Color32::from_rgb(0xcf, 0x49, 0x45), // red
];
/// github light: color-blind neighbors 18.2; closest pairs peach/yellow 18.6, blue/mauve 18.7, peach/red 19.1 (on #ffffff).
const GITHUB_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x1f, 0x5f, 0xfa), // blue
    Color32::from_rgb(0x9e, 0x3f, 0x00), // peach
    Color32::from_rgb(0x00, 0x9a, 0xb2), // teal
    Color32::from_rgb(0xb2, 0x88, 0x00), // yellow
    Color32::from_rgb(0xe5, 0x43, 0xc8), // pink
    Color32::from_rgb(0x35, 0x72, 0x00), // green
    Color32::from_rgb(0x85, 0x15, 0xc7), // mauve
    Color32::from_rgb(0xfd, 0x29, 0x39), // red
];
/// gruvbox dark: color-blind neighbors 8.7; closest pairs teal/green 10.8, peach/yellow 11.0, yellow/green 11.2 (on #1d2021).
const GRUVBOX_DARK: [Color32; 8] = [
    Color32::from_rgb(0x67, 0x7e, 0xef), // blue
    Color32::from_rgb(0xca, 0x61, 0x00), // peach
    Color32::from_rgb(0x34, 0xb7, 0x5e), // teal
    Color32::from_rgb(0x94, 0x7b, 0x00), // yellow
    Color32::from_rgb(0xc3, 0x49, 0x8b), // pink
    Color32::from_rgb(0xa0, 0xa3, 0x00), // green
    Color32::from_rgb(0xa3, 0x60, 0xcd), // mauve
    Color32::from_rgb(0xeb, 0x61, 0x6c), // red
];
/// gruvbox light: color-blind neighbors 10.5; closest pairs peach/green 15.6, teal/green 15.6, pink/red 15.9 (on #f9f5d7).
const GRUVBOX_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x4c, 0x89, 0xff), // blue
    Color32::from_rgb(0x9d, 0x3f, 0x00), // peach
    Color32::from_rgb(0x00, 0x9e, 0x76), // teal
    Color32::from_rgb(0xd1, 0x72, 0x00), // yellow
    Color32::from_rgb(0xa9, 0x00, 0x7c), // pink
    Color32::from_rgb(0x5d, 0x6c, 0x00), // green
    Color32::from_rgb(0x8a, 0x2e, 0xda), // mauve
    Color32::from_rgb(0xe7, 0x00, 0x4a), // red
];
/// nord dark: color-blind neighbors 15.2; closest pairs pink/red 10.5, pink/mauve 10.8, peach/red 10.9 (on #272c36).
const NORD_DARK: [Color32; 8] = [
    Color32::from_rgb(0x13, 0x90, 0xed), // blue
    Color32::from_rgb(0xd6, 0x5c, 0x17), // peach
    Color32::from_rgb(0x00, 0xb3, 0xaa), // teal
    Color32::from_rgb(0xc4, 0x92, 0x00), // yellow
    Color32::from_rgb(0xcc, 0x53, 0x97), // pink
    Color32::from_rgb(0x7b, 0xa2, 0x00), // green
    Color32::from_rgb(0xc9, 0x74, 0xdb), // mauve
    Color32::from_rgb(0xf1, 0x67, 0x78), // red
];
/// nord light: color-blind neighbors 15.2; closest pairs pink/mauve 14.1, peach/yellow 14.6, yellow/green 15.8 (on #eceff4).
const NORD_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x00, 0x59, 0xd7), // blue
    Color32::from_rgb(0xf3, 0x4e, 0x00), // peach
    Color32::from_rgb(0x00, 0x98, 0xa6), // teal
    Color32::from_rgb(0xac, 0x78, 0x00), // yellow
    Color32::from_rgb(0xf4, 0x38, 0xa5), // pink
    Color32::from_rgb(0x41, 0x94, 0x00), // green
    Color32::from_rgb(0xb9, 0x35, 0xd1), // mauve
    Color32::from_rgb(0xb9, 0x00, 0x59), // red
];
/// dracula dark: color-blind neighbors 12.5; closest pairs peach/yellow 15.1, pink/mauve 15.2, yellow/green 15.2 (on #21222c).
const DRACULA_DARK: [Color32; 8] = [
    Color32::from_rgb(0x24, 0x9e, 0xfb), // blue
    Color32::from_rgb(0xd9, 0x85, 0x00), // peach
    Color32::from_rgb(0x00, 0x8f, 0x96), // teal
    Color32::from_rgb(0x7f, 0x84, 0x00), // yellow
    Color32::from_rgb(0xd9, 0x6e, 0xc5), // pink
    Color32::from_rgb(0x14, 0xb9, 0x68), // green
    Color32::from_rgb(0x88, 0x62, 0xd5), // mauve
    Color32::from_rgb(0xcf, 0x48, 0x55), // red
];
/// dracula light: color-blind neighbors 11.7; closest pairs pink/red 18.7, yellow/green 18.8, peach/yellow 19.0 (on #fffbeb).
const DRACULA_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x5f, 0x85, 0xff), // blue
    Color32::from_rgb(0x9a, 0x43, 0x00), // peach
    Color32::from_rgb(0x00, 0x68, 0x94), // teal
    Color32::from_rgb(0xa0, 0x8d, 0x00), // yellow
    Color32::from_rgb(0xc5, 0x00, 0x7a), // pink
    Color32::from_rgb(0x0c, 0x75, 0x00), // green
    Color32::from_rgb(0x6e, 0x28, 0xd8), // mauve
    Color32::from_rgb(0xff, 0x42, 0x2f), // red
];
/// onedark dark: color-blind neighbors 17.6; closest pairs peach/yellow 12.8, pink/red 12.9, yellow/green 12.9 (on #21252b).
const ONEDARK_DARK: [Color32; 8] = [
    Color32::from_rgb(0x00, 0x83, 0xcf), // blue
    Color32::from_rgb(0xdd, 0x82, 0x00), // peach
    Color32::from_rgb(0x00, 0xaf, 0xbf), // teal
    Color32::from_rgb(0x95, 0x7b, 0x00), // yellow
    Color32::from_rgb(0xdc, 0x68, 0xb5), // pink
    Color32::from_rgb(0x8d, 0xaa, 0x00), // green
    Color32::from_rgb(0x9a, 0x5f, 0xcf), // mauve
    Color32::from_rgb(0xd2, 0x4b, 0x5b), // red
];
/// onedark light: color-blind neighbors 23.5; closest pairs peach/yellow 18.9, blue/teal 19.1, peach/green 19.1 (on #fafafa).
const ONEDARK_LIGHT: [Color32; 8] = [
    Color32::from_rgb(0x0d, 0x4e, 0xe9), // blue
    Color32::from_rgb(0x7c, 0x5a, 0x00), // peach
    Color32::from_rgb(0x00, 0x97, 0xd6), // teal
    Color32::from_rgb(0xd3, 0x7d, 0x00), // yellow
    Color32::from_rgb(0xdf, 0x52, 0xe4), // pink
    Color32::from_rgb(0x42, 0x9a, 0x00), // green
    Color32::from_rgb(0x93, 0x00, 0xb7), // mauve
    Color32::from_rgb(0xcf, 0x00, 0x2c), // red
];

/// The series palette of a theme family's dark or light version.
pub fn palette_of(f: crate::theme::ThemeFamily, dark: bool) -> &'static [Color32; 8] {
    use crate::theme::ThemeFamily::*;
    match (f, dark) {
        (Catppuccin, true) => &PALETTE,
        (Catppuccin, false) => &PALETTE_LIGHT,
        (GitHub, true) => &GITHUB_DARK,
        (GitHub, false) => &GITHUB_LIGHT,
        (Gruvbox, true) => &GRUVBOX_DARK,
        (Gruvbox, false) => &GRUVBOX_LIGHT,
        (Nord, true) => &NORD_DARK,
        (Nord, false) => &NORD_LIGHT,
        (Dracula, true) => &DRACULA_DARK,
        (Dracula, false) => &DRACULA_LIGHT,
        (OneDark, true) => &ONEDARK_DARK,
        (OneDark, false) => &ONEDARK_LIGHT,
    }
}

/// The series palette of the theme shown (its dark or light version).
pub fn palette(dark: bool) -> &'static [Color32; 8] {
    palette_of(crate::theme::family(), dark)
}

/// The theme's green, for what is on (a bitmask's set bits).
pub fn on_color(dark: bool) -> Color32 {
    palette(dark)[slot::GREEN]
}

/// A bitmask's bits, one a line: set bits with a large green square and their text at full
/// strength, the rest with an outline square and faint. Parameters and the plot legend
/// show bits this way.
pub fn bit_lines(ui: &mut egui::Ui, lines: &[(bool, String)]) {
    use egui::RichText;
    let on = on_color(ui.visuals().dark_mode);
    let size = ui.style().text_styles[&egui::TextStyle::Body].size * 1.35;
    ui.spacing_mut().item_spacing.y = 0.0;
    for (set, text) in lines {
        // Top-aligned, and the text wraps: a row's labels would otherwise run as wide as a
        // long description, past the tooltip's width.
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let glyph = RichText::new(if *set { "■" } else { "□" }).size(size);
            ui.label(if *set { glyph.color(on) } else { glyph.weak() });
            let text = if *set { RichText::new(text).strong() } else { RichText::new(text).weak() };
            ui.add(egui::Label::new(text).wrap());
        });
    }
}

/// Palette slots by name, for colors with a meaning (flight modes).
mod slot {
    pub const BLUE: usize = 0;
    pub const PEACH: usize = 1;
    pub const TEAL: usize = 2;
    pub const YELLOW: usize = 3;
    pub const PINK: usize = 4;
    pub const GREEN: usize = 5;
    pub const MAUVE: usize = 6;
    pub const RED: usize = 7;
}

/// The palette before 0.1.2 (Catppuccin Mocha and Latte accents: blue, peach, green, red,
/// mauve, yellow, teal, pink, sky, lavender), as saved layouts and presets store it, with
/// the slot of today's palette each becomes: the same family, sky as teal, lavender as mauve.
const OLD_DARK: [Color32; 10] = [
    Color32::from_rgb(137, 180, 250),
    Color32::from_rgb(250, 179, 135),
    Color32::from_rgb(166, 227, 161),
    Color32::from_rgb(243, 139, 168),
    Color32::from_rgb(203, 166, 247),
    Color32::from_rgb(249, 226, 175),
    Color32::from_rgb(148, 226, 213),
    Color32::from_rgb(245, 194, 231),
    Color32::from_rgb(137, 220, 235),
    Color32::from_rgb(180, 190, 254),
];
const OLD_LIGHT: [Color32; 10] = [
    Color32::from_rgb(30, 102, 245),
    Color32::from_rgb(254, 100, 11),
    Color32::from_rgb(64, 160, 43),
    Color32::from_rgb(210, 15, 57),
    Color32::from_rgb(136, 57, 239),
    Color32::from_rgb(223, 142, 29),
    Color32::from_rgb(23, 146, 153),
    Color32::from_rgb(234, 118, 203),
    Color32::from_rgb(4, 165, 229),
    Color32::from_rgb(114, 135, 253),
];
const OLD_SLOT: [usize; 10] = [
    slot::BLUE,
    slot::PEACH,
    slot::GREEN,
    slot::RED,
    slot::MAUVE,
    slot::YELLOW,
    slot::TEAL,
    slot::PINK,
    slot::TEAL,
    slot::MAUVE,
];

/// A warning sign (a triangle with "!"), drawn: the fonts have no ⚠. `size` is its height
/// in points; hover text goes on the returned response.
pub fn warn_icon(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size * 1.1, size), egui::Sense::hover());
    let col = ui.visuals().warn_fg_color;
    let r = rect.shrink(size * 0.06);
    let tri = vec![egui::pos2(r.center().x, r.top()), r.right_bottom(), r.left_bottom()];
    ui.painter().add(egui::Shape::convex_polygon(tri, egui::Color32::TRANSPARENT, egui::Stroke::new(1.4, col)));
    let x = r.center().x;
    let h = r.height();
    ui.painter().line_segment(
        [egui::pos2(x, r.top() + h * 0.36), egui::pos2(x, r.top() + h * 0.66)],
        egui::Stroke::new(1.5, col),
    );
    ui.painter().circle_filled(egui::pos2(x, r.top() + h * 0.81), 0.9, col);
    resp
}

/// A word that should stand out but isn't a problem ("edited"), as a filled badge: amber and
/// red text are kept for problems, and blue text alone would look like a link.
pub fn badge(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let v = ui.visuals();
    let (fill, fg) = (crate::theme::highlight(v), v.panel_fill);
    let r = egui::Frame::new()
        .fill(fill)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| ui.label(egui::RichText::new(text).small().strong().color(fg)));
    // The edge around the text too: hover text shows over the whole badge.
    r.inner | r.response
}

/// A series' color for the current theme: palette colors follow the theme, a color the
/// user picked is kept as is. Series store the Catppuccin dark color of their slot.
pub fn series_color(c: Color32, dark: bool) -> Color32 {
    match palette_slot(c) {
        Some(k) => palette(dark)[k],
        None => c,
    }
}

/// The palette slot a stored color stands for: any theme's palette today, or the one
/// before 0.1.2.
pub(crate) fn palette_slot(c: Color32) -> Option<usize> {
    crate::theme::ThemeFamily::ALL
        .iter()
        .flat_map(|&f| [palette_of(f, true), palette_of(f, false)])
        .find_map(|p| p.iter().position(|&x| x == c))
        .or_else(|| [&OLD_DARK, &OLD_LIGHT].iter().find_map(|p| p.iter().position(|&x| x == c)).map(|k| OLD_SLOT[k]))
}

/// A flight mode's color on a dark (`dark`) or light background: from the series palette,
/// so it passes the same checks. Modes with a meaning keep a fixed family (AUTO green, RTL
/// red, LAND peach, GUIDED mauve, LOITER and the holds teal, the manual modes neutral gray);
/// any other mode hashes to blue, yellow or pink. Every mode band is labeled by name, so
/// two of those sharing a color stay readable.
///
/// The map, 3D view and KML draw over map tiles or their own backgrounds, not a theme's:
/// they use the bright (`dark`) version whatever the theme.
pub fn mode_color(name: &str, dark: bool) -> Color32 {
    let pal = palette(dark);
    let k = match name {
        "AUTO" => slot::GREEN,
        "RTL" | "SMART_RTL" | "QRTL" | "AUTO_RTL" => slot::RED,
        "LAND" | "QLAND" => slot::PEACH,
        "GUIDED" => slot::MAUVE,
        "LOITER" | "QLOITER" | "HOLD" | "POSHOLD" => slot::TEAL,
        // Catppuccin Overlay 2 (Mocha / Latte): neutral, 3:1 or better on both backgrounds.
        "MANUAL" | "STABILIZE" | "ACRO" => {
            return if dark { Color32::from_rgb(147, 153, 178) } else { Color32::from_rgb(124, 127, 147) }
        }
        _ => [slot::BLUE, slot::YELLOW, slot::PINK][logcore::vehicle::mode_color_index(name) % 3],
    };
    pal[k]
}

/// Turbo colormap, `x` in 0..=1.
pub fn turbo(x: f64) -> Color32 {
    let x = x.clamp(0.0, 1.0);
    let r =
        0.13572138 + x * (4.61539260 + x * (-42.66032258 + x * (132.13108234 + x * (-152.94239396 + x * 59.28637943))));
    let g = 0.09140261 + x * (2.19418839 + x * (4.84296658 + x * (-14.18503333 + x * (4.27729857 + x * 2.82956604))));
    let b =
        0.10667330 + x * (12.64194608 + x * (-60.58204836 + x * (110.36276771 + x * (-89.90310912 + x * 27.34824973))));
    let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0) as u8;
    Color32::from_rgb(c(r), c(g), c(b))
}

/// Marker and label color for an event; darker variants keep contrast on light backgrounds.
/// Routine events are gray like messages: color is for what may need attention, and arming.
pub fn event_color(kind: logcore::EventKind, dark: bool) -> Color32 {
    use logcore::EventKind::*;
    let (d, l) = match kind {
        Arm => ((60, 200, 60), (25, 135, 25)),
        Disarm | Event => ((160, 160, 160), (105, 105, 105)),
        Error => ((235, 60, 60), (195, 35, 35)),
        ErrorCleared => ((120, 170, 120), (65, 125, 65)),
    };
    let (r, g, b) = if dark { d } else { l };
    Color32::from_rgb(r, g, b)
}

/// Parameter changes: the theme's teal.
pub fn param_color(dark: bool) -> Color32 {
    palette(dark)[slot::TEAL]
}

/// Automatic parameter updates (the firmware's own bookkeeping): muted, so user changes
/// stand out.
pub fn auto_param_color(dark: bool) -> Color32 {
    match crate::theme::family() {
        // the theme's hint color, as below (without building its visuals per row)
        crate::theme::ThemeFamily::Catppuccin if dark => crate::theme::mocha::OVERLAY2,
        crate::theme::ThemeFamily::Catppuccin => Color32::from_rgb(98, 103, 114),
        // the theme's own muted text
        f => crate::theme::chrome(f, dark).weak,
    }
}

pub fn param_change_color(c: &logcore::ParamChange, dark: bool) -> Color32 {
    if c.automatic {
        auto_param_color(dark)
    } else {
        param_color(dark)
    }
}

/// Min/max decimation of the visible part of a series to about two points per pixel.
/// Keeps one sample outside each edge so lines run to the plot border.
pub fn decimate(t: &[f64], v: &[f64], x0: f64, x1: f64, pixels: usize) -> Vec<[f64; 2]> {
    let n = t.len();
    if n == 0 || x0.is_nan() || x1.is_nan() {
        return Vec::new();
    }
    // In the order times are sorted in (`total_cmp`), so NaN times can't break the search.
    let i0 = t.partition_point(|&x| !logcore::at_or_before(x0, x)).saturating_sub(1);
    let i1 = (t.partition_point(|&x| logcore::at_or_before(x, x1)) + 1).min(n);
    if i1 <= i0 {
        return Vec::new();
    }
    let count = i1 - i0;
    let pixels = pixels.max(16);
    let mut out = Vec::with_capacity(pixels * 2 + 2);
    if count <= pixels * 3 {
        out.extend((i0..i1).filter(|&i| v[i].is_finite() && t[i].is_finite()).map(|i| [t[i], v[i]]));
        return out;
    }
    let bucket = count as f64 / pixels as f64;
    let mut b = 0usize;
    while b < pixels {
        let s = i0 + (b as f64 * bucket) as usize;
        // The last bucket ends at the last sample, whatever the rounding.
        let e = if b + 1 == pixels { i1 } else { (i0 + ((b + 1) as f64 * bucket) as usize).min(i1) };
        b += 1;
        extremes(t, v, s, e, &mut out);
    }
    out
}

/// As [`decimate`], but its buckets fixed in the samples (a power of two of them, from the
/// log's first): a view that slides along, as following a live log does every frame, draws
/// the same points for the same samples, rather than ones that shimmer as buckets shift.
pub fn decimate_aligned(t: &[f64], v: &[f64], x0: f64, x1: f64, pixels: usize) -> Vec<[f64; 2]> {
    let n = t.len();
    if n == 0 || x0.is_nan() || x1.is_nan() {
        return Vec::new();
    }
    let i0 = t.partition_point(|&x| !logcore::at_or_before(x0, x)).saturating_sub(1);
    let i1 = (t.partition_point(|&x| logcore::at_or_before(x, x1)) + 1).min(n);
    if i1 <= i0 {
        return Vec::new();
    }
    let count = i1 - i0;
    let pixels = pixels.max(16);
    if count <= pixels * 3 {
        return (i0..i1).filter(|&i| v[i].is_finite() && t[i].is_finite()).map(|i| [t[i], v[i]]).collect();
    }
    let bucket = count.div_ceil(pixels).next_power_of_two();
    let mut out = Vec::with_capacity(2 * count / bucket + 4);
    let mut s = i0 / bucket * bucket;
    while s < i1 {
        let e = s + bucket;
        extremes(t, v, s.max(i0), e.min(i1), &mut out);
        s = e;
    }
    out
}

/// The lowest and highest finite samples from `s` to `e`, in time order.
fn extremes(t: &[f64], v: &[f64], s: usize, e: usize, out: &mut Vec<[f64; 2]>) {
    if s >= e {
        return;
    }
    let (mut lo, mut hi) = (usize::MAX, usize::MAX);
    for i in s..e {
        let y = v[i];
        if !y.is_finite() || !t[i].is_finite() {
            continue;
        }
        if lo == usize::MAX || y < v[lo] {
            lo = i;
        }
        if hi == usize::MAX || y > v[hi] {
            hi = i;
        }
    }
    if lo == usize::MAX {
        return;
    }
    let (a, c) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    out.push([t[a], v[a]]);
    if c != a {
        out.push([t[c], v[c]]);
    }
}

/// Insert `[NaN, NaN]` separators across abnormally large time gaps, marking where a plot
/// line should break instead of bridging missing/disarmed periods. egui_plot does not break
/// lines at NaN (it feeds them to the tessellator), so draw each of [`gap_runs`] as its own
/// `Line` with the same name: the legend merges items that share a name.
pub fn break_gaps(pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if pts.len() < 3 {
        return pts;
    }
    let step = (pts.len() / 256).max(1);
    let mut dts: Vec<f64> = Vec::with_capacity(256);
    for i in (step..pts.len()).step_by(step) {
        let dt = pts[i][0] - pts[i - step][0];
        if dt.is_finite() && dt > 0.0 {
            dts.push(dt / step as f64);
        }
    }
    if dts.is_empty() {
        return pts;
    }
    dts.sort_by(f64::total_cmp);
    let med_dt = dts[dts.len() / 2];
    let thresh = (20.0 * med_dt).max(2.0);
    let mut out = Vec::with_capacity(pts.len() + 4);
    for i in 0..pts.len() {
        if i > 0 {
            let dt = pts[i][0] - pts[i - 1][0];
            if dt.is_finite() && dt > thresh && pts[i - 1][0].is_finite() && pts[i][0].is_finite() {
                out.push([f64::NAN, f64::NAN]);
            }
        }
        out.push(pts[i]);
    }
    out
}

/// The unbroken runs of points between [`break_gaps`] separators.
/// `pts` (in time order) only within `spans` (sorted), with a break (`[NaN, NaN]`, see
/// `gap_runs`) between spans so no line crosses the time left out; spans that touch are one.
/// A stepped series (`held`) holds its value across each span: from its start, to its end,
/// and over a span with no sample of its own.
pub fn keep_spans(pts: &[[f64; 2]], spans: &[(f64, f64)], held: bool) -> Vec<[f64; 2]> {
    let mut merged: Vec<(f64, f64)> = Vec::with_capacity(spans.len());
    for &(a, b) in spans {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let spans = merged;
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    let mut open: Option<usize> = None; // the span being drawn
    let mut next = 0; // the first span not yet drawn
    let mut held_value: Option<f64> = None; // the last value, for a stepped series
    let brk = |out: &mut Vec<[f64; 2]>| {
        if !out.is_empty() {
            out.push([f64::NAN, f64::NAN]);
        }
    };
    for p in pts {
        if p[0].is_nan() {
            if open.is_some() {
                out.push(*p);
            }
            continue;
        }
        let j = spans.partition_point(|s| s.1 < p[0]);
        let inside = spans.get(j).is_some_and(|s| s.0 <= p[0]);
        if let Some(c) = open {
            if !inside || j != c {
                if let (true, Some(v)) = (held, held_value) {
                    out.push([spans[c].1, v]);
                }
                open = None;
            }
        }
        if let (true, Some(v)) = (held, held_value) {
            // spans passed with no sample of their own: the value held across them
            for s in &spans[next.min(j)..j] {
                brk(&mut out);
                out.push([s.0, v]);
                out.push([s.1, v]);
            }
        }
        next = next.max(j);
        if inside {
            if open != Some(j) {
                brk(&mut out);
                if let (true, Some(v)) = (held, held_value) {
                    if spans[j].0 < p[0] {
                        out.push([spans[j].0, v]);
                    }
                }
                open = Some(j);
                next = j + 1;
            }
            out.push(*p);
        }
        if !p[1].is_nan() {
            held_value = Some(p[1]);
        }
    }
    // After the last sample, a stepped series still holds its value: to the end of the span
    // it is in, and across the spans after it.
    if let (true, Some(v)) = (held, held_value) {
        if let Some(c) = open {
            out.push([spans[c].1, v]);
        }
        for s in &spans[next..] {
            brk(&mut out);
            out.push([s.0, v]);
            out.push([s.1, v]);
        }
    }
    out
}

pub fn gap_runs(pts: &[[f64; 2]]) -> impl Iterator<Item = &[[f64; 2]]> {
    pts.split(|p| p[0].is_nan()).filter(|r| !r.is_empty())
}

/// Average rate of samples at times `t`, Hz; `None` with fewer than two or no time between
/// the first and last.
pub fn rate_hz(t: &[f64]) -> Option<f64> {
    let (first, last) = (*t.first()?, *t.last()?);
    let span = last - first;
    (t.len() > 1 && span.is_finite() && span > 0.0).then(|| (t.len() - 1) as f64 / span)
}

/// Degrees east from longitude `from` to `to`, the short way round (across ±180° when that
/// is shorter).
pub fn dlon(from: f64, to: f64) -> f64 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// A longitude in −180°..180°.
pub fn wrap_lon(lon: f64) -> f64 {
    (lon + 180.0).rem_euclid(360.0) - 180.0
}

/// Value of a series at time `t` (last sample at or before `t`).
pub fn value_at(t: &[f64], v: &[f64], at: f64) -> Option<f64> {
    // Also None for a NaN `at`.
    if t.is_empty() || at.is_nan() || at < t[0] {
        return None;
    }
    let i = t.partition_point(|&x| logcore::at_or_before(x, at)).saturating_sub(1);
    Some(v[i])
}

/// Min, max, mean and (population) standard deviation of the finite samples in a range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub std: f64,
    pub n: usize,
}

/// Per-block summaries of a series, so min/max/mean/std over any time range take
/// O(blocks + 2·BLOCK) work instead of a scan of every sample. Costs about 1/30 of
/// the series' memory. Sums are taken around the first value, so a large constant (an
/// altitude, a time) doesn't swamp small changes in rounding.
pub struct RangeStats {
    /// Per block: count, mean and sum of squared deviations from it, min, max.
    blocks: Vec<Moments>,
}

/// Count, mean and sum of squared deviations (`M2`) of some samples, with their extremes.
/// Kept in these terms, not as raw sums, so a series far from zero or drifting doesn't lose
/// its spread to rounding.
#[derive(Clone, Copy)]
struct Moments {
    n: usize,
    mean: f64,
    m2: f64,
    min: f64,
    max: f64,
}

impl Moments {
    fn stats(self) -> Option<Stats> {
        (self.n > 0).then(|| Stats {
            min: self.min,
            max: self.max,
            mean: self.mean,
            std: (self.m2 / self.n as f64).max(0.0).sqrt(),
            n: self.n,
        })
    }

    const EMPTY: Moments = Moments { n: 0, mean: 0.0, m2: 0.0, min: f64::INFINITY, max: f64::NEG_INFINITY };

    /// Of the finite samples of `v`, in two passes.
    fn of(v: &[f64]) -> Moments {
        let mut m = Moments::EMPTY;
        let mut sum = 0.0;
        for &x in v.iter().filter(|x| x.is_finite()) {
            m.n += 1;
            sum += x;
            m.min = m.min.min(x);
            m.max = m.max.max(x);
        }
        if m.n > 0 {
            m.mean = sum / m.n as f64;
            m.m2 = v.iter().filter(|x| x.is_finite()).map(|x| (x - m.mean) * (x - m.mean)).sum();
        }
        m
    }

    /// Both together (Chan et al.'s pairwise update).
    fn merge(self, o: Moments) -> Moments {
        if o.n == 0 {
            return self;
        }
        if self.n == 0 {
            return o;
        }
        let n = self.n + o.n;
        let d = o.mean - self.mean;
        let (a, b) = (self.n as f64, o.n as f64);
        Moments {
            n,
            mean: self.mean + d * b / n as f64,
            m2: self.m2 + o.m2 + d * d * a * b / n as f64,
            min: self.min.min(o.min),
            max: self.max.max(o.max),
        }
    }
}

const BLOCK: usize = 1024;

impl RangeStats {
    pub fn new(v: &[f64]) -> Self {
        RangeStats { blocks: v.chunks(BLOCK).map(Moments::of).collect() }
    }

    /// Statistics of `v[i0..i1]` (`v` is the series these blocks were built from).
    pub fn query(&self, v: &[f64], i0: usize, i1: usize) -> Option<Stats> {
        self.moments(v, i0, i1).stats()
    }

    fn moments(&self, v: &[f64], i0: usize, i1: usize) -> Moments {
        let i1 = i1.min(v.len());
        if i0 >= i1 {
            return Moments::EMPTY;
        }
        let (b0, b1) = (i0.div_ceil(BLOCK), i1 / BLOCK);
        if b0 >= b1 {
            Moments::of(&v[i0..i1])
        } else {
            let whole = self.blocks[b0..b1].iter().fold(Moments::EMPTY, |acc, b| acc.merge(*b));
            Moments::of(&v[i0..b0 * BLOCK]).merge(whole).merge(Moments::of(&v[b1 * BLOCK..i1]))
        }
    }

    /// Statistics of the samples in any of `spans` (`t0 <= time <= t1` each; sorted and not
    /// overlapping, as [`crate::time_filter`] gives them): a filter's legend and fits.
    pub fn query_spans(&self, time: &[f64], v: &[f64], spans: &[(f64, f64)]) -> Option<Stats> {
        let m = spans.iter().filter(|s| !s.0.is_nan() && !s.1.is_nan()).fold(Moments::EMPTY, |acc, &(t0, t1)| {
            let i0 = time.partition_point(|&t| !logcore::at_or_before(t0, t));
            let i1 = time.partition_point(|&t| logcore::at_or_before(t, t1));
            acc.merge(self.moments(v, i0, i1))
        });
        m.stats()
    }

    /// Statistics of the samples with `t0 <= time <= t1`.
    pub fn query_time(&self, time: &[f64], v: &[f64], t0: f64, t1: f64) -> Option<Stats> {
        if t0.is_nan() || t1.is_nan() {
            return None;
        }
        let i0 = time.partition_point(|&t| !logcore::at_or_before(t0, t));
        let i1 = time.partition_point(|&t| logcore::at_or_before(t, t1));
        self.query(v, i0, i1)
    }
}

/// Field names of a position table: latitude, longitude, altitude and, for a GPS, its fix
/// status (3 or more is a 3D fix).
type Fields = (&'static str, &'static str, &'static str, Option<&'static str>);

/// The vehicle's position over time, with attitude for 3D display.
#[derive(Default, Clone)]
pub struct Track {
    pub t: Vec<f64>,
    pub lat: Vec<f64>,
    pub lon: Vec<f64>,
    pub alt: Vec<f64>,
    pub source: String,
    /// [`Track::outline`], worked out once.
    pub(crate) outline: std::sync::OnceLock<Vec<usize>>,
}

impl Track {
    /// The expression for the altitude the track holds, in meters.
    pub fn alt_expr(&self) -> String {
        // (the two MAVLink messages log it in millimeters)
        match self.source.as_str() {
            s @ ("GLOBAL_POSITION_INT" | "GPS_RAW_INT") => format!("{s}.alt / 1000"),
            s => format!("{s}.Alt"),
        }
    }

    /// At most a few thousand of the track's points with a position (indices, in order,
    /// the last included): enough to draw it small, as the video overlay's map does every
    /// frame.
    pub fn outline(&self) -> &[usize] {
        self.outline.get_or_init(|| {
            let n = self.t.len();
            if n == 0 {
                return Vec::new();
            }
            let step = (n / 3000).max(1);
            let ok = |i: &usize| {
                let (la, lo) = (self.lat[*i], self.lon[*i]);
                la.is_finite() && lo.is_finite() && (la, lo) != (0.0, 0.0)
            };
            let mut idx: Vec<usize> = (0..n).step_by(step).filter(ok).collect();
            if idx.last() != Some(&(n - 1)) && ok(&(n - 1)) {
                idx.push(n - 1);
            }
            idx
        })
    }

    pub fn from_log(log: &Log) -> Track {
        // (message, (lat, lon, alt, fix status), scale for lat/lon, scale for alt)
        let candidates: [(&str, Fields, f64, f64); 4] = [
            ("POS", ("Lat", "Lng", "Alt", None), 1.0, 1.0),
            ("GPS", ("Lat", "Lng", "Alt", Some("Status")), 1.0, 1.0),
            ("GLOBAL_POSITION_INT", ("lat", "lon", "alt", None), 1e-7, 1e-3),
            ("GPS_RAW_INT", ("lat", "lon", "alt", Some("fix_type")), 1e-7, 1e-3),
        ];
        for (msg, fields, s, sa) in candidates {
            let Some(tb) = log.table(msg) else { continue };
            if let Some(tr) = Track::from_table(tb, fields, s, sa) {
                return tr;
            }
        }
        Track::default()
    }

    /// Positions from one table (field names for lat, lon, alt and a GPS fix status;
    /// scales for lat/lon and alt), skipping no-fix (0, 0) and invalid rows, and rows
    /// without a 3D fix: a receiver can log a stale position before it has one. `None`
    /// with fewer than 2 points.
    fn from_table(tb: &logcore::MsgTable, (la, lo, al, fix): Fields, s: f64, sa: f64) -> Option<Track> {
        let (lat, lon, alt) = (tb.num(la)?, tb.num(lo)?, tb.num(al)?);
        let fix = fix.and_then(|f| tb.num(f));
        let mut tr = Track { source: tb.name.clone(), ..Default::default() };
        for i in 0..tb.len() {
            let (a, b) = (lat[i] * s, lon[i] * s);
            let h = alt[i] * sa;
            // A NaN fix status (not logged in this row) is no fix either.
            if fix.as_ref().is_some_and(|f| f[i].is_nan() || f[i] < 3.0)
                || !tb.time[i].is_finite()
                || a == 0.0 && b == 0.0
                || !a.is_finite()
                || !b.is_finite()
                || !h.is_finite()
                || a.abs() > 90.0
                || b.abs() > 180.0
            {
                continue;
            }
            tr.t.push(tb.time[i]);
            tr.lat.push(a);
            tr.lon.push(b);
            tr.alt.push(h);
        }
        (tr.t.len() >= 2).then_some(tr)
    }

    /// Each GPS receiver's own positions (DataFlash GPS instances, or MAVLink GPS_RAW_INT
    /// and GPS2_RAW from the vehicle), named GPS1, GPS2, … `exclude` is the vehicle
    /// track's table, when that already is a GPS.
    pub fn gps_tracks(log: &Log, exclude: &str) -> Vec<Track> {
        let mut out = Vec::new();
        for tb in log.messages.values() {
            if tb.name == exclude {
                continue;
            }
            let (fields, s, sa, n) = match tb.base.as_str() {
                // Senders other than the vehicle are tables named like "GPS_RAW_INT[255:190]".
                "GPS" => (("Lat", "Lng", "Alt", Some("Status")), 1.0, 1.0, tb.instance.unwrap_or(0) + 1),
                "GPS_RAW_INT" if tb.name == tb.base => (("lat", "lon", "alt", Some("fix_type")), 1e-7, 1e-3, 1),
                "GPS2_RAW" if tb.name == tb.base => (("lat", "lon", "alt", Some("fix_type")), 1e-7, 1e-3, 2),
                _ => continue,
            };
            if let Some(mut tr) = Track::from_table(tb, fields, s, sa) {
                tr.source = format!("GPS{n}");
                out.push(tr);
            }
        }
        out.sort_by(|a, b| a.source.cmp(&b.source));
        out
    }

    pub fn is_empty(&self) -> bool {
        self.t.is_empty()
    }

    /// Interpolated (lat, lon, alt) at time `t`, clamped to the track.
    pub fn at(&self, t: f64) -> Option<(f64, f64, f64)> {
        if self.t.is_empty() || !t.is_finite() {
            return None;
        }
        let i = self.t.partition_point(|&x| logcore::at_or_before(x, t));
        if i == 0 {
            return Some((self.lat[0], self.lon[0], self.alt[0]));
        }
        if i >= self.t.len() {
            let j = self.t.len() - 1;
            return Some((self.lat[j], self.lon[j], self.alt[j]));
        }
        let f = (t - self.t[i - 1]) / (self.t[i] - self.t[i - 1]).max(1e-9);
        let l = |v: &[f64]| v[i - 1] + (v[i] - v[i - 1]) * f;
        // Longitude the short way, so a flight across ±180° doesn't sweep round the globe.
        let lon = wrap_lon(self.lon[i - 1] + dlon(self.lon[i - 1], self.lon[i]) * f);
        Some((l(&self.lat), lon, l(&self.alt)))
    }
}

/// The time cursor's color and width on plots: green while playing, else red.
pub fn cursor_look(dark: bool, playing: bool) -> (Color32, f32) {
    match (playing, dark) {
        (true, true) => (Color32::from_rgb(56, 224, 110), 2.0),
        (true, false) => (Color32::from_rgb(16, 150, 60), 2.0),
        (false, true) => (Color32::from_rgb(245, 90, 90), 1.8),
        (false, false) => (Color32::from_rgb(205, 45, 45), 1.8),
    }
}

/// Roll, pitch, yaw in degrees at time `t`.
pub fn attitude_at(log: &Log, t: f64) -> Option<(f64, f64, f64)> {
    let (tb, names, k) = match log.table("ATT") {
        Some(tb) => (tb, ["Roll", "Pitch", "Yaw"], 1.0),
        None => (log.table("ATTITUDE")?, ["roll", "pitch", "yaw"], 180.0 / std::f64::consts::PI),
    };
    let read = |i: usize| -> Option<(f64, f64, f64)> {
        let att = (tb.num_at(names[0], i)? * k, tb.num_at(names[1], i)? * k, tb.num_at(names[2], i)? * k);
        // A gap (NaN) is no attitude, not one to draw with.
        (att.0.is_finite() && att.1.is_finite() && att.2.is_finite()).then_some(att)
    };
    let i = tb.index_at(t)?;
    let a = read(i)?;
    // Between two samples, drawn the way between them (angles the short way round), so the
    // HUD and the 3D view move smoothly at a video's or the screen's rate; not across a gap.
    let Some(f) = between(&tb.time, i, t) else { return Some(a) };
    let Some(b) = read(i + 1) else { return Some(a) };
    let signed = |v: f64| if v > 180.0 { v - 360.0 } else { v };
    Some((signed(lerp_angle(a.0, b.0, f)), a.1 + (b.1 - a.1) * f, lerp_angle(a.2, b.2, f)))
}

/// The angle a fraction `f` of the short way from `a` to `b` (degrees), from 0 to 360.
pub fn lerp_angle(a: f64, b: f64, f: f64) -> f64 {
    let d = (b - a + 180.0).rem_euclid(360.0) - 180.0;
    (a + d * f).rem_euclid(360.0)
}

/// How far `t` is from sample `i` to the next (0 to 1), when the next is near enough to draw
/// a line to (a second at most: more is a gap, not a sample rate).
pub fn between(time: &[f64], i: usize, t: f64) -> Option<f64> {
    let (t0, t1) = (*time.get(i)?, *time.get(i + 1)?);
    (t1 > t0 && t1 - t0 <= 1.0 && t > t0).then(|| ((t - t0) / (t1 - t0)).min(1.0))
}

/// Holds a background job back until its key has stopped changing for a moment, so panning
/// or zooming (which changes the key every frame) starts one job when it ends, not one per
/// frame.
pub struct Settle<K> {
    wanted: Option<(K, std::time::Instant)>,
}

impl<K> Default for Settle<K> {
    fn default() -> Self {
        Settle { wanted: None }
    }
}

impl<K: PartialEq + Clone> Settle<K> {
    pub const DELAY: std::time::Duration = std::time::Duration::from_millis(150);

    /// Whether a job for `key` may start now. `immediate` (nothing shown or running) skips the wait;
    /// otherwise a repaint is asked for when the wait ends.
    pub fn ready(&mut self, key: &K, immediate: bool, ctx: &egui::Context) -> bool {
        let now = std::time::Instant::now();
        let since = match &self.wanted {
            Some((k, t)) if k == key => *t,
            _ => {
                self.wanted = Some((key.clone(), now));
                now
            }
        };
        let waited = now.duration_since(since);
        if immediate || waited >= Self::DELAY {
            self.wanted = None;
            true
        } else {
            ctx.request_repaint_after(Self::DELAY - waited);
            false
        }
    }
}

/// Run a worker thread's job, turning a panic into an error: the thread always reports
/// back, so whatever waits on it (a spinner, a "Checking" status) ends.
pub fn guarded<R>(what: &str, f: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|p| {
        let msg = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
        Err(format!("{what} failed unexpectedly{}", msg.map(|m| format!(": {m}")).unwrap_or_default()))
    })
}

/// Write a file through a temporary one, so a crash or a full disk never leaves half a
/// file where a whole one is expected.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    write_atomic_with(path, |w| std::io::Write::write_all(w, data))
}

/// [`write_atomic`], with the contents written by `fill` as they are made: a large file is
/// never held in memory whole.
pub fn write_atomic_with<T, E: From<std::io::Error>>(
    path: &std::path::Path,
    fill: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<T, E>,
) -> Result<T, E> {
    // A write that fails part way (a full disk) leaves no partial file behind either.
    let tmp = Scratch::beside(path);
    let r = tmp.write(fill)?;
    std::fs::rename(tmp.path(), path)?;
    Ok(r)
}

/// A temporary file beside `path`, removed when this is dropped: for a file written whole
/// before it takes its place, or an export's first step, too large for memory.
pub struct Scratch(std::path::PathBuf);

impl Scratch {
    /// Named for this process and this use: two running copies, or two threads writing the
    /// same file (terrain workers fetching one tile), don't share a temporary file, and a
    /// target named `x.tmp` isn't its own.
    pub fn beside(path: &std::path::Path) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = path.file_name().map_or_else(Default::default, |n| n.to_string_lossy().into_owned());
        Self(path.with_file_name(format!(".{name}.{}.{seq}.part", std::process::id())))
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }

    /// Write its contents by `fill`, as they are made.
    pub fn write<T, E: From<std::io::Error>>(
        &self,
        fill: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<T, E>,
    ) -> Result<T, E> {
        use std::io::Write as _;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&self.0)?);
        let r = fill(&mut w)?;
        w.flush()?;
        Ok(r)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A time as `mm:ss.sss` (minutes beyond 99 keep counting), with a sign before negative
/// times (`-00:00.500`) and `--:--` for a time that isn't a number.
pub fn fmt_time(t: f64) -> String {
    if !t.is_finite() {
        return "--:--".into();
    }
    // Round once, to whole milliseconds, so 59.9999 s reads 01:00.000, not 00:60.000.
    let ms = (t.abs() * 1000.0).round() as u64;
    let sign = if t < 0.0 && ms > 0 { "-" } else { "" };
    format!("{sign}{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// Format a Unix timestamp (seconds) as `YYYY-MM-DD HH:MM UTC`.
pub fn fmt_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs = unix_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", secs / 3600, secs / 60 % 60)
}

/// Convert days since 1970-01-01 to `(year, month, day)` (Howard Hinnant's algorithm).
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y + i64::from(m <= 2), m, d)
}

/// Shorten an ArduPilot firmware string for the window title:
/// `"ArduRover V4.7.3 (a1b2c3d4)"` → `"Rover 4.7.3 (a1b2c3d4)"`.
pub fn format_firmware_title(fw: &str) -> String {
    let s = fw.trim();
    let s = s.strip_prefix("Ardu").unwrap_or(s);
    // Drop a leading 'V' before a version digit (" V4.7.3" → " 4.7.3").
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        let c = chars[i];
        let drop_v = c == 'V'
            && (i == 0 || chars[i - 1].is_ascii_whitespace())
            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if !drop_v {
            out.push(c);
        }
    }
    out
}

/// Window title for the active log, e.g. `"Rover 4.7.3 (a1b2c3d4) - 2026-12-19 14:32 UTC"`.
pub fn window_title(log: Option<&crate::state::LoadedLog>) -> String {
    let Some(l) = log else {
        return "Strake — ArduPilot log viewer".into();
    };
    let base = l
        .log
        .firmware
        .as_deref()
        .map(format_firmware_title)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| l.name.clone());
    match l.log.utc_start {
        Some(ts) => format!("{base} - {}", fmt_utc(ts)),
        None => base,
    }
}

/// Whether a key pressed without a modifier (Space, N) is free for the app's own shortcut:
/// no text field or other control has the keyboard, and no menu, dropdown or dialog is open
/// (dialogs as of last frame).
pub fn bare_keys_free(ctx: &egui::Context) -> bool {
    !ctx.egui_wants_keyboard_input()
        && !ctx.any_popup_open()
        && !ctx.data(|d| d.get_temp::<bool>(egui::Id::unique(KEYS_HELD)).unwrap_or(false))
        && ctx.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none())
}

const KEYS_HELD: &str = "bare keys held";

/// Hold the bare keys (see [`bare_keys_free`]) while `on`: for a floating box that is
/// neither a popup nor a modal, the command palette, whose text box loses focus when a
/// click lands elsewhere in it. Called every frame.
pub fn hold_bare_keys(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(KEYS_HELD), on));
}

/// Match `pattern` against `text` (case-insensitive) and return a relevance score.
///
/// - Empty/whitespace pattern matches everything with score 0.
/// - Space-separated tokens must all match (AND); scores are summed.
/// - Tokens containing `*` or `?` are matched as globs (`*` = 0+ chars, `?` = 1 char).
/// - Other tokens prefer substring matches (boosting exact/prefix/boundary hits) and fall
///   back to ordered subsequence fuzzy matching.
///
/// To match one pattern against many texts, build a [`Fuzzy`] once instead.
pub fn fuzzy_match(pattern: &str, text: &str) -> Option<i32> {
    Fuzzy::new(pattern).score(text)
}

/// A [`fuzzy_match`] pattern, lowercased and split once, for matching many texts.
pub struct Fuzzy {
    /// Lowercased tokens, and whether each is a glob.
    tokens: Vec<(Vec<char>, bool)>,
}

impl Fuzzy {
    pub fn new(pattern: &str) -> Self {
        let tokens = pattern
            .split_ascii_whitespace()
            .map(|tok| {
                let needle: Vec<char> = tok.chars().map(|c| c.to_ascii_lowercase()).collect();
                let glob = needle.contains(&'*') || needle.contains(&'?');
                (needle, glob)
            })
            .collect();
        Fuzzy { tokens }
    }

    /// No tokens: matches everything.
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    pub fn matches(&self, text: &str) -> bool {
        self.score(text).is_some()
    }

    /// The relevance of `text`, or `None` when some token doesn't match it.
    pub fn score(&self, text: &str) -> Option<i32> {
        if self.tokens.is_empty() {
            return Some(0);
        }
        thread_local! {
            static HAY: std::cell::RefCell<Vec<char>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        HAY.with_borrow_mut(|hay| {
            hay.clear();
            hay.extend(text.chars().map(|c| c.to_ascii_lowercase()));
            let mut total = 0i32;
            for (needle, glob) in &self.tokens {
                total += if *glob {
                    glob_match(needle, hay).then_some(100)
                } else {
                    substring_score(needle, hay).or_else(|| subseq_score(needle, hay))
                }?;
            }
            Some(total)
        })
    }
}

fn is_boundary(c: char) -> bool {
    matches!(c, '.' | '_' | '-' | ' ' | '/')
}

/// `text` matches the wildcard `pattern` as a whole (`*` any run, `?` one character),
/// ignoring case, as Python's fnmatch does.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let low = |s: &str| s.chars().map(|c| c.to_ascii_lowercase()).collect::<Vec<char>>();
    glob_match(&low(pattern), &low(text))
}

fn glob_match(pat: &[char], text: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < text.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            let next_t = st + 1;
            star = Some((sp, next_t));
            pi = sp + 1;
            ti = next_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

fn substring_score(needle: &[char], hay: &[char]) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > hay.len() {
        return None;
    }
    let mut best: Option<i32> = None;
    for start in 0..=(hay.len() - needle.len()) {
        if &hay[start..start + needle.len()] == needle {
            let mut score = 200;
            if start == 0 && needle.len() == hay.len() {
                score += 100;
            } else if start == 0 {
                score += 60;
            } else if is_boundary(hay[start - 1]) {
                score += 40;
            }
            // Prefer shorter targets when otherwise tied.
            score -= (hay.len() - needle.len()).min(80) as i32 / 4;
            best = Some(best.map_or(score, |b| b.max(score)));
        }
    }
    best
}

fn subseq_score(needle: &[char], hay: &[char]) -> Option<i32> {
    let mut ni = 0usize;
    let mut prev: Option<usize> = None;
    let mut score = 50i32;
    for (hi, &ch) in hay.iter().enumerate() {
        if ni < needle.len() && ch == needle[ni] {
            if hi == 0 || is_boundary(hay[hi - 1]) {
                score += 15;
            }
            if let Some(p) = prev {
                if hi == p + 1 {
                    score += 12;
                } else {
                    score -= (hi - p - 1).min(10) as i32;
                }
            }
            prev = Some(hi);
            ni += 1;
        }
    }
    // (lazily: with the needle longer than the text, the length difference is negative)
    (ni == needle.len()).then(|| score - (hay.len() - needle.len()).min(60) as i32 / 4)
}

/// One of several, as a segmented control: the options side by side in one frame, the
/// chosen one highlighted. Toolbars use it for every pick-one choice (FFT / Spectrogram /
/// Bode), checkboxes for on/off options, and plain buttons for actions, so each kind of
/// control always looks the same. Returns the index clicked, chosen already or not.
pub fn segmented(ui: &mut egui::Ui, selected: Option<usize>, options: &[(&str, &str)]) -> Option<usize> {
    let mut clicked = None;
    egui::Frame::new()
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(ui.visuals().widgets.inactive.corner_radius)
        .inner_margin(1.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                for (i, (label, tip)) in options.iter().enumerate() {
                    let r = ui.add(egui::Button::selectable(selected == Some(i), *label));
                    let r = if tip.is_empty() { r } else { r.on_hover_text(*tip) };
                    if r.clicked() {
                        clicked = Some(i);
                    }
                }
            });
        });
    clicked
}

/// What a pane shows with no log open.
pub const NO_LOG: &str = "No log loaded";

/// A pane with nothing to show: why, quietly in its middle. (The active plot has the way in,
/// a button to open a log.)
pub fn empty_pane(ui: &mut egui::Ui, why: &str) {
    ui.centered_and_justified(|ui| ui.weak(why));
}

/// A labeled cluster of toolbar controls: a faint outline and a small caption, so a dense
/// toolbar reads as a few groups. In a wrapping row it moves to the next line as one piece
/// when it doesn't fit (judged by its width last frame: a frame's size isn't known before).
pub fn cluster<R>(ui: &mut egui::Ui, caption: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = ui.scope_id().with(("cluster", caption));
    let last: Option<f32> = ui.ctx().data(|d| d.get_temp(id));
    let mid_row = ui.cursor().left() > ui.max_rect().left() + 1.0;
    if ui.layout().main_wrap && mid_row && last.is_some_and(|w| w > ui.available_size_before_wrap().x) {
        ui.end_row();
    }
    let stroke = egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let r = egui::Frame::new().stroke(stroke).corner_radius(4.0).inner_margin(egui::Margin::symmetric(5, 1)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(caption).small().weak());
                add(ui)
            })
            .inner
        },
    );
    ui.ctx().data_mut(|d| d.insert_temp(id, r.response.rect.width()));
    r.inner
}

/// [`segmented`] over values: sets `value` to the option clicked; true if it changed.
pub fn segmented_value<T: PartialEq + Clone>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str, &str)]) -> bool {
    let selected = options.iter().position(|(v, _, _)| v == value);
    let labels: Vec<(&str, &str)> = options.iter().map(|(_, l, t)| (*l, *t)).collect();
    match segmented(ui, selected, &labels) {
        Some(i) if options[i].0 != *value => {
            *value = options[i].0.clone();
            true
        }
        _ => false,
    }
}

/// The how-to hints already learned: each is shown until its gesture has been used once.
#[derive(Clone, Default, PartialEq)]
pub struct Learned(pub std::collections::BTreeSet<String>);

fn learned_id() -> egui::Id {
    egui::Id::unique("strake-learned-hints")
}

/// Whether the hint `key` has been learned (its gesture used once).
pub fn learned(ctx: &egui::Context, key: &str) -> bool {
    ctx.data(|d| d.get_temp::<Learned>(learned_id()).is_some_and(|l| l.0.contains(key)))
}

/// Record that the gesture hint `key` teaches has been used: the hint stops showing. The
/// app keeps the set in its settings ([`learned_set`] / [`set_learned`]).
pub fn learn(ctx: &egui::Context, key: &str) {
    if !learned(ctx, key) {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Learned>(learned_id()).0.insert(key.to_string()));
    }
}

/// The learned hints, to save.
pub fn learned_set(ctx: &egui::Context) -> Learned {
    ctx.data(|d| d.get_temp::<Learned>(learned_id()).unwrap_or_default())
}

/// Replace the learned hints (from settings at start, or empty for Help → Show hints again).
pub fn set_learned(ctx: &egui::Context, l: Learned) {
    ctx.data_mut(|d| d.insert_temp(learned_id(), l));
}

/// A small how-to line (`text`) until the gesture it teaches has been used once (`key`; see
/// [`learn`]). The same how-to stays in the control's tooltip and in Help, so nothing is
/// lost: it only stops taking room once it is known. Returns whether it was shown.
pub fn hint(ui: &mut egui::Ui, key: &str, text: &str) -> bool {
    hint_with(ui, key, text, egui::TextWrapMode::Wrap)
}

/// [`hint`] on one line, left out where it doesn't fit (a toolbar's spare room): a hint
/// cut to "Click…" says nothing.
pub fn hint_line(ui: &mut egui::Ui, key: &str, text: &str) -> bool {
    let width = egui::WidgetText::from(egui::RichText::new(text).small())
        .into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Small)
        .size()
        .x;
    if width > ui.available_width() - ui.spacing().item_spacing.x {
        return false;
    }
    hint_with(ui, key, text, egui::TextWrapMode::Extend)
}

fn hint_with(ui: &mut egui::Ui, key: &str, text: &str, wrap: egui::TextWrapMode) -> bool {
    if learned(ui.ctx(), key) {
        return false;
    }
    ui.add(egui::Label::new(egui::RichText::new(text).small().weak()).wrap_mode(wrap));
    true
}

/// A heading or bearing as three digits, 000°–359° (never 360°).
pub fn fmt_heading(deg: f64) -> String {
    format!("{:03}°", (deg.round() as i64).rem_euclid(360))
}

#[cfg(test)]
mod tests {
    #[test]
    fn headings_wrap_after_rounding() {
        for (h, want) in
            [(0.0, "000°"), (7.4, "007°"), (359.4, "359°"), (359.7, "000°"), (-0.3, "000°"), (-90.0, "270°")]
        {
            assert_eq!(super::fmt_heading(h), want, "{h}");
        }
    }

    #[test]
    fn samples_are_drawn_the_way_between_them() {
        let time = [0.0, 0.1, 0.2, 5.0];
        assert_eq!(super::between(&time, 0, 0.05), Some(0.5));
        assert_eq!(super::between(&time, 0, 0.0), None, "on a sample");
        assert_eq!(super::between(&time, 2, 1.0), None, "across a gap");
        assert_eq!(super::between(&time, 3, 6.0), None, "after the last");
        assert!((super::lerp_angle(350.0, 10.0, 0.5) - 0.0).abs() < 1e-9, "across north");
        assert!((super::lerp_angle(170.0, -170.0, 0.25) - 175.0).abs() < 1e-9, "inverted, the short way");
        assert!((super::lerp_angle(10.0, 30.0, 0.5) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn keep_spans_breaks_between_them() {
        let pts: Vec<[f64; 2]> = (0..10).map(|i| [i as f64, i as f64 * 10.0]).collect();
        let kept = super::keep_spans(&pts, &[(1.5, 3.0), (6.0, 7.5)], false);
        let times: Vec<f64> = kept.iter().map(|p| p[0]).collect();
        assert_eq!(times[..2], [2.0, 3.0]);
        assert!(times[2].is_nan(), "a break between spans");
        assert_eq!(times[3..], [6.0, 7.0]);
        assert_eq!(super::gap_runs(&kept).count(), 2);
        // A step holds its value into the span: drawn from the span's start.
        let held = super::keep_spans(&pts, &[(1.5, 3.0)], true);
        assert_eq!(held[0], [1.5, 10.0]);
        assert!(super::keep_spans(&pts, &[], false).is_empty());
        // Spans that touch (two modes ticked, one after the other) are one: no break.
        let joined = super::keep_spans(&pts, &[(1.5, 3.0), (3.0, 4.5)], false);
        assert!(joined.iter().all(|p| !p[0].is_nan()));
        // A stepped series with no sample in a span is held across it, and to each span's end.
        let sparse = [[0.0, 1.0], [10.0, 2.0]];
        let held = super::keep_spans(&sparse, &[(2.0, 4.0), (6.0, 8.0)], true);
        assert_eq!(held[..2], [[2.0, 1.0], [4.0, 1.0]]);
        assert!(held[2][0].is_nan());
        assert_eq!(held[3..], [[6.0, 1.0], [8.0, 1.0]]);
        let ends = super::keep_spans(&pts, &[(1.5, 3.5)], true);
        assert_eq!(ends.last(), Some(&[3.5, 30.0]), "held to the span's end");
        // The last sample inside a span, and spans after it: held to the end of each.
        let tail = super::keep_spans(&[[0.0, 1.0], [3.0, 2.0]], &[(2.0, 4.0), (6.0, 8.0)], true);
        assert_eq!(tail[..3], [[2.0, 1.0], [3.0, 2.0], [4.0, 2.0]]);
        assert!(tail[3][0].is_nan());
        assert_eq!(tail[4..], [[6.0, 2.0], [8.0, 2.0]]);
        // Not stepped: nothing is drawn past the last sample.
        assert_eq!(super::keep_spans(&[[0.0, 1.0], [3.0, 2.0]], &[(2.0, 4.0), (6.0, 8.0)], false), [[3.0, 2.0]]);
    }

    #[test]
    fn hints_stay_learned_until_reset() {
        let ctx = egui::Context::default();
        assert!(!learned(&ctx, "plot-legend"));
        learn(&ctx, "plot-legend");
        assert!(learned(&ctx, "plot-legend") && !learned(&ctx, "fields"));
        assert_eq!(learned_set(&ctx).0.into_iter().collect::<Vec<_>>(), ["plot-legend"]);
        set_learned(&ctx, Learned::default());
        assert!(!learned(&ctx, "plot-legend"));
    }

    /// A badge's hover text shows over its edge as well as its word.
    #[test]
    fn a_badge_is_hovered_to_its_edge() {
        let seen = std::rc::Rc::new(std::cell::Cell::new((egui::Rect::NOTHING, false)));
        let s = seen.clone();
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(200.0, 100.0)).build_ui(move |ui| {
            let r = badge(ui, "edited");
            s.set((r.rect, r.hovered()));
        });
        h.run_steps(2);
        let rect = seen.get().0;
        for (what, at, over) in [
            ("the word", rect.center(), true),
            ("the edge", rect.left_center() + egui::vec2(2.0, 0.0), true),
            ("outside", rect.right_center() + egui::vec2(20.0, 0.0), false),
        ] {
            h.hover_at(at);
            h.run_steps(2);
            assert_eq!(seen.get().1, over, "{what}");
        }
    }

    /// The palette's design checks (see `PALETTE`), so a change to it is measured, not
    /// eyeballed: OKLCH lightness band and chroma floor for lines, WCAG contrast on each
    /// theme's plot background, and OKLab ΔE (×100) under normal vision (every pair) and
    /// simulated protanopia / deuteranopia (Machado, Oliveira & Fernandes 2009, severity 1;
    /// neighbors in palette order).
    #[test]
    fn palette_meets_its_design_checks() {
        fn lin(c: Color32) -> [f64; 3] {
            [c.r(), c.g(), c.b()].map(|v| {
                let v = v as f64 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            })
        }
        fn oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
            let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
            let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
            let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
            [
                0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
                1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
                0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
            ]
        }
        const PROTAN: [[f64; 3]; 3] =
            [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]];
        const DEUTAN: [[f64; 3]; 3] =
            [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]];
        let sim = |c: Color32, m: &[[f64; 3]; 3]| {
            let v = lin(c);
            m.map(|row| (row[0] * v[0] + row[1] * v[1] + row[2] * v[2]).clamp(0.0, 1.0))
        };
        let de = |a: [f64; 3], b: [f64; 3]| {
            let (a, b) = (oklab(a), oklab(b));
            100.0 * ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        let lum = |c: Color32| {
            let v = lin(c);
            0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
        };
        let contrast = |a: Color32, b: Color32| {
            let (x, y) = (lum(a), lum(b));
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        // (palette, plot background, lightness band, contrast floor, every-pair ΔE floor,
        // color-blind neighbors' floor). Catppuccin's dark lines are held brighter (4.3:1);
        // the other dark themes' backgrounds are lighter, so their floor is 3.5:1, and their
        // accents closer together (Nord dark is the closest, at 10.5; Nord light, at 14.1, is the
        // closest light one).
        use crate::theme::ThemeFamily::{self, *};
        let floors = |f: ThemeFamily, dark: bool| match (f, dark) {
            (Catppuccin, true) => (4.3, 12.9, 12.9),
            (Catppuccin, false) => (3.0, 17.0, 12.9),
            (Gruvbox, true) | (Nord, true) => (3.5, 10.5, 8.0),
            (_, true) => (3.5, 12.0, 8.0),
            (Nord, false) => (3.0, 14.0, 8.0),
            (_, false) => (3.0, 15.0, 8.0),
        };
        let themes = ThemeFamily::ALL.into_iter().flat_map(|f| {
            [true, false].map(|dark| {
                let band = if dark { (0.48, 0.70) } else { (0.43, 0.78) };
                let (contrast, pair, cvd) = floors(f, dark);
                (palette_of(f, dark), crate::theme::chrome(f, dark).plot, band, contrast, pair, cvd)
            })
        });
        for (pal, bg, (lo, hi), min_contrast, min_de, min_cvd) in themes {
            for &c in pal.iter() {
                let [l, a, b] = oklab(lin(c));
                assert!((lo..=hi).contains(&l), "{c:?}: lightness {l:.3} outside {lo}–{hi}");
                assert!(a.hypot(b) >= 0.10, "{c:?}: chroma {:.3} reads gray", a.hypot(b));
                assert!(contrast(c, bg) >= min_contrast, "{c:?}: {:.2}:1 on {bg:?}", contrast(c, bg));
            }
            for i in 0..pal.len() {
                for j in i + 1..pal.len() {
                    let d = de(lin(pal[i]), lin(pal[j]));
                    assert!(d >= min_de, "{:?} and {:?}: ΔE {d:.1} under normal vision", pal[i], pal[j]);
                }
            }
            for w in pal.windows(2) {
                for m in [&PROTAN, &DEUTAN] {
                    let d = de(sim(w[0], m), sim(w[1], m));
                    assert!(d >= min_cvd, "{:?} and {:?}: ΔE {d:.1} under color-blind simulation", w[0], w[1]);
                }
            }
        }
    }

    #[test]
    fn saved_colors_of_the_old_palette_keep_their_family() {
        // Old blue, green and red (Mocha, as saved in dark) and peach (Latte, saved in light).
        let old = [(Color32::from_rgb(137, 180, 250), 0), (Color32::from_rgb(166, 227, 161), 5)];
        for (c, k) in old {
            assert_eq!(series_color(c, true), PALETTE[k]);
            assert_eq!(series_color(c, false), PALETTE_LIGHT[k]);
        }
        assert_eq!(series_color(Color32::from_rgb(254, 100, 11), true), PALETTE[1]);
        // Sky and lavender, gone, become teal and mauve.
        assert_eq!(series_color(Color32::from_rgb(137, 220, 235), true), PALETTE[2]);
        assert_eq!(series_color(Color32::from_rgb(114, 135, 253), true), PALETTE[6]);
        // Today's palette follows the theme; a picked color is kept.
        assert_eq!(series_color(PALETTE[3], false), PALETTE_LIGHT[3]);
        assert_eq!(series_color(PALETTE_LIGHT[3], true), PALETTE[3]);
        let picked = Color32::from_rgb(1, 2, 3);
        assert_eq!(series_color(picked, true), picked);
    }

    #[test]
    fn mode_colors_follow_the_theme_and_keep_their_meaning() {
        assert_eq!(mode_color("AUTO", true), PALETTE[5]);
        assert_eq!(mode_color("AUTO", false), PALETTE_LIGHT[5]);
        assert_eq!(mode_color("QRTL", true), PALETTE[7]);
        // Any other mode: blue, yellow or pink, the same in every run.
        let c = mode_color("ALT_HOLD", true);
        assert!([PALETTE[0], PALETTE[3], PALETTE[4]].contains(&c));
        assert_eq!(c, mode_color("ALT_HOLD", true));
    }
    #[test]
    fn longitude_crosses_the_antimeridian_the_short_way() {
        use super::{dlon, Track};
        assert!((dlon(179.9, -179.9) - 0.2).abs() < 1e-9);
        assert!((dlon(-179.9, 179.9) + 0.2).abs() < 1e-9);
        assert!((dlon(10.0, 20.0) - 10.0).abs() < 1e-9);
        let tr = Track {
            t: vec![0.0, 1.0],
            lat: vec![0.0; 2],
            lon: vec![179.9, -179.9],
            alt: vec![0.0; 2],
            ..Default::default()
        };
        let (_, lon, _) = tr.at(0.75).unwrap();
        assert!((lon - -179.95).abs() < 1e-9, "{lon}");
    }

    #[test]
    fn wildcard_matches_whole_text() {
        assert!(wildcard_match("*arming check*", "PreArm: Arming check failed"));
        assert!(wildcard_match("gps?", "GPS1"));
        assert!(!wildcard_match("gps", "GPS1"));
        assert!(!wildcard_match("*fence", "Fence breach"));
    }

    #[test]
    fn range_stats_keep_precision_far_from_the_first_value() {
        // ±1 around 0 for a while, then around 1e9: the std over the later part is 1.
        let v: Vec<f64> =
            (0..50_000).map(|i| if i < 100 { 0.0 } else { 1e9 } + if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let rs = RangeStats::new(&v);
        let s = rs.query(&v, 30_000, 40_000).unwrap();
        assert_eq!(s.n, 10_000);
        assert!((s.std - 1.0).abs() < 1e-6, "std {}", s.std);
        assert!((s.mean - 1e9).abs() < 1e-6);
        // Across blocks and partial ends, the same as summing directly.
        let w: Vec<f64> = (0..5000).map(|i| ((i * 37) % 101) as f64).collect();
        let rs = RangeStats::new(&w);
        let s = rs.query(&w, 17, 4321).unwrap();
        let part = &w[17..4321];
        let mean = part.iter().sum::<f64>() / part.len() as f64;
        let std = (part.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / part.len() as f64).sqrt();
        assert!((s.mean - mean).abs() < 1e-9 && (s.std - std).abs() < 1e-9);
        assert_eq!((s.min, s.max), (0.0, 100.0));
    }

    #[test]
    fn fuzzy_and_wildcard_matching() {
        use super::fuzzy_match;
        assert_eq!(fuzzy_match("", "ATT.Roll"), Some(0));
        assert_eq!(fuzzy_match("   ", "ATT.Roll"), Some(0));
        assert!(fuzzy_match("hntch", "INS_HNTCH_FREQ").is_some());
        assert!(fuzzy_match("arll", "ATT.Roll").is_some());
        assert!(fuzzy_match("INS_*_FREQ", "INS_HNTCH_FREQ").is_some());
        assert!(fuzzy_match("INS_*_FREQ", "INS_ACCEL_FILTER").is_none());
        assert!(fuzzy_match("ATT.???l", "ATT.Roll").is_some());
        assert!(fuzzy_match("ATT.???l", "ATT.Pitch").is_none());
        assert!(fuzzy_match("ekf pos", "EKF4.PosX").is_some());
        assert!(fuzzy_match("ekf pos", "ATT.Roll").is_none());
        assert!(fuzzy_match("zzz", "ATT.Roll").is_none());
        // A word longer than the text matches nothing.
        assert!(fuzzy_match("disconnect", "Clear").is_none());
        // Exact/prefix substring beats distant subsequence.
        let exact = fuzzy_match("roll", "Roll").unwrap();
        let sub = fuzzy_match("roll", "ATT.DesRoll").unwrap();
        let fuzzy = fuzzy_match("arll", "ATT.Roll").unwrap();
        assert!(exact > sub && sub > fuzzy, "{exact} {sub} {fuzzy}");
    }

    #[test]
    fn utc_and_title_formatting() {
        use super::{fmt_utc, format_firmware_title};
        assert_eq!(fmt_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(fmt_utc(1_766_154_720), "2025-12-19 14:32 UTC");
        assert_eq!(format_firmware_title("ArduRover V4.7.3 (a1b2c3d4)"), "Rover 4.7.3 (a1b2c3d4)");
        assert_eq!(format_firmware_title("ArduCopter V4.5.7 (deadbeef)"), "Copter 4.5.7 (deadbeef)");
        assert_eq!(format_firmware_title("PX4 v1.14"), "PX4 v1.14");
    }

    #[test]
    fn times_format_with_sign_and_carry() {
        use super::fmt_time;
        assert_eq!(fmt_time(0.0), "00:00.000");
        assert_eq!(fmt_time(83.25), "01:23.250");
        assert_eq!(fmt_time(59.9999), "01:00.000");
        assert_eq!(fmt_time(-0.5), "-00:00.500");
        assert_eq!(fmt_time(-61.0), "-01:01.000");
        assert_eq!(fmt_time(-0.0001), "00:00.000");
        assert_eq!(fmt_time(6000.0), "100:00.000");
        assert_eq!(fmt_time(f64::NAN), "--:--");
    }

    #[test]
    fn range_stats_over_spans_match_a_plain_scan() {
        // Samples at t = i / 10, with NaNs; spans across block boundaries, one past the end.
        let v: Vec<f64> =
            (0..5000).map(|i| if i % 97 == 0 { f64::NAN } else { ((i * 37) % 211) as f64 - 100.0 }).collect();
        let t: Vec<f64> = (0..5000).map(|i| i as f64 / 10.0).collect();
        let rs = super::RangeStats::new(&v);
        let spans = [(1.0, 20.0), (100.05, 300.0), (480.0, 900.0)];
        let f: Vec<f64> = t
            .iter()
            .zip(&v)
            .filter(|(t, x)| x.is_finite() && spans.iter().any(|s| s.0 <= **t && **t <= s.1))
            .map(|(_, x)| *x)
            .collect();
        let mean = f.iter().sum::<f64>() / f.len() as f64;
        let g = rs.query_spans(&t, &v, &spans).unwrap();
        assert_eq!(g.n, f.len());
        assert_eq!(g.min, f.iter().copied().fold(f64::INFINITY, f64::min));
        assert_eq!(g.max, f.iter().copied().fold(f64::NEG_INFINITY, f64::max));
        assert!((g.mean - mean).abs() < 1e-9);
        let std = (f.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / f.len() as f64).sqrt();
        assert!((g.std - std).abs() < 1e-9);
        // One span over everything is the plain query; no spans, nothing.
        assert_eq!(rs.query_spans(&t, &v, &[(0.0, 1e9)]), rs.query(&v, 0, v.len()));
        assert_eq!(rs.query_spans(&t, &v, &[]), None);
    }

    #[test]
    fn range_stats_match_a_plain_scan() {
        // Mixed values with NaNs, over many block boundaries and ranges.
        let v: Vec<f64> =
            (0..5000).map(|i| if i % 97 == 0 { f64::NAN } else { ((i * 37) % 211) as f64 - 100.0 }).collect();
        let rs = super::RangeStats::new(&v);
        for (a, b) in [(0, 5000), (0, 1), (3, 900), (1000, 1024), (1023, 2049), (17, 4999), (4096, 5000), (2500, 2500)]
        {
            let want = {
                let f: Vec<f64> = v[a..b].iter().copied().filter(|x| x.is_finite()).collect();
                (!f.is_empty()).then(|| super::Stats {
                    min: f.iter().copied().fold(f64::INFINITY, f64::min),
                    max: f.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    mean: f.iter().sum::<f64>() / f.len() as f64,
                    std: {
                        let m = f.iter().sum::<f64>() / f.len() as f64;
                        (f.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / f.len() as f64).sqrt()
                    },
                    n: f.len(),
                })
            };
            let got = rs.query(&v, a, b);
            match (got, want) {
                (Some(g), Some(w)) => {
                    assert_eq!((g.min, g.max, g.n), (w.min, w.max, w.n), "{a}..{b}");
                    assert!((g.mean - w.mean).abs() < 1e-9, "{a}..{b}");
                    assert!((g.std - w.std).abs() < 1e-9, "{a}..{b}");
                }
                (g, w) => assert_eq!(g, w, "{a}..{b}"),
            }
        }
    }

    use super::*;

    /// Threads writing one file at once each write their own temporary file: every write
    /// succeeds and the file is always one of them whole.
    #[test]
    fn concurrent_atomic_writes_to_one_file() {
        let dir = std::env::temp_dir().join(format!("strake-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tile.png");
        let bodies: Vec<Vec<u8>> = (0..8u8).map(|k| vec![k; 200_000]).collect();
        std::thread::scope(|s| {
            for b in &bodies {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(path, b).unwrap();
                    }
                });
            }
        });
        let got = std::fs::read(&path).unwrap();
        assert!(bodies.contains(&got));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "no temporary files left: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_track_outline_is_a_few_thousand_points_with_its_ends() {
        let n = 100_001;
        let mut tr = super::Track {
            t: (0..n).map(|i| i as f64).collect(),
            lat: vec![-35.0; n],
            lon: vec![149.0; n],
            alt: vec![0.0; n],
            ..Default::default()
        };
        // No fix at the start: those points left out.
        tr.lat[..100].fill(0.0);
        tr.lon[..100].fill(0.0);
        let o = tr.outline();
        assert!(o.len() > 2000 && o.len() < 3100, "{} (every n / 3000th, rounded down)", o.len());
        assert!(o[0] >= 100 && o.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(o.last(), Some(&(n - 1)), "the last point");
    }

    #[test]
    fn decimating_a_sliding_view_keeps_its_points() {
        let t: Vec<f64> = (0..100_000).map(|i| i as f64 * 0.001).collect();
        let v: Vec<f64> = (0..100_000).map(|i| ((i * 7919) % 1000) as f64).collect();
        let a = super::decimate_aligned(&t, &v, 10.0, 40.0, 500);
        let b = super::decimate_aligned(&t, &v, 10.017, 40.017, 500);
        // Away from the ends, the same points.
        let inner = |p: &Vec<[f64; 2]>| p.iter().filter(|q| q[0] > 12.0 && q[0] < 38.0).copied().collect::<Vec<_>>();
        assert_eq!(inner(&a), inner(&b));
        assert!(a.len() < 2_000, "decimated: {}", a.len());
    }

    #[test]
    fn decimate_keeps_extremes() {
        let t: Vec<f64> = (0..100_000).map(|i| i as f64).collect();
        let mut v = vec![0.0; t.len()];
        v[50_000] = 10.0;
        v[70_000] = -5.0;
        let d = decimate(&t, &v, 0.0, 100_000.0, 500);
        assert!(d.len() <= 1002);
        assert!(d.iter().any(|p| p[1] == 10.0));
        assert!(d.iter().any(|p| p[1] == -5.0));
        let d = decimate(&t, &v, 10.0, 20.0, 500);
        assert_eq!(d.first().unwrap()[0], 9.0);
        assert_eq!(d.last().unwrap()[0], 21.0);
    }

    #[test]
    fn break_gaps_inserts_nan_across_long_pauses() {
        let mut pts: Vec<[f64; 2]> = (0..10).map(|i| [i as f64 * 0.1, i as f64]).collect();
        pts.extend((0..10).map(|i| [60.0 + i as f64 * 0.1, i as f64]));
        let broken = break_gaps(pts);
        assert_eq!(broken.len(), 21);
        assert!(broken[10][0].is_nan() && broken[10][1].is_nan());
        assert_eq!(broken[9][0], 0.9);
        assert_eq!(broken[11][0], 60.0);
        let runs: Vec<_> = gap_runs(&broken).collect();
        assert_eq!(runs.len(), 2);
        assert!(runs.iter().all(|r| r.len() == 10 && r.iter().all(|p| p[0].is_finite())));
    }
}
