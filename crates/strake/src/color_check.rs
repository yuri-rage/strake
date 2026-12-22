//! Color measurements for the design-check tests: sRGB to linear and OKLab, OKLCH back to
//! sRGB, WCAG contrast, OKLab ΔE (×100), and simulated protanopia and deuteranopia
//! (Machado, Oliveira & Fernandes 2009, severity 1). See docs/plot-colors.md.

/// An sRGB color, 0..255 per channel.
pub type Rgb = [u8; 3];

pub fn lin(c: Rgb) -> [f64; 3] {
    c.map(|v| {
        let v = v as f64 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn encode(v: f64) -> f64 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Linear sRGB to OKLab.
pub fn oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// OKLCH (hue in degrees) to sRGB, `None` outside the gamut.
pub fn from_oklch(l: f64, c: f64, h: f64) -> Option<Rgb> {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    let rgb = [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    ];
    rgb.iter()
        .all(|v| (-1e-6..=1.0 + 1e-6).contains(v))
        .then(|| rgb.map(|v| (encode(v.clamp(0.0, 1.0)) * 255.0).round() as u8))
}

/// OKLCH lightness, chroma and hue (degrees).
pub fn oklch(c: Rgb) -> [f64; 3] {
    let [l, a, b] = oklab(lin(c));
    [l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0)]
}

pub const PROTAN: [[f64; 3]; 3] =
    [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]];
pub const DEUTAN: [[f64; 3]; 3] =
    [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]];

/// `c` as seen with the color vision `m` (linear sRGB).
pub fn sim(c: Rgb, m: &[[f64; 3]; 3]) -> [f64; 3] {
    let v = lin(c);
    m.map(|row| (row[0] * v[0] + row[1] * v[1] + row[2] * v[2]).clamp(0.0, 1.0))
}

/// OKLab distance ×100 between two linear sRGB colors.
pub fn de(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (oklab(a), oklab(b));
    100.0 * ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The smallest ΔE between `a` and `b` with normal vision, protanopia and deuteranopia.
pub fn de_all(a: Rgb, b: Rgb) -> f64 {
    de(lin(a), lin(b)).min(de(sim(a, &PROTAN), sim(b, &PROTAN))).min(de(sim(a, &DEUTAN), sim(b, &DEUTAN)))
}

pub fn lum(c: Rgb) -> f64 {
    let v = lin(c);
    0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
}

/// WCAG contrast ratio.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklch_round_trips() {
        for c in [[255, 220, 0], [69, 123, 228], [17, 17, 27], [255, 255, 255]] {
            let [l, ch, h] = oklch(c);
            let back = from_oklch(l, ch, h).unwrap();
            assert!(c.iter().zip(back).all(|(a, b)| (*a as i32 - b as i32).abs() <= 1), "{c:?} {back:?}");
        }
        assert!(from_oklch(0.9, 0.4, 260.0).is_none());
    }
}
