//! Software rasteriser: an RGBA canvas with alpha blending, glyph drawing and
//! PNG encoding, plus decoded images.

use std::collections::HashMap;

use fontdue::Metrics;

use crate::text::{FontKind, Fonts};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }

    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
}

/// A decoded image in RGBA8 form.
#[derive(Clone, Debug)]
pub struct DecodedImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

impl DecodedImage {
    /// Decode PNG / JPEG / GIF / WebP / BMP bytes.
    pub fn decode(bytes: &[u8]) -> Option<DecodedImage> {
        let img = image::load_from_memory(bytes).ok()?;
        let rgba = img.to_rgba8();
        let width = rgba.width() as usize;
        let height = rgba.height() as usize;
        Some(DecodedImage {
            width,
            height,
            rgba: rgba.into_raw(),
        })
    }
}

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    /// RGBA8 pixels, row-major, top-left origin.
    pub pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(width: usize, height: usize, background: Color) -> Canvas {
        let mut pixels = vec![0u8; width * height * 4];
        for px in pixels.chunks_exact_mut(4) {
            px[0] = background.r;
            px[1] = background.g;
            px[2] = background.b;
            px[3] = 255;
        }
        Canvas {
            width,
            height,
            pixels,
        }
    }

    /// Source-over blend of `color` with an extra coverage value (0..=255).
    #[inline]
    fn blend(&mut self, x: i32, y: i32, color: Color, coverage: u8) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let alpha = (coverage as u32 * color.a as u32 + 127) / 255;
        if alpha == 0 {
            return;
        }
        let idx = (y as usize * self.width + x as usize) * 4;
        let inv = 255 - alpha;
        let px = &mut self.pixels[idx..idx + 4];
        px[0] = ((color.r as u32 * alpha + px[0] as u32 * inv + 127) / 255) as u8;
        px[1] = ((color.g as u32 * alpha + px[1] as u32 * inv + 127) / 255) as u8;
        px[2] = ((color.b as u32 * alpha + px[2] as u32 * inv + 127) / 255) as u8;
        px[3] = 255;
    }

    /// Fill an axis-aligned rectangle, clipped to the canvas.
    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        if color.a == 0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let x0 = x.floor().max(0.0) as i32;
        let y0 = y.floor().max(0.0) as i32;
        let x1 = (x + w).ceil().min(self.width as f32) as i32;
        let y1 = (y + h).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend(px, py, color, 255);
            }
        }
    }

    /// Draw an 8-bit coverage mask (e.g. a glyph bitmap) in `color`.
    pub fn draw_mask(&mut self, x: i32, y: i32, w: usize, h: usize, mask: &[u8], color: Color) {
        for row in 0..h {
            for col in 0..w {
                let coverage = mask[row * w + col];
                if coverage > 0 {
                    self.blend(x + col as i32, y + row as i32, color, coverage);
                }
            }
        }
    }

    /// Draw an RGBA image, scaled to `dst_w` x `dst_h` (nearest neighbour).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_rgba(
        &mut self,
        x: i32,
        y: i32,
        dst_w: usize,
        dst_h: usize,
        src_w: usize,
        src_h: usize,
        rgba: &[u8],
    ) {
        if dst_w == 0 || dst_h == 0 || src_w == 0 || src_h == 0 {
            return;
        }
        for row in 0..dst_h {
            let dy = y + row as i32;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            let sy = (((row as f32 + 0.5) * src_h as f32 / dst_h as f32).floor() as usize).min(src_h - 1);
            for col in 0..dst_w {
                let dx = x + col as i32;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                let sx = (((col as f32 + 0.5) * src_w as f32 / dst_w as f32).floor() as usize).min(src_w - 1);
                let si = (sy * src_w + sx) * 4;
                let a = rgba[si + 3];
                if a == 0 {
                    continue;
                }
                let color = Color {
                    r: rgba[si],
                    g: rgba[si + 1],
                    b: rgba[si + 2],
                    a,
                };
                self.blend(dx, dy, color, 255);
            }
        }
    }

    /// Encode the canvas as an 8-bit RGBA PNG.
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
            writer.write_image_data(&self.pixels).map_err(|e| e.to_string())?;
        }
        Ok(out)
    }
}

/// Cache of rasterised glyphs, keyed by font kind, pixel size, character and
/// the resolved font slot (primary font or a fallback).
pub struct GlyphCache {
    map: HashMap<(FontKind, u32, char, u32), (Metrics, Vec<u8>)>,
}

impl GlyphCache {
    pub fn new() -> GlyphCache {
        GlyphCache {
            map: HashMap::new(),
        }
    }
}

/// Draw a run of text with its left edge at `x` and baseline at `baseline`.
/// Returns the advance width in pixels. `underline` draws a line under the run.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    canvas: &mut Canvas,
    fonts: &Fonts,
    cache: &mut GlyphCache,
    kind: FontKind,
    px: f32,
    x: f32,
    baseline: f32,
    text: &str,
    color: Color,
    underline: bool,
) -> f32 {
    let mut pen = x;
    let base_i = baseline.round() as i32;

    for ch in text.chars() {
        let (slot, font) = match fonts.resolve(kind, ch) {
            Some(found) => found,
            None => {
                pen += fonts.measure(kind, px, ch);
                continue;
            }
        };
        let key = (kind, px.to_bits(), ch, slot);
        if !cache.map.contains_key(&key) {
            let (metrics, bitmap) = font.rasterize(ch, px);
            cache.map.insert(key, (metrics, bitmap));
        }
        if let Some((metrics, bitmap)) = cache.map.get(&key) {
            let gx = pen.round() as i32 + metrics.xmin;
            let gy = base_i - (metrics.ymin + metrics.height as i32);
            if metrics.width > 0 && metrics.height > 0 {
                canvas.draw_mask(gx, gy, metrics.width, metrics.height, bitmap, color);
            }
            pen += metrics.advance_width;
        }
    }

    if underline {
        let thickness = (px * 0.07).max(1.0);
        canvas.fill_rect(x, baseline + (px * 0.08).max(1.0), pen - x, thickness, color);
    }
    pen - x
}
