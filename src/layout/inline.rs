//! Boxes around parts of lines: the backgrounds, borders and padding of inline
//! elements, and positioned elements that stay where their line would have put
//! them.

use super::block::decorations;
use super::flow::{Content, Flow, Fragment};
use super::{Gap, ItemKind, Layouter, Mark};
use crate::canvas::{Rect, TRANSPARENT};
use crate::dom::NodeId;
use crate::style::{Align, Style};
use unicode_bidi::Level;

/// Boxes inside of this many others are not drawn, because each line needs all
/// of those around it.
const MAX_NESTED: usize = 32;

/// An inline element with a box, as far as it is on the current line.
pub(super) struct InlineBox {
    node: NodeId,
    layer: u16,
    /// The fragments of the line that are inside.
    start: usize,
    /// `None` until the element ends.
    end: Option<usize>,
    /// Whether it starts on this line.
    starts: bool,
    /// How much of the `lead` of its first fragment is outside of it, and how
    /// much of the `trail` of the last one is inside.
    before: f32,
    after: f32,
    /// Its margins, borders and padding.
    start_width: f32,
    end_width: f32,
    /// Whether a space at its edge would be inside.
    starts_with_space: bool,
    ends_with_space: bool,
    /// Whether the line comes after a block inside the element.
    is_after_block: bool,
}

/// What is before and after a fragment when a line is put in visual order.
#[derive(Clone, Copy)]
pub(super) struct Edges {
    /// Changes to its `lead` and `trail`, and the levels that they are at.
    pub lead: f32,
    pub trail: f32,
    pub before: Level,
    pub after: Level,
}

/// The open boxes of a column.
#[derive(Default)]
pub(super) struct InlineBoxes {
    list: Vec<InlineBox>,
    /// How many have not ended.
    open: usize,
}

/// A positioned element without offsets, which goes to where it would have been
/// without `position` (CSS 2 section 10.3.7 and 10.6.4).
pub(super) struct Static {
    pub layer: u16,
    pub from: Mark,
    pub to: Mark,
    /// How many fragments of the line are before it.
    pub index: usize,
    /// The distance from them.
    pub space: f32,
    /// Where a line with nothing else would start.
    pub align: Align,
    /// Which coordinates are missing.
    pub needs: (bool, bool),
    /// Blocks would end the line.
    pub is_block: bool,
}

/// A line whose fragments have got their places.
pub(super) struct PlacedLine<'a> {
    pub fragments: &'a [Fragment],
    /// The numbers that they had before they were put in visual order. Empty if
    /// that was not necessary.
    pub origins: &'a [usize],
    /// How many fragments there were.
    pub count: usize,
    pub left: f32,
    pub top: f32,
    pub baseline: f32,
    pub bottom: f32,
    pub width: f32,
}

impl PlacedLine<'_> {
    /// Where a fragment is now.
    fn find(&self, index: usize) -> usize {
        if self.origins.is_empty() { index } else { self.origins.partition_point(|o| *o < index) }
    }
}

