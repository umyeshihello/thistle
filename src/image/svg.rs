//! SVG, drawn at exactly the size it is needed at.

use super::Bitmap;
use crate::font::{BUNDLED, Face};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, Font, FontData, FontKey, FontResolver, ImageHrefResolver, Options, Resolvers, Tree};

/// How far elements can be nested. Threads have limited stacks.
const MAX_DEPTH: u32 = 128;

/// The size from the attributes of the root element. Without `width` and
/// `height`, that of the `viewBox` has to do.
pub fn size(bytes: &[u8]) -> Option<(f32, f32)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let start = text.match_indices("<svg").map(|(i, _)| i + 4).find(|i| {
        // Not something like <svgfoo>.
        text[*i..].starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
    })?;
    let mut attributes = text[start..].split('>').next()?;
    let (mut width, mut height, mut view_box) = (None, None, None);
    while let Some((name, rest)) = attributes.split_once('=') {
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, rest) = rest[1..].split_once(quote)?;
        match name.trim() {
            "width" => width = length(value),
            "height" => height = length(value),
            "viewBox" => {
                let mut numbers = value.split([' ', ',', '\n', '\t']).filter(|n| !n.is_empty()).skip(2);
                let mut next = || numbers.next()?.parse::<f32>().ok().filter(|n| *n > 0.0);
                view_box = next().zip(next());
            }
            _ => {}
        }
        attributes = rest;
    }
    Some(match (width, height, view_box) {
        (Some(width), Some(height), _) => (width, height),
        (Some(width), None, Some((w, h))) => (width, width * h / w),
        (None, Some(height), Some((w, h))) => (height * w / h, height),
        (None, None, Some(size)) => size,
        // The default size of embedded content (CSS 2 section 10.3.2).
        _ => (width.unwrap_or(300.0), height.unwrap_or(150.0)),
    })
}

fn length(value: &str) -> Option<f32> {
    let value = value.trim();
    let end = value.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(value.len());
    let factor = match &value[end..] {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" | "em" | "rem" => 16.0,
        "ex" => 8.0,
        "mm" => 96.0 / 25.4,
        "cm" => 96.0 / 2.54,
        "in" => 96.0,
        _ => return None,
    };
    value[..end].trim().parse::<f32>().ok().map(|n| n * factor).filter(|n| *n > 0.0 && n.is_finite())
}

pub fn decode(bytes: &[u8], (width, height): (u32, u32)) -> Option<Bitmap> {
    let options = Options { max_depth: MAX_DEPTH, font_family: "sans-serif".into(), ..Options::default() };
    let resolvers = Resolvers {
        image_href: ImageHrefResolver {
            // By default, SVG images could read any file on this computer.
            resolve_string: Box::new(|_, _, _| None),
            ..ImageHrefResolver::default()
        },
        font: &BundledFonts,
    };
    let tree = Tree::from_data(bytes, &options, &resolvers).ok()?;
    let mut pixmap = Pixmap::new(width, height)?;
    let scale = Transform::from_scale(width as f32 / tree.size().width(), height as f32 / tree.size().height());
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    let mut all = 255;
    let pack = |p: &[u8; 4]| {
        all &= p[3];
        u32::from_be_bytes([p[3], p[0], p[1], p[2]])
    };
    let pixels = pixmap.data().as_chunks::<4>().0.iter().map(pack).collect();
    Some(Bitmap { width, height, is_opaque: all == 255, pixels })
}

/// Text in SVG images uses the same fonts as pages.
struct BundledFonts;

impl FontResolver for BundledFonts {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        let is_mono = font.families().iter().any(|family| match family {
            usvg::FontFamily::Monospace => true,
            usvg::FontFamily::Named(name) => name.to_ascii_lowercase().contains("mono"),
            _ => false,
        });
        let face = match font {
            _ if is_mono => Face::Mono,
            _ if font.weight() >= 600 => Face::Bold,
            _ if font.style() != usvg::FontStyle::Normal => Face::Italic,
            _ => Face::Regular,
        };
        Some(FontKey(face as u64))
    }

    fn select_fallback(&self, _: char, _: &Font, used: &[FontKey]) -> Option<FontKey> {
        let regular = FontKey(Face::Regular as u64);
        (!used.contains(&regular)).then_some(regular)
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        Some(FontData::new(BUNDLED[key.0 as usize], 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let size = |svg: &str| size(svg.as_bytes());
        assert_eq!(size("<?xml version='1.0'?><!-- <svgx> --><svg width='2in' height=\"10\"/>"), Some((192.0, 10.0)));
        assert_eq!(size("<svg viewBox='0 0 20,10' width='40px'>"), Some((40.0, 20.0)));
        assert_eq!(size("<svg\nviewBox = '-5 -5 20 10' width='100%' height='100%'>"), Some((20.0, 10.0)));
        assert_eq!(size("<svg>"), Some((300.0, 150.0)));
        assert_eq!(size("<html>"), None);
        assert_eq!(size("<svg width='-1' height='x"), None);
    }

    #[test]
    fn draws() {
        let svg =
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 2 1'><rect width='1' height='1' fill='#123456'/>
            <image href='/etc/passwd' width='1' height='1'/></svg>";
        let bitmap = decode(svg.as_bytes(), (4, 2)).unwrap();
        assert_eq!(bitmap.pixels, [0xff12_3456, 0xff12_3456, 0, 0].repeat(2));
        let text = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 20 20'><text y='15'>H</text></svg>";
        assert!(decode(text.as_bytes(), (20, 20)).unwrap().pixels.iter().any(|p| p >> 24 > 128));
        assert!(decode(b"<svg", (4, 2)).is_none());
    }
}
