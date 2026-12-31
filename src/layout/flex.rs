//! Flexible boxes (CSS Flexible Box Layout Level 1). Rows can grow, shrink and
//! wrap. Columns stack their items at their natural height.

use super::flow::Flow;
use super::{Layouter, Mark};
use crate::canvas::Rect;
use crate::dom::NodeId;
use crate::style::{Align, Display, Distribute, Length, Style};

struct FlexItem<'a> {
    node: NodeId,
    /// Text directly inside the container has no style of its own.
    style: Option<&'a Style>,
    /// Left and right. `None` is `auto`, which takes up free space.
    margins: [Option<f32>; 2],
    /// Widths include border and padding, but not margins. This is the one
    /// before growing and shrinking.
    base: f32,
    width: f32,
    min: f32,
    max: f32,
    grow: f32,
    shrink: f32,
}

impl FlexItem<'_> {
    fn margins(&self) -> f32 {
        self.margins.iter().flatten().sum()
    }

    fn outer_width(&self) -> f32 {
        self.width + self.margins()
    }
}

impl<'a> Layouter<'a> {
    pub(super) fn flex(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let mut items = self.flex_items(flow, id, style);
        if style.reverse {
            items.reverse();
        }
        if style.column {
            self.flex_column(flow, &items, style);
            return;
        }
        let gap = style.gap.1.of(flow.width);
        let mut rest = &mut items[..];
        let mut is_first = true;
        while !rest.is_empty() {
            // Take as many items as fit, but at least one.
            let mut width = 0.0;
            let mut count = 0;
            for item in rest.iter() {
                let next = width + item.outer_width() + if count > 0 { gap } else { 0.0 };
                if style.wrap_items && count > 0 && next > flow.width {
                    break;
                }
                (width, count) = (next, count + 1);
            }
            let line;
            (line, rest) = rest.split_at_mut(count);
            if !std::mem::take(&mut is_first) {
                flow.y += style.gap.0.of(flow.width);
            }
            resolve_widths(line, flow.width - gap * (count - 1) as f32);
            self.flex_row(flow, line, gap, style);
        }
    }

