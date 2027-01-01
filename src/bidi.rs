//! Text that mixes directions, such as English words in Arabic text. What goes
//! where is decided by the Unicode Bidirectional Algorithm (UAX #9).

use crate::dom::{Document, NodeId, Span};
use crate::font::{Context, Face, Fonts, Run};
use std::ops::Range;
use unicode_bidi::{BidiClass, BidiDataSource, BidiInfo, Level, bidi_class};

/// The table of the library, with shortcuts for what is most common.
struct Classes;

impl BidiDataSource for Classes {
    fn bidi_class(&self, c: char) -> BidiClass {
        match c {
            'a'..='z' | 'A'..='Z' => BidiClass::L,
            ' ' => BidiClass::WS,
            '0'..='9' => BidiClass::EN,
            '.' | ',' | ':' | '/' => BidiClass::CS,
            '+' | '-' => BidiClass::ES,
            '#'..='%' => BidiClass::ET,
            '!'..='~' | '\u{fffc}' => BidiClass::ON,
            '\u{5d0}'..='\u{5ea}' => BidiClass::R,
            '\u{620}'..='\u{64a}' | '\u{671}'..='\u{6d3}' => BidiClass::AL,
            '\u{64b}'..='\u{65f}' => BidiClass::NSM,
            _ => bidi_class(c),
        }
    }
}

/// Whether a character belongs to a script that is written from right to left.
pub fn is_rtl(c: char) -> bool {
    match c {
        // Nothing between these is.
        ..'\u{590}' | '\u{900}'..='\u{200e}' | '\u{2010}'..='\u{fb1c}' => false,
        c => matches!(Classes.bidi_class(c), BidiClass::R | BidiClass::AL),
    }
}

/// Whether there is anything in a text that is not simply left to right.
pub fn has_rtl(text: &str) -> bool {
    // In UTF-8, everything below U+0580 starts with a smaller byte than this.
    !text.is_ascii() && text.bytes().any(|b| b >= 0xd6) && text.chars().any(is_rtl)
}

/// The direction of the first letter, which `dir=auto` stands for.
pub fn first_direction<'a>(texts: impl Iterator<Item = &'a str>) -> Option<bool> {
    texts.flat_map(str::chars).find_map(|c| match bidi_class(c) {
        BidiClass::R | BidiClass::AL => Some(true),
        BidiClass::L => Some(false),
        _ => None,
    })
}

/// The levels of all bytes of a paragraph. Odd ones go from right to left.
pub fn levels(paragraph: &str, rtl: bool) -> Vec<Level> {
    // It makes no difference how many letters of one kind there are in a row,
    // so one of each is enough. This saves most of the work.
    let mut short = String::with_capacity(paragraph.len() / 2);
    let mut starts: Vec<(usize, usize)> = Vec::with_capacity(paragraph.len() / 2);
    let mut last = BidiClass::ON;
    for (at, c) in paragraph.char_indices() {
        let class = Classes.bidi_class(c);
        let is_after_letter = matches!(last, BidiClass::L | BidiClass::R | BidiClass::AL);
        // Marks belong to the letter before them.
        if !is_after_letter || class != last && class != BidiClass::NSM {
            starts.push((at, short.len()));
            short.push(c);
            last = class;
        }
    }
    let short_levels = full_levels(&short, rtl);
    let mut levels = Vec::with_capacity(paragraph.len());
    let ends = starts.iter().skip(1).map(|s| s.0).chain([paragraph.len()]);
    for ((_, in_short), end) in starts.iter().zip(ends) {
        levels.resize(end, short_levels[*in_short]);
    }
    levels
}

fn full_levels(paragraph: &str, rtl: bool) -> Vec<Level> {
    let base = if rtl { Level::rtl() } else { Level::ltr() };
    BidiInfo::new_with_data_source(&Classes, paragraph, Some(base)).levels
}

/// The numbers of some parts of a line, given their levels, from left to right.
pub fn visual_order(levels: &[Level]) -> Vec<usize> {
    BidiInfo::reorder_visual(levels)
}

/// A line of text outside of the page's layout, for example in a text field.
pub struct Line<'a> {
    text: &'a str,
    face: Face,
    size: f32,
    /// In the order of the text.
    parts: Vec<Part>,
    pub width: f32,
}

struct Part {
    range: Range<usize>,
    rtl: bool,
    x: f32,
    width: f32,
}

