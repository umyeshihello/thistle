//! Filling a column with lines of inline content, around floats.

use super::inline::{InlineBoxes, PlacedLine, Static};
use super::{Gap, Item, ItemKind, Layouter, Mark, Text, shift_items};
use crate::bidi;
use crate::canvas::Rect;
use crate::dom::{NodeId, Span};
use crate::font::{Context, Face, Metrics, Run, spaces, split_directions};
use crate::form::{self, Control};
use crate::style::{Align, Display, Embedding, LineHeight, Marker, Position, Side, Space, Style, Vertical};
use unicode_bidi::Level;

/// Widths that are added up in different ways can differ by this much, and must
/// still count as equal.
pub(super) const TOLERANCE: f32 = 0.1;

/// A piece of a line that is never broken up.
pub(super) struct Fragment {
    node: NodeId,
    content: Content,
    /// What the element around it is part of, see `stack`.
    layer: u16,
    /// Relative to the start of the line, once that is complete.
    pub x: f32,
    pub width: f32,
    /// Width of the space before it, which disappears at the start of a line.
    pub space: f32,
    /// Margins, borders and padding of inline elements that start before it,
    /// and of those that end after it.
    pub lead: f32,
    pub trail: f32,
    gap: Gap,
    /// Whether a line can be broken before it.
    can_break: bool,
    /// Extent above and below the baseline.
    ascent: f32,
    descent: f32,
    /// How far its own baseline is above that of the line.
    raise: f32,
    hidden: bool,
}

pub(super) enum Content {
    /// Keeps a place for the box of an empty inline element.
    Nothing,
    Item(ItemKind),
    /// An inline block that has been laid out at the origin.
    Box {
        items: Vec<Item>,
        from: Mark,
        to: Mark,
    },
}

impl Fragment {
    /// A part of its text.
    fn part(&self, span: Span, is_rtl: bool, gap: Gap) -> Fragment {
        let mut content = Content::Nothing;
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
        self.space + self.lead + self.width + self.trail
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
    /// What percentages of heights refer to. `None` if it is not known yet.
    pub height: Option<f32>,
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
    /// Floats that came up in the middle of a line, and go below it, with
    /// their layers.
    waiting: Vec<(NodeId, u16)>,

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
    pub(super) space: Option<f32>,
    gap: Gap,
    can_break: bool,
    /// For the next fragment.
    pub(super) lead: f32,
    pub(super) boxes: InlineBoxes,
    /// Positioned elements that go somewhere on the current line.
    pub(super) statics: Vec<Static>,
    /// A list marker waiting for the first line of its item, with its width and
    /// its layer.
    marker: Option<(NodeId, ItemKind, f32, u16)>,
}

impl Flow {
    pub fn new(left: f32, y: f32, width: f32) -> Flow {
        Flow {
            left,
            width: width.max(1.0),
            height: None,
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
            boxes: InlineBoxes::default(),
            statics: Vec::new(),
            marker: None,
        }
    }

    /// The containing block of what is in the column.
    pub fn space(&self) -> Space {
        Space { width: self.width, height: self.height }
    }

    /// The left side of something in a column that is turned around.
    pub fn mirrored(&self, x: f32, width: f32) -> f32 {
        2.0 * self.left + self.width - x - width
    }

    pub fn add_margin(&mut self, margin: f32) {
        self.margin = (self.margin.0.max(margin), self.margin.1.min(margin));
    }

