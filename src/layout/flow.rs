//! Filling a column with lines of inline content, around floats.

use super::{Gap, Item, ItemKind, Layouter, Mark, Text, shift_items};
use crate::bidi;
use crate::canvas::{Color, Rect, TRANSPARENT};
use crate::dom::{NodeId, Span};
use crate::font::{ASCENT, Context, DESCENT, Face, Run, split_directions};
use crate::form::{self, Control};
use crate::style::{Align, Display, Embedding, Marker, Position, Side, Style, Vertical};
use unicode_bidi::Level;

/// A piece of a line that is never broken up.
struct Fragment {
    node: NodeId,
    content: Content,
    /// Relative to the start of the line, once that is complete.
    x: f32,
    width: f32,
    /// Width of the space before it, which disappears at the start of a line.
    space: f32,
    /// Margins and padding of inline elements that start or end before it.
    lead: f32,
    gap: Gap,
    /// Whether a line can be broken before it.
    can_break: bool,
    /// Extent above and below the baseline.
    ascent: f32,
    descent: f32,
    /// How far its own baseline is above that of the line.
    raise: f32,
    background: Color,
    hidden: bool,
}

enum Content {
    Item(ItemKind),
    /// An inline block that has been laid out at the origin.
    Box {
        items: Vec<Item>,
        from: Mark,
        to: Mark,
    },
}

impl Fragment {
    fn new(node: NodeId, content: Content, width: f32, (ascent, descent): (f32, f32), style: &Style) -> Fragment {
        Fragment {
            node,
            content,
            x: 0.0,
            width,
            space: 0.0,
            lead: 0.0,
            gap: Gap::None,
            can_break: false,
            ascent: ascent + style.raise,
            descent: descent - style.raise,
            raise: style.raise,
            background: TRANSPARENT,
            hidden: style.is_hidden(),
        }
    }

    /// A part of its text.
    fn part(&self, span: Span, is_rtl: bool, gap: Gap) -> Fragment {
        let mut content = Content::Box { items: Vec::new(), from: Mark::default(), to: Mark::default() };
        if let Content::Item(mut kind) = self.content {
            if let ItemKind::Text { text, rtl, .. } = &mut kind {
                (*text, *rtl) = (Text::Document(span), is_rtl);
            }
            content = Content::Item(kind);
        }
        Fragment { content, gap, ..*self }
    }

    fn text_span(&self) -> Option<Span> {
        match self.content {
            Content::Item(ItemKind::Text { text: Text::Document(span), .. }) => Some(span),
            _ => None,
        }
    }

    fn total_width(&self) -> f32 {
        self.space + self.lead + self.width
    }
}

pub struct Float {
    pub side: Side,
    /// The horizontal position where other content can start or must end.
    pub edge: f32,
    pub top: f32,
    pub bottom: f32,
}

/// The state of filling a column with content.
pub struct Flow {
    pub left: f32,
    pub width: f32,
    /// The bottom of what has been placed so far.
    pub y: f32,
    /// Space owed before the next content. Adjoining margins collapse here
    /// into the largest positive and the smallest negative one.
    margin: (f32, f32),
    /// The tops of open blocks, and which of them still depend on `margin`.
    pub tops: Vec<f32>,
    pub open_tops: Vec<usize>,
    pub floats: Vec<Float>,
    /// The items of floats, which are drawn after the backgrounds around them.
    pub floated: Vec<Item>,
    /// Floats that came up in the middle of a line, and go below it.
    waiting: Vec<NodeId>,

    align: Align,
    /// Whether the block goes from right to left.
    pub rtl: bool,
    /// The least extent of a line, from the style of the block.
    pub strut: (f32, f32),
    line: Vec<Fragment>,
    line_left: f32,
    line_limit: f32,
    line_width: f32,
    /// Width of whitespace seen since the last fragment.
    space: Option<f32>,
    gap: Gap,
    can_break: bool,
    lead: f32,
    background: Color,
    /// A list marker waiting for the first line of its item.
    pub marker: Option<(NodeId, ItemKind, f32)>,
}

