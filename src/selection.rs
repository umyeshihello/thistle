//! Selecting text on a page.

use crate::bidi;
use crate::dom::{Document, Span};
use crate::editor::word_at;
use crate::font::Fonts;
use crate::layout::{Gap, Item, ItemKind, Layout, Text};
use std::ops::Range;

/// A place between two characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// Index into `Layout::items`.
    pub item: usize,
    /// Offset into the document's text, within the item's range.
    pub offset: u32,
}

/// Only valid for the layout it was made with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub anchor: Position,
    pub focus: Position,
}

/// List markers, controls and the like cannot be selected.
fn span(item: &Item) -> Option<Span> {
    match item.kind {
        ItemKind::Text { text: Text::Document(span), .. } => Some(span),
        _ => None,
    }
}

fn spans(layout: &Layout) -> impl DoubleEndedIterator<Item = (usize, &Item, Span)> {
    layout.items.iter().enumerate().filter_map(|(i, item)| Some((i, item, span(item)?)))
}

impl Position {
    /// The position closest to a point.
    pub fn at(layout: &Layout, doc: &Document, fonts: &mut Fonts, x: f32, y: f32) -> Option<Position> {
        let distance = |start: f32, len: f32, at: f32| (start - at).max(at - start - len).max(0.0);
        let key = |item: &Item| (distance(item.rect.y, item.rect.h, y), distance(item.rect.x, item.rect.w, x));
        // The line comes first, then what is closest on it.
        let closest = spans(layout).min_by(|a, b| key(a.1).partial_cmp(&key(b.1)).unwrap_or(std::cmp::Ordering::Equal));
        let (index, item, span) = closest?;
        let ItemKind::Text { face, size, rtl, .. } = item.kind else { return None };
        let offset = fonts.offset_at(bidi::run(doc, item.node, span, face, size, rtl), x - item.rect.x);
        Some(Position { item: index, offset: span.start + offset as u32 })
    }
}

impl Selection {
    pub fn all(layout: &Layout) -> Option<Selection> {
        let (first, _, start) = spans(layout).next()?;
        let (last, _, end) = spans(layout).next_back()?;
        let anchor = Position { item: first, offset: start.start };
        Some(Selection { anchor, focus: Position { item: last, offset: end.end } })
    }

    pub fn word(layout: &Layout, doc: &Document, at: Position) -> Option<Selection> {
        let span = span(&layout.items[at.item])?;
        let word = word_at(doc.str(span), (at.offset - span.start) as usize);
        let position = |offset: usize| Position { item: at.item, offset: span.start + offset as u32 };
        Some(Selection { anchor: position(word.start), focus: position(word.end) })
    }

    /// Everything between two line breaks that wrapping did not cause.
    pub fn paragraph(layout: &Layout, at: Position) -> Option<Selection> {
        let starts = |item: &Item| matches!(item.gap, Gap::Lines(_));
        let first = (0..=at.item).rev().find(|i| starts(&layout.items[*i])).unwrap_or(0);
        let next = (at.item + 1..layout.items.len()).find(|i| starts(&layout.items[*i]));
        let range = first..next.unwrap_or(layout.items.len());
        let mut inside = spans(layout).filter(|(i, ..)| range.contains(i));
        let (item, _, start) = inside.next()?;
        let (last, _, end) = inside.next_back().unwrap_or((item, &layout.items[item], start));
        let anchor = Position { item, offset: start.start };
        Some(Selection { anchor, focus: Position { item: last, offset: end.end } })
    }

