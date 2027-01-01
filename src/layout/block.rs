//! Boxes with margins, borders and padding: in the flow, floating, and
//! positioned.

use super::flex::{Fills, Natural};
use super::flow::{Float, Flow};
use super::inline::Static;
use super::{Container, Gap, ItemKind, Layouter};
use crate::canvas::{Rect, TRANSPARENT};
use crate::dom::{NodeId, ROOT};
use crate::form;
use crate::style::{Align, Display, Length, Position, Side, Space, Style};

impl Layouter<'_> {
    /// Lays out a block below the previous content.
    pub(super) fn block(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        self.end_inline_boxes(flow);
        self.finish_line(flow);
        let container = flow.width;
        let margin = |side: usize| style.margin[side].map(|m| m.of(container));
        flow.add_margin_or_clear(margin(0).unwrap_or(0.0), style.clear);

        let is_table = style.display == Display::Table;
        let image = self.image(id);
        let is_separate =
            is_table || image.is_some() || style.display == Display::Flex || style.clip || style.flow_root;
        let margins = margin(1).unwrap_or(0.0) + margin(3).unwrap_or(0.0);
        let (mut left, mut available) = (flow.left, container);
        if is_separate && !flow.floats.is_empty() {
            // Such boxes go beside floats instead of behind them.
            let needed = match style.width {
                Some(width) => style.outer_width(width, container),
                None => self.extent(id).min.min(container - margins),
            };
            let y = flow.next_y();
            let found = flow.find_space(y, needed + margins);
            if found > y {
                flow.apply_margin();
                flow.y = found;
            }
            let (band_left, band_right) = flow.band(found);
            (left, available) = (band_left, band_right - band_left);
        }
        let width = match (style.width, image) {
            (Some(width), _) => style.outer_width(width, container),
            (None, Some(_)) => self.auto_width(id, style, available - margins, flow.space()),
            (None, None) if is_table => self.shrink_to_fit(id, available - margins),
            (None, None) => available - margins,
        };
        let width = self.clamp_width(id, style, width, container).max(0.0);
        let free = (available - margins - width).max(0.0);
        let centers = self.doc.parent(id).is_some_and(|p| self.styles.get(p).align == Align::CenterAll);
        let x = left
            + match (margin(3), margin(1)) {
                (None, None) => free / 2.0,
                (None, Some(_)) => free,
                (Some(before), _) if centers => before + free / 2.0,
                (Some(before), Some(_)) if flow.rtl => before + free,
                (Some(before), _) => before,
            };

        if is_separate {
            flow.apply_margin();
            flow.y += self.place_box(id, style, (x, flow.y), width, flow.space(), None);
        } else {
            let (from, layer, space) = (self.mark(), self.layer, flow.space());
            let fills = std::mem::take(&mut self.fills);
            let is_relative = style.position == Position::Relative;
            if is_relative {
                self.enter_layer(id, style.z_index);
            }
            self.block_in_flow(flow, id, style, x, width);
            if is_relative {
                self.leave_relative(layer, from, style, space);
            }
            self.fills = fills.max(Fills::of(style, space));
        }
        flow.add_margin(margin(2).unwrap_or(0.0));
    }

    /// Lays out a block whose margins and floats interact with those outside.
    fn block_in_flow(&mut self, flow: &mut Flow, id: NodeId, style: &Style, x: f32, width: f32) {
        let (container, space) = (flow.width, flow.space());
        let outside = self.mark();
        self.add_anchor(id, 0.0);
        let start = self.begin_box(id, style);
        let (above, below) = (style.frame(0, container), style.frame(2, container));
        let inner_height = style.definite_height(space).map(|h| (h - above - below).max(0.0));
        let has_height = inner_height.is_some_and(|h| h > 0.0) || style.height_limits(space).0 > above + below;
        // Nothing separates the margin at the top from that of the first
        // child without a border or padding. Then the top is not known yet.
        let index = flow.tops.len();
        flow.open_tops.push(index);
        flow.tops.push(flow.next_y());
        // The margins of the root element do not collapse with any others.
        let is_root = self.doc.parent(id) == Some(ROOT);
        if above > 0.0 || is_root {
            flow.apply_margin();
        }
        flow.y += above;

        let before = (flow.left, flow.width, flow.height, flow.strut, flow.rtl);
        // What is around the block has no background behind it.
        let boxes = self.leave_inline_boxes(flow);
        flow.left = x + style.frame(3, container);
        flow.width = (width - style.frame_width(container)).max(1.0);
        (flow.height, flow.strut, flow.rtl) = (inner_height, self.line_extent(style), style.rtl);
        let padding = style.padding[0].of(container) + style.padding[2].of(container);
        let padding_box = inner_height.map(|h| h + padding);
        let y = flow.next_y() - style.padding[0].of(container);
        let is_container = self.enter_container(style, x, y, width, padding_box);
        self.contents(flow, id);
        self.finish_line(flow);
        (flow.left, flow.width, flow.height, flow.strut, flow.rtl) = before;
        flow.boxes = boxes;

        if below > 0.0 || has_height || is_root {
            flow.apply_margin();
        }
        let is_empty = flow.open_tops.contains(&index);
        flow.open_tops.retain(|i| *i != index);
        let top = if is_empty { flow.y } else { flow.tops[index] };
        flow.tops.truncate(index);
        let height = style.outer_height(flow.y - top - above, space);
        flow.y = top + height;
        if let Some((_, y)) = self.out.anchors.get_mut(outside.anchors).filter(|(node, _)| *node == id) {
            *y = top;
        }
        self.end_box(start, id, style, Rect::new(x, top, width, height));
        if is_container {
            self.leave_container(height - style.border(0) - style.border(2));
        }
        self.shift(outside, self.mark(), style.translate.0.of(width), style.translate.1.of(height));
    }

    /// Lays out an element in a rectangle of its own, whose contents do not
    /// affect anything outside, and returns its height. The position and size
    /// include border and padding, but not margins. Without a `height`, it
    /// follows from the style and the contents.
    pub(super) fn place_box(
        &mut self,
        id: NodeId,
        style: &Style,
        at: (f32, f32),
        width: f32,
        space: Space,
        height: Option<f32>,
    ) -> f32 {
        let (from, layer) = (self.mark(), self.layer);
        let (fills, outgrown) = (std::mem::take(&mut self.fills), std::mem::take(&mut self.outgrown));
        let is_relative = style.position == Position::Relative;
        if is_relative {
            self.enter_layer(id, style.z_index);
        }
        let content;
        let (x, y) = at;
        self.add_anchor(id, y);
        let placed = if form::control(self.doc, id).is_some() {
            let mut flow = Flow::new(x, y, width);
            self.contents(&mut flow, id);
            self.finish_flow(&mut flow);
            content = flow.y - y;
            content
        } else if let Some(image) = self.image(id) {
            content = self.place_image(id, style, image, at, width, space, height);
            content
        } else {
            let placed;
            (placed, content) = self.place_contents(id, style, at, width, space, height);
            placed
        };
        if is_relative {
            self.leave_relative(layer, from, style, space);
        }
        self.last_box = Natural { width, height: placed, content, fills: self.fills };
        self.fills = fills.max(Fills::of(style, space));
        self.outgrown |= outgrown;
        placed
    }

    /// Returns the height of the box, and what it would be for its contents
    /// alone.
    fn place_contents(
        &mut self,
        id: NodeId,
        style: &Style,
        (x, y): (f32, f32),
        width: f32,
        space: Space,
        height: Option<f32>,
    ) -> (f32, f32) {
        let container = space.width;
        let outside = self.mark();
        let start = self.begin_box(id, style);
        let from = self.mark();
        let top = y + style.frame(0, container);
        let left = x + style.frame(3, container);
        let frame = style.frame_height(container);
        // Others decide about this height, or it is a percentage.
        let is_given = height.is_some() || style.has_relative_height();
        let height = height.or_else(|| style.definite_height(space));
        let borders = style.border(0) + style.border(2);
        let mut flow = Flow::new(left, top, width - style.frame_width(container));
        flow.height = height.map(|h| (h - frame).max(0.0));
        (flow.strut, flow.rtl) = (self.line_extent(style), style.rtl);
        let is_container = self.enter_container(style, x, y + style.border(0), width, height.map(|h| h - borders));
        let mut natural = None;
        match style.display {
            Display::Flex | Display::InlineFlex => {
                let limits = style.height_limits(space);
                natural = self.flex(&mut flow, id, style, (limits.0 - frame, limits.1 - frame));
            }
            Display::Table | Display::InlineTable => self.table(&mut flow, id, style),
            _ => self.contents(&mut flow, id),
        }
        self.finish_flow(&mut flow);
        let content = flow.y - top + frame;
        let mut height = height.unwrap_or_else(|| style.outer_height(flow.y - top, space));
        // Nothing inside of a page can be scrolled, so boxes that would need it
        // get as high as their contents, and so do those around them. Heights
        // in pixels are kept, as they are mostly meant for cutting things off.
        self.outgrown &= is_given;
        if is_given && (style.scrolls || self.outgrown) && content > height + 1.0 {
            height = content;
            self.outgrown = true;
        }
        self.end_box(start, id, style, Rect::new(x, y, width, height));
        if is_container {
            self.leave_container(height - borders);
        }
        // The overflow of the whole page is that of the window (CSS Overflow
        // Level 3, section 3.3).
        if style.clip && !self.outgrown && !matches!(self.doc.tag(id), "html" | "body") {
            let (top, right, bottom, left) = (style.border(0), style.border(1), style.border(2), style.border(3));
            self.clip_since(from, Rect::new(x + left, y + top, width - left - right, height - top - bottom));
        }
        self.shift(outside, self.mark(), style.translate.0.of(width), style.translate.1.of(height));
        (height, natural.map_or(content, |natural| natural + frame))
    }

    /// Applies the limits of a width. Tables also have to fit their contents,
    /// unless not even the container does.
    pub(super) fn clamp_width(&mut self, id: NodeId, style: &Style, width: f32, container: f32) -> f32 {
        let width = style.clamp_width(width, container);
        match style.display {
            Display::Table | Display::InlineTable => width.max(self.content_min(id, style).min(container)),
            _ => width,
        }
    }

    /// The width of a box that is as wide as its contents, if they fit.
    pub(super) fn shrink_to_fit(&mut self, id: NodeId, available: f32) -> f32 {
        self.extent(id).max.min(available).max(0.0)
    }

    pub(super) fn float(&mut self, flow: &mut Flow, id: NodeId, style: &Style, side: Side) {
        let container = flow.width;
        let margin = |side: usize| style.margin[side].map_or(0.0, |m| m.of(container));
        let margins = margin(1) + margin(3);
        let width = match style.width {
            Some(width) => style.outer_width(width, container),
            None => self.auto_width(id, style, container - margins, flow.space()),
        };
        let width = self.clamp_width(id, style, width, container);
        // Floats never go above earlier ones.
        let above = flow.floats.last().map_or(f32::MIN, |f| f.top);
        let y = flow.next_y().max(above).max(flow.floats_bottom(style.clear));
        let y = flow.find_space(y, width + margins);
        let (left, right) = flow.band(y);
        let x = if side == Side::Left { left } else { right - width - margins };

        let start = self.out.items.len();
        let height = self.place_box(id, style, (x + margin(3), y + margin(0)), width, flow.space(), None);
        flow.floated.extend(self.out.items.drain(start..));
        let edge = if side == Side::Left { x + width + margins } else { x };
        flow.floats.push(Float { side, edge, top: y, bottom: y + margin(0) + height + margin(2) });
    }

    /// Lays out an element that takes no space in the flow.
    pub(super) fn absolute(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let parent = &self.containers[self.containers.len() - 1];
        let (parent_x, parent_y) = (parent.x, parent.y);
        let space = Space { width: parent.width, height: parent.height };
        let container = space.width;
        let margin = |side: usize| style.margin[side].map_or(0.0, |m| m.of(container));
        let inset = |side: usize| style.inset[side].map(|i| i.of(container));
        let (left, right) = (inset(3), inset(1));
        let is_image = self.image(id).is_some();
        let width = match (style.width, left, right) {
            (Some(width), ..) => style.outer_width(width, container),
            (None, Some(left), Some(right)) if !is_image => container - left - right - margin(1) - margin(3),
            _ => self.auto_width(id, style, container, space),
        };
        let width = self.clamp_width(id, style, width, container).max(0.0);
        let (top, bottom) = (style.inset[0], style.inset[2]);
        // It fills the space between two offsets, if that is known by now.
        let height = match (style.height, top, bottom, space.height) {
            (None, Some(top), Some(bottom), Some(height)) if !is_image => {
                let (min, max) = style.height_limits(space);
                let height = height - top.of(height) - bottom.of(height) - margin(0) - margin(2);
                Some(height.min(max).max(min).max(style.frame_height(container)))
            }
            _ => None,
        };

        // Without offsets, it stays where it would have been. That can depend
        // on a line that is not complete.
        let needs = (left.is_none() && right.is_none(), top.is_none() && bottom.is_none());
        let waits = if style.was_inline { needs.0 || needs.1 } else { needs.1 && !flow.is_line_empty() };
        let x = match (left, right) {
            (Some(left), Some(right)) if style.margin[1].is_none() && style.margin[3].is_none() => {
                parent_x + left + (container - left - right - width) / 2.0
            }
            // With both and a width, the direction decides which one counts.
            (Some(left), right) if right.is_none() || !flow.rtl => parent_x + left + margin(3),
            (_, Some(right)) => parent_x + container - right - width - margin(1),
            _ if flow.rtl => {
                let edge = if style.was_inline { 0.0 } else { flow.left + flow.width };
                edge - width - margin(1)
            }
            _ => margin(3) + if style.was_inline { 0.0 } else { flow.left },
        };
        let y = match (top, bottom) {
            (Some(top), _) => parent_y + top.pixels,
            (None, Some(_)) => parent_y,
            (None, None) if waits => 0.0,
            (None, None) => flow.next_y(),
        };

        let (from, previous) = (self.mark(), self.layer);
        self.enter_layer(id, style.z_index);
        let height = self.place_box(id, style, (x, y + margin(0)), width, space, height);
        let (to, layer) = (self.mark(), std::mem::replace(&mut self.layer, previous));
        if layer == previous {
            return;
        }
        if waits {
            let index = flow.line_len();
            let distance = flow.lead + if index > 0 { flow.space.unwrap_or(0.0) } else { 0.0 };
            let align = self.doc.parent(id).map_or(Align::Start, |parent| self.styles.get(parent).align);
            let is_block = !style.was_inline;
            flow.statics.push(Static { layer, from, to, index, space: distance, align, needs, is_block });
        }
        // The rest depends on the height of the container, which may only be
        // known at its end.
        let offset = match (top, bottom) {
            (Some(top), _) => Length { pixels: 0.0, ..top },
            (None, Some(bottom)) => {
                let below = bottom.pixels + height + margin(0) + margin(2);
                Length { pixels: -below, fraction: 1.0 - bottom.fraction }
            }
            (None, None) => return,
        };
        if let Some(container) = self.containers.last_mut().filter(|_| offset != Length::ZERO) {
            container.waiting.push((layer, from, to, offset));
        }
    }

    /// Ends the innermost container, now that its height is known.
    pub(super) fn leave_container(&mut self, height: f32) {
        for (layer, from, to, offset) in self.containers.pop().map(|c| c.waiting).unwrap_or_default() {
            self.fills = self.fills.max(Fills::Size);
            self.move_layer(layer, from, to, 0.0, offset.of(height));
        }
    }

    /// Makes a positioned box the reference for offsets inside it. The height
    /// is that inside of the borders, if it is known.
    fn enter_container(&mut self, style: &Style, x: f32, y: f32, width: f32, height: Option<f32>) -> bool {
        let is_container = style.position != Position::Static;
        if is_container {
            let width = width - style.border(1) - style.border(3);
            self.containers.push(Container { x: x + style.border(3), y, width, height, waiting: Vec::new() });
        }
        is_container
    }

    // Backgrounds and borders. They come before the contents, although their
    // size is only known afterwards, so their place is reserved first.

    /// Reserves the items of a box and returns the index of the first.
    pub(super) fn begin_box(&mut self, id: NodeId, style: &Style) -> usize {
        let start = self.out.items.len();
        let decorations = self.decorations(id, style, Rect::default());
        for (rect, mut kind) in decorations {
            if let ItemKind::Image(_) = kind {
                kind = self.background_image(style).unwrap_or(ItemKind::Fill(TRANSPARENT));
            }
            self.push(rect, id, kind, Gap::None);
        }
        start
    }

    /// How many items `begin_box` reserves.
    pub(super) fn decoration_count(&self, id: NodeId, style: &Style) -> usize {
        self.decorations(id, style, Rect::default()).len()
    }

    fn decorations(&self, id: NodeId, style: &Style, rect: Rect) -> Vec<(Rect, ItemKind)> {
        // Form controls have a look of their own.
        if form::control(self.doc, id).is_some() { Vec::new() } else { decorations(style, rect, [true; 4]) }
    }

    /// Fills them in.
    pub(super) fn end_box(&mut self, start: usize, id: NodeId, style: &Style, rect: Rect) {
        for (i, (rect, kind)) in self.decorations(id, style, rect).into_iter().enumerate() {
            let item = &mut self.out.items[start + i];
            (item.rect, item.node) = (rect, id);
            // Images were chosen when the item was reserved.
            if !matches!(kind, ItemKind::Image(_)) {
                item.kind = kind;
            }
        }
    }
}

