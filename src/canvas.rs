//! Drawing into a buffer of `0x00RRGGBB` pixels.

use crate::bidi::Line;
use crate::font::{Face, Fonts, Run};
use crate::image::Bitmap;

/// The lowest three bytes are red, green and blue. The highest is how
/// transparent the colour is, so that plain `0xRRGGBB` numbers are opaque.
pub type Color = u32;

pub const TRANSPARENT: Color = 0xff00_0000;

/// Channels go from 0 to 255, alpha from 0 to 1. Others are clamped.
pub fn rgba(red: f32, green: f32, blue: f32, alpha: f32) -> Color {
    let byte = |n: f32| u32::from(n.round() as u8);
    match 255 - byte(alpha * 255.0) {
        255 => TRANSPARENT,
        transparency => transparency << 24 | byte(red) << 16 | byte(green) << 8 | byte(blue),
    }
}

/// From 0 for invisible to 255 for opaque.
pub fn opacity(color: Color) -> u32 {
    255 - (color >> 24)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// The part covered by both. Its size is negative if there is none.
    pub fn intersect(&self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = (self.x + self.w).min(other.x + other.w);
        let bottom = (self.y + self.h).min(other.y + other.h);
        Rect::new(x, y, right - x, bottom - y)
    }

    /// The whole pixels that it touches.
    pub fn round_out(&self) -> Rect {
        let (x, y) = (self.x.floor(), self.y.floor());
        Rect::new(x, y, (self.x + self.w).ceil() - x, (self.y + self.h).ceil() - y)
    }

    pub fn inset(&self, by: f32) -> Rect {
        Rect::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }
}

pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: usize,
    /// Left, top, right, bottom. Always inside the buffer.
    clip: [usize; 4],
    /// What the clip can never go beyond.
    limit: [usize; 4],
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize) -> Self {
        let height = pixels.len() / width.max(1);
        let limit = [0, 0, width, height];
        Canvas { pixels, width, clip: limit, limit }
    }

    /// Restricts drawing to a rectangle until the next call.
    pub fn set_clip(&mut self, rect: Rect) {
        self.clip = bounds(rect, self.limit);
    }

    /// Restricts all drawing from now on to a rectangle.
    pub fn set_limit(&mut self, rect: Rect) {
        let height = self.pixels.len() / self.width.max(1);
        self.limit = bounds(rect, [0, 0, self.width, height]);
        self.clip = self.limit;
    }

    pub fn fill(&mut self, rect: Rect, color: Color) {
        let [left, top, right, bottom] = bounds(rect, self.clip);
        for row in self.pixels.chunks_exact_mut(self.width.max(1)).take(bottom).skip(top) {
            match opacity(color) {
                0 => return,
                255 => row[left..right].fill(color),
                alpha => row[left..right].iter_mut().for_each(|p| *p = blend(*p, color, alpha)),
            }
        }
    }

    pub fn border(&mut self, rect: Rect, thickness: f32, color: Color) {
        let Rect { x, y, w, h } = rect;
        self.fill(Rect::new(x, y, w, thickness), color);
        self.fill(Rect::new(x, y + h - thickness, w, thickness), color);
        self.fill(Rect::new(x, y, thickness, h), color);
        self.fill(Rect::new(x + w - thickness, y, thickness, h), color);
    }

    /// Draws an image into `tile`, stretching it if it has another size, and
    /// next to that in the directions that it repeats in. With a tint, it is a
    /// stencil for that colour.
    pub fn image(&mut self, bitmap: &Bitmap, tile: Rect, repeat: (bool, bool), tint: Option<Color>) {
        // Rounded like the sizes that images are decoded to.
        let [x, y] = [tile.x, tile.y].map(|n| n.round().clamp(-1e9, 1e9) as i64);
        let [w, h] = [tile.w, tile.h].map(|n| n.round().clamp(1.0, 1e9) as i64);
        let [mut left, mut top, mut right, mut bottom] = self.clip.map(|n| n as i64);
        if !repeat.0 {
            (left, right) = (left.max(x), right.min(x + w));
        }
        if !repeat.1 {
            (top, bottom) = (top.max(y), bottom.min(y + h));
        }
        if left >= right || top >= bottom || bitmap.pixels.is_empty() {
            return;
        }
        let columns = left as usize..right as usize;
        let size = (bitmap.width as usize, bitmap.height as usize);
        let is_exact = (w, h) == (size.0 as i64, size.1 as i64);
        let samples: Vec<Sample> = match is_exact {
            true => Vec::new(),
            false => (left..right).map(|column| Sample::new((column - x).rem_euclid(w), w, size.0)).collect(),
        };
        let mut line = vec![0; samples.len()];
        for row in top..bottom {
            let inside = (row - y).rem_euclid(h);
            let start = row as usize * self.width;
            let below = &mut self.pixels[start + columns.start..start + columns.end];
            if is_exact {
                let source = &bitmap.pixels[inside as usize * size.0..][..size.0];
                let mut from = (left - x).rem_euclid(w) as usize;
                let mut below = below;
                while !below.is_empty() {
                    let count = below.len().min(size.0 - from);
                    let (part, rest) = below.split_at_mut(count);
                    put(part, &source[from..from + count], bitmap.is_opaque, tint);
                    (below, from) = (rest, 0);
                }
            } else {
                let vertical = Sample::new(inside, h, size.1);
                let upper = &bitmap.pixels[vertical.first * size.0..][..size.0];
                let lower = &bitmap.pixels[vertical.second * size.0..][..size.0];
                for (out, across) in line.iter_mut().zip(&samples) {
                    let upper = mix(upper[across.first], upper[across.second], across.weight);
                    let lower = mix(lower[across.first], lower[across.second], across.weight);
                    *out = mix(upper, lower, vertical.weight);
                }
                put(below, &line, bitmap.is_opaque, tint);
            }
        }
    }

    /// Draws one line of text that is not part of a page.
    pub fn text(&mut self, fonts: &mut Fonts, at: (f32, f32), face: Face, size: f32, color: Color, text: &str) {
        let line = Line::new(fonts, face, size, text, false);
        self.line(fonts, at, color, &line);
    }

    pub fn line(&mut self, fonts: &mut Fonts, (x, y): (f32, f32), color: Color, line: &Line) {
        line.runs().for_each(|(left, run)| self.run(fonts, (x + left, y), color, run));
    }

    /// Draws text that goes in one direction. `at` is the left end of the
    /// baseline.
    pub fn run(&mut self, fonts: &mut Fonts, at: (f32, f32), color: Color, run: Run) {
        if run.size < 1.0 {
            return;
        }
        let mut places = Vec::with_capacity(run.text.len());
        fonts.place(run, &mut places);
        let right = self.clip[2] as f32;
        for place in places {
            let x = at.0 + place.x * run.size;
            if x - run.size >= right {
                continue;
            }
            let top = at.1.round() as i32 - (place.y * run.size).round() as i32;
            if let Some(glyph) = fonts.image(place, run.size) {
                let left = x.round() as i32 + glyph.left;
                for (row, coverage) in glyph.coverage.chunks_exact(glyph.width).enumerate() {
                    self.blend_row(left, top + glyph.top + row as i32, coverage, color);
                }
            }
        }
    }

    fn blend_row(&mut self, left: i32, y: i32, coverage: &[u8], color: Color) {
        let [clip_left, top, right, bottom] = self.clip.map(|v| v as i32);
        if y < top || y >= bottom {
            return;
        }
        let row = y as usize * self.width;
        for (x, &alpha) in (left..).zip(coverage) {
            if alpha > 0 && x >= clip_left && x < right {
                let pixel = &mut self.pixels[row + x as usize];
                *pixel = blend(*pixel, color, u32::from(alpha) * opacity(color) / 255);
            }
        }
    }
}

/// The two pixels that are closest to a position, and how much of the second
/// to use, from 0 to 256.
struct Sample {
    first: usize,
    second: usize,
    weight: u32,
}

impl Sample {
    /// `at` is a pixel out of `shown`, and `len` the number in the image.
    fn new(at: i64, shown: i64, len: usize) -> Sample {
        let position = (at as f32 + 0.5) * len as f32 / shown as f32 - 0.5;
        let position = position.clamp(0.0, len as f32 - 1.0);
        let first = position as usize;
        Sample { first, second: (first + 1).min(len - 1), weight: (position.fract() * 256.0) as u32 }
    }
}

/// Mixes two pixels of an image, including their alpha.
#[inline(always)]
fn mix(a: u32, b: u32, weight: u32) -> u32 {
    const EVEN: u32 = 0x00ff_00ff;
    let low = ((a & EVEN) * (256 - weight) + (b & EVEN) * weight) >> 8 & EVEN;
    let high = ((a >> 8 & EVEN) * (256 - weight) + (b >> 8 & EVEN) * weight) & !EVEN;
    low | high
}

