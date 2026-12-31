//! Finding glyphs for characters, their widths and their images.

mod glyph;
mod shape;
mod system;
mod web;

pub use glyph::Glyph;
use glyph::Synthetic;
pub use harfrust::Font;
use harfrust::{Buffer, GlyphId, ShapePlan};
pub use shape::Context;
use shape::{QuickHasher, Shaped, is_complex};
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use web::WebFonts;
pub use web::{FontSet, decode};

/// The bundled fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Base {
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

/// Which fonts to use for some text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    base: Base,
    /// A group of the page's own fonts, which are tried first. 0 is none.
    web: u16,
}

impl Face {
    pub const REGULAR: Face = Face::new(Base::Regular, 0);
    pub const BOLD: Face = Face::new(Base::Bold, 0);

    pub const fn new(base: Base, web: u16) -> Face {
        Face { base, web }
    }

    fn index(self) -> usize {
        usize::from(self.web) * BUNDLED.len() + self.base as usize
    }
}

/// Distance from the top of a line of text to its baseline, in ems.
pub const ASCENT: f32 = 0.98;
pub const DESCENT: f32 = 0.29;

const MAX_CACHED_BYTES: usize = 2 << 20;
const TAB_WIDTH: f32 = 8.0;
/// Numbers of web fonts start here, those of others at 0.
const WEB: u16 = 0x8000;

/// A font that is ready for use.
struct Instance {
    font: Font,
    units_per_em: f32,
    synthetic: Synthetic,
    /// Preparations for shaping, one for each script and direction.
    plans: Vec<ShapePlan>,
}

impl Instance {
    fn new(font: Font, synthetic: Synthetic) -> Instance {
        let units_per_em = f32::from(font.units_per_em().max(1));
        Instance { font, units_per_em, synthetic, plans: Vec::new() }
    }

    fn glyph(&self, c: char) -> Option<u16> {
        let glyph = self.font.charmap().map_unicode(c)?;
        u16::try_from(glyph.to_u32()).ok().filter(|g| *g != 0)
    }

    /// In ems.
    fn advance(&self, glyph: u16) -> f32 {
        self.font.glyph_metrics().h_advance(GlyphId::from(glyph)) / self.units_per_em
    }
}

/// The glyph of a character by itself.
#[derive(Clone, Copy)]
struct Found {
    font: u16,
    glyph: u16,
    /// In ems.
    advance: f32,
}

/// Where a glyph goes, in ems from the start of the baseline and upwards.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    font: u16,
    glyph: u16,
    pub x: f32,
    pub y: f32,
}

/// Text that goes in one direction. Its fonts can differ.
#[derive(Clone, Copy, Debug)]
pub struct Run<'a> {
    pub text: &'a str,
    pub face: Face,
    /// The font size in pixels.
    pub size: f32,
    pub rtl: bool,
    pub context: Context,
}

type Table<K, V> = HashMap<K, V, BuildHasherDefault<QuickHasher>>;
type Ascii = [Option<Found>; 128];

pub struct Fonts {
    /// The bundled fonts, followed by the system fonts opened so far.
    fonts: Vec<Instance>,
    web: WebFonts,
    /// The glyphs of ASCII characters by the number of the face, which makes
    /// the common case fast.
    ascii: Vec<Option<Box<Ascii>>>,
    others: Table<(Face, char), Found>,
    shaped: Table<u64, Rc<Shaped>>,
    buffer: Buffer,
    /// System fonts not opened yet, best last. `None` until first needed.
    candidates: Option<Vec<PathBuf>>,
    /// By font, glyph and size.
    glyphs: Table<(u16, u16, u32), Glyph>,
    cached_bytes: usize,
}

impl Default for Fonts {
    fn default() -> Self {
        let open = |data: &'static [u8]| {
            Instance::new(Font::new(data, 0).expect("bundled fonts are valid"), Synthetic::default())
        };
        Fonts {
            fonts: BUNDLED.map(open).into(),
            web: WebFonts::default(),
            ascii: Vec::new(),
            others: Table::default(),
            shaped: Table::default(),
            buffer: Buffer::new(),
            candidates: None,
            glyphs: Table::default(),
            cached_bytes: 0,
        }
    }
}

impl Fonts {
    /// The advance width of a character by itself, in ems.
    pub fn advance(&mut self, face: Face, c: char) -> f32 {
        self.find(face, c).advance
    }

    /// The width of a string in pixels, wherever its parts end up.
    pub fn width(&mut self, face: Face, size: f32, text: &str) -> f32 {
        let mut width = 0.0;
        for (range, rtl) in split_directions(text) {
            width += self.run_width(Run { text: &text[range], face, size, rtl, context: Context::default() });
        }
        width
    }

    pub fn run_width(&mut self, run: Run) -> f32 {
        let mut width = 0.0;
        if run.face.web == 0 && run.text.is_ascii() {
            run.text.chars().for_each(|c| width += self.find(run.face, c).advance);
            return width * run.size;
        }
        self.each_char(run, |_, w| {
            width += w;
            true
        });
        width * run.size
    }