    /// The same selection in another layout of the same page.
    pub fn moved(&self, layout: &Layout) -> Option<Selection> {
        let find = |position: Position| {
            let contains = |span: Span| span.start <= position.offset && position.offset <= span.end;
            let (item, ..) = spans(layout).find(|(_, _, span)| contains(*span))?;
            Some(Position { item, ..position })
        };
        Some(Selection { anchor: find(self.anchor)?, focus: find(self.focus)? })
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    /// The selected part of an item, relative to the start of its text.
    pub fn range_in(&self, index: usize, item: &Item) -> Option<Range<usize>> {
        let (start, end) = (self.anchor.min(self.focus), self.anchor.max(self.focus));
        if index < start.item || index > end.item {
            return None;
        }
        let span = span(item)?;
        let from = if index == start.item { start.offset } else { span.start };
        let to = if index == end.item { end.offset } else { span.end };
        (from < to).then(|| (from - span.start) as usize..(to - span.start) as usize)
    }

    /// The selected text, with line breaks where the page has them and tabs
    /// between table cells.
    pub fn text(&self, layout: &Layout, doc: &Document) -> String {
        let mut out = String::new();
        let mut previous: Option<&Item> = None;
        let mut gap = Gap::None;
        for (i, item) in layout.items.iter().enumerate() {
            gap = gap.max(item.gap);
            let (Some(range), Some(span)) = (self.range_in(i, item), span(item)) else { continue };
            if let Some(previous) = previous {
                let (a, b) = (previous.rect, item.rect);
                let same_row = b.y < a.y + a.h && a.y < b.y + b.h && (b.x >= a.x + a.w || a.x >= b.x + b.w);
                match gap {
                    Gap::None => {}
                    Gap::Space => out.push(' '),
                    Gap::Lines(_) if same_row => out.push('\t'),
                    Gap::Lines(n) => out.extend(std::iter::repeat_n('\n', usize::from(n))),
                }
            }
            out.push_str(&doc.str(span)[range]);
            previous = Some(item);
            gap = Gap::None;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;
    use crate::images::Images;
    use crate::style::{Window, compute};
    use crate::url::Url;

    fn page(html: &str, width: f32) -> (Document, Layout, Fonts) {
        let (mut doc, mut fonts) = (parse(html), Fonts::default());
        let window = Window { width, height: 500.0, scale: 1.0 };
        let mut images = Images::new(Url::parse("http://a/").unwrap());
        let styles = compute(&mut doc, &[], window);
        let layout = Layout::new(&doc, &styles, &mut fonts, &mut images, window);
        (doc, layout, fonts)
    }

    fn copy_all(html: &str, width: f32) -> String {
        let (doc, layout, _) = page(html, width);
        Selection::all(&layout).unwrap().text(&layout, &doc)
    }

    #[test]
    fn copied_text_keeps_its_structure() {
        // Wrapped lines are joined again; real breaks stay.
        assert_eq!(copy_all("<p>aaa <a href=x>bbb</a>, ccc ddd<p>e", 70.0), "aaa bbb, ccc ddd\ne");
        assert_eq!(copy_all("日本語日本語", 60.0), "日本語日本語");
        assert_eq!(copy_all("a<br>b<br><br>c<ul><li>d<li>e</ul>f", 300.0), "a\nb\n\nc\nd\ne\nf");
        assert_eq!(copy_all("<pre>if x:\n    <b>y</b>\n\n<b>z</b>\n</pre>", 300.0), "if x:\n    y\n\nz");
        assert_eq!(copy_all("<table><tr><td>a<td>b<tr><td>c<td>d</table>", 300.0), "a\tb\nc\td");
    }

    #[test]
    fn positions_words_and_paragraphs() {
        let (doc, layout, mut fonts) = page("<p>one two</p><p>three <b>four</b> five</p>", 300.0);
        let mut at = |x, y| Position::at(&layout, &doc, &mut fonts, x, y).unwrap();
        // Anywhere outside the text counts as the closest place in it.
        let (start, end) = (at(-5.0, -5.0), at(999.0, 999.0));
        let text = |s: Selection| s.text(&layout, &doc);
        assert_eq!(text(Selection { anchor: end, focus: start }), "one two\nthree four five");
        let two = at(50.0, 30.0);
        assert_eq!(text(Selection::word(&layout, &doc, two).unwrap()), "two");
        assert_eq!(text(Selection { anchor: start, focus: two }), "one t");
        assert_eq!(text(Selection::paragraph(&layout, two).unwrap()), "one two");
        assert_eq!(text(Selection::paragraph(&layout, end).unwrap()), "three four five");
    }

    #[test]
    fn nothing_to_select() {
        let (doc, layout, mut fonts) = page("<hr><input>", 300.0);
        assert!(Selection::all(&layout).is_none());
        assert!(Position::at(&layout, &doc, &mut fonts, 0.0, 0.0).is_none());
    }
}
