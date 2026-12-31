//! Drawing into a buffer of `0x00RRGGBB` pixels.

use crate::font::{Face, Fonts};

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
fn opacity(color: Color) -> u32 {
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

    pub fn inset(&self, by: f32) -> Rect {
        Rect::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }
}

pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: usize,
    /// Left, top, right, bottom. Always inside the buffer.
    clip: [usize; 4],
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize) -> Self {
        let height = pixels.len() / width.max(1);
        Canvas { pixels, width, clip: [0, 0, width, height] }
    }

    /// Restricts drawing to a rectangle until the next call.
    pub fn set_clip(&mut self, rect: Rect) {
        let height = self.pixels.len() / self.width.max(1);
        self.clip = bounds(rect, [0, 0, self.width, height]);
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

    /// Draws one line of text and returns the x position after it.
    pub fn text(&mut self, fonts: &mut Fonts, at: (f32, f32), face: Face, size: f32, color: Color, text: &str) -> f32 {
        let (mut x, baseline) = (at.0, at.1.round() as i32);
        if size < 1.0 {
            return x;
        }
        for c in text.chars() {
            if x >= self.clip[2] as f32 {
                break;
            }
            if let Some(glyph) = fonts.glyph(face, c, size) {
                let left = x.round() as i32 + glyph.left;
                for (row, coverage) in glyph.coverage.chunks_exact(glyph.width).enumerate() {
                    self.blend_row(left, baseline + glyph.top + row as i32, coverage, color);
                }
            }
            x += fonts.advance(face, c) * size;
        }
        x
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
        canvas.text(&mut Fonts::default(), (-9.0, 2.0), Face::Bold, 30.0, 3, "HHH");
        assert_eq!(pixels, [1, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
    }

    #[test]
    fn blends() {
        assert_eq!(blend(0x123456, 0xabcdef, 255), 0xabcdef);
        assert_eq!(blend(0x123456, 0xabcdef, 0), 0x123456);
        assert_eq!(blend(0, 0xffffff, 128), 0x808080);
    }
}
