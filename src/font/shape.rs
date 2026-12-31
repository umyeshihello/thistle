//! Text whose glyphs depend on each other: letters that are joined, stacked or
//! combined. The rules for it are in the fonts (OpenType, chapter 2), and are
//! applied by HarfRust. It works on one word at a time.

use super::{Face, Fonts, Place};
use crate::image::survive;
use harfrust::{Buffer, Direction, ShapeOptions, ShapePlan, ShapePlanKey, ShaperFont};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// How many words to remember.
const MAX_WORDS: usize = 8192;

/// The letters next to a piece of text. Arabic ones are joined to them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Context {
    pub before: Option<char>,
    pub after: Option<char>,
}

/// Whether text with this character cannot be drawn one by one.
pub fn is_complex(c: char) -> bool {
    c >= '\u{300}'
        && matches!(c, '\u{300}'..='\u{36f}' | '\u{590}'..='\u{109f}' | '\u{135d}'..='\u{135f}'
            | '\u{1700}'..='\u{18af}' | '\u{1920}'..='\u{194f}' | '\u{1a00}'..='\u{1dff}'
            | '\u{200c}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{2de0}'..='\u{2dff}' | '\u{a800}'..='\u{abff}'
            | '\u{fb1d}'..='\u{fdff}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}' | '\u{fe70}'..='\u{fefc}'
            | '\u{10800}'..='\u{11fff}' | '\u{1e900}'..='\u{1efff}')
}

/// Whether a character belongs to the one before it.
fn continues(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{591}'..='\u{5bd}' | '\u{5bf}' | '\u{5c1}' | '\u{5c2}' | '\u{5c4}' | '\u{5c5}'
        | '\u{610}'..='\u{61a}' | '\u{64b}'..='\u{65f}' | '\u{670}' | '\u{6d6}'..='\u{6dc}' | '\u{6df}'..='\u{6e4}'
        | '\u{6e7}' | '\u{6e8}' | '\u{6ea}'..='\u{6ed}' | '\u{8d3}'..='\u{8ff}' | '\u{200c}' | '\u{200d}'
        | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}')
}

/// Much faster than the standard one for short words. Pages could make words
/// that have the same hash, which would only make them slower themselves.
#[derive(Default)]
pub struct QuickHasher(u64);

impl QuickHasher {
    fn add(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for QuickHasher {
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        chunks.iter().for_each(|chunk| self.add(u64::from_le_bytes(*chunk)));
        rest.iter().for_each(|byte| self.add(u64::from(*byte)));
    }

    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }

    fn write_u16(&mut self, n: u16) {
        self.add(u64::from(n));
    }

    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    fn finish(&self) -> u64 {
        // The table looks at the highest and the lowest bits.
        self.0 ^ self.0 >> 32
    }
}

/// Where groups of characters that belong together start, and their widths.
type Advances = Vec<(u32, f32)>;

pub(super) struct Shaped {
    /// What it was made from, as different words can have the same hash.
    text: Box<str>,
    key: (Face, bool, Context),
    /// From left to right, with positions in ems.
    pub glyphs: Box<[Place]>,
    /// The width of each character, in the order of the text.
    pub widths: Box<[f32]>,
    pub width: f32,
}

impl Fonts {
    /// `text` should not have spaces, as they would only make it less likely
    /// to be the same as something else.
    pub(super) fn shape(&mut self, face: Face, text: &str, rtl: bool, context: Context) -> Rc<Shaped> {
        let key = (face, rtl, context);
        let mut hasher = QuickHasher::default();
        (key, text).hash(&mut hasher);
        let hash = hasher.finish();
        if let Some(known) = self.shaped.get(&hash).filter(|s| s.key == key && *s.text == *text) {
            return known.clone();
        }
        let shaped = Rc::new(self.shape_word(face, text, rtl, context));
        if self.shaped.len() >= MAX_WORDS {
            self.shaped.clear();
        }
        self.shaped.insert(hash, shaped.clone());
        shaped
    }

