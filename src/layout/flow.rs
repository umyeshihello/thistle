//! Filling a column with lines of inline content, around floats.

use super::{Gap, Item, ItemKind, Layouter, Mark, Text, shift_items};
use crate::canvas::{Color, Rect, TRANSPARENT};
use crate::dom::{NodeId, Span};
use crate::font::{ASCENT, DESCENT, Face};
use crate::form::{self, Control};
use crate::style::{Align, Display, Marker, Position, Side, Style, Vertical};

/// A piece of a line that is never broken up.
struct Fragment {
    node: NodeId,
    content: Content,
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
            align: Align::Left,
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
        for child in doc.children(id) {
            match doc.text_span(child) {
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
        self.add_anchor(id, flow.next_y());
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
        let side = |i: usize| style.margin[i].map_or(0.0, |m| m.of(flow.width)) + style.frame(i, flow.width);
        let (before, after) = (side(3), side(1));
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
        if let Some(control) = form::control(self.doc, id) {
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
                (Text::Number(number), self.fonts.width(Face::Regular, style.size, &format!("{number}. ")))
            }
            _ if self.doc.tag(id) == "summary" => {
                let is_open = self.doc.parent(id).is_some_and(|p| self.doc.attr(p, "open").is_some());
                let arrow = if is_open { "▾" } else { "▸" };
                (Text::Static(arrow), self.fonts.width(Face::Regular, style.size, "▸ "))
            }
            _ => (Text::Static("•"), self.fonts.width(Face::Regular, style.size, "• ")),
        };
        let plain = Style { bold: false, italic: false, mono: false, ..style.clone() };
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
        let width = self.fonts.width(style.face(), style.size, text);
        if width <= flow.width || !style.wrap {
            self.place_text(flow, id, Text::Document(span), width, style);
            return;
        }
        // Too long for any line, so break it between characters.
        let (mut start, mut width) = (span.start, 0.0);
        for (i, c) in text.char_indices() {
            let advance = self.fonts.advance(style.face(), c) * style.size;
            let end = span.start + i as u32;
            if width + advance > flow.width && end > start {
                self.place_text(flow, id, Text::Document(Span { start, end }), width, style);
                flow.can_break = true;
                (start, width) = (end, 0.0);
            }
            width += advance;
        }
        self.place_text(flow, id, Text::Document(Span { start, end: span.end }), width, style);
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
        let mut x = flow.line_left
            + match flow.align {
                Align::Left => 0.0,
                Align::Center | Align::CenterAll => free / 2.0,
                Align::Right => free,
            };
        if let Some((node, kind, width)) = flow.marker.take() {
            let size = if let ItemKind::Text { size, .. } = kind { size } else { 0.0 };
            self.push(text_rect(flow.line_left - width, baseline, width, size), node, kind, Gap::None);
        }
        let first = self.out.items.len();
        for f in flow.line.drain(..) {
            x += f.space + f.lead;
            let left = x;
            x += f.width;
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
            if f.lead == 0.0 && self.extend_last(first, f.node, kind, x) {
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

fn text_kind(text: Text, style: &Style) -> ItemKind {
    let Style { size, color, underline, strike, .. } = *style;
    ItemKind::Text { text, size, color, face: style.face(), underline, strike }
}

fn text_rect(x: f32, baseline: f32, width: f32, size: f32) -> Rect {
    Rect::new(x, baseline - ASCENT * size, width, (ASCENT + DESCENT) * size)
}

/// Chinese and Japanese can be broken between any two characters.
pub fn breaks_anywhere(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}