    /// Where the space between two characters is, in pixels from the left.
    pub fn x_of(&mut self, run: Run, offset: usize) -> f32 {
        let (mut before, mut total) = (0.0, 0.0);
        self.each_char(run, |at, w| {
            before += if at < offset { w } else { 0.0 };
            total += w;
            true
        });
        run.size * if run.rtl { total - before } else { before }
    }

    /// The left side and the width of a part, in pixels.
    pub fn extent(&mut self, run: Run, part: Range<usize>) -> (f32, f32) {
        let (a, b) = (self.x_of(run, part.start), self.x_of(run, part.end));
        (a.min(b), (a - b).abs())
    }

    /// The position between two characters that is closest to `x`, in pixels.
    pub fn offset_at(&mut self, run: Run, x: f32) -> usize {
        let mut left = if run.rtl { self.run_width(run) - x } else { x } / run.size;
        let mut found = run.text.len();
        self.each_char(run, |at, w| {
            if left < w / 2.0 {
                found = at;
                return false;
            }
            left -= w;
            true
        });
        found
    }

    /// Calls `visit` with the offset and the width in ems of each character, in
    /// the order of the text, until it returns `false`.
    pub fn each_char(&mut self, run: Run, mut visit: impl FnMut(usize, f32) -> bool) {
        for (start, body, separator) in words(run.text) {
            if is_simple(run, body) {
                for (at, c) in body.char_indices() {
                    if !visit(start + at, self.find(run.face, c).advance) {
                        return;
                    }
                }
            } else {
                let shaped = self.shape(run.face, body, run.rtl, word_context(run, start, body));
                for ((at, _), width) in body.char_indices().zip(&shaped.widths) {
                    if !visit(start + at, *width) {
                        return;
                    }
                }
            }
            if let Some(separator) = separator
                && !visit(start + body.len(), self.find(run.face, separator).advance)
            {
                return;
            }
        }
    }

    /// Adds the glyphs that have to be drawn for some text.
    pub fn place(&mut self, run: Run, out: &mut Vec<Place>) {
        if !run.rtl {
            let mut x = 0.0;
            for (start, word, separator) in words(run.text) {
                x += self.place_word(run, start, word, x, out);
                x += separator.map_or(0.0, |c| self.find(run.face, c).advance);
            }
            return;
        }
        // From the left, so the last word comes first.
        let mut x = 0.0;
        for (start, word, separator) in words(run.text).collect::<Vec<_>>().into_iter().rev() {
            x += separator.map_or(0.0, |c| self.find(run.face, c).advance);
            x += self.place_word(run, start, word, x, out);
        }
    }

    /// Returns the width.
    fn place_word(&mut self, run: Run, start: usize, word: &str, left: f32, out: &mut Vec<Place>) -> f32 {
        if !is_simple(run, word) {
            let shaped = self.shape(run.face, word, run.rtl, word_context(run, start, word));
            out.extend(shaped.glyphs.iter().map(|g| Place { x: g.x + left, ..*g }));
            return shaped.width;
        }
        let mut x = left;
        for c in word.chars() {
            let Found { font, glyph, advance } = self.find(run.face, c);
            if !is_invisible(c) {
                out.push(Place { font, glyph, x, y: 0.0 });
            }
            x += advance;
        }
        x - left
    }

    /// The image of a glyph at a font size in pixels, or `None` if it is blank.
    pub fn image(&mut self, place: Place, size: f32) -> Option<&Glyph> {
        let key = (place.font, place.glyph, size.to_bits());
        if !self.glyphs.contains_key(&key) {
            let Instance { font, units_per_em, synthetic, .. } = self.instance_mut(place.font);
            let glyph =
                crate::image::survive(|| Some(glyph::draw(font, place.glyph, size / *units_per_em, *synthetic)));
            let glyph = glyph.unwrap_or_default();
            if self.cached_bytes > MAX_CACHED_BYTES {
                self.glyphs.clear();
                self.cached_bytes = 0;
            }
            self.cached_bytes += glyph.coverage.len();
            self.glyphs.insert(key, glyph);
        }
        self.glyphs.get(&key).filter(|g| g.width > 0)
    }

    fn find(&mut self, face: Face, c: char) -> Found {
        if c.is_ascii() {
            let known = self.ascii.get(face.index()).and_then(Option::as_ref);
            if let Some(found) = known.and_then(|table| table[c as usize]) {
                return found;
            }
        } else if let Some(found) = self.others.get(&(face, c)) {
            return *found;
        }
        let (font, glyph) = self.resolve(face, if c == '\t' { ' ' } else { c });
        let advance = match c {
            '\t' => self.instance_mut(font).advance(glyph) * TAB_WIDTH,
            _ if is_invisible(c) => 0.0,
            _ => self.instance_mut(font).advance(glyph),
        };
        let found = Found { font, glyph, advance };
        if c.is_ascii() {
            if self.ascii.len() <= face.index() {
                self.ascii.resize_with(face.index() + 1, || None);
            }
            self.ascii[face.index()].get_or_insert_with(|| Box::new([None; 128]))[c as usize] = Some(found);
        } else {
            self.others.insert((face, c), found);
        }
        found
    }

