//! Application window icon, rasterized directly from the exact geometry of
//! `crates/strake/assets/strake-icon.svg` so no external SVG tool is required at build time.

const ICON_SIZE: u32 = 128;
const VIEWBOX: f32 = 512.0;
const COLOR_RGB: [u8; 3] = [0x5B, 0x9B, 0xD5];
const TRACE_HALF_WIDTH: f32 = 8.0; // stroke-width="16"
const KNOCKOUT_RADIUS_SQ: f32 = 11.0 * 11.0; // stroke-width="22"

const BODY: &[(f32, f32)] = &[
    (256.0, 474.0),
    (222.0, 384.0),
    (186.0, 356.0),
    (166.0, 310.0),
    (104.0, 286.0),
    (16.0, 258.0),
    (136.0, 246.0),
    (164.0, 236.0),
    (204.0, 236.0),
    (108.0, 82.0),
    (124.0, 82.0),
    (228.0, 224.0),
    (256.0, 212.0),
    (284.0, 224.0),
    (388.0, 82.0),
    (404.0, 82.0),
    (308.0, 236.0),
    (348.0, 236.0),
    (376.0, 246.0),
    (496.0, 258.0),
    (408.0, 286.0),
    (346.0, 310.0),
    (326.0, 356.0),
    (290.0, 384.0),
];

const CANOPY: &[(f32, f32)] =
    &[(256.0, 254.0), (228.0, 300.0), (236.0, 356.0), (256.0, 398.0), (276.0, 356.0), (284.0, 300.0)];

const INTAKE_L: &[(f32, f32)] = &[(184.0, 304.0), (208.0, 310.0), (216.0, 338.0), (194.0, 332.0)];

const INTAKE_R: &[(f32, f32)] = &[(328.0, 304.0), (304.0, 310.0), (296.0, 338.0), (318.0, 332.0)];

const TRACE: &[(f32, f32)] = &[
    (30.0, 212.0),
    (88.0, 212.0),
    (122.0, 174.0),
    (154.0, 200.0),
    (204.0, 134.0),
    (246.0, 176.0),
    (304.0, 80.0),
    (348.0, 182.0),
    (388.0, 134.0),
    (424.0, 196.0),
    (482.0, 196.0),
];

/// Build the 128x128 RGBA window icon for `eframe`.
pub fn app_icon() -> egui::IconData {
    let trace_poly = miter_stroke_polygon(TRACE, TRACE_HALF_WIDTH);
    let scale = VIEWBOX / ICON_SIZE as f32;
    let mut rgba = vec![0u8; (ICON_SIZE * ICON_SIZE * 4) as usize];

    for py in 0..ICON_SIZE {
        for px in 0..ICON_SIZE {
            let mut hits = 0u32;
            for sy in 0..4 {
                let y = (py as f32 + (sy as f32 + 0.5) * 0.25) * scale;
                for sx in 0..4 {
                    let x = (px as f32 + (sx as f32 + 0.5) * 0.25) * scale;
                    if sample(x, y, &trace_poly) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let alpha = ((hits * 255 + 8) / 16) as u8;
                let idx = ((py * ICON_SIZE + px) * 4) as usize;
                rgba[idx] = COLOR_RGB[0];
                rgba[idx + 1] = COLOR_RGB[1];
                rgba[idx + 2] = COLOR_RGB[2];
                rgba[idx + 3] = alpha;
            }
        }
    }

    egui::IconData { rgba, width: ICON_SIZE, height: ICON_SIZE }
}

fn sample(x: f32, y: f32, trace_poly: &[(f32, f32)]) -> bool {
    if point_in_poly(x, y, BODY) {
        return !point_in_poly(x, y, CANOPY) && !point_in_poly(x, y, INTAKE_L) && !point_in_poly(x, y, INTAKE_R);
    }
    point_in_poly(x, y, trace_poly) && dist_sq_to_edges(x, y, BODY) > KNOCKOUT_RADIUS_SQ
}

fn point_in_poly(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (x1, y1) = poly[i];
        let (x2, y2) = poly[j];
        if (y1 > py) != (y2 > py) && px < (x2 - x1) * (py - y1) / (y2 - y1) + x1 {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn dist_sq_to_edges(px: f32, py: f32, poly: &[(f32, f32)]) -> f32 {
    let mut best = f32::INFINITY;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (ax, ay) = poly[j];
        let (bx, by) = poly[i];
        let abx = bx - ax;
        let aby = by - ay;
        let len_sq = abx * abx + aby * aby;
        let t = if len_sq > 0.0 { ((px - ax) * abx + (py - ay) * aby) / len_sq } else { 0.0 }.clamp(0.0, 1.0);
        let dx = px - (ax + t * abx);
        let dy = py - (ay + t * aby);
        best = best.min(dx * dx + dy * dy);
        j = i;
    }
    best
}

/// Convert an open polyline into its closed miter-joined stroke polygon (`stroke-linecap="butt"`).
fn miter_stroke_polygon(pts: &[(f32, f32)], half_w: f32) -> Vec<(f32, f32)> {
    let n = pts.len();
    let seg_normal = |a: (f32, f32), b: (f32, f32)| -> (f32, f32) {
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = (dx * dx + dy * dy).sqrt();
        (-dy / len, dx / len)
    };

    let mut upper = Vec::with_capacity(n);
    let mut lower = Vec::with_capacity(n);
    for i in 0..n {
        let (ox, oy) = if i == 0 {
            let (nx, ny) = seg_normal(pts[0], pts[1]);
            (nx * half_w, ny * half_w)
        } else if i == n - 1 {
            let (nx, ny) = seg_normal(pts[n - 2], pts[n - 1]);
            (nx * half_w, ny * half_w)
        } else {
            let (n0x, n0y) = seg_normal(pts[i - 1], pts[i]);
            let (n1x, n1y) = seg_normal(pts[i], pts[i + 1]);
            let mx = n0x + n1x;
            let my = n0y + n1y;
            let denom = mx * n0x + my * n0y;
            (mx * half_w / denom, my * half_w / denom)
        };
        upper.push((pts[i].0 + ox, pts[i].1 + oy));
        lower.push((pts[i].0 - ox, pts[i].1 - oy));
    }

    upper.extend(lower.into_iter().rev());
    upper
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_expected_dimensions_and_pixels() {
        let icon = app_icon();
        assert_eq!(icon.width, ICON_SIZE);
        assert_eq!(icon.height, ICON_SIZE);
        assert_eq!(icon.rgba.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);

        let (px, _) = icon.rgba.as_chunks::<4>();
        let opaque = px.iter().filter(|px| px[3] == 255).count();
        let transparent = px.iter().filter(|px| px[3] == 0).count();
        assert!(opaque > 1000, "expected substantial opaque silhouette, got {opaque}");
        assert!(transparent > 1000, "expected transparent negative space, got {transparent}");
        assert!(px.iter().all(|px| px[3] == 0 || px[..3] == COLOR_RGB));
    }
}
