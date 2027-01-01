//! Fonts that pages bring along (CSS Fonts Level 4, sections 4 and 5). A file
//! is only loaded if the page has text for it, and the text is shown in another
//! font until it is there.

use super::Instance;
use super::glyph::Synthetic;
use crate::css::{Families, FontFace};
use crate::image::survive;
use harfrust::Font;
use harfrust::Tag;
use harfrust::font::Variation;
use std::collections::HashMap;
use std::sync::Arc;

/// Larger files are not worth the wait and the memory.
const MAX_FILE: usize = 20 << 20;
/// How large they can get when they are unpacked.
const MAX_UNPACKED: u64 = 40 << 20;
const MAX_GROUPS: usize = 4000;
/// From here on, letters count as bold (section 2.2).
const BOLD: u16 = 600;

/// Opens a font file: WOFF, WOFF2, or the TrueType and OpenType files that
/// these contain.
pub fn decode(file: Vec<u8>) -> Option<Font> {
    if file.len() > MAX_FILE {
        return None;
    }
    survive(|| {
        let data = match file.get(..4)? {
            b"wOFF" if woff_size(&file)? > MAX_UNPACKED => return None,
            b"wOFF" => wuff::decompress_woff1(&file).ok()?,
            b"wOF2" => wuff::decompress_woff2(&file).ok()?,
            _ => file,
        };
        Font::new(data, 0).filter(|font| font.num_glyphs() > 0 && font.units_per_em() > 0)
    })
}

/// The size of all tables of a WOFF 1 file, for which the library would reserve
/// memory whatever it is (W3C WOFF 1.0, section 5).
fn woff_size(file: &[u8]) -> Option<u64> {
    let count = u16::from_be_bytes(file.get(12..14)?.try_into().ok()?);
    let tables = file.get(44..)?.as_chunks::<20>().0.iter().take(usize::from(count));
    Some(tables.map(|t| u64::from(u32::from_be_bytes([t[12], t[13], t[14], t[15]]))).sum())
}

/// A way to use one of the font faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Candidate {
    /// Index into `FontSet::faces`.
    face: u16,
    weight: u16,
    synthetic: Synthetic,
}

/// All `@font-face` rules of a page, and what its elements use of them.
#[derive(Debug, Default)]
pub struct FontSet {
    faces: Vec<FontFace>,
    /// What to look for characters in, in order.
    groups: Vec<Vec<Candidate>>,
    known: HashMap<(Arc<Families>, u16, bool), u16>,
}

impl FontSet {
    pub fn new(faces: Vec<FontFace>) -> FontSet {
        FontSet { faces, ..FontSet::default() }
    }

    /// A number for the fonts that some text can use, or 0 if there are none.
    pub fn group(&mut self, families: &Arc<Families>, weight: u16, italic: bool) -> u16 {
        if self.faces.is_empty() || self.groups.len() >= MAX_GROUPS {
            return 0;
        }
        let key = (families.clone(), weight, italic);
        if let Some(group) = self.known.get(&key) {
            return *group;
        }
        let candidates: Vec<_> = families.names.iter().flat_map(|name| self.select(name, weight, italic)).collect();
        let group = match self.groups.iter().position(|g| *g == candidates) {
            _ if candidates.is_empty() => 0,
            Some(same) => same + 1,
            None => {
                self.groups.push(candidates);
                self.groups.len()
            }
        } as u16;
        self.known.insert(key, group);
        group
    }

    /// The faces of a family that are closest to a style. There can be several
    /// for different characters, of which the last one wins.
    fn select(&self, family: &str, weight: u16, italic: bool) -> Vec<Candidate> {
        let faces = || (0u16..).zip(&self.faces).filter(|(_, f)| *f.family == *family);
        let distance = |face: &FontFace| (face.italic != italic, weight_distance(face.weights, weight));
        let Some(best) = faces().map(|(_, f)| distance(f)).min() else { return Vec::new() };
        let matching = faces().filter(|(_, f)| distance(f) == best);
        let candidates = matching.map(|(face, f)| Candidate {
            face,
            weight: weight.clamp(f.weights.0, f.weights.1),
            synthetic: Synthetic { italic: italic && !f.italic, bold: weight >= BOLD && f.weights.1 < BOLD },
        });
        let mut candidates: Vec<_> = candidates.collect();
        candidates.reverse();
        candidates
    }
}