impl<'a> Line<'a> {
    /// `rtl` is the direction of the line as a whole.
    pub fn new(fonts: &mut Fonts, face: Face, size: f32, text: &'a str, rtl: bool) -> Line<'a> {
        let mut line = Line { text, face, size, parts: Vec::new(), width: 0.0 };
        let part = |fonts: &mut Fonts, range: Range<usize>, rtl: bool| {
            let run = Run { text: &text[range.clone()], face, size, rtl, context: Context::default(), spacing: 0.0 };
            Part { range, rtl, x: 0.0, width: fonts.run_width(run) }
        };
        if !rtl && !has_rtl(text) {
            let whole = part(fonts, 0..text.len(), false);
            line.width = whole.width;
            line.parts.push(whole);
            return line;
        }
        let levels = levels(text, rtl);
        let mut part_levels = Vec::new();
        for range in same_level(&levels) {
            part_levels.push(levels[range.start]);
            line.parts.push(part(fonts, range.clone(), levels[range.start].is_rtl()));
        }
        for i in visual_order(&part_levels) {
            line.parts[i].x = line.width;
            line.width += line.parts[i].width;
        }
        line
    }

    fn run(&self, part: &Part) -> Run<'a> {
        let text = &self.text[part.range.clone()];
        Run { text, face: self.face, size: self.size, rtl: part.rtl, context: Context::default(), spacing: 0.0 }
    }

    /// The parts that go in one direction, with their left sides.
    pub fn runs(&self) -> impl Iterator<Item = (f32, Run<'a>)> {
        self.parts.iter().map(|part| (part.x, self.run(part)))
    }

    /// Where the cursor goes for a position in the text.
    pub fn x_of(&self, fonts: &mut Fonts, offset: usize) -> f32 {
        // Between two directions, it belongs to the character before it.
        let part = self.parts.iter().find(|p| offset <= p.range.end && (offset > p.range.start || offset == 0));
        part.map_or(0.0, |p| p.x + fonts.x_of(self.run(p), offset - p.range.start))
    }

    /// The position in the text closest to `x`.
    pub fn offset_at(&self, fonts: &mut Fonts, x: f32) -> usize {
        let distance = |p: &Part| (p.x - x).max(x - p.x - p.width).max(0.0);
        let Some(part) = self.parts.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))) else { return 0 };
        part.range.start + fonts.offset_at(self.run(part), x - part.x)
    }

    /// The left sides and widths of what covers a part of the text.
    pub fn extents(&self, fonts: &mut Fonts, selected: Range<usize>) -> Vec<(f32, f32)> {
        let mut extents = Vec::new();
        for part in &self.parts {
            let (start, end) = (selected.start.max(part.range.start), selected.end.min(part.range.end));
            if start < end {
                let (left, w) = fonts.extent(self.run(part), start - part.range.start..end - part.range.start);
                extents.push((part.x + left, w));
            }
        }
        extents
    }
}

/// Splits a paragraph, or a part of one, where its level changes.
pub fn same_level(levels: &[Level]) -> impl Iterator<Item = Range<usize>> {
    let mut start = 0;
    levels.chunk_by(|a, b| a == b).map(move |chunk| {
        let range = start..start + chunk.len();
        start = range.end;
        range
    })
}

/// Elements that do not separate the letters around their edges.
const INLINE: [&str; 21] = [
    "a", "abbr", "b", "big", "cite", "code", "del", "em", "font", "i", "ins", "kbd", "mark", "q", "s", "small", "span",
    "strike", "strong", "u", "var",
];

/// A part of the document's text that goes in one direction.
pub fn run(doc: &Document, node: NodeId, span: Span, face: Face, size: f32, rtl: bool) -> Run<'_> {
    Run { text: doc.str(span), face, size, rtl, context: context(doc, node, span.start..span.end), spacing: 0.0 }
}

/// The letters around a part of a text node, which can be in other nodes.
pub fn context(doc: &Document, node: NodeId, part: Range<u32>) -> Context {
    let Some(span) = doc.text_span(node) else { return Context::default() };
    if part.start < span.start || part.end > span.end {
        return Context::default(); // Text from an attribute.
    }
    let text = doc.str(span);
    let (start, end) = ((part.start - span.start) as usize, (part.end - span.start) as usize);
    let is_joined = |c: Option<char>| c.is_some_and(shapes_neighbours);
    let inside = &text[start..end];
    let before = || text[..start].chars().next_back().or_else(|| neighbour(doc, node, false));
    let after = || text[end..].chars().next().or_else(|| neighbour(doc, node, true));
    Context {
        before: Some(inside)
            .filter(|t| is_joined(t.chars().next()))
            .and_then(|_| before())
            .filter(|c| shapes_neighbours(*c)),
        after: Some(inside)
            .filter(|t| is_joined(t.chars().next_back()))
            .and_then(|_| after())
            .filter(|c| shapes_neighbours(*c)),
    }
}