    /// Measures the children and finds their widths before growing.
    fn flex_items(&mut self, flow: &Flow, id: NodeId, container: &Style) -> Vec<FlexItem<'a>> {
        let mut items = Vec::new();
        for node in self.doc.children(id) {
            let style = self.styles.get(node);
            if let Some(span) = self.doc.text_span(node) {
                if !self.doc.str(span).trim().is_empty() {
                    let extent = self.text_extent(node);
                    let (base, width, min, max) = (extent.max, extent.max, extent.min, f32::MAX);
                    let margins = [Some(0.0); 2];
                    items.push(FlexItem { node, style: None, margins, base, width, min, max, grow: 0.0, shrink: 1.0 });
                }
                continue;
            }
            if style.display == Display::None {
                continue;
            }
            if style.is_out_of_flow() {
                self.absolute(flow, node, style);
                continue;
            }
            let extent = self.extent(node);
            let outer = |width: Length| style.outer_width(width, flow.width);
            let basis = if container.column { style.width } else { style.basis.or(style.width) };
            // Items do not shrink below their contents, unless told otherwise.
            let min = match style.min_width {
                Some(min) => outer(min),
                None if style.clip => 0.0,
                None => style.width.map_or(extent.min, |w| outer(w).min(self.content_min(node, style))),
            };
            let max = style.max_width.map_or(f32::MAX, outer);
            let base = basis.map_or(extent.max, outer);
            items.push(FlexItem {
                node,
                style: Some(style),
                margins: [3, 1].map(|side| style.margin[side].map(|m| m.of(flow.width))),
                base,
                width: base.min(max).max(min),
                min,
                max: max.max(min),
                grow: style.grow,
                shrink: style.shrink,
            });
        }
        items
    }

    fn flex_row(&mut self, flow: &mut Flow, items: &[FlexItem], gap: f32, style: &Style) {
        let used = items.iter().map(FlexItem::outer_width).sum::<f32>() + gap * (items.len() - 1) as f32;
        let mut free = (flow.width - used).max(0.0);
        let auto_margins = items.iter().flat_map(|i| i.margins).filter(Option::is_none).count();
        let auto_margin = free / auto_margins.max(1) as f32;
        if auto_margins > 0 {
            free = 0.0;
        }
        let count = items.len() as f32;
        let (mut x, between) = match style.justify {
            Distribute::Start | Distribute::Stretch => (0.0, 0.0),
            Distribute::Center => (free / 2.0, 0.0),
            Distribute::End => (free, 0.0),
            Distribute::Between if items.len() > 1 => (0.0, free / (count - 1.0)),
            Distribute::Between => (0.0, 0.0),
            Distribute::Around => (free / count / 2.0, free / count),
            Distribute::Evenly => (free / (count + 1.0), free / (count + 1.0)),
        };
        x += flow.left;

        let mut placed: Vec<(Mark, Mark, Rect)> = Vec::with_capacity(items.len());
        let mut line_height = 0.0f32;
        // Rows from right to left are laid out as if they were not, and then
        // turned around.
        let start = usize::from(style.rtl);
        for item in items {
            x += item.margins[start].unwrap_or(auto_margin);
            let from = self.mark();
            let left = if style.rtl { flow.mirrored(x, item.width) } else { x };
            let height = self.flex_item(item, (left, flow.y), flow.width);
            placed.push((from, self.mark(), Rect::new(left, flow.y, item.width, height)));
            line_height = line_height.max(height + self.vertical_margins(item, flow.width));
            x += item.width + item.margins[1 - start].unwrap_or(auto_margin) + gap + between;
        }
        if !style.wrap_items {
            line_height = line_height.max(style.outer_height(0.0, flow.width) - style.frame_height(flow.width));
        }
        for (item, (from, to, rect)) in items.iter().zip(placed) {
            let free = line_height - rect.h - self.vertical_margins(item, flow.width);
            let align = item.style.and_then(|s| s.align_self).unwrap_or(style.align_items);
            match align {
                Distribute::Center => self.shift(from, to, 0.0, free / 2.0),
                Distribute::End => self.shift(from, to, 0.0, free),
                Distribute::Stretch => {
                    if let Some(style) = item.style.filter(|s| s.height.is_none()) {
                        // Only the background and border need to change.
                        let y = rect.y + style.margin[0].map_or(0.0, |m| m.of(flow.width));
                        self.end_box(from.items, item.node, style, Rect { y, h: rect.h + free, ..rect });
                    }
                }
                _ => {}
            }
        }
        flow.y += line_height;
    }

    fn flex_column(&mut self, flow: &mut Flow, items: &[FlexItem], container: &Style) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                flow.y += container.gap.0.of(flow.width);
            }
            let align = item.style.and_then(|s| s.align_self).unwrap_or(container.align_items);
            let is_auto = item.style.is_none_or(|s| s.width.is_none());
            let available = (flow.width - item.margins()).max(0.0);
            let stretches = align == Distribute::Stretch && is_auto && !item.margins.contains(&None);
            let width = if stretches { available.min(item.max) } else { item.width.min(available) };
            let free = available - width;
            let offset = match (item.margins, align) {
                ([None, None], _) | (_, Distribute::Center) => free / 2.0,
                ([None, _], _) => free,
                ([_, None], _) => 0.0,
                (_, align) if (align == Distribute::End) != container.rtl => free,
                _ => 0.0,
            };
            let x = flow.left + item.margins[0].unwrap_or(0.0) + offset;
            let item = &FlexItem { width, ..*item };
            let height = self.flex_item(item, (x, flow.y), flow.width);
            flow.y += height + self.vertical_margins(item, flow.width);
        }
    }

    fn vertical_margins(&self, item: &FlexItem, container: f32) -> f32 {
        let margin = |side: usize| item.style.and_then(|s| s.margin[side]).map_or(0.0, |m| m.of(container));
        margin(0) + margin(2)
    }

    /// Lays out an item below its top margin and returns its height.
    fn flex_item(&mut self, item: &FlexItem, (x, y): (f32, f32), container: f32) -> f32 {
        let Some(style) = item.style else {
            let mut flow = Flow::new(x, y, item.width);
            let style = self.styles.get(item.node);
            // The style is that of the container, whose alignment is for its
            // own box and not for this one.
            let style = Style { align: Align::Start, ..style.clone() };
            flow.rtl = style.rtl;
            if let Some(span) = self.doc.text_span(item.node) {
                self.text(&mut flow, item.node, span, &style);
            }
            self.finish_flow(&mut flow);
            return flow.y - y;
        };
        self.add_anchor(item.node, y);
        let y = y + style.margin[0].map_or(0.0, |m| m.of(container));
        self.place_box(item.node, style, (x, y), item.width, container)
    }
}

/// Distributes positive or negative free space (section 9.7). Items that reach
/// a limit are fixed there, and the rest share what is left.
fn resolve_widths(items: &mut [FlexItem], available: f32) {
    let mut fixed = vec![false; items.len()];
    let grows = items.iter().map(FlexItem::outer_width).sum::<f32>() < available;
    let factor = |item: &FlexItem| if grows { item.grow } else { item.shrink * item.base };
    loop {
        let mut free = available;
        let mut factors = 0.0;
        for (i, item) in items.iter().enumerate() {
            free -= item.margins() + if fixed[i] { item.width } else { item.base };
            if !fixed[i] {
                factors += factor(item);
            }
        }
        if factors <= 0.0 || (free > 0.0) != grows {
            return;
        }
        if grows && factors < 1.0 {
            free *= factors;
        }
        let mut hit_limit = false;
        for (i, item) in items.iter_mut().enumerate() {
            if fixed[i] {
                continue;
            }
            let ideal = item.base + free * factor(item) / factors;
            item.width = ideal.clamp(item.min, item.max);
            if item.width != ideal {
                fixed[i] = true;
                hit_limit = true;
            }
        }
        if !hit_limit {
            return;
        }
    }
}