/// How bad a match is (section 5.2, step 4.3).
fn weight_distance((min, max): (u16, u16), wanted: u16) -> (u8, u16) {
    if (min..=max).contains(&wanted) {
        return (0, 0);
    }
    let is_above = min > wanted;
    let distance = if is_above { min - wanted } else { wanted - max };
    let rank = match wanted {
        400..=500 if is_above && min <= 500 => 1,
        400..=500 => 2 + u8::from(is_above),
        _ => 1 + u8::from(is_above != (wanted > 500)),
    };
    (rank, distance)
}

enum File {
    Loading,
    Ready(Font),
    Failed,
}

/// The web fonts of the current page.
#[derive(Default)]
pub(super) struct WebFonts {
    set: Arc<FontSet>,
    /// By address.
    files: HashMap<Arc<str>, File>,
    /// Addresses that have to be loaded.
    pub wanted: Vec<Arc<str>>,
    pub instances: Vec<Instance>,
    known: HashMap<Candidate, u16>,
}

impl WebFonts {
    /// Keeps the files, as pages mostly use the same ones after a change.
    pub fn replace_set(&mut self, set: Arc<FontSet>) {
        self.set = set;
        self.instances.clear();
        self.known.clear();
    }

    /// Takes in a file. Returns whether it was expected.
    pub fn loaded(&mut self, url: &str, font: Option<Font>) -> bool {
        let Some(file) = self.files.get_mut(url) else { return false };
        *file = font.map_or(File::Failed, File::Ready);
        true
    }

    /// Looks for a character in the fonts of a group. Returns the index of an
    /// instance and the glyph.
    pub fn find(&mut self, group: u16, c: char) -> Option<(u16, u16)> {
        let set = self.set.clone();
        let group = set.groups.get(usize::from(group).checked_sub(1)?)?;
        for candidate in group {
            let face = &set.faces[usize::from(candidate.face)];
            if !face.covers(c) {
                continue;
            }
            let Some(instance) = self.instance(*candidate, face, c) else { continue };
            if let Some(glyph) = self.instances[usize::from(instance)].glyph(c) {
                return Some((instance, glyph));
            }
        }
        None
    }

    /// The first font of a group that is there and has a space, which is the one
    /// that lines are made for (CSS Fonts Level 4, section 5.1).
    pub fn first(&mut self, group: u16) -> Option<u16> {
        let set = self.set.clone();
        let group = set.groups.get(usize::from(group).checked_sub(1)?)?;
        group.iter().find_map(|candidate| {
            let face = Some(&set.faces[usize::from(candidate.face)]).filter(|face| face.covers(' '))?;
            self.instance(*candidate, face, ' ')
        })
    }

    fn instance(&mut self, candidate: Candidate, face: &FontFace, c: char) -> Option<u16> {
        if let Some(known) = self.known.get(&candidate) {
            return Some(*known);
        }
        let mut sources = face.sources.iter().filter(|url| !matches!(self.files.get(*url), Some(File::Failed)));
        let url = sources.next()?;
        let font = match self.files.get(url) {
            Some(File::Ready(font)) => font,
            // A space alone is not worth a font.
            None if !c.is_whitespace() => {
                self.wanted.push(url.clone());
                self.files.insert(url.clone(), File::Loading);
                return None;
            }
            _ => return None,
        };
        let weight = Tag::new(b"wght");
        let font = match font.axes().get_by_tag(weight) {
            Some(_) => {
                let settings = [Variation::new(weight, f32::from(candidate.weight))];
                font.instance_builder().variations(settings).build()
            }
            None => font.clone(),
        };
        let index = u16::try_from(self.instances.len()).ok().filter(|i| *i < super::WEB)?;
        self.instances.push(Instance::new(font, candidate.synthetic));
        self.known.insert(candidate, index);
        Some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_weights() {
        let best =
            |wanted: u16, there: &[u16]| *there.iter().min_by_key(|w| weight_distance((**w, **w), wanted)).unwrap();
        assert_eq!(best(400, &[300, 500, 700]), 500);
        assert_eq!(best(400, &[300, 600]), 300);
        assert_eq!(best(500, &[400, 600]), 400);
        assert_eq!(best(300, &[100, 400]), 100);
        assert_eq!(best(300, &[400, 700]), 400);
        assert_eq!(best(700, &[400, 600, 900]), 900);
        assert_eq!(best(700, &[400, 600]), 600);
        assert_eq!(weight_distance((100, 900), 450), (0, 0));
    }
}