/// Letters of scripts that are joined, and the marks on them.
fn shapes_neighbours(c: char) -> bool {
    matches!(c, '\u{600}'..='\u{7ff}' | '\u{840}'..='\u{8ff}' | '\u{1800}'..='\u{18af}' | '\u{200d}'
        | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
}

/// The next character after a node, or the one before it, unless something
/// is in between.
fn neighbour(doc: &Document, node: NodeId, forwards: bool) -> Option<char> {
    let is_inline = |node: NodeId| INLINE.contains(&doc.tag(node));
    let mut current = node;
    loop {
        let sibling = if forwards { doc.next_sibling(current) } else { doc.previous_sibling(current) };
        let Some(mut next) = sibling else {
            current = doc.parent(current).filter(|p| is_inline(*p))?;
            continue;
        };
        loop {
            if let Some(span) = doc.text_span(next) {
                let text = doc.str(span);
                let found = if forwards { text.chars().next() } else { text.chars().next_back() };
                if found.is_some() {
                    return found;
                }
                break;
            }
            if !is_inline(next) {
                return None;
            }
            match if forwards { doc.first_child(next) } else { doc.children(next).last() } {
                Some(child) => next = child,
                None => break,
            }
        }
        current = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;

    #[test]
    fn shortcuts() {
        for c in '\0'..=char::MAX {
            let class = bidi_class(c);
            assert_eq!(Classes.bidi_class(c), class, "{c:?}");
            assert_eq!(is_rtl(c), matches!(class, BidiClass::R | BidiClass::AL), "{c:?}");
        }
    }

    #[test]
    fn short_and_full_levels_agree() {
        let pieces = [
            "a",
            "bc",
            "\u{5d0}",
            "\u{628}\u{62a}",
            "\u{64e}",
            " ",
            "1",
            "23",
            "\u{661}",
            "(",
            ")",
            "[",
            "]",
            ".",
            ",",
            "+",
            "%",
            "\u{fffc}",
            "\u{2066}",
            "\u{2067}",
            "\u{2069}",
            "\u{202a}",
            "\u{202b}",
            "\u{202e}",
            "\u{202c}",
            "\u{200f}",
            "\t",
            "\u{301}",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for round in 0..20_000 {
            let mut text = String::new();
            for _ in 0..round % 25 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                text += pieces[seed as usize % pieces.len()];
            }
            for rtl in [false, true] {
                assert_eq!(levels(&text, rtl), full_levels(&text, rtl), "{text:?}");
            }
        }
    }

    #[test]
    fn directions() {
        assert!(has_rtl("abc שלום") && has_rtl("ب") && !has_rtl("é – “日本” 😀"));
        assert_eq!(first_direction(["12 ", "«ب abc"].into_iter()), Some(true));
        assert_eq!(first_direction(["(a ب"].into_iter()), Some(false));
        assert_eq!(first_direction(["1."].into_iter()), None);
    }

    #[test]
    fn mixed_lines() {
        let fonts = &mut Fonts::default();
        let text = "ab גד 12";
        let line = Line::new(fonts, Face::REGULAR, 10.0, text, false);
        // Numbers after Hebrew are to the left of it: "ab 12 דג".
        assert_eq!(line.x_of(fonts, 0), 0.0);
        let (hebrew, number) = (line.x_of(fonts, 5), line.x_of(fonts, 9));
        assert!(number < hebrew, "{number} {hebrew}");
        assert_eq!(line.offset_at(fonts, 0.0), 0);
        assert_eq!(line.offset_at(fonts, 999.0), 3, "the start of the Hebrew word");
        assert_eq!(line.extents(fonts, 0..text.len()).iter().map(|e| e.1).sum::<f32>(), line.width);
        assert_eq!(line.extents(fonts, 1..5).len(), 2);
        // In a line from right to left, the Latin word is on the right.
        let line = Line::new(fonts, Face::REGULAR, 10.0, text, true);
        assert!(line.x_of(fonts, 1) > line.x_of(fonts, 5));
        let empty = Line::new(fonts, Face::REGULAR, 10.0, "", true);
        assert_eq!((empty.x_of(fonts, 0), empty.offset_at(fonts, 5.0), empty.width), (0.0, 0, 0.0));
    }

    #[test]
    fn letters_in_other_elements() {
        let doc = parse("<p>كت<a href=x><b>ا</b></a>ب <i>د</i><br>ر x<div>ب</div>");
        let texts: Vec<_> = doc.descendants(0).filter(|n| doc.text_span(*n).is_some()).collect();
        let around = |i: usize| {
            let span = doc.text_span(texts[i]).unwrap();
            let context = context(&doc, texts[i], span.start..span.end);
            (context.before, context.after)
        };
        assert_eq!(around(0), (None, Some('ا')));
        assert_eq!(around(1), (Some('ت'), Some('ب')));
        assert_eq!(around(2), (Some('ا'), None), "ends with a space");
        assert_eq!(around(3), (None, None));
        let span = doc.text_span(texts[0]).unwrap();
        assert_eq!(context(&doc, texts[0], span.start..span.start + 2).after, Some('ت'));
    }
}
