//! Glyph lookup, metrics and rasterising.

use ab_glyph::{Font, FontRef, GlyphId, PxScale, point};
use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

/// The bundled fonts, which are always tried first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    Bold,
    Italic,
    Mono,
}

pub static BUNDLED: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/DejaVuSans.ttf"),
    include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf"),
    include_bytes!("../assets/fonts/DejaVuSans-Oblique.ttf"),
    include_bytes!("../assets/fonts/DejaVuSansMono.ttf"),
];

/// Distance from the top of a line of text to its baseline, in ems.
pub const ASCENT: f32 = 0.98;
pub const DESCENT: f32 = 0.29;

const MAX_FALLBACK_FONTS: usize = 100;
const MAX_CACHED_BYTES: usize = 2 << 20;
const TAB_WIDTH: f32 = 8.0;

/// A rasterised glyph. `left` and `top` are relative to the pen position.
pub struct Glyph {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    /// One byte per pixel, row by row.
    pub coverage: Box<[u8]>,
}

pub struct Fonts {
    /// The bundled fonts, followed by the fallback fonts opened so far.
    fonts: Vec<FontRef<'static>>,
    /// Advance widths in ems. The array makes the common case fast.
    ascii: [[f32; 128]; 4],
    advances: HashMap<(Face, char), f32>,
    /// System fonts not opened yet, best last. `None` until first needed.
    candidates: Option<Vec<PathBuf>>,
    glyphs: HashMap<(Face, char, u32), Glyph>,
    cached_bytes: usize,
}

impl Default for Fonts {
    fn default() -> Self {
        let parse = |data| FontRef::try_from_slice(data).expect("bundled fonts are valid");
        let mut fonts = Fonts {
            fonts: BUNDLED.map(parse).into(),
            ascii: [[0.0; 128]; 4],
            advances: HashMap::new(),
            candidates: None,
            glyphs: HashMap::new(),
            cached_bytes: 0,
        };
        for face in [Face::Regular, Face::Bold, Face::Italic, Face::Mono] {
            for c in ' '..='~' {
                fonts.ascii[face as usize][c as usize] = fonts.measure(face, c);
            }
            fonts.ascii[face as usize][usize::from(b'\t')] = fonts.measure(face, ' ') * TAB_WIDTH;
        }
        fonts
    }
}

impl Fonts {
    /// The advance width of a character in ems.
    pub fn advance(&mut self, face: Face, c: char) -> f32 {
        if c.is_ascii() {
            return self.ascii[face as usize][c as usize];
        }
        if let Some(&advance) = self.advances.get(&(face, c)) {
            return advance;
        }
        let advance = self.measure(face, c);
        self.advances.insert((face, c), advance);
        advance
    }

    /// The width of a string in pixels.
    pub fn width(&mut self, face: Face, size: f32, text: &str) -> f32 {
        text.chars().map(|c| self.advance(face, c)).sum::<f32>() * size
    }

    /// The byte position of the character boundary closest to `x`, in ems.
    /// `len` is the position after the last character.
    pub fn offset_at(
        &mut self,
        face: Face,
        mut x: f32,
        chars: impl Iterator<Item = (usize, char)>,
        len: usize,
    ) -> usize {
        for (i, c) in chars {
            let advance = self.advance(face, c);
            if x < advance / 2.0 {
                return i;
            }
            x -= advance;
        }
        len
    }

    fn measure(&mut self, face: Face, c: char) -> f32 {
        if is_invisible(c) {
            return 0.0;
        }
        let (font, glyph) = self.resolve(face, c);
        let font = &self.fonts[font];
        font.h_advance_unscaled(glyph) / font.units_per_em().unwrap_or(1000.0)
    }

    /// Finds a font that has the character. Falls back to "missing" boxes.
    fn resolve(&mut self, face: Face, c: char) -> (usize, GlyphId) {
        let opened = (0..self.fonts.len()).filter(|i| *i >= BUNDLED.len());
        for i in [face as usize, Face::Regular as usize].into_iter().chain(opened) {
            let glyph = self.fonts[i].glyph_id(c);
            if glyph.0 != 0 {
                return (i, glyph);
            }
        }
        while let Some(path) = self.candidates.get_or_insert_with(find_system_fonts).pop() {
            let Some(font) = open(&path) else { continue };
            let glyph = font.glyph_id(c);
            self.fonts.push(font);
            if glyph.0 != 0 {
                return (self.fonts.len() - 1, glyph);
            }
        }
        (face as usize, GlyphId(0))
    }

