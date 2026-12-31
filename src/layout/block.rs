//! Boxes with margins, borders and padding: in the flow, floating, and
//! positioned.

use super::flow::{Float, Flow};
use super::{Container, Gap, ItemKind, Layouter, Mark};
use crate::canvas::{Rect, TRANSPARENT};
use crate::dom::NodeId;
use crate::form;
use crate::style::{Align, Display, Length, Position, Side, Style};

impl Layouter<'_> {
    /// Lays out a block below the previous content.
    pub(super) fn block(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        self.finish_line(flow);
        let container = flow.width;
        let margin = |side: usize| style.margin[side].map(|m| m.of(container));
        flow.add_margin(margin(0).unwrap_or(0.0));
        let cleared = flow.floats_bottom(style.clear);
        if cleared > flow.next_y() {
            flow.apply_margin();
            flow.y = cleared;
        }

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
            (None, Some(_)) => self.auto_width(id, style, available - margins, container),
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

        let from = self.mark();
        if is_separate {
            flow.apply_margin();
            flow.y += self.place_box(id, style, (x, flow.y), width, container);
        } else {
            self.block_in_flow(flow, id, style, x, width);
        }
        flow.add_margin(margin(2).unwrap_or(0.0));
        if style.position == Position::Relative {
            self.shift_relative(from, style, container);
        }
    }

    /// Lays out a block whose margins and floats interact with those outside.
    fn block_in_flow(&mut self, flow: &mut Flow, id: NodeId, style: &Style, x: f32, width: f32) {
        let container = flow.width;
        let outside = self.mark();
        self.add_anchor(id, 0.0);
        let start = self.begin_box(id, style);
        let (above, below) = (style.frame(0, container), style.frame(2, container));
        let is_fixed = |height: Option<Length>| height.and_then(Length::fixed).is_some_and(|h| h > 0.0);
        let has_height = is_fixed(style.height) || is_fixed(style.min_height);
        // Nothing separates the margin at the top from that of the first
        // child without a border or padding. Then the top is not known yet.
        let index = flow.tops.len();
        flow.open_tops.push(index);
        flow.tops.push(flow.next_y());
        if above > 0.0 || has_height {
            flow.apply_margin();
        }
        flow.y += above;

        let before = (flow.left, flow.width, flow.strut, flow.rtl);
        flow.left = x + style.frame(3, container);
        flow.width = (width - style.frame_width(container)).max(1.0);
        (flow.strut, flow.rtl) = (style.line_extent(), style.rtl);
        let is_container = self.enter_container(style, x, flow.next_y() - style.padding[0].of(container), width);
        self.contents(flow, id);
        self.finish_line(flow);
        (flow.left, flow.width, flow.strut, flow.rtl) = before;

        if below > 0.0 || has_height {
            flow.apply_margin();
        }
        let is_empty = flow.open_tops.contains(&index);
        flow.open_tops.retain(|i| *i != index);
        let top = if is_empty { flow.y } else { flow.tops[index] };
        flow.tops.truncate(index);
        let height = style.outer_height(flow.y - top - above, container);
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
    /// affect anything outside, and returns its height. The position and width
    /// include border and padding, but not margins.
    pub(super) fn place_box(
        &mut self,
        id: NodeId,
        style: &Style,
        (x, y): (f32, f32),
        width: f32,
        container: f32,
    ) -> f32 {
        let outside = self.mark();
        self.add_anchor(id, y);
        if form::control(self.doc, id).is_some() {
            let mut flow = Flow::new(x, y, width);
            self.contents(&mut flow, id);
            self.finish_flow(&mut flow);
            return flow.y - y;
        }
        if let Some(image) = self.image(id) {
            return self.place_image(id, style, image, (x, y), width, container);
        }
        let start = self.begin_box(id, style);
        let from = self.mark();
        let top = y + style.frame(0, container);
        let left = x + style.frame(3, container);
        let mut flow = Flow::new(left, top, width - style.frame_width(container));
        (flow.strut, flow.rtl) = (style.line_extent(), style.rtl);
        let is_container = self.enter_container(style, x, y + style.border(0), width);
        match style.display {
            Display::Flex | Display::InlineFlex => self.flex(&mut flow, id, style),
            Display::Table | Display::InlineTable => self.table(&mut flow, id, style),
            _ => self.contents(&mut flow, id),
        }
        self.finish_flow(&mut flow);
        let height = style.outer_height(flow.y - top, container);
        self.end_box(start, id, style, Rect::new(x, y, width, height));
        if is_container {
            self.leave_container(height - style.border(0) - style.border(2));
        }
        if style.clip {
            let (top, right, bottom, left) = (style.border(0), style.border(1), style.border(2), style.border(3));
            self.clip_since(from, Rect::new(x + left, y + top, width - left - right, height - top - bottom));
        }
        self.shift(outside, self.mark(), style.translate.0.of(width), style.translate.1.of(height));
        height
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
            None => self.auto_width(id, style, container - margins, container),
        };
        let width = self.clamp_width(id, style, width, container);
        // Floats never go above earlier ones.
        let above = flow.floats.last().map_or(f32::MIN, |f| f.top);
        let y = flow.next_y().max(above).max(flow.floats_bottom(style.clear));
        let y = flow.find_space(y, width + margins);
        let (left, right) = flow.band(y);
        let x = if side == Side::Left { left } else { right - width - margins };

        let start = self.out.items.len();
        let height = self.place_box(id, style, (x + margin(3), y + margin(0)), width, container);
        flow.floated.extend(self.out.items.drain(start..));
        let edge = if side == Side::Left { x + width + margins } else { x };
        flow.floats.push(Float { side, edge, top: y, bottom: y + margin(0) + height + margin(2) });
    }

    /// Lays out an element that takes no space in the flow.
    pub(super) fn absolute(&mut self, flow: &Flow, id: NodeId, style: &Style) {
        let parent = &self.containers[self.containers.len() - 1];
        let (parent_x, parent_y) = (parent.x, parent.y);
        let container = parent.width;
        let margin = |side: usize| style.margin[side].map_or(0.0, |m| m.of(container));
        let inset = |side: usize| style.inset[side].map(|i| i.of(container));
        let (left, right) = (inset(3), inset(1));
        let width = match (style.width, left, right) {
            (Some(width), ..) => style.outer_width(width, container),
            (None, Some(left), Some(right)) if self.image(id).is_none() => {
                container - left - right - margin(1) - margin(3)
            }
            _ => self.auto_width(id, style, container, container),
        };
        let width = self.clamp_width(id, style, width, container).max(0.0);
        let x = match (left, right) {
            (Some(left), Some(right)) if style.margin[1].is_none() && style.margin[3].is_none() => {
                parent_x + left + (container - left - right - width) / 2.0
            }
            // With both and a width, the direction decides which one counts.
            (Some(left), right) if right.is_none() || !flow.rtl => parent_x + left + margin(3),
            (_, Some(right)) => parent_x + container - right - width - margin(1),
            _ if flow.rtl => flow.left + flow.width - width - margin(1),
            _ => flow.left + margin(3),
        };
        let top = style.inset[0];
        let y = match (top, style.inset[2]) {
            (Some(top), _) => parent_y + top.pixels,
            (None, Some(_)) => parent_y,
            (None, None) => flow.next_y(),
        };

        let from = self.mark();
        let height = self.place_box(id, style, (x, y + margin(0)), width, container);
        // Positioned elements inside this one go on top of it.
        let inner = self.overlays.split_off(from.overlays);
        self.overlays.extend(self.out.items.drain(from.items..));
        self.overlays.extend(inner);
        if style.behind {
            self.overlays[from.overlays..].iter_mut().for_each(|item| item.behind = true);
        }
        // The rest depends on the height of the container, which may only be
        // known at its end.
        let offset = match (top, style.inset[2]) {
            (Some(top), _) => Length { pixels: 0.0, ..top },
            (None, Some(bottom)) => {
                let below = bottom.pixels + height + margin(0) + margin(2);
                Length { pixels: -below, fraction: 1.0 - bottom.fraction }
            }
            (None, None) => return,
        };
        let to = self.mark();
        if let Some(container) = self.containers.last_mut().filter(|_| offset != Length::ZERO) {
            container.waiting.push((from, to, offset));
        }
    }

    /// Ends the innermost container, now that its height is known.
    pub(super) fn leave_container(&mut self, height: f32) {
        for (from, to, offset) in self.containers.pop().map(|c| c.waiting).unwrap_or_default() {
            // Its items are all overlays by now.
            let (from, to) = (Mark { items: 0, ..from }, Mark { items: 0, ..to });
            self.shift(from, to, 0.0, offset.of(height));
        }
    }

    /// Makes a positioned box the reference for offsets inside it.
    fn enter_container(&mut self, style: &Style, x: f32, y: f32, width: f32) -> bool {
        let is_container = style.position != Position::Static;
        if is_container {
            let width = width - style.border(1) - style.border(3);
            self.containers.push(Container { x: x + style.border(3), y, width, waiting: Vec::new() });
        }
        is_container
    }

    /// Moves what was added since a mark by the offsets of the element.
    pub(super) fn shift_relative(&mut self, from: Mark, style: &Style, container: f32) {
        let inset = |side: usize| style.inset[side].map(|i| i.of(container));
        let dx = inset(3).or(inset(1).map(|right| -right)).unwrap_or(0.0);
        let dy = inset(0).or(inset(2).map(|bottom| -bottom)).unwrap_or(0.0);
        self.shift(from, self.mark(), dx, dy);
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
        if form::control(self.doc, id).is_some() { Vec::new() } else { decorations(style, rect) }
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
/// the rectangle.
fn decorations(style: &Style, rect: Rect) -> Vec<(Rect, ItemKind)> {
    let mut items = Vec::new();
    if style.is_hidden() {
        return items;
    }
    if style.background != TRANSPARENT && style.mask.is_none() {
        items.push((rect, ItemKind::Fill(style.background)));
    }
    if style.image.is_some() || style.mask.is_some() {
        items.push((rect, ItemKind::Image(0)));
    }
    let widths = [0, 1, 2, 3].map(|side| style.border(side));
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