impl Layouter<'_> {
    /// Lays out what is inside an inline element with a box.
    pub(super) fn inline_box(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        if flow.boxes.open >= MAX_NESTED {
            self.children(flow, id);
            return;
        }
        let margin = |side: usize| style.margin[side].map_or(0.0, |m| m.of(flow.width));
        let (start, end) = if style.rtl { (1, 3) } else { (3, 1) };
        let (start_margin, start_frame) = (margin(start), style.frame(start, flow.width));
        let (end_margin, end_frame) = (margin(end), style.frame(end, flow.width));
        flow.lead += start_margin;
        flow.boxes.list.push(InlineBox {
            node: id,
            layer: self.layer,
            start: flow.line_len(),
            end: None,
            starts: true,
            before: flow.lead,
            after: 0.0,
            start_width: start_margin + start_frame,
            end_width: end_margin + end_frame,
            starts_with_space: flow.space.is_none(),
            ends_with_space: false,
            is_after_block: false,
        });
        flow.lead += start_frame;
        flow.boxes.open += 1;
        self.children(flow, id);
        flow.boxes.open -= 1;

        let find = |flow: &Flow| flow.boxes.list.iter().rposition(|b| b.node == id && b.end.is_none());
        let Some(mut index) = find(flow) else { return };
        let inline_box = &flow.boxes.list[index];
        if inline_box.start >= flow.line_len() {
            // Empty boxes only count if they take up space (CSS 2 section
            // 9.4.2).
            let needs_end = (end_margin != 0.0 || end_frame != 0.0) && (inline_box.starts || inline_box.is_after_block);
            let needs_start = (start_margin != 0.0 || start_frame != 0.0) && inline_box.starts;
            if !needs_start && !needs_end {
                flow.boxes.list.remove(index);
                return;
            }
            self.place_nothing(flow, id, style);
            let Some(found) = find(flow) else { return };
            index = found;
        }
        let count = flow.line_len();
        let has_space = flow.space.is_some();
        let Some(last) = flow.last_fragment() else { return };
        last.trail += end_frame;
        let after = last.trail;
        last.trail += end_margin;
        let inline_box = &mut flow.boxes.list[index];
        (inline_box.end, inline_box.after, inline_box.ends_with_space) = (Some(count), after, has_space);
        if end_frame + end_margin != 0.0 {
            self.widen_line(flow, end_frame + end_margin);
        }
    }

    /// Gives the edge of an inline element a line before a block inside of it
    /// starts.
    pub(super) fn end_inline_boxes(&mut self, flow: &mut Flow) {
        if flow.lead != 0.0
            && let Some(last) = flow.boxes.list.last()
        {
            let id = last.node;
            self.place_nothing(flow, id, self.styles.get(id));
        }
    }

    /// Takes the open boxes away while a block inside of them is laid out.
    pub(super) fn leave_inline_boxes(&mut self, flow: &mut Flow) -> InlineBoxes {
        let mut boxes = std::mem::take(&mut flow.boxes);
        boxes.list.iter_mut().for_each(|b| b.is_after_block = true);
        boxes
    }

    /// Finds out where the edges of boxes go in text with several directions,
    /// given the level of each fragment. The left and right edges should not
    /// change places with text that goes in the other direction.
    pub(super) fn turn_edges(&self, levels: &[Level], boxes: &InlineBoxes) -> Vec<Edges> {
        let count = levels.len();
        let mut edges: Vec<Edges> =
            levels.iter().map(|level| Edges { lead: 0.0, trail: 0.0, before: *level, after: *level }).collect();
        for inline_box in boxes.list.iter().filter(|b| b.start < count) {
            let end = inline_box.end.filter(|end| *end <= count);
            let (first, last) = (inline_box.start, end.unwrap_or(count) - 1);
            // That of the box as a whole.
            let Some(level) = levels.get(first..=last).and_then(|inside| inside.iter().min()) else { continue };
            edges[first].before = edges[first].before.min(*level);
            edges[last].after = edges[last].after.min(*level);
            if level.is_rtl() != self.styles.get(inline_box.node).rtl {
                let start_width = if inline_box.starts { inline_box.start_width } else { 0.0 };
                let end_width = if end.is_some() { inline_box.end_width } else { 0.0 };
                edges[first].lead += end_width - start_width;
                edges[last].trail += start_width - end_width;
            }
        }
        edges
    }

    /// Draws the boxes on a line. They go below all of its contents.
    pub(super) fn draw_inline_boxes(&mut self, flow: &mut Flow, line: &PlacedLine) {
        if flow.boxes.list.is_empty() {
            return;
        }
        let count = line.count;
        for inline_box in flow.boxes.list.iter().filter(|b| b.start < count) {
            let style = self.styles.get(inline_box.node);
            let end = inline_box.end.filter(|end| *end <= count);
            let range = line.find(inline_box.start)..line.find(end.unwrap_or(count));
            let Some(inside @ [first, .., _] | inside @ [first]) = line.fragments.get(range.clone()) else { continue };
            let last = &inside[inside.len() - 1];
            let mut before = if inline_box.starts { first.lead - inline_box.before } else { first.lead };
            let mut after = if end.is_some() { inline_box.after } else { last.trail };
            let (mut left, mut right) = (first.x, last.x + last.width);
            if line.origins.is_empty() {
                if inline_box.starts && inline_box.starts_with_space {
                    before += first.space;
                }
                if end.is_some() && inline_box.ends_with_space {
                    after += line.fragments.get(range.end).map_or(0.0, |next| next.space);
                }
            } else {
                // Parts that are apart from each other get one box together.
                for f in inside {
                    (left, right) = (left.min(f.x), right.max(f.x + f.width));
                }
            }
            let (to_left, to_right) = if style.rtl { (after, before) } else { (before, after) };
            (left, right) = (left - to_left, right + to_right);
            let font = self.fonts.metrics(style.face(), style.size);
            let (above, below) = (style.frame(0, flow.width), style.frame(2, flow.width));
            let top = line.baseline - style.raise - font.ascent - above;
            let height = above + font.ascent + font.descent + below;
            let rect = Rect::new(line.left + left, top, right - left, height);

            // The sides where the element goes on have no border. Images start
            // again on each line, which is a simplification.
            let (starts, ends) = (inline_box.starts, end.is_some());
            let sides = if style.rtl { [true, starts, true, ends] } else { [true, ends, true, starts] };
            let layer = std::mem::replace(&mut self.layer, inline_box.layer);
            for (rect, mut kind) in decorations(style, rect, sides) {
                if let ItemKind::Image(_) = kind {
                    kind = self.background_image(style).unwrap_or(ItemKind::Fill(TRANSPARENT));
                }
                self.push(rect, inline_box.node, kind, Gap::None);
            }
            self.layer = layer;
        }
        flow.boxes.list.retain_mut(|b| {
            if b.start < count {
                if b.end.is_some_and(|end| end <= count) {
                    return false;
                }
                (b.start, b.before, b.starts, b.is_after_block) = (count, 0.0, false, false);
            }
            b.start -= count;
            b.end = b.end.map(|end| end - count);
            true
        });
    }

    /// Moves positioned elements to their place on a line.
    pub(super) fn place_statics(&mut self, flow: &mut Flow, line: &PlacedLine) {
        if flow.statics.is_empty() {
            return;
        }
        for mut element in std::mem::take(&mut flow.statics) {
            if element.index > line.count {
                element.index -= line.count;
                flow.statics.push(element);
                continue;
            }
            let previous = line.find(element.index).checked_sub(1).and_then(|i| line.fragments.get(i));
            let x = match previous {
                Some(f) if flow.rtl => f.x - f.trail - element.space,
                Some(f) => f.x + f.width + f.trail + element.space,
                None if flow.rtl => line.width - element.space,
                None => element.space,
            };
            let x = if element.is_block { None } else { Some(line.left + x) };
            self.place_static(element, x, line);
        }
    }

    /// The same for a line that has nothing else on it.
    pub(super) fn place_lonely_statics(&mut self, flow: &mut Flow) {
        for element in std::mem::take(&mut flow.statics) {
            let y = flow.next_y();
            let (left, right) = flow.band(y);
            let free = (right - left).max(0.0);
            let start = left + element.align.offset(flow.rtl, free);
            let line = PlacedLine {
                fragments: &[],
                origins: &[],
                count: 0,
                left: start,
                top: y,
                baseline: y,
                bottom: y,
                width: 0.0,
            };
            self.place_static(element, Some(start), &line);
        }
    }

    fn place_static(&mut self, element: Static, x: Option<f32>, line: &PlacedLine) {
        let y = if element.is_block { line.bottom } else { line.top };
        let dx = x.filter(|_| element.needs.0).unwrap_or(0.0);
        let dy = if element.needs.1 { y } else { 0.0 };
        self.move_layer(element.layer, element.from, element.to, dx, dy);
    }

    /// Adds something without a size to the line, for a box to be around.
    fn place_nothing(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let extent = self.line_extent(style);
        let fragment = self.fragment(id, Content::Nothing, 0.0, extent, style);
        self.place(flow, fragment, style);
    }
}