    /// Finds a font that has the character. Falls back to "missing" boxes.
    fn resolve(&mut self, face: Face, c: char) -> (u16, u16) {
        if face.web > 0
            && let Some((font, glyph)) = self.web.find(face.web, c)
        {
            return (WEB + font, glyph);
        }
        let opened = BUNDLED.len()..self.fonts.len();
        for i in [face.base as usize, Base::Regular as usize].into_iter().chain(opened) {
            if let Some(glyph) = self.fonts[i].glyph(c) {
                return (i as u16, glyph);
            }
        }
        // The system fonts are not going to have these either.
        if !is_invisible(c) {
            while let Some(path) = self.candidates.get_or_insert_with(system::find).pop() {
                let Some(font) = system::open(&path) else { continue };
                self.fonts.push(Instance::new(font, Synthetic::default()));
                let index = self.fonts.len() - 1;
                if let Some(glyph) = self.fonts[index].glyph(c) {
                    return (index as u16, glyph);
                }
            }
        }
        (face.base as u16, 0)
    }

    fn instance_mut(&mut self, font: u16) -> &mut Instance {
        match font.checked_sub(WEB) {
            Some(index) => &mut self.web.instances[usize::from(index)],
            None => &mut self.fonts[usize::from(font)],
        }
    }

    // Fonts of pages

    /// Uses the fonts of the current page. Has to be called when its styles
    /// have been computed.
    pub fn use_set(&mut self, set: &Arc<FontSet>) {
        self.web.replace_set(set.clone());
        self.forget_text();
        self.glyphs.retain(|key, _| key.0 < WEB);
        self.cached_bytes = self.glyphs.values().map(|g| g.coverage.len()).sum();
    }

    /// Frees the fonts of a page that is not shown any more.
    pub fn leave_page(&mut self) {
        self.web = WebFonts::default();
        self.use_set(&Arc::default());
    }

    /// Addresses of fonts that turned out to be needed.
    pub fn take_wanted(&mut self) -> Vec<Arc<str>> {
        std::mem::take(&mut self.web.wanted)
    }

    /// Takes in a font that has been loaded, or that could not be. Returns
    /// whether the page needs a new layout.
    pub fn loaded(&mut self, url: &str, font: Option<Font>) -> bool {
        let is_expected = self.web.loaded(url, font);
        if is_expected {
            self.forget_text();
        }
        is_expected
    }

    /// Forgets which glyphs belong to text in web fonts.
    fn forget_text(&mut self) {
        self.ascii.truncate(BUNDLED.len());
        self.others.retain(|(face, _), _| face.web == 0);
        self.shaped.clear();
    }
}

/// Whether the glyphs of a word can be looked up one by one. Fonts of pages can
/// have rules for any text, such as names that turn into icons.
fn is_simple(run: Run, word: &str) -> bool {
    !run.rtl && run.face.web == 0 && (word.is_ascii() || !word.chars().any(is_complex))
}

/// Only the first and the last word of a run touch what is around it.
fn word_context(run: Run, start: usize, word: &str) -> Context {
    Context {
        before: run.context.before.filter(|_| start == 0),
        after: run.context.after.filter(|_| start + word.len() == run.text.len()),
    }
}

/// Words with where they start, and the space or tab after them.
fn words(text: &str) -> impl Iterator<Item = (usize, &str, Option<char>)> {
    let mut start = 0;
    text.split_inclusive([' ', '\t']).map(move |word| {
        let at = start;
        start += word.len();
        let separator = word.chars().next_back().filter(|c| matches!(c, ' ' | '\t'));
        (at, &word[..word.len() - usize::from(separator.is_some())], separator)
    })
}

/// Splits text where its letters change direction, without looking any closer.
pub fn split_directions(text: &str) -> impl Iterator<Item = (Range<usize>, bool)> {
    let mut start = 0;
    let is_mixed = crate::bidi::has_rtl(text);
    std::iter::from_fn(move || {
        if start >= text.len() {
            return None;
        }
        let from = start;
        let mut rtl = None;
        start = text.len();
        for (i, c) in text[from..].char_indices().take_while(|_| is_mixed) {
            let direction = if crate::bidi::is_rtl(c) { Some(true) } else { c.is_alphanumeric().then_some(false) };
            match (rtl, direction) {
                (Some(a), Some(b)) if a != b => {
                    start = from + i;
                    break;
                }
                (None, Some(_)) => rtl = direction,
                _ => {}
            }
        }
        Some((from..start, rtl.unwrap_or(false)))
    })
}

/// Controls, zero-width characters, direction marks and variation selectors.
fn is_invisible(c: char) -> bool {
    matches!(c, '\0'..='\x1f' | '\x7f'..='\u{9f}' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}')
}

#[cfg(test)]
mod tests;