    fn shape_word(&mut self, face: Face, text: &str, rtl: bool, context: Context) -> Shaped {
        // Parts that are in different fonts.
        let mut parts: Vec<(u16, usize, usize)> = Vec::new();
        for (at, c) in text.char_indices() {
            let end = at + c.len_utf8();
            let font = match parts.last() {
                Some(last) if continues(c) => last.0,
                _ => self.find(face, c).font,
            };
            match parts.last_mut() {
                Some(last) if last.0 == font => last.2 = end,
                _ => parts.push((font, at, end)),
            }
        }

        let mut widths = Vec::with_capacity(text.len());
        let mut drawn: Vec<(Vec<Place>, f32)> = Vec::with_capacity(parts.len());
        for (font, start, end) in parts {
            let mut around = [String::new(), String::new()];
            around[0].extend(context.before);
            around[0] += &text[..start];
            around[1] += &text[end..];
            around[1].extend(context.after);
            let part = &text[start..end];
            let shaped = survive(|| self.shape_part(font, part, rtl, &around));
            // Damaged fonts leave the characters as they are.
            drawn.push(match shaped {
                Some((glyphs, advances)) => {
                    spread(part, &advances, &mut widths);
                    (glyphs, advances.iter().map(|a| a.1).sum())
                }
                // Damaged fonts leave the characters as they are.
                None => self.place_each(face, part, &mut widths),
            });
        }
        if rtl {
            drawn.reverse();
        }
        let (mut glyphs, mut width) = (Vec::new(), 0.0);
        for (part, part_width) in drawn {
            glyphs.extend(part.into_iter().map(|g| Place { x: g.x + width, ..g }));
            width += part_width;
        }
        Shaped { text: text.into(), key: (face, rtl, context), glyphs: glyphs.into(), widths: widths.into(), width }
    }

    /// Returns the glyphs, and how far characters at some offsets reach.
    fn shape_part(
        &mut self,
        font: u16,
        text: &str,
        rtl: bool,
        [before, after]: &[String; 2],
    ) -> Option<(Vec<Place>, Advances)> {
        let mut buffer = std::mem::replace(&mut self.buffer, Buffer::new());
        buffer.clear();
        buffer.push_str(text);
        buffer.set_pre_context(before);
        buffer.set_post_context(after);
        let direction = if rtl { Direction::RightToLeft } else { Direction::LeftToRight };
        buffer.set_direction(direction);
        buffer.guess_segment_properties();
        let instance = self.instance_mut(font);
        let key = ShapePlanKey::new(&instance.font, buffer.script(), direction).language(buffer.language());
        let known = instance.plans.iter().position(|plan| key.matches(plan));
        let plan = known.unwrap_or_else(|| {
            let plan = ShapePlan::new(&instance.font, direction, buffer.script(), buffer.language(), &[]);
            instance.plans.push(plan);
            instance.plans.len() - 1
        });
        let options = ShapeOptions::new().plan(Some(&instance.plans[plan]));
        harfrust::shape(&ShaperFont::new(&instance.font), &mut buffer, options).ok()?;

        let em = 1.0 / instance.units_per_em;
        let mut glyphs = Vec::with_capacity(buffer.len());
        let mut advances: Advances = Vec::with_capacity(buffer.len());
        let mut x = 0.0;
        for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
            let advance = position.x_advance as f32 * em;
            glyphs.push(Place {
                font,
                glyph: u16::try_from(info.glyph_id).unwrap_or(0),
                x: x + position.x_offset as f32 * em,
                y: position.y_offset as f32 * em,
            });
            match advances.last_mut() {
                Some(last) if last.0 == info.cluster => last.1 += advance,
                _ => advances.push((info.cluster, advance)),
            }
            x += advance;
        }
        self.buffer = buffer;
        if rtl {
            advances.reverse();
        }
        Some((glyphs, advances))
    }

    /// Puts characters next to each other.
    fn place_each(&mut self, face: Face, text: &str, widths: &mut Vec<f32>) -> (Vec<Place>, f32) {
        let mut x = 0.0;
        let glyphs = text.chars().map(|c| {
            let found = self.find(face, c);
            let place = Place { font: found.font, glyph: found.glyph, x, y: 0.0 };
            widths.push(found.advance);
            x += found.advance;
            place
        });
        (glyphs.collect(), x)
    }
}

/// Some glyphs stand for several characters. The cursor can still go between
/// these, so each gets a part of the width.
fn spread(text: &str, advances: &[(u32, f32)], widths: &mut Vec<f32>) {
    for (i, (start, advance)) in advances.iter().enumerate() {
        let end = advances.get(i + 1).map_or(text.len(), |next| next.0 as usize);
        let cluster = text.get(*start as usize..end).unwrap_or_default();
        let count = cluster.chars().filter(|c| !continues(*c)).count();
        let share = |c: char| if count == 0 || !continues(c) { advance / count.max(1) as f32 } else { 0.0 };
        widths.extend(cluster.chars().map(share));
    }
}