impl Flow {
    pub fn new(left: f32, y: f32, width: f32) -> Flow {
        Flow {
            left,
            width: width.max(1.0),
            y,
            margin: (0.0, 0.0),
            tops: Vec::new(),
            open_tops: Vec::new(),
            floats: Vec::new(),
            floated: Vec::new(),
            waiting: Vec::new(),
            align: Align::Start,
            rtl: false,
            strut: (0.0, 0.0),
            line: Vec::new(),
            line_left: left,
            line_limit: width,
            line_width: 0.0,
            space: None,
            gap: Gap::Lines(1),
            can_break: false,
            lead: 0.0,
            background: TRANSPARENT,
            marker: None,
        }
    }

    /// The left side of something in a column that is turned around.
    pub fn mirrored(&self, x: f32, width: f32) -> f32 {
        2.0 * self.left + self.width - x - width
    }

    pub fn add_margin(&mut self, margin: f32) {
        self.margin = (self.margin.0.max(margin), self.margin.1.min(margin));
    }

    /// Where the next content would start.
    pub fn next_y(&self) -> f32 {
        self.y + self.margin.0 + self.margin.1
    }

    pub fn apply_margin(&mut self) {
        self.y = self.next_y();
        self.margin = (0.0, 0.0);
        for top in self.open_tops.drain(..) {
            self.tops[top] = self.y;
        }
    }

    /// The free space between floats at a height, as left and right edge.
    pub fn band(&self, y: f32) -> (f32, f32) {
        let (mut left, mut right) = (self.left, self.left + self.width);
        for float in self.floats.iter().filter(|f| f.top <= y && y < f.bottom) {
            match float.side {
                Side::Left => left = left.max(float.edge),
                Side::Right => right = right.min(float.edge),
            }
        }
        (left, right)
    }

    /// The first height from `y` on where `width` fits between the floats, or
    /// where there are none left.
    pub fn find_space(&self, mut y: f32, width: f32) -> f32 {
        loop {
            let (left, right) = self.band(y);
            if right - left >= width || right - left >= self.width {
                return y;
            }
            let bottoms = self.floats.iter().filter(|f| f.top <= y && y < f.bottom).map(|f| f.bottom);
            let next = bottoms.fold(f32::MAX, f32::min);
            if next == f32::MAX {
                return y;
            }
            y = next;
        }
    }

    /// The bottom of the floats on the given sides.
    pub fn floats_bottom(&self, (left, right): (bool, bool)) -> f32 {
        let counts = |f: &&Float| if f.side == Side::Left { left } else { right };
        self.floats.iter().filter(counts).map(|f| f.bottom).fold(f32::MIN, f32::max)
    }

    pub fn is_line_empty(&self) -> bool {
        self.line.is_empty()
    }

    /// Looks for a place where the first fragment of a line fits.
    fn start_line(&mut self, width: f32) {
        if !self.floats.is_empty() {
            let y = self.next_y();
            let found = self.find_space(y, width);
            if found > y {
                self.apply_margin();
                self.y = found;
            }
        }
        let (left, right) = self.band(self.next_y());
        (self.line_left, self.line_limit) = (left, right - left);
    }
}

