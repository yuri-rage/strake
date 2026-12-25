//! Drawing egui's output into an image on the CPU, for frames made off screen (a video's
//! overlay, exported): the same shapes the panes draw, without a GPU or a window.
//!
//! A headless [`egui::Context`] lays out and tessellates the shapes; [`Canvas`] fills the
//! triangles. Colors are blended as egui's own renderers blend them: premultiplied, in
//! gamma space.

use egui::epaint::{ClippedPrimitive, ImageDelta, Primitive, TextureId};
use egui::{Color32, Pos2, Rect};
use std::collections::HashMap;

/// An image being drawn: premultiplied RGBA, row by row, transparent where nothing is.
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// A texture the shapes sample: premultiplied RGBA.
struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

impl Texture {
    /// Bilinear, the way egui's renderers sample (`uv` from 0 to 1 across the texture).
    fn sample(&self, uv: Pos2) -> [f32; 4] {
        let [w, h] = self.size;
        let x = uv.x * w as f32 - 0.5;
        let y = uv.y * h as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let at = |xi: f32, yi: f32| {
            let xi = (xi as isize).clamp(0, w as isize - 1) as usize;
            let yi = (yi as isize).clamp(0, h as isize - 1) as usize;
            self.pixels[yi * w + xi].to_array()
        };
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0));
        let mut out = [0.0; 4];
        for i in 0..4 {
            let top = a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx;
            let bottom = c[i] as f32 * (1.0 - fx) + d[i] as f32 * fx;
            out[i] = (top * (1.0 - fy) + bottom * fy) / 255.0;
        }
        out
    }
}

/// The textures egui hands out (its font atlas), kept up to date from each frame's deltas.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, Texture>);

impl Textures {
    pub fn apply(&mut self, delta: &egui::TexturesDelta) {
        for (id, ds) in &delta.set {
            for d in ds {
                self.set(*id, d);
            }
        }
        for id in &delta.free {
            self.0.remove(id);
        }
    }

    fn set(&mut self, id: TextureId, d: &ImageDelta) {
        let egui::ImageData::Color(img) = &d.image;
        match d.pos {
            None => {
                self.0.insert(id, Texture { size: img.resolution(), pixels: img.pixels().to_vec() });
            }
            Some([x0, y0]) => {
                let Some(t) = self.0.get_mut(&id) else { return };
                let [w, h] = img.resolution();
                for y in 0..h {
                    for x in 0..w {
                        let (tx, ty) = (x0 + x, y0 + y);
                        if tx < t.size[0] && ty < t.size[1] {
                            t.pixels[ty * t.size[0] + tx] = img.pixels()[y * w + x];
                        }
                    }
                }
            }
        }
    }
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Canvas {
        Canvas { width, height, rgba: vec![0; width * height * 4] }
    }

    pub fn clear(&mut self) {
        self.rgba.fill(0);
    }

    /// Draw tessellated shapes, their positions in points, `ppp` pixels to a point.
    pub fn draw(&mut self, prims: &[ClippedPrimitive], textures: &Textures, ppp: f32) {
        for p in prims {
            let Primitive::Mesh(mesh) = &p.primitive else { continue };
            let tex = textures.0.get(&mesh.texture_id);
            let clip = Rect::from_min_max(
                (p.clip_rect.min.to_vec2() * ppp).round().to_pos2(),
                (p.clip_rect.max.to_vec2() * ppp).round().to_pos2(),
            );
            for tri in mesh.indices.as_chunks::<3>().0 {
                let v = [0, 1, 2].map(|k| &mesh.vertices[tri[k] as usize]);
                self.triangle(
                    v.map(|v| (v.pos.to_vec2() * ppp).to_pos2()),
                    v.map(|v| v.uv),
                    v.map(|v| v.color),
                    tex,
                    clip,
                );
            }
        }
    }