/// Puts pixels of an image on top of what is there.
fn put(below: &mut [u32], above: &[u32], is_opaque: bool, tint: Option<Color>) {
    let pixels = below.iter_mut().zip(above);
    if let Some(tint) = tint {
        pixels.for_each(|(below, above)| *below = blend(*below, tint, (above >> 24) * opacity(tint) / 255));
    } else if is_opaque {
        pixels.for_each(|(below, above)| *below = above & 0xff_ffff);
    } else {
        pixels.for_each(|(below, above)| {
            let alpha = above >> 24;
            let rest = 256 - (alpha + (alpha >> 7));
            let faded = |mask: u32| (((*below & mask) * rest) >> 8) & mask;
            // The image's colours are already multiplied by its alpha.
            *below = (above & 0xff_ffff) + (faded(0x00ff_00ff) | faded(0x0000_ff00));
        });
    }
}

fn bounds(rect: Rect, clip: [usize; 4]) -> [usize; 4] {
    // Converting to usize turns negative numbers into 0.
    let left = (rect.x.round() as usize).clamp(clip[0], clip[2]);
    let top = (rect.y.round() as usize).clamp(clip[1], clip[3]);
    let right = ((rect.x + rect.w).round() as usize).clamp(left, clip[2]);
    let bottom = ((rect.y + rect.h).round() as usize).clamp(top, clip[3]);
    [left, top, right, bottom]
}

/// Mixes two colours, handling red and blue in a single multiplication.
fn blend(below: Color, above: Color, alpha: u32) -> Color {
    let alpha = alpha + (alpha >> 7); // 0..=256
    let mix = |mask: u32| ((below & mask) * (256 - alpha) + (above & mask) * alpha) >> 8 & mask;
    mix(0x00ff_00ff) | mix(0x0000_ff00)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips() {
        let mut pixels = [0; 16];
        let mut canvas = Canvas::new(&mut pixels, 4);
        canvas.fill(Rect::new(-5.0, -5.0, 6.0, 6.0), 1);
        canvas.fill(Rect::new(3.0, 3.0, 1e9, 1e9), 2);
        canvas.set_clip(Rect::new(1.0, 1.0, 1.0, 1.0));
        canvas.fill(Rect::new(0.0, 0.0, 4.0, 4.0), 3);
        canvas.text(&mut Fonts::default(), (-9.0, 2.0), Face::BOLD, 30.0, 3, "HHH");
        assert_eq!(pixels, [1, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
    }

    #[test]
    fn images() {
        let draw = |bitmap: &Bitmap, tile: Rect, repeat, tint| {
            let mut pixels = [0xffffff; 8];
            Canvas::new(&mut pixels, 4).image(bitmap, tile, repeat, tint);
            pixels
        };
        let bitmap = Bitmap { width: 2, height: 1, is_opaque: false, pixels: vec![0xff00_0001, 0x8000_0000] };
        const W: u32 = 0xffffff;
        const G: u32 = 0x7e7e7e;
        let tile = Rect::new(-1.0, 1.0, 2.0, 1.0);
        assert_eq!(draw(&bitmap, tile, (false, false), None), [W, W, W, W, G, W, W, W]);
        assert_eq!(draw(&bitmap, tile, (true, false), None), [W, W, W, W, G, 1, G, 1]);
        assert_eq!(draw(&bitmap, tile, (true, true), Some(5))[..2], [0x7e7e81, 5]);
        // Stretched, with the average in the middle.
        let grey = Bitmap { width: 2, height: 1, is_opaque: true, pixels: vec![0xff00_0000, 0xff00_0080] };
        let wide = draw(&grey, Rect::new(0.0, 0.0, 4.0, 1.0), (false, false), None);
        assert_eq!(wide, [0, 0x20, 0x60, 0x80, W, W, W, W]);
        draw(&grey, Rect::new(1e30, -1e30, 1e30, 1e30), (true, true), None);
    }

    #[test]
    fn blends() {
        assert_eq!(blend(0x123456, 0xabcdef, 255), 0xabcdef);
        assert_eq!(blend(0x123456, 0xabcdef, 0), 0x123456);
        assert_eq!(blend(0, 0xffffff, 128), 0x808080);
    }
}
