//! The boxes that `::before` and `::after` add, with their text (CSS Generated
//! Content Level 3) and the counters in it (CSS Lists Level 3).

use super::Style;
use crate::css::{Counts, Filter, Key, Piece, Pseudo};
use crate::dom::{Document, NodeId};
use std::collections::HashMap;

/// All text that style sheets can add to a page, in bytes. Real ones need a
/// few kilobytes.
const MAX_TEXT: usize = 4 << 20;
const MAX_COUNTERS: usize = 1000;
const QUOTES: [&str; 4] = ["“", "”", "‘", "’"];

/// Whether an element shows its contents, so that something can be added.
/// Expects a filter with its name and those of its ancestors.
pub fn can_contain(doc: &Document, id: NodeId, filter: &Filter) -> bool {
    const REPLACED: [&str; 10] =
        ["img", "input", "select", "option", "textarea", "br", "wbr", "iframe", "video", "canvas"];
    // Walking up the tree for every element would take too long.
    let is_in_svg = || filter.may_have(Key::Tag("svg")) && doc.ancestors(id).any(|a| doc.tag(a) == "svg");
    !REPLACED.contains(&doc.tag(id)) && !is_in_svg()
}

pub enum Part {
    Text(String),
    Image(Box<str>),
}

/// A box to add to the document.
pub struct NewBox {
    parent: NodeId,
    pseudo: Pseudo,
    pub style: u32,
    parts: Vec<Part>,
}

impl NewBox {
    pub fn has_image(&self) -> bool {
        self.parts.iter().any(|part| matches!(part, Part::Image(_)))
    }
}

struct Counter {
    name: Box<str>,
    value: i32,
    /// It exists for the siblings of the element that made it and everything
    /// inside of them, which is all at this depth or below.
    depth: usize,
}

/// Goes through the elements in document order.
#[derive(Default)]
pub struct Generator {
    /// The current element and its ancestors, with their `::after`.
    open: Vec<(NodeId, Option<u32>)>,
    /// The innermost ones are last.
    counters: Vec<Counter>,
    /// How many quotes are open.
    quotes: usize,
    text_len: usize,
    boxes: Vec<NewBox>,
}

impl Generator {
    /// Expects all elements that are not hidden.
    pub fn enter(
        &mut self,
        doc: &Document,
        styles: &[Style],
        id: NodeId,
        style: u32,
        before: Option<u32>,
        after: Option<u32>,
    ) {
        while self.open.last().is_some_and(|(open, _)| Some(*open) != doc.parent(id)) {
            self.leave(doc, styles);
        }
        self.open.push((id, after));
        self.count(&styles[style as usize], self.open.len());
        if let Some(before) = before {
            self.add_box(doc, styles, id, Pseudo::Before, before);
        }
    }

    pub fn finish(mut self, doc: &Document, styles: &[Style]) -> Vec<NewBox> {
        while !self.open.is_empty() {
            self.leave(doc, styles);
        }
        self.boxes
    }

    fn leave(&mut self, doc: &Document, styles: &[Style]) {
        if let Some((id, Some(after))) = self.open.last().copied() {
            self.add_box(doc, styles, id, Pseudo::After, after);
        }
        let depth = self.open.len();
        while self.counters.last().is_some_and(|c| c.depth > depth) {
            self.counters.pop();
        }
        self.open.pop();
    }

    fn count(&mut self, style: &Style, depth: usize) {
        let list = |counts: &Option<std::sync::Arc<Counts>>| counts.clone();
        for (name, value) in list(&style.counter_reset).iter().flat_map(|c| c.iter()) {
            match self.counters.iter_mut().rev().take_while(|c| c.depth == depth).find(|c| c.name == *name) {
                Some(counter) => counter.value = *value,
                None => self.add_counter(name, *value, depth),
            }
        }
        for (counts, is_set) in [(&style.counter_increment, false), (&style.counter_set, true)] {
            for (name, value) in list(counts).iter().flat_map(|c| c.iter()) {
                match self.counters.iter_mut().rfind(|c| c.name == *name) {
                    Some(counter) if is_set => counter.value = *value,
                    Some(counter) => counter.value = counter.value.saturating_add(*value),
                    None => self.add_counter(name, *value, depth),
                }
            }
        }
    }