    /// Fill a triangle, colors and texture coordinates interpolated, pixels sampled at their
    /// centers. Edges shared by two triangles are filled once (the top-left rule), so the
    /// feathered edges egui tessellates don't show seams.
    fn triangle(&mut self, p: [Pos2; 3], uv: [Pos2; 3], c: [Color32; 3], tex: Option<&Texture>, clip: Rect) {
        let area = (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[2].x - p[0].x) * (p[1].y - p[0].y);
        if area.abs() < 1e-12 || !area.is_finite() {
            return;
        }
        // Wound one way, so the edge tests and the top-left rule hold for either winding.
        let (p, uv, c) =
            if area < 0.0 { ([p[0], p[2], p[1]], [uv[0], uv[2], uv[1]], [c[0], c[2], c[1]]) } else { (p, uv, c) };
        let area = area.abs();
        let x0 = p.iter().map(|q| q.x).fold(f32::INFINITY, f32::min).max(clip.min.x).max(0.0).floor() as isize;
        let x1 = p.iter().map(|q| q.x).fold(f32::NEG_INFINITY, f32::max).min(clip.max.x).min(self.width as f32).ceil()
            as isize;
        let y0 = p.iter().map(|q| q.y).fold(f32::INFINITY, f32::min).max(clip.min.y).max(0.0).floor() as isize;
        let y1 = p.iter().map(|q| q.y).fold(f32::NEG_INFINITY, f32::max).min(clip.max.y).min(self.height as f32).ceil()
            as isize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Edge k runs from p[k+1] to p[k+2]; its function is positive inside (y grows down,
        // so a positive area winds clockwise on screen).
        let edge = |a: Pos2, b: Pos2, q: Pos2| (b.x - a.x) * (q.y - a.y) - (b.y - a.y) * (q.x - a.x);
        // A pixel exactly on an edge is in when the edge is a top or a left one.
        let top_left = |a: Pos2, b: Pos2| {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            (dy == 0.0 && dx < 0.0) || dy > 0.0
        };
        let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
        let tl = edges.map(|(a, b)| top_left(a, b));
        let cf = c.map(|c| c.to_array().map(|x| x as f32 / 255.0));
        let w = self.width;
        for y in y0..y1 {
            for x in x0..x1 {
                let q = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
                let mut b = [0.0f32; 3];
                let mut inside = true;
                for k in 0..3 {
                    let e = edge(edges[k].0, edges[k].1, q);
                    if e < 0.0 || (e == 0.0 && !tl[k]) {
                        inside = false;
                        break;
                    }
                    b[k] = e / area;
                }
                if !inside {
                    continue;
                }
                let mut src = [0.0f32; 4];
                for (i, s) in src.iter_mut().enumerate() {
                    *s = b[0] * cf[0][i] + b[1] * cf[1][i] + b[2] * cf[2][i];
                }
                if let Some(t) = tex {
                    let u = Pos2::new(
                        b[0] * uv[0].x + b[1] * uv[1].x + b[2] * uv[2].x,
                        b[0] * uv[0].y + b[1] * uv[1].y + b[2] * uv[2].y,
                    );
                    let s = t.sample(u);
                    for i in 0..4 {
                        src[i] *= s[i];
                    }
                }
                if src[3] <= 0.0 && src[..3].iter().all(|v| *v <= 0.0) {
                    continue;
                }
                let o = (y as usize * w + x as usize) * 4;
                let d = &mut self.rgba[o..o + 4];
                let keep = 1.0 - src[3].clamp(0.0, 1.0);
                for i in 0..4 {
                    d[i] = ((src[i] * 255.0 + d[i] as f32 * keep).round()).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Draws frames off screen with egui: its fonts (Strake's), laid out and rasterized at the
/// frame's own scale.
pub struct Offscreen {
    ctx: egui::Context,
    textures: Textures,
    pub canvas: Canvas,
    /// Pixels to a point.
    pub ppp: f32,
}

impl Offscreen {
    /// A frame `width`×`height` pixels, `ppp` pixels to a point.
    pub fn new(width: usize, height: usize, ppp: f32) -> Offscreen {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts());
        Offscreen { ctx, textures: Textures::default(), canvas: Canvas::new(width, height), ppp }
    }

    /// The frame's size in points.
    pub fn rect(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(self.canvas.width as f32, self.canvas.height as f32) / self.ppp)
    }

    /// Draw a frame: `paint` is given a painter over the whole of it.
    pub fn frame(&mut self, mut paint: impl FnMut(&egui::Painter)) {
        let rect = self.rect();
        let mut input = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.ppp);
        let mut out = self.ctx.run_pass(input, |ctx| {
            let p = ctx.layer_painter(egui::LayerId::background());
            paint(&p);
        });
        self.textures.apply(&out.textures_delta);
        out.textures_delta.clear();
        let prims = self.ctx.tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
        self.canvas.clear();
        self.canvas.draw(&prims, &self.textures, out.pixels_per_point);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(c: &Canvas, x: usize, y: usize) -> [u8; 4] {
        let o = (y * c.width + x) * 4;
        c.rgba[o..o + 4].try_into().unwrap()
    }

    #[test]
    fn a_filled_rect_covers_its_pixels_once() {
        let mut o = Offscreen::new(40, 30, 1.0);
        o.frame(|p| {
            p.rect_filled(Rect::from_min_size(Pos2::new(10.0, 10.0), egui::vec2(10.0, 10.0)), 0.0, Color32::RED);
        });
        // Inside: solid red, blended once (a seam between its two triangles would differ).
        for y in 11..19 {
            for x in 11..19 {
                assert_eq!(px(&o.canvas, x, y), [255, 0, 0, 255], "at {x},{y}");
            }
        }
        assert_eq!(px(&o.canvas, 2, 2), [0, 0, 0, 0]);
        assert_eq!(px(&o.canvas, 30, 25), [0, 0, 0, 0]);
    }

    #[test]
    fn translucent_colors_blend_premultiplied() {
        let mut o = Offscreen::new(20, 20, 1.0);
        let half = Color32::from_black_alpha(128);
        o.frame(|p| {
            p.rect_filled(Rect::from_min_size(Pos2::ZERO, egui::vec2(20.0, 20.0)), 0.0, Color32::WHITE);
            p.rect_filled(Rect::from_min_size(Pos2::ZERO, egui::vec2(20.0, 20.0)), 0.0, half);
        });
        let [r, g, b, a] = px(&o.canvas, 10, 10);
        assert_eq!(a, 255);
        assert!((r as i32 - 127).abs() <= 1 && r == g && g == b, "{r} {g} {b}");
    }

    #[test]
    fn text_is_drawn_at_the_frame_scale() {
        // The same text at twice the scale covers about four times the pixels.
        let ink = |ppp: f32| {
            let mut o = Offscreen::new((120.0 * ppp) as usize, (40.0 * ppp) as usize, ppp);
            o.frame(|p| {
                p.text(
                    Pos2::new(4.0, 4.0),
                    egui::Align2::LEFT_TOP,
                    "HUD 123",
                    egui::FontId::proportional(14.0),
                    Color32::WHITE,
                );
            });
            o.canvas.rgba.as_chunks::<4>().0.iter().map(|c| c[3] as f64 / 255.0).sum::<f64>()
        };
        let (a, b) = (ink(1.0), ink(2.0));
        assert!(a > 20.0, "text drawn: {a}");
        assert!((b / a - 4.0).abs() < 0.6, "{a} {b}");
    }
}