    /// Adds the margin above a block, unless it has to go below floats, which
    /// counts instead (CSS 2 section 9.5.2).
    pub fn add_margin_or_clear(&mut self, margin: f32, clear: (bool, bool)) {
        let before = self.margin;
        self.add_margin(margin);
        let cleared = self.floats_bottom(clear);
        if cleared > self.next_y() {
            self.margin = before;
            self.apply_margin();
            self.y = cleared;
        }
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
            if right - left + TOLERANCE >= width || right - left >= self.width {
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

    pub(super) fn line_len(&self) -> usize {
        self.line.len()
    }

    pub(super) fn last_fragment(&mut self) -> Option<&mut Fragment> {
        self.line.last_mut()
    }

    /// Whether whitespace shows after what is on the line, and not only next to
    /// another space (CSS Text Level 3, section 4.1.1).
    fn has_room_for_space(&self) -> bool {
        for fragment in self.line.iter().rev() {
            if !matches!(fragment.content, Content::Nothing) {
                return true;
            }
            if fragment.space > 0.0 {
                break;
            }
        }
        false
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
                flow.waiting.push((id, self.layer));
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
        let (from, layer) = (self.mark(), self.layer);
        let is_relative = style.position == Position::Relative;
        if is_relative {
            self.enter_layer(id, style.z_index);
        }
        self.add_anchor(id, flow.next_y());
        if style.has_box {
            self.inline_box(flow, id, style);
        } else {
            self.children(flow, id);
        }
        if is_relative {
            self.leave_relative(layer, from, style, flow.space());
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
                        let extent = self.line_extent(style);
                        self.place_text(flow, id, Text::Static("[image]"), width, extent, style);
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
        flow.marker = Some((id, text_kind(text, &plain), width, self.layer));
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
        let extent = self.line_extent(style);
        let mut start = span.start;
        for (i, line) in self.doc.str(span).split('\n').enumerate() {
            if i > 0 {
                self.line_break(flow, style);
            }
            let end = start + line.len() as u32;
            if style.keep_spaces {
                for part in line.split_inclusive(' ') {
                    let part_end = start + part.len() as u32;
                    self.word(flow, id, Span { start, end: part_end }, extent, style);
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
        let text = self.doc.str(span);
        let is_blank = text.bytes().all(|b| b.is_ascii_whitespace());
        let extent = if is_blank { (0.0, 0.0) } else { self.line_extent(style) };
        let mut start = 0;
        for (i, c) in text.char_indices() {
            let end = i + c.len_utf8();
            if c.is_ascii_whitespace() {
                self.word(flow, id, at(start, i), extent, style);
                flow.space = Some(self.fonts.advance(style.face(), ' ') * style.size);
                flow.can_break |= style.wrap;
                start = end;
            } else if breaks_anywhere(c) && style.wrap {
                self.word(flow, id, at(start, i), extent, style);
                flow.can_break = true;
                self.word(flow, id, at(i, end), extent, style);
                flow.can_break = true;
                start = end;
            }
        }
        self.word(flow, id, at(start, text.len()), extent, style);
    }

    /// `extent` is that of a line of its element.
    fn word(&mut self, flow: &mut Flow, id: NodeId, span: Span, extent: (f32, f32), style: &Style) {
        if span.start == span.end {
            return;
        }
        let text = self.doc.str(span);
        let width = self.text_width(id, span, style);
        if width <= flow.width + TOLERANCE || !style.wrap {
            self.place_text(flow, id, Text::Document(span), width, extent, style);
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
                self.place_text(flow, id, Text::Document(Span { start, end }), width, extent, style);
                flow.can_break = true;
                (start, width) = (end, 0.0);
            }
            width += advance;
        }
        self.place_text(flow, id, Text::Document(Span { start, end: span.end }), width, extent, style);
    }

    /// The width of a part of a text node. Its letters can be joined to those
    /// next to it.
    pub(super) fn text_width(&mut self, id: NodeId, span: Span, style: &Style) -> f32 {
        let (doc, face, size) = (self.doc, style.face(), style.size);
        let text = doc.str(span);
        if text.is_ascii() {
            return self.fonts.run_width(Run {
                text,
                face,
                size,
                rtl: false,
                context: Context::default(),
                spacing: 0.0,
            });
        }
        let mut width = 0.0;
        for (part, rtl) in split_directions(text) {
            let part = Span { start: span.start + part.start as u32, end: span.start + part.end as u32 };
            width += self.fonts.run_width(bidi::run(doc, id, part, face, size, rtl));
        }
        width
    }

    fn place_text(
        &mut self,
        flow: &mut Flow,
        id: NodeId,
        text: Text,
        width: f32,
        mut extent: (f32, f32),
        style: &Style,
    ) {
        if style.line_height == LineHeight::Normal
            && let Text::Document(span) = text
            && (style.web_fonts > 0 || !self.doc.str(span).is_ascii())
        {
            extent = self.fonts.line_extent(style.face(), style.size, self.doc.str(span));
        }
        let fragment = self.fragment(id, Content::Item(text_kind(text, style)), width, extent, style);
        self.place(flow, fragment, style);
    }

    /// The least extent of a line above and below the baseline.
    pub(super) fn line_extent(&mut self, style: &Style) -> (f32, f32) {
        style.line_extent(self.fonts.metrics(style.face(), style.size))
    }

    pub(super) fn fragment(
        &self,
        node: NodeId,
        content: Content,
        width: f32,
        (ascent, descent): (f32, f32),
        style: &Style,
    ) -> Fragment {
        Fragment {
            node,
            content,
            layer: self.layer,
            x: 0.0,
            width,
            space: 0.0,
            lead: 0.0,
            trail: 0.0,
            gap: Gap::None,
            can_break: false,
            ascent: ascent + style.raise,
            descent: descent - style.raise,
            raise: style.raise,
            hidden: style.is_hidden(),
        }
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
            self.fragment(id, content, width.min(flow.width), extent, &Style { raise: 0.0, ..style.clone() });
        self.place(flow, fragment, style);
        flow.can_break = true;
    }

    fn inline_block(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let container = flow.width;
        let margin = |side: usize| style.margin[side].map_or(0.0, |m| m.of(container));
        let margins = margin(1) + margin(3);
        let width = match style.width {
            Some(width) => style.outer_width(width, container),
            None => self.auto_width(id, style, container - margins, flow.space()),
        };
        let width = self.clamp_width(id, style, width, container);
        let from = self.mark();
        self.baseline = None;
        let height = self.place_box(id, style, (margin(3), 0.0), width, flow.space(), None);
        let to = self.mark();
        let items = self.out.items.split_off(from.items);
        // The baseline is that of the last line, or the bottom without one.
        let baseline = self.baseline.take().filter(|_| !style.clip).unwrap_or(height);
        let extent = (baseline + margin(0), height - baseline + margin(2));
        let raise = match style.vertical {
            Vertical::Top => style.raise,
            // The middle goes to that of lowercase letters.
            Vertical::Middle => (extent.1 - extent.0) / 2.0 + 0.25 * style.size,
            Vertical::Bottom => extent.1 - self.fonts.metrics(style.face(), style.size).descent,
        };
        let content = Content::Box { items, from, to };
        let fragment = self.fragment(id, content, width + margins, extent, &Style { raise, ..style.clone() });
        flow.can_break |= style.wrap && !flow.is_line_empty();
        self.place(flow, fragment, style);
        flow.can_break = style.wrap;
    }

    // Lines

    /// Adds a fragment to the current line, starting a new one when it is full.
    pub(super) fn place(&mut self, flow: &mut Flow, mut fragment: Fragment, style: &Style) {
        let mut space = flow.space.take();
        if space.is_some() && !flow.has_room_for_space() {
            space = Some(0.0);
        }
        fragment.can_break = std::mem::take(&mut flow.can_break);
        fragment.space = space.unwrap_or(0.0);
        fragment.lead = std::mem::take(&mut flow.lead);
        fragment.gap = std::mem::take(&mut flow.gap).max(if space.is_some() { Gap::Space } else { Gap::None });
        if !flow.line.is_empty() && flow.line_width + fragment.total_width() > flow.line_limit + TOLERANCE {
            if fragment.can_break {
                self.wrap_line(flow, true);
            } else {
                // "link" and "," are separate fragments but must stay together,
                // so the break has to go before earlier fragments.
                self.break_earlier(flow);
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

    /// Breaks the line at the last place inside of it where that is possible.
    fn break_earlier(&mut self, flow: &mut Flow) {
        let last_break = flow.line.iter().rposition(|f| f.can_break).filter(|i| *i > 0);
        let Some(index) = last_break else { return };
        let mut tail = flow.line.split_off(index);
        self.wrap_line(flow, true);
        tail[0].space = 0.0;
        let width = tail.iter().map(Fragment::total_width).sum();
        flow.start_line(width);
        (flow.line, flow.line_width) = (tail, width);
    }

    /// Makes room for the end of an inline element after the last fragment.
    pub(super) fn widen_line(&mut self, flow: &mut Flow, by: f32) {
        flow.line_width += by;
        if flow.line_width > flow.line_limit + TOLERANCE {
            let (space, can_break) = (flow.space, flow.can_break);
            self.break_earlier(flow);
            (flow.space, flow.can_break) = (space, can_break);
        }
    }

    /// Handles `<br>` and line breaks in preformatted text.
    fn line_break(&mut self, flow: &mut Flow, style: &Style) {
        if flow.line.is_empty() {
            flow.apply_margin();
            let (ascent, descent) = self.line_extent(style);
            self.place_lonely_statics(flow);
            flow.y += ascent + descent;
        }
        self.wrap_line(flow, false);
        flow.gap = Gap::Lines(if let Gap::Lines(n) = flow.gap { n.saturating_add(1) } else { 1 });
    }

    /// Ends the line at the edge of a block.
    pub(super) fn finish_line(&mut self, flow: &mut Flow) {
        self.wrap_line(flow, false);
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

    /// Turns the current line, if there is one, into items. `is_full` is
    /// whether the text goes on in the next line.
    fn wrap_line(&mut self, flow: &mut Flow, is_full: bool) {
        flow.space = None;
        flow.can_break = false;
        if flow.line.is_empty() {
            self.place_lonely_statics(flow);
        } else {
            self.emit_line(flow, is_full);
        }
        for (id, layer) in std::mem::take(&mut flow.waiting) {
            let style = self.styles.get(id);
            let layer = std::mem::replace(&mut self.layer, layer);
            self.float(flow, id, style, style.float.unwrap_or(Side::Left));
            self.layer = layer;
        }
    }

    fn emit_line(&mut self, flow: &mut Flow, is_full: bool) {
        flow.apply_margin();
        let ascent = flow.line.iter().map(|f| f.ascent).fold(flow.strut.0, f32::max);
        let descent = flow.line.iter().map(|f| f.descent).fold(flow.strut.1, f32::max);
        let baseline = flow.y + ascent;
        self.baseline = Some(baseline);
        let mut free = (flow.line_limit - flow.line_width).max(0.0);
        let is_justified = is_full && flow.align == Align::Justify && self.justify(&mut flow.line, free);
        if is_justified {
            flow.line_width += std::mem::take(&mut free);
        }
        let start = flow.line_left + flow.align.offset(flow.rtl, free);
        if let Some((node, kind, width, layer)) = flow.marker.take() {
            let ItemKind::Text { size, .. } = kind else { unreachable!("markers are text") };
            let x = if flow.rtl {
                flow.line_left + flow.line_limit + self.fonts.advance(Face::REGULAR, ' ') * size
            } else {
                flow.line_left - width
            };
            let font = self.fonts.metrics(Face::REGULAR, size);
            let layer = std::mem::replace(&mut self.layer, layer);
            self.push(text_rect(x, baseline, width, font), node, kind, Gap::None);
            self.layer = layer;
        }
        let count = flow.line.len();
        let mut origins = Vec::new();
        let is_mixed = flow.rtl || flow.line.iter().any(|f| self.has_rtl(f));
        if is_mixed {
            (flow.line, origins) = self.reorder(std::mem::take(&mut flow.line), flow.rtl, &flow.boxes);
        } else {
            place_in_order(&mut flow.line);
        }
        let mut fragments = std::mem::take(&mut flow.line);
        let line = PlacedLine {
            fragments: &fragments,
            origins: &origins,
            count,
            left: start,
            top: flow.y,
            baseline,
            bottom: flow.y + ascent + descent,
            width: flow.line_width,
        };
        self.place_statics(flow, &line);
        self.draw_inline_boxes(flow, &line);
        let first = self.out.items.len();
        let outer_layer = self.layer;
        for f in fragments.drain(..) {
            self.layer = f.layer;
            let left = start + f.x;
            let kind = match f.content {
                Content::Box { mut items, from, to } => {
                    let dy = baseline - f.ascent;
                    let dy = dy + self.styles.get(f.node).margin[0].map_or(0.0, |m| m.of(flow.width));
                    // The items were taken out, the rest is still in place.
                    self.shift_rest(from, to, left, dy);
                    shift_items(&mut items, left, dy);
                    if let Some(item) = items.iter_mut().find(|i| i.gap != Gap::None) {
                        item.gap = f.gap;
                    }
                    self.out.items.append(&mut items);
                    continue;
                }
                Content::Nothing => continue,
                Content::Item(kind) => kind,
            };
            if f.hidden {
                continue;
            }
            if !is_mixed && f.lead == 0.0 && self.extend_last(first, f.node, kind, left + f.width) {
                continue;
            }
            let (rect, kind) = match kind {
                ItemKind::Text { text, size, color, face, rtl, underline, strike, .. } => {
                    let rect = text_rect(left, baseline - f.raise, f.width, self.fonts.metrics(face, size));
                    let justified = is_justified;
                    (rect, ItemKind::Text { text, size, color, face, rtl, underline, strike, justified })
                }
                _ => (Rect::new(left, baseline - f.ascent, f.width, f.ascent + f.descent), kind),
            };
            self.push(rect, f.node, kind, f.gap);
        }
        self.layer = outer_layer;
        // Keeps its memory for the next line.
        flow.line = fragments;
        flow.line_width = 0.0;
        flow.y += ascent + descent;
    }

    /// Shares free space between the spaces of a line (CSS Text Level 3,
    /// section 6.4). Returns whether there are any.
    fn justify(&self, line: &mut [Fragment], free: f32) -> bool {
        let text = |f: &Fragment| f.text_span().map_or("", |span| self.doc.str(span));
        let inside = |f: &Fragment| spaces(text(f));
        // What is before a tab must not move.
        if line.iter().any(|f| text(f).contains('\t')) {
            return false;
        }
        let count: usize = line.iter().map(|f| usize::from(f.space > 0.0) + inside(f)).sum();
        if count == 0 || free <= 0.0 {
            return false;
        }
        let each = free / count as f32;
        for f in line {
            f.width += each * inside(f) as f32;
            if f.space > 0.0 {
                f.space += each;
            }
        }
        true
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
    ///
    /// Also returns which fragment each of them was part of.
    fn reorder(&mut self, line: Vec<Fragment>, rtl: bool, boxes: &InlineBoxes) -> (Vec<Fragment>, Vec<usize>) {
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
        let firsts: Vec<Level> = places.iter().map(|(_, range)| levels[range.start]).collect();
        let edges = self.turn_edges(&firsts, boxes);

        // What is next to each other, including empty space.
        let mut parts: Vec<(Level, f32, Option<Fragment>)> = Vec::with_capacity(line.len());
        let mut origins = Vec::with_capacity(line.len());
        for (index, (f, (space, range))) in line.into_iter().zip(&places).enumerate() {
            let (first, space) = (levels[range.start], *space);
            let joined = parts.last_mut().filter(|(level, _, last)| {
                let is_near = last.as_ref().filter(|last| last.node == f.node).and_then(Fragment::text_span);
                let is_near = is_near.zip(f.text_span()).is_some_and(|(a, b)| b.start.wrapping_sub(a.end) <= 1);
                is_near && f.lead == 0.0 && *level == first && (f.space == 0.0 || levels[space] == first)
            });
            let is_joined = joined.is_some();
            if let Some((_, width, _)) = joined {
                *width += f.space;
            } else {
                if f.space > 0.0 {
                    parts.push((levels[space], f.space, None));
                }
                let lead = f.lead + edges[index].lead;
                if lead != 0.0 {
                    parts.push((edges[index].before, lead, None));
                }
            }
            let trail = f.trail + edges[index].trail;
            let Some(span) = f.text_span() else {
                origins.push(index);
                parts.push((first, f.width, Some(f)));
                if trail != 0.0 {
                    parts.push((edges[index].after, trail, None));
                }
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
                    last.trail = f.trail;
                } else {
                    let gap = if i == 0 { f.gap } else { Gap::None };
                    origins.push(index);
                    parts.push((level, part_width, Some(f.part(part, level.is_rtl(), gap))));
                }
            }
            if trail != 0.0 {
                parts.push((edges[index].after, trail, None));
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
        (placed.filter_map(|((_, width, f), x)| Some(Fragment { x, width, ..f? })).collect(), origins)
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
        if let Some(last) = self.out.items[first..].last_mut()
            && last.node == node
            && let ItemKind::Text { text: Text::Document(a), .. } = &mut last.kind
            && let ItemKind::Text { text: Text::Document(b), .. } = kind
            && b.start - a.end <= 1
        {
            a.end = b.end;
            last.rect.w = right - last.rect.x;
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
        right = f.x + f.width + f.trail;
    }
}

fn text_kind(text: Text, style: &Style) -> ItemKind {
    let Style { size, color, underline, strike, .. } = *style;
    ItemKind::Text { text, size, color, face: style.face(), rtl: style.rtl, underline, strike, justified: false }
}

fn text_rect(x: f32, baseline: f32, width: f32, font: Metrics) -> Rect {
    Rect::new(x, baseline - font.ascent, width, font.ascent + font.descent)
}

/// Chinese and Japanese can be broken between any two characters.
pub fn breaks_anywhere(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}