/// The background and borders of a box. The number of them does not depend on
/// the rectangle. `sides` are those that can have a border.
pub(super) fn decorations(style: &Style, rect: Rect, sides: [bool; 4]) -> Vec<(Rect, ItemKind)> {
    let mut items = Vec::new();
    if !style.has_box || style.is_hidden() {
        return items;
    }
    if style.background != TRANSPARENT && style.mask.is_none() {
        items.push((rect, ItemKind::Fill(style.background)));
    }
    if style.image.is_some() || style.mask.is_some() {
        items.push((rect, ItemKind::Image(0)));
    }
    let widths = [0, 1, 2, 3].map(|side| if sides[side] { style.border(side) } else { 0.0 });
    let colors = [0, 1, 2, 3].map(|side| style.border_color(side));
    if widths[0] > 0.0 && widths.iter().all(|w| *w == widths[0]) && colors.iter().all(|c| *c == colors[0]) {
        items.push((rect, ItemKind::Border { width: widths[0], color: colors[0] }));
        return items;
    }
    let Rect { x, y, w, h } = rect;
    let sides = [
        Rect::new(x, y, w, widths[0]),
        Rect::new(x + w - widths[1], y, widths[1], h),
        Rect::new(x, y + h - widths[2], w, widths[2]),
        Rect::new(x, y, widths[3], h),
    ];
    for (i, side) in sides.into_iter().enumerate() {
        if widths[i] > 0.0 && colors[i] != TRANSPARENT {
            items.push((side, ItemKind::Fill(colors[i])));
        }
    }
    items
}