impl Layouter<'_> {
    /// Lays out everything inside an element.
    pub(super) fn contents(&mut self, flow: &mut Flow, id: NodeId) {
        let style = self.styles.get(id);
        if style.display == Display::ListItem && style.marker != Marker::None && !style.is_hidden() {
            self.set_marker(flow, id, style);
        }
        if !self.replaced(flow, id) {
            self.children(flow, id);
        }
        if style.display == Display::ListItem && !flow.is_line_empty() {
            self.finish_line(flow);
        }
        flow.marker = None;
    }

    pub(super) fn children(&mut self, flow: &mut Flow, id: NodeId) {
        let doc = self.doc;
        self.nodes(flow, doc.children(id));
    }

    pub(super) fn nodes(&mut self, flow: &mut Flow, nodes: impl Iterator<Item = NodeId>) {
        for child in nodes {
            match self.doc.text_span(child) {
                Some(span) => self.text(flow, child, span, self.styles.get(child)),
                None => self.element(flow, child),
            }
        }
    }

    fn element(&mut self, flow: &mut Flow, id: NodeId) {
        let style = self.styles.get(id);
        if style.display == Display::None {
            return;
        }
        if style.is_out_of_flow() {
            self.absolute(flow, id, style);
        } else if let Some(side) = style.float {
            if flow.is_line_empty() {
                self.float(flow, id, style, side);
            } else {
                flow.waiting.push(id);
            }
        } else {
            match style.display {
                Display::Inline => self.inline(flow, id, style),
                Display::InlineBlock | Display::InlineFlex | Display::InlineTable => {
                    if !self.replaced(flow, id) {
                        self.inline_block(flow, id, style);
                    }
                }
                _ => self.block(flow, id, style),
            }
        }
    }

    /// Remembers where an element starts, without its margin. Boxes do this
    /// when they are placed, so that they take it along when they are moved.
    pub(super) fn add_anchor(&mut self, id: NodeId, y: f32) {
        if self.doc.attr(id, "id").is_some() || self.doc.attr(id, "name").is_some() {
            self.out.anchors.push((id, y));
        }
    }

    fn inline(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        if self.image(id).is_some() {
            self.inline_block(flow, id, style);
            return;
        }
        if self.replaced(flow, id) {
            return;
        }
        self.add_anchor(id, flow.next_y());
        let side = |i: usize| style.margin[i].map_or(0.0, |m| m.of(flow.width)) + style.frame(i, flow.width);
        let (before, after) = if style.rtl { (side(1), side(3)) } else { (side(3), side(1)) };
        let background = flow.background;
        if style.background != TRANSPARENT {
            flow.background = style.background;
        }
        flow.lead += before;
        let from = self.mark();
        self.children(flow, id);
        flow.lead += after;
        flow.background = background;
        if style.position == Position::Relative {
            // Only affects blocks inside; the lines are not placed yet.
            self.shift_relative(from, style, flow.width);
        }
    }

    /// Handles elements that are more than a box around their children.
    /// Returns whether this is one.
    fn replaced(&mut self, flow: &mut Flow, id: NodeId) -> bool {
        let style = self.styles.get(id);
        let control = form::control(self.doc, id);
        if control.is_some() || matches!(self.doc.tag(id), "br" | "wbr" | "img") {
            self.add_anchor(id, flow.next_y());
        }
        if let Some(control) = control {
            self.control(flow, id, control, style);
            return true;
        }
        match self.doc.tag(id) {
            "br" => {
                self.line_break(flow, style);
                let bottom = flow.floats_bottom(style.clear);
                if bottom > flow.next_y() {
                    flow.apply_margin();
                    flow.y = bottom;
                }
            }
            "wbr" => flow.can_break = true,
            "img" => {
                // An image that failed to load. Links around it need something
                // to click on in any case.
                match self.doc.attr_span(id, "alt") {
                    Some(alt) if !self.doc.str(alt).trim().is_empty() => self.words(flow, id, alt, style),
                    _ if self.doc.ancestors(id).any(|a| self.doc.tag(a) == "a") => {
                        let width = self.fonts.width(style.face(), style.size, "[image]");
                        self.place_text(flow, id, Text::Static("[image]"), width, style);
                    }
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    fn set_marker(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let (text, width) = match style.marker {
            Marker::Number => {
                let number = self.list_number(id);
                (Text::Number(number), self.fonts.width(Face::REGULAR, style.size, &format!("{number}. ")))
            }
            _ if self.doc.tag(id) == "summary" => {
                let is_open = self.doc.parent(id).is_some_and(|p| self.doc.attr(p, "open").is_some());
                let arrow = if is_open { "▾" } else { "▸" };
                (Text::Static(arrow), self.fonts.width(Face::REGULAR, style.size, "▸ "))
            }
            _ => (Text::Static("•"), self.fonts.width(Face::REGULAR, style.size, "• ")),
        };
        let plain = Style { weight: 400, italic: false, mono: false, web_fonts: 0, ..style.clone() };
        flow.marker = Some((id, text_kind(text, &plain), width));
    }

    /// Counts from the previous item, so that long lists take linear time.
    fn list_number(&mut self, id: NodeId) -> i32 {
        let number = |id, name| self.doc.attr(id, name).and_then(|v| v.trim().parse::<i32>().ok());
        let parent = self.doc.parent(id).unwrap_or(id);
        let mut skipped = 0i32;
        let mut base = number(parent, "start").unwrap_or(1).saturating_sub(1);
        let is_item = |n: &NodeId| self.styles.get(*n).display == Display::ListItem;
        for item in std::iter::once(id).chain(self.doc.previous_elements(id).filter(is_item)) {
            if item == self.last_number.0 {
                base = self.last_number.1;
                break;
            }
            if let Some(value) = number(item, "value") {
                base = value;
                break;
            }
            skipped = skipped.saturating_add(1);
        }
        self.last_number = (id, base.saturating_add(skipped));
        self.last_number.1
    }

    // Text

    pub(super) fn text(&mut self, flow: &mut Flow, id: NodeId, span: Span, style: &Style) {
        if !style.keep_lines {
            self.words(flow, id, span, style);
            return;
        }
        let mut start = span.start;
        for (i, line) in self.doc.str(span).split('\n').enumerate() {
            if i > 0 {
                self.line_break(flow, style);
            }
            let end = start + line.len() as u32;
            if style.keep_spaces {
                for part in line.split_inclusive(' ') {
                    let part_end = start + part.len() as u32;
                    self.word(flow, id, Span { start, end: part_end }, style);
                    flow.can_break = style.wrap;
                    start = part_end;
                }
            } else {
                self.words(flow, id, Span { start, end }, style);
            }
            start = end + 1;
        }
    }

    /// Adds text whose whitespace collapses.
    fn words(&mut self, flow: &mut Flow, id: NodeId, span: Span, style: &Style) {
        let at = |start: usize, end: usize| Span { start: span.start + start as u32, end: span.start + end as u32 };
        let mut start = 0;
        let text = self.doc.str(span);
        for (i, c) in text.char_indices() {
            let end = i + c.len_utf8();
            if c.is_ascii_whitespace() {
                self.word(flow, id, at(start, i), style);
                flow.space = Some(self.fonts.advance(style.face(), ' ') * style.size);
                flow.can_break |= style.wrap;
                start = end;
            } else if breaks_anywhere(c) && style.wrap {
                self.word(flow, id, at(start, i), style);
                flow.can_break = true;
                self.word(flow, id, at(i, end), style);
                flow.can_break = true;
                start = end;
            }
        }
        self.word(flow, id, at(start, text.len()), style);
    }

    fn word(&mut self, flow: &mut Flow, id: NodeId, span: Span, style: &Style) {
        if span.start == span.end {
            return;
        }
        let text = self.doc.str(span);
        let width = self.text_width(id, span, style);
        if width <= flow.width || !style.wrap {
            self.place_text(flow, id, Text::Document(span), width, style);
            return;
        }
        // Too long for any line, so break it between characters.
        let mut advances = Vec::with_capacity(text.len());
        for (part, rtl) in split_directions(text) {
            let at = |offset: usize| span.start + offset as u32;
            let run = bidi::run(
                self.doc,
                id,
                Span { start: at(part.start), end: at(part.end) },
                style.face(),
                style.size,
                rtl,
            );
            self.fonts.each_char(run, |i, width| {
                advances.push((at(part.start + i), width * style.size));
                true
            });
        }
        let (mut start, mut width) = (span.start, 0.0);
        for (end, advance) in advances {
            if width + advance > flow.width && end > start {
                self.place_text(flow, id, Text::Document(Span { start, end }), width, style);
                flow.can_break = true;
                (start, width) = (end, 0.0);
            }
            width += advance;
        }
        self.place_text(flow, id, Text::Document(Span { start, end: span.end }), width, style);
    }

    /// The width of a part of a text node. Its letters can be joined to those
    /// next to it.
    pub(super) fn text_width(&mut self, id: NodeId, span: Span, style: &Style) -> f32 {
        let (doc, face, size) = (self.doc, style.face(), style.size);
        let text = doc.str(span);
        if text.is_ascii() {
            return self.fonts.run_width(Run { text, face, size, rtl: false, context: Context::default() });
        }
        let mut width = 0.0;
        for (part, rtl) in split_directions(text) {
            let part = Span { start: span.start + part.start as u32, end: span.start + part.end as u32 };
            width += self.fonts.run_width(bidi::run(doc, id, part, face, size, rtl));
        }
        width
    }

    fn place_text(&mut self, flow: &mut Flow, id: NodeId, text: Text, width: f32, style: &Style) {
        let content = Content::Item(text_kind(text, style));
        let background = flow.background;
        let fragment = Fragment { background, ..Fragment::new(id, content, width, style.line_extent(), style) };
        self.place(flow, fragment, style);
    }

    fn control(&mut self, flow: &mut Flow, id: NodeId, control: Control, style: &Style) {
        if control == Control::Hidden {
            return;
        }
        let (width, height) = self.control_size(id, control, style, Some(flow.width));
        let extent = (height * 0.72, height * 0.28);
        flow.can_break = true;
        let content = Content::Item(ItemKind::Control(control));
        let fragment =
            Fragment::new(id, content, width.min(flow.width), extent, &Style { raise: 0.0, ..style.clone() });
        self.place(flow, fragment, style);
        flow.can_break = true;
    }

    fn inline_block(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let container = flow.width;
        let margin = |side: usize| style.margin[side].map_or(0.0, |m| m.of(container));
        let margins = margin(1) + margin(3);
        let width = match style.width {
            Some(width) => style.outer_width(width, container),
            None => self.auto_width(id, style, container - margins, container),
        };
        let width = self.clamp_width(id, style, width, container);
        let from = self.mark();
        self.baseline = None;
        let height = self.place_box(id, style, (margin(3), 0.0), width, container);
        let to = self.mark();
        let items = self.out.items.split_off(from.items);
        // The baseline is that of the last line, or the bottom without one.
        let baseline = self.baseline.take().filter(|_| !style.clip).unwrap_or(height);
        let extent = (baseline + margin(0), height - baseline + margin(2));
        let raise = match style.vertical {
            Vertical::Top => style.raise,
            // The middle goes to that of lowercase letters.
            Vertical::Middle => (extent.1 - extent.0) / 2.0 + 0.25 * style.size,
            Vertical::Bottom => extent.1 - DESCENT * style.size,
        };
        let content = Content::Box { items, from, to };
        let fragment = Fragment::new(id, content, width + margins, extent, &Style { raise, ..style.clone() });
        flow.can_break |= style.wrap && !flow.is_line_empty();
        self.place(flow, fragment, style);
        flow.can_break = style.wrap;
    }

    // Lines

    /// Adds a fragment to the current line, starting a new one when it is full.
    fn place(&mut self, flow: &mut Flow, mut fragment: Fragment, style: &Style) {
        let space = flow.space.take();
        fragment.can_break = std::mem::take(&mut flow.can_break);
        fragment.space = space.unwrap_or(0.0);
        fragment.lead = std::mem::take(&mut flow.lead);
        fragment.gap = std::mem::take(&mut flow.gap).max(if space.is_some() { Gap::Space } else { Gap::None });
        if !flow.line.is_empty() && flow.line_width + fragment.total_width() > flow.line_limit {
            let last_break = flow.line.iter().rposition(|f| f.can_break).filter(|i| *i > 0);
            if fragment.can_break {
                self.wrap_line(flow);
            } else if let Some(i) = last_break {
                // "link" and "," are separate fragments but must stay together,
                // so the break has to go before earlier fragments.
                let mut tail = flow.line.split_off(i);
                self.wrap_line(flow);
                tail[0].space = 0.0;
                let width = tail.iter().map(Fragment::total_width).sum();
                flow.start_line(width);
                (flow.line, flow.line_width) = (tail, width);
            }
        }
        if flow.line.is_empty() {
            fragment.space = 0.0;
            flow.align = style.align;
            flow.start_line(fragment.total_width());
        }
        flow.line_width += fragment.total_width();
        flow.line.push(fragment);
    }

    /// Handles `<br>` and line breaks in preformatted text.
    fn line_break(&mut self, flow: &mut Flow, style: &Style) {
        if flow.line.is_empty() {
            flow.apply_margin();
            let (ascent, descent) = style.line_extent();
            flow.y += ascent + descent;
        }
        self.wrap_line(flow);
        flow.gap = Gap::Lines(if let Gap::Lines(n) = flow.gap { n.saturating_add(1) } else { 1 });
    }

    /// Ends the line at the edge of a block.
    pub(super) fn finish_line(&mut self, flow: &mut Flow) {
        self.wrap_line(flow);
        flow.lead = 0.0;
        flow.gap = flow.gap.max(Gap::Lines(1));
    }

    /// Ends a column that contains all of its margins and floats.
    pub(super) fn finish_flow(&mut self, flow: &mut Flow) {
        self.finish_line(flow);
        flow.apply_margin();
        flow.y = flow.y.max(flow.floats_bottom((true, true)));
        self.out.items.append(&mut flow.floated);
    }

    /// Turns the current line, if there is one, into items.
    fn wrap_line(&mut self, flow: &mut Flow) {
        flow.space = None;
        flow.can_break = false;
        if !flow.line.is_empty() {
            self.emit_line(flow);
        }
        for id in std::mem::take(&mut flow.waiting) {
            let style = self.styles.get(id);
            self.float(flow, id, style, style.float.unwrap_or(Side::Left));
        }
    }

    fn emit_line(&mut self, flow: &mut Flow) {
        flow.apply_margin();
        let ascent = flow.line.iter().map(|f| f.ascent).fold(flow.strut.0, f32::max);
        let descent = flow.line.iter().map(|f| f.descent).fold(flow.strut.1, f32::max);
        let baseline = flow.y + ascent;
        self.baseline = Some(baseline);
        let free = (flow.line_limit - flow.line_width).max(0.0);
        let start = flow.line_left
            + match flow.align {
                Align::Center | Align::CenterAll => free / 2.0,
                Align::Left => 0.0,
                Align::Right => free,
                Align::Start => {
                    if flow.rtl {
                        free
                    } else {
                        0.0
                    }
                }
                Align::End => {
                    if flow.rtl {
                        0.0
                    } else {
                        free
                    }
                }
            };
        if let Some((node, kind, width)) = flow.marker.take() {
            let ItemKind::Text { size, .. } = kind else { unreachable!("markers are text") };
            let x = if flow.rtl {
                flow.line_left + flow.line_limit + self.fonts.advance(Face::REGULAR, ' ') * size
            } else {
                flow.line_left - width
            };
            self.push(text_rect(x, baseline, width, size), node, kind, Gap::None);
        }
        let first = self.out.items.len();
        let is_mixed = flow.rtl || flow.line.iter().any(|f| self.has_rtl(f));
        if is_mixed {
            flow.line = self.reorder(std::mem::take(&mut flow.line), flow.rtl);
        } else {
            place_in_order(&mut flow.line);
        }
        for f in flow.line.drain(..) {
            let left = start + f.x;
            let kind = match f.content {
                Content::Box { mut items, from, to } => {
                    let dy = baseline - f.ascent;
                    let dy = dy + self.styles.get(f.node).margin[0].map_or(0.0, |m| m.of(flow.width));
                    // The items were taken out, the rest is still in place.
                    let (from, to) = (Mark { items: 0, ..from }, Mark { items: 0, ..to });
                    self.shift(from, to, left, dy);
                    shift_items(&mut items, left, dy);
                    if let Some(item) = items.iter_mut().find(|i| i.gap != Gap::None) {
                        item.gap = f.gap;
                    }
                    self.out.items.append(&mut items);
                    continue;
                }
                Content::Item(kind) => kind,
            };
            if f.hidden {
                continue;
            }
            let rect = match kind {
                ItemKind::Text { size, .. } => text_rect(left, baseline - f.raise, f.width, size),
                _ => Rect::new(left, baseline - f.ascent, f.width, f.ascent + f.descent),
            };
            if !is_mixed && f.lead == 0.0 && self.extend_last(first, f.node, kind, left + f.width) {
                continue;
            }
            if f.background != TRANSPARENT {
                self.push(rect, f.node, ItemKind::Fill(f.background), Gap::None);
            }
            self.push(rect, f.node, kind, f.gap);
        }
        flow.line_width = 0.0;
        flow.y += ascent + descent;
    }

    fn has_rtl(&self, fragment: &Fragment) -> bool {
        let text = fragment.text_span().map(|span| self.doc.str(span));
        self.styles.get(fragment.node).rtl || text.is_some_and(bidi::has_rtl)
    }

    /// Finds the places of the fragments of a line whose text goes in several
    /// directions, or from right to left. They stay in the order in which they
    /// are read, but can get split where the direction changes.
    ///
    /// Strictly speaking, a whole paragraph should be looked at, but the only
    /// thing it can change is where numbers and punctuation at the start of a
    /// line belong to.
    fn reorder(&mut self, line: Vec<Fragment>, rtl: bool) -> Vec<Fragment> {
        // The text of the line, with characters that say what elements do.
        let mut text = String::new();
        let mut open: Vec<(NodeId, &str)> = Vec::new();
        let mut places = Vec::with_capacity(line.len());
        for f in &line {
            let around = self.embeddings(f.node);
            let same = open.iter().zip(&around).take_while(|(a, (b, ..))| a.0 == *b).count();
            open.drain(same..).rev().for_each(|(_, end)| text += end);
            let space = text.len();
            if f.space > 0.0 {
                text.push(' ');
            }
            for (node, start, end) in around.into_iter().skip(same) {
                text += start;
                open.push((node, end));
            }
            let start = text.len();
            match f.content {
                Content::Item(ItemKind::Text { text: Text::Document(span), .. }) => text += self.doc.str(span),
                Content::Item(ItemKind::Text { text: Text::Static(name), .. }) => text += name,
                _ => text.push('\u{fffc}'),
            }
            places.push((space, start..text.len()));
        }
        let levels = bidi::levels(&text, rtl);

        // What is next to each other, including empty space.
        let mut parts: Vec<(Level, f32, Option<Fragment>)> = Vec::with_capacity(line.len());
        for (f, (space, range)) in line.into_iter().zip(places) {
            let first = levels[range.start];
            let joined = parts.last_mut().filter(|(level, _, last)| {
                let is_near = last.as_ref().filter(|last| last.node == f.node).and_then(Fragment::text_span);
                let is_near = is_near.zip(f.text_span()).is_some_and(|(a, b)| b.start.wrapping_sub(a.end) <= 1);
                is_near && f.lead == 0.0 && *level == first && (f.space == 0.0 || levels[space] == first)
            });
            let is_joined = joined.is_some();
            if let Some((_, width, _)) = joined {
                *width += f.space;
            } else {
                let before = parts.last().map_or(first, |p| p.0);
                if f.space > 0.0 {
                    parts.push((levels[space], f.space, None));
                }
                if f.lead != 0.0 {
                    parts.push((before.min(first), f.lead, None));
                }
            }
            let Some(span) = f.text_span() else {
                parts.push((first, f.width, Some(f)));
                continue;
            };
            let style = self.styles.get(f.node);
            let is_whole = levels[range.clone()].iter().all(|l| *l == first);
            for (i, part) in bidi::same_level(&levels[range.clone()]).enumerate() {
                let level = levels[range.start + part.start];
                let part = Span { start: span.start + part.start as u32, end: span.start + part.end as u32 };
                let run = bidi::run(self.doc, f.node, part, style.face(), style.size, level.is_rtl());
                let part_width = if is_whole { f.width } else { self.fonts.run_width(run) };
                if i == 0
                    && is_joined
                    && let Some((_, width, Some(last))) = parts.last_mut()
                    && let Content::Item(ItemKind::Text { text: Text::Document(span), .. }) = &mut last.content
                {
                    *width += part_width;
                    span.end = part.end;
                } else {
                    let gap = if i == 0 { f.gap } else { Gap::None };
                    parts.push((level, part_width, Some(f.part(part, level.is_rtl(), gap))));
                }
            }
        }

        let levels: Vec<Level> = parts.iter().map(|p| p.0).collect();
        let mut lefts = vec![0.0; parts.len()];
        let mut x = 0.0;
        for i in bidi::visual_order(&levels) {
            lefts[i] = x;
            x += parts[i].1;
        }
        let placed = parts.into_iter().zip(lefts);
        placed.filter_map(|((_, width, f), x)| Some(Fragment { x, width, ..f? })).collect()
    }

    /// The inline elements around a node that have a direction of their own,
    /// from the outside, with the characters that do the same in plain text
    /// (CSS Writing Modes section 2.2).
    fn embeddings(&self, node: NodeId) -> Vec<(NodeId, &'static str, &'static str)> {
        let mut found = Vec::new();
        for id in self.doc.ancestors(node).filter(|id| *id != node) {
            let style = self.styles.get(id);
            if style.display != Display::Inline {
                break;
            }
            let characters = match (style.embedding, style.rtl) {
                (Embedding::None, _) => continue,
                (Embedding::Embed, false) => ("\u{202a}", "\u{202c}"),
                (Embedding::Embed, true) => ("\u{202b}", "\u{202c}"),
                (Embedding::Isolate, false) => ("\u{2066}", "\u{2069}"),
                (Embedding::Isolate, true) => ("\u{2067}", "\u{2069}"),
                (Embedding::Override, false) => ("\u{2066}\u{202d}", "\u{202c}\u{2069}"),
                (Embedding::Override, true) => ("\u{2067}\u{202e}", "\u{202c}\u{2069}"),
            };
            found.push((id, characters.0, characters.1));
        }
        found.reverse();
        found
    }

    /// Joins words of the same text node on one line into one item.
    fn extend_last(&mut self, first: usize, node: NodeId, kind: ItemKind, right: f32) -> bool {
        let items = &mut self.out.items[first..];
        let count = items.len();
        if let Some(last) = items.last_mut()
            && last.node == node
            && let ItemKind::Text { text: Text::Document(a), .. } = &mut last.kind
            && let ItemKind::Text { text: Text::Document(b), .. } = kind
            && b.start - a.end <= 1
        {
            a.end = b.end;
            last.rect.w = right - last.rect.x;
            let width = last.rect.w;
            // Its background comes right before it.
            if count >= 2
                && let background = &mut items[count - 2]
                && background.node == node
                && matches!(background.kind, ItemKind::Fill(_))
            {
                background.rect.w = width;
            }
            return true;
        }
        false
    }
}

/// Finds the places of fragments that go from left to right.
fn place_in_order(line: &mut [Fragment]) {
    let mut right = 0.0;
    for f in line {
        f.x = right + f.space + f.lead;
        right = f.x + f.width;
    }
}

fn text_kind(text: Text, style: &Style) -> ItemKind {
    let Style { size, color, underline, strike, .. } = *style;
    ItemKind::Text { text, size, color, face: style.face(), rtl: style.rtl, underline, strike }
}

fn text_rect(x: f32, baseline: f32, width: f32, size: f32) -> Rect {
    Rect::new(x, baseline - ASCENT * size, width, (ASCENT + DESCENT) * size)
}

/// Chinese and Japanese can be broken between any two characters.
pub fn breaks_anywhere(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}