    /// The glyph image at a font size in pixels, or `None` if it is blank.
    pub fn glyph(&mut self, face: Face, c: char, size: f32) -> Option<&Glyph> {
        if c == ' ' || is_invisible(c) {
            return None;
        }
        let key = (face, c, size.to_bits());
        if !self.glyphs.contains_key(&key) {
            let glyph = self.rasterise(face, c, size);
            if self.cached_bytes > MAX_CACHED_BYTES {
                self.glyphs.clear();
                self.cached_bytes = 0;
            }
            self.cached_bytes += glyph.coverage.len();
            self.glyphs.insert(key, glyph);
        }
        self.glyphs.get(&key).filter(|g| g.width > 0)
    }

    fn rasterise(&mut self, face: Face, c: char, size: f32) -> Glyph {
        let (font, glyph) = self.resolve(face, c);
        let font = &self.fonts[font];
        // ab_glyph scales by line height rather than by em.
        let scale = size * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0);
        let glyph = glyph.with_scale_and_position(PxScale::from(scale), point(0.0, 0.0));
        let Some(outline) = font.outline_glyph(glyph) else {
            return Glyph { left: 0, top: 0, width: 0, coverage: Box::default() };
        };
        let bounds = outline.px_bounds();
        let width = bounds.width() as usize;
        let mut coverage = vec![0; width * bounds.height() as usize];
        outline.draw(|x, y, c| {
            if let Some(pixel) = coverage.get_mut(y as usize * width + x as usize) {
                *pixel = (c * 255.0) as u8;
            }
        });
        Glyph { left: bounds.min.x as i32, top: bounds.min.y as i32, width, coverage: coverage.into() }
    }
}

/// Controls, zero-width characters, direction marks and variation selectors.
fn is_invisible(c: char) -> bool {
    matches!(c, '\0'..='\x1f' | '\x7f'..='\u{9f}' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}

fn open(path: &Path) -> Option<FontRef<'static>> {
    let file = File::open(path).ok()?;
    // SAFETY: system font files are not modified in place while in use.
    let map = unsafe { Mmap::map(&file) }.ok()?;
    // Fonts stay open until the program exits. The number of them is limited.
    let data: &'static Mmap = Box::leak(Box::new(map));
    FontRef::try_from_slice_and_index(data, 0).ok()
}

fn find_system_fonts() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/usr/share/fonts"), "/usr/local/share/fonts".into()];
    if let Some(windows) = std::env::var_os("WINDIR") {
        dirs = vec![PathBuf::from(windows).join("Fonts")];
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/fonts"));
    }
    let mut found = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
            } else if let Some(rank) = rank(&entry.file_name().to_string_lossy()) {
                found.push((rank, path));
            }
        }
    }
    found.sort();
    found.truncate(MAX_FALLBACK_FONTS);
    found.into_iter().rev().map(|(_, path)| path).collect()
}

/// How early to try a font file, lowest first, or `None` for unsuitable ones.
fn rank(file_name: &str) -> Option<u8> {
    let name = file_name.to_ascii_lowercase();
    let contains = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    if !contains(&[".ttf", ".otf", ".ttc"]) || contains(&["bold", "italic", "oblique", "light", "thin", "color"]) {
        return None;
    }
    // Fonts covering the most used scripts, on Linux and then on Windows.
    if contains(&["sanscjk", "sansfallback", "wqy", "msyh", "msgothic", "malgun.", "arial.", "seguisym", "nirmala."]) {
        return Some(0);
    }
    Some(if contains(&["notosans", "tahoma.", "leelawui.", "ebrima.", "gadugi."]) { 1 } else { 2 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_and_glyphs() {
        let mut fonts = Fonts::default();
        let m = fonts.width(Face::Regular, 10.0, "m");
        assert!((m - 9.74).abs() < 0.01, "{m}");
        assert_eq!(fonts.width(Face::Mono, 10.0, "il"), fonts.width(Face::Mono, 10.0, "MW"));
        assert_eq!(fonts.width(Face::Regular, 10.0, "\u{200b}\u{ad}"), 0.0);
        let glyph = fonts.glyph(Face::Regular, 'H', 20.0).unwrap();
        assert!(glyph.top < -13 && glyph.coverage.contains(&255));
        assert!(fonts.glyph(Face::Regular, ' ', 20.0).is_none());
        // Must not fail whatever fonts are installed.
        assert!(fonts.width(Face::Regular, 10.0, "語\u{10ffff}") > 0.0);
    }
}