    fn add_counter(&mut self, name: &str, value: i32, depth: usize) {
        if self.counters.len() < MAX_COUNTERS {
            self.counters.push(Counter { name: name.into(), value, depth });
        }
    }

    fn add_box(&mut self, doc: &Document, styles: &[Style], parent: NodeId, pseudo: Pseudo, index: u32) {
        let style = &styles[index as usize];
        self.count(style, self.open.len() + 1);
        let mut parts = Vec::new();
        let mut text = String::new();
        for piece in style.content.iter().flat_map(|content| content.iter()) {
            match piece {
                Piece::Text(piece) => text.push_str(piece),
                Piece::Attr(name) => text.push_str(doc.attr(parent, name).unwrap_or_default()),
                Piece::Counter { name, separator, style } => {
                    let mut values: Vec<i32> =
                        self.counters.iter().filter(|c| c.name == *name).map(|c| c.value).collect();
                    if separator.is_none() {
                        values.drain(..values.len().saturating_sub(1));
                    }
                    if values.is_empty() {
                        values.push(0);
                    }
                    for (i, value) in values.into_iter().enumerate() {
                        if i > 0 {
                            text.push_str(separator.as_deref().unwrap_or_default());
                        }
                        style.write(value, &mut text);
                    }
                }
                Piece::Image(url) => {
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(Part::Image(url.clone()));
                }
                Piece::OpenQuote => {
                    text.push_str(QUOTES[self.quotes.min(1) * 2]);
                    self.quotes += 1;
                }
                Piece::CloseQuote if self.quotes > 0 => {
                    self.quotes -= 1;
                    text.push_str(QUOTES[self.quotes.min(1) * 2 + 1]);
                }
                Piece::CloseQuote => {}
            }
            // Only hostile pages get here.
            if self.text_len + text.len() > MAX_TEXT {
                return;
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        let len = |part: &Part| if let Part::Text(text) = part { text.len() } else { 0 };
        self.text_len += parts.iter().map(len).sum::<usize>();
        self.boxes.push(NewBox { parent, pseudo, style: index, parts });
    }
}

/// Puts the boxes into the document and their styles into `by_node`.
pub fn add(doc: &mut Document, boxes: &[NewBox], image_styles: &[u32], by_node: &mut Vec<u32>) {
    if boxes.is_empty() {
        return;
    }
    let parts = || boxes.iter().flat_map(|b| &b.parts);
    let text = parts().map(|part| if let Part::Text(text) = part { text.len() } else { 0 }).sum();
    let nodes = boxes.len() + parts().count();
    doc.start_generated(nodes, text);
    by_node.reserve_exact(nodes);
    let names = ["::before", "::after", "img"].map(|name| doc.intern(name).0);
    // Boxes with the same image share its address, which can be all of it.
    let mut images: HashMap<&str, NodeId> = HashMap::new();
    for (new, image_style) in boxes.iter().zip(image_styles) {
        let id = doc.new_element(names[new.pseudo as usize], &[], |_, _| {});
        by_node.push(new.style);
        match doc.first_child(new.parent) {
            Some(first) if new.pseudo == Pseudo::Before => doc.insert_before(first, id),
            _ => doc.append(new.parent, id),
        }
        for part in &new.parts {
            match part {
                Part::Text(text) => {
                    doc.append_text(id, |out| out.push_str(text));
                    by_node.push(new.style);
                }
                Part::Image(url) => {
                    let image = match images.get(&**url) {
                        Some(known) => doc.clone_element(*known),
                        None => {
                            let attrs = [("src", &**url), ("alt", "")];
                            doc.new_element(names[2], &attrs, |value, out| out.push_str(value))
                        }
                    };
                    images.insert(url, image);
                    doc.append(id, image);
                    by_node.push(*image_style);
                }
            }
        }
    }
    debug_assert_eq!(by_node.len(), doc.len());
}
