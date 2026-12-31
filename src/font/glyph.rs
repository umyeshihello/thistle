//! Drawing the outlines of glyphs.

use ab_glyph_rasterizer::{Point, Rasterizer, point};
use harfrust::font::glyph::outline::{DrawMemory, DrawOptions, PathElement};
use harfrust::{Font, GlyphId};

/// Larger ones only come from damaged fonts.
const MAX_SIDE: f32 = 4000.0;
/// How far slanted letters lean, for fonts without real italics.
const SLANT: f32 = 0.2;

/// An image of a glyph. `left` and `top` are relative to the pen position.
#[derive(Default)]
pub struct Glyph {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    /// One byte per pixel, row by row.
    pub coverage: Box<[u8]>,
}

/// Changes to a font that does not have the wanted style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Synthetic {
    pub italic: bool,
    pub bold: bool,
}

/// `scale` is in pixels per font unit. Blank if there is no outline.
pub fn draw(font: &Font, glyph: u16, scale: f32, synthetic: Synthetic) -> Glyph {
    let mut path: Vec<PathElement> = Vec::new();
    let outline = font.outline_glyphs().get(GlyphId::from(glyph));
    if outline.is_none_or(|o| o.draw(&DrawOptions::default(), DrawMemory::Scratch, &mut path).is_err()) {
        return Glyph::default();
    }
    let slant = if synthetic.italic { SLANT } else { 0.0 };
    let place = |x: f32, y: f32| point((x + y * slant) * scale, -y * scale);
    let (mut min, mut max) = (point(f32::MAX, f32::MAX), point(f32::MIN, f32::MIN));
    let mut add = |x: f32, y: f32| {
        let p = place(x, y);
        (min, max) = (point(min.x.min(p.x), min.y.min(p.y)), point(max.x.max(p.x), max.y.max(p.y)));
    };
    for element in &path {
        match *element {
            PathElement::MoveTo { x, y } | PathElement::LineTo { x, y } => add(x, y),
            PathElement::QuadTo { cx0, cy0, x, y } => {
                add(cx0, cy0);
                add(x, y);
            }
            PathElement::CurveTo { cx0, cy0, cx1, cy1, x, y } => {
                add(cx0, cy0);
                add(cx1, cy1);
                add(x, y);
            }
            PathElement::Close => {}
        }
    }
    let (left, top) = (min.x.floor(), min.y.floor());
    let (width, height) = (max.x.ceil() - left, max.y.ceil() - top);
    if !(width > 0.0 && height > 0.0 && width <= MAX_SIDE && height <= MAX_SIDE) {
        return Glyph::default();
    }

    let mut raster = Rasterizer::new(width as usize, height as usize);
    let place = |x: f32, y: f32| {
        let p = place(x, y);
        point(p.x - left, p.y - top)
    };
    let (mut start, mut at) = (Point::default(), Point::default());
    for element in &path {
        match *element {
            PathElement::MoveTo { x, y } => {
                raster.draw_line(at, start);
                (start, at) = (place(x, y), place(x, y));
            }
            PathElement::LineTo { x, y } => {
                raster.draw_line(at, place(x, y));
                at = place(x, y);
            }
            PathElement::QuadTo { cx0, cy0, x, y } => {
                raster.draw_quad(at, place(cx0, cy0), place(x, y));
                at = place(x, y);
            }
            PathElement::CurveTo { cx0, cy0, cx1, cy1, x, y } => {
                raster.draw_cubic(at, place(cx0, cy0), place(cx1, cy1), place(x, y));
                at = place(x, y);
            }
            PathElement::Close => {
                raster.draw_line(at, start);
                at = start;
            }
        }
    }
    raster.draw_line(at, start);
    let width = width as usize;
    let mut coverage = vec![0; width * height as usize];
    raster.for_each_pixel(|i, c| {
        if let Some(pixel) = coverage.get_mut(i) {
            *pixel = (c * 255.0) as u8;
        }
    });
    let glyph = Glyph { left: left as i32, top: top as i32, width, coverage: coverage.into() };
    if synthetic.bold { embolden(glyph, scale * f32::from(font.units_per_em())) } else { glyph }
}

/// Makes all strokes wider.
fn embolden(glyph: Glyph, size: f32) -> Glyph {
    let extra = (size / 24.0).round().max(1.0) as usize;
    let width = glyph.width + extra;
    let mut coverage = vec![0u8; glyph.coverage.len() / glyph.width * width];
    for (out, row) in coverage.chunks_exact_mut(width).zip(glyph.coverage.chunks_exact(glyph.width)) {
        for shift in 0..=extra {
            out[shift..].iter_mut().zip(row).for_each(|(out, c)| *out = (*out).max(*c));
        }
    }
    Glyph { width, coverage: coverage.into(), ..glyph }
}
