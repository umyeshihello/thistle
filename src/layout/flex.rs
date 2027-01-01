//! Flexible boxes (CSS Flexible Box Layout Level 1). Rows and columns can grow
//! and shrink, and rows can wrap.

use super::flow::{Flow, TOLERANCE};
use super::{Layouter, Mark};
use crate::canvas::Rect;
use crate::dom::NodeId;
use crate::form;
use crate::style::{Align, Display, Distribute, Length, Position, Space, Style};

/// How many boxes inside of each other can be laid out a second time because
/// their height has changed. Only needed in case that remembering their heights
/// does not help, as the work could double with each of them.
const MAX_REPEATS: u8 = 2;

/// What in a box depends on its height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fills {
    #[default]
    Nothing,
    /// The position or size of something.
    Size,
    /// A percentage that could not be resolved, as the height was not known.
    Unknown,
}

impl Fills {
    /// What a box with a style means for the one around it.
    pub fn of(style: &Style, space: Space) -> Fills {
        match space.height {
            _ if !style.has_relative_height() => Fills::Nothing,
            Some(_) => Fills::Size,
            None => Fills::Unknown,
        }
    }
}

#[derive(Clone, Copy)]
struct FlexItem<'a> {
    node: NodeId,
    /// Text directly inside the container has no style of its own.
    style: Option<&'a Style>,
    size: Size,
}

/// What is known about an item in the direction of the container. Sizes include
/// border and padding, but not margins.
#[derive(Clone, Copy)]
struct Size {
    /// Before and after it. `None` is `auto`, which takes up free space.
    margins: [Option<f32>; 2],
    /// Before growing and shrinking.
    base: f32,
    size: f32,
    min: f32,
    max: f32,
    grow: f32,
    shrink: f32,
}

impl Size {
    fn margins(&self) -> f32 {
        self.margins.iter().flatten().sum()
    }

    fn outer(&self) -> f32 {
        self.size + self.margins()
    }
}

/// A box that was laid out with the height that it has by itself.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Natural {
    pub width: f32,
    pub height: f32,
    /// The height without the one from the style sheet.
    pub content: f32,
    pub fills: Fills,
}

/// An item that has been laid out.
struct Placed {
    from: Checkpoint,
    to: Mark,
    rect: Rect,
    natural: Natural,
}

/// How much there was before something that may have to be done again.
#[derive(Clone, Copy)]
struct Checkpoint {
    mark: Mark,
    images: usize,
    layers: usize,
    waiting: usize,
    baseline: Option<f32>,
}

impl<'a> Layouter<'a> {
    /// `limits` are the least and the greatest height of the contents. Returns
    /// the height that these have by themselves, if it is a different one.
    pub(super) fn flex(&mut self, flow: &mut Flow, id: NodeId, style: &Style, limits: (f32, f32)) -> Option<f32> {
        let mut items = self.flex_items(flow, id, style);
        if style.reverse {
            items.reverse();
        }
        if style.column {
            return Some(self.flex_column(flow, &items, style, limits));
        }
        let gap = style.gap.1.of(flow.width);
        let mut rest = &mut items[..];
        let mut is_first = true;
        while !rest.is_empty() {
            // Take as many items as fit, but at least one.
            let mut width = 0.0;
            let mut count = 0;
            for item in rest.iter() {
                let next = width + item.size.outer() + if count > 0 { gap } else { 0.0 };
                if style.wrap_items && count > 0 && next > flow.width + TOLERANCE {
                    break;
                }
                (width, count) = (next, count + 1);
            }
            let line;
            (line, rest) = rest.split_at_mut(count);
            if !std::mem::take(&mut is_first) {
                flow.y += style.gap.0.of(flow.width);
            }
            resolve_sizes(line, flow.width - gap * (count - 1) as f32);
            self.flex_row(flow, line, gap, style, limits);
        }
        None
    }

    /// Measures the children and finds their widths before growing.
    fn flex_items(&mut self, flow: &mut Flow, id: NodeId, container: &Style) -> Vec<FlexItem<'a>> {
        let mut items = Vec::new();
        for node in self.doc.children(id) {
            let style = self.styles.get(node);
            if let Some(span) = self.doc.text_span(node) {
                if !self.doc.str(span).trim().is_empty() {
                    let extent = self.text_extent(node);
                    let (base, size, min, max) = (extent.max, extent.max, extent.min, f32::MAX);
                    let size = Size { margins: [Some(0.0); 2], base, size, min, max, grow: 0.0, shrink: 1.0 };
                    items.push(FlexItem { node, style: None, size });
                }
                continue;
            }
            if style.display == Display::None {
                continue;
            }
            if style.is_out_of_flow() {
                self.absolute(flow, node, style);
                self.place_lonely_statics(flow);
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
            let size = Size {
                margins: [3, 1].map(|side| style.margin[side].map(|m| m.of(flow.width))),
                base,
                size: base.min(max).max(min),
                min,
                max: max.max(min),
                grow: style.grow,
                shrink: style.shrink,
            };
            items.push(FlexItem { node, style: Some(style), size });
        }
        items
    }

    fn flex_row(&mut self, flow: &mut Flow, items: &[FlexItem], gap: f32, style: &Style, limits: (f32, f32)) {
        let start = usize::from(style.rtl);
        let (mut x, between, auto_margin) = distribute(items, flow.width, gap, style.justify);
        x += flow.left;
        // Rows from right to left are laid out as if they were not, and then
        // turned around.
        let mut lefts = Vec::with_capacity(items.len());
        for FlexItem { size, .. } in items {
            x += size.margins[start].unwrap_or(auto_margin);
            lefts.push(if style.rtl { flow.mirrored(x, size.size) } else { x });
            x += size.size + size.margins[1 - start].unwrap_or(auto_margin) + gap + between;
        }

        let space = flow.space();
        // The height of the only line is that of the container.
        let clamp = |height: f32| if style.wrap_items { height } else { height.min(limits.1).max(limits.0) };
        let tallest = |heights: &mut dyn Iterator<Item = f32>| heights.fold(0.0, f32::max);
        let known: Option<Vec<f32>> = match flow.height.filter(|_| !style.wrap_items) {
            Some(height) => Some(vec![height]),
            None => {
                let outer = |item: &FlexItem| Some(self.known_height(item, space)? + vertical_margins(item, space));
                items.iter().map(outer).collect()
            }
        };
        let known = known.map(|heights| clamp(tallest(&mut heights.into_iter())));

        let mut placed = Vec::with_capacity(items.len());
        self.place_row(flow, items, &lefts, style, known, &mut placed);
        let outer = |(item, placed): (&FlexItem, &Placed)| placed.rect.h + vertical_margins(item, space);
        let measured = clamp(tallest(&mut items.iter().zip(&placed).map(outer)));
        let mut line_height = known.unwrap_or(measured);
        let is_stale = |(item, placed): (&FlexItem, &Placed)| {
            let free = line_height - outer((item, placed));
            stretches(item, style)
                && (placed.natural.fills == Fills::Unknown
                    || placed.natural.fills == Fills::Size && changes(item, free))
        };
        let first_stale = match known {
            None if self.repeats < MAX_REPEATS => items.iter().zip(&placed).position(is_stale),
            _ => None,
        };
        if let Some(first) = first_stale {
            self.roll_back(placed[first].from);
            placed.truncate(first);
            self.repeats += 1;
            self.place_row(flow, items, &lefts, style, Some(line_height), &mut placed);
            self.repeats -= 1;
        }
        if !style.wrap_items && self.fills == Fills::Nothing {
            let shows = |(item, placed): (&FlexItem, &Placed)| match align(item, style, true) {
                Distribute::Stretch => placed.natural.fills > Fills::Nothing || item.style.is_some_and(|s| s.has_box),
                align => align != Distribute::Start,
            };
            if items.iter().zip(&placed).any(shows) {
                self.fills = Fills::Size;
            }
        }
        if self.outgrown {
            line_height = line_height.max(measured);
        }

        for (item, Placed { from, to, rect, .. }) in items.iter().zip(placed) {
            let free = line_height - rect.h - vertical_margins(item, space);
            match align(item, style, free > 0.0) {
                Distribute::Center => self.shift(from.mark, to, 0.0, free / 2.0),
                Distribute::End => self.shift(from.mark, to, 0.0, free),
                Distribute::Stretch if known.is_none() && stretches(item, style) && changes(item, free) => {
                    if let Some(style) = item.style {
                        // Only the background and border need to change.
                        self.end_box(from.mark.items, item.node, style, Rect { h: rect.h + free, ..rect });
                    }
                }
                _ => {}
            }
        }
        flow.y += line_height;
    }

    /// Lays out the items of a line that are missing in `placed` next to each
    /// other. Those that stretch do so if its height is known already.
    fn place_row(
        &mut self,
        flow: &Flow,
        items: &[FlexItem],
        lefts: &[f32],
        container: &Style,
        line_height: Option<f32>,
        placed: &mut Vec<Placed>,
    ) {
        let space = flow.space();
        for (item, left) in items.iter().zip(lefts).skip(placed.len()) {
            let height = line_height.filter(|_| stretches(item, container)).and_then(|height| {
                let style = item.style?;
                let (min, max) = style.height_limits(space);
                let height = height - vertical_margins(item, space);
                Some(height.min(max).max(min).max(style.frame_height(space.width)))
            });
            let y = flow.y + vertical_margin(item, 0, space);
            placed.push(self.flex_item(item, (*left, y), item.size.size, space, height));
        }
    }

    fn flex_column(&mut self, flow: &mut Flow, items: &[FlexItem], container: &Style, limits: (f32, f32)) -> f32 {
        let space = flow.space();
        let gap = container.gap.0.of(flow.width);
        // Across, each item is on its own.
        let across = |item: &FlexItem| {
            let size = &item.size;
            let align = item.style.and_then(|s| s.align_self).unwrap_or(container.align_items);
            let is_auto = item.style.is_none_or(|s| s.width.is_none());
            let available = (flow.width - size.margins()).max(0.0);
            let stretches = align == Distribute::Stretch && is_auto && !size.margins.contains(&None);
            let width = match (stretches, is_auto) {
                (true, _) => available.min(size.max),
                (_, true) => size.size.min(available),
                _ => size.size,
            };
            let free = available - width;
            let offset = match (size.margins, align) {
                ([None, None], _) | (_, Distribute::Center) => free / 2.0,
                ([None, _], _) => free,
                ([_, None], _) => 0.0,
                (_, align) if (align == Distribute::End) != container.rtl => free,
                _ => 0.0,
            };
            (flow.left + size.margins[0].unwrap_or(0.0) + offset, width)
        };
        let across: Vec<(f32, f32)> = items.iter().map(across).collect();

        // First with the heights that they have by themselves, which is all
        // that most columns need.
        let known = |(item, (_, width)): (&FlexItem, &(f32, f32))| self.known_natural(item, *width, space);
        let known: Option<Vec<Natural>> = items.iter().zip(&across).map(known).collect();
        let mut placed: Vec<Placed> = Vec::new();
        if known.is_none() {
            let mut y = flow.y;
            for (item, (x, width)) in items.iter().zip(&across) {
                y += vertical_margin(item, 0, space);
                placed.push(self.flex_item(item, (*x, y), *width, space, None));
                y += placed[placed.len() - 1].rect.h + vertical_margin(item, 2, space) + gap;
            }
        }
        let mut naturals = known.unwrap_or_else(|| placed.iter().map(|p| p.natural).collect());
        for (item, natural) in items.iter().zip(&mut naturals) {
            // Percentages do not count for what the contents need.
            if depends_on(item, space)
                && let Some(known) = self.naturals.get(&item.node).filter(|n| n.width == natural.width)
            {
                natural.content = natural.content.min(known.content);
            }
            if space.height.is_none() && item.style.and_then(|s| s.basis).is_some_and(|b| b.fraction != 0.0) {
                self.fills = Fills::Unknown;
            }
        }
        let mut lengths: Vec<FlexItem> =
            items.iter().zip(&naturals).map(|(item, natural)| item.with_height(natural, space)).collect();
        if container.wrap_items {
            // Several columns are not supported, but at least nothing shrinks.
            lengths.iter_mut().for_each(|item| item.size.shrink = 0.0);
        }
        let gaps = gap * items.len().saturating_sub(1) as f32;
        let total = lengths.iter().map(|item| item.size.outer()).sum::<f32>() + gaps;
        let available = flow.height.unwrap_or(total.min(limits.1).max(limits.0));
        resolve_sizes(&mut lengths, available - gaps);
        let justify = match container.justify {
            Distribute::FlexStart | Distribute::Stretch if container.reverse => Distribute::End,
            Distribute::FlexEnd if container.reverse => Distribute::Start,
            Distribute::Right => Distribute::Start,
            justify => justify,
        };
        let (offset, between, auto_margin) = distribute(&lengths, available, gap, justify);
        let has_changed = |(item, natural): (&FlexItem, &Natural)| (item.size.size - natural.height).abs() > TOLERANCE;
        let is_stale = |pair: (&FlexItem, &Natural)| match pair.1.fills {
            Fills::Nothing => false,
            Fills::Size => has_changed(pair),
            Fills::Unknown => flow.height.is_some() || has_changed(pair),
        };
        let first_stale = lengths.iter().zip(&naturals).position(is_stale);
        let repeats = first_stale.filter(|_| self.repeats < MAX_REPEATS).and_then(|i| Some((i, placed.get(i)?.from)));
        if let Some((first, before)) = repeats {
            self.roll_back(before);
            placed.truncate(first);
        }
        let fills = matches!(justify, Distribute::Start | Distribute::FlexStart | Distribute::Stretch);
        if !fills || lengths.iter().any(|item| item.size.grow > 0.0 || item.size.margins.contains(&None)) {
            self.fills = self.fills.max(Fills::Size);
        }

        let mut y = flow.y + offset;
        self.repeats += u8::from(repeats.is_some());
        let mut placed = placed.into_iter();
        for ((item, natural), (x, width)) in lengths.iter().zip(&naturals).zip(&across) {
            y += item.size.margins[0].unwrap_or(auto_margin);
            let changed = is_stale((item, natural)) || has_changed((item, natural));
            let changed = changed.then_some(item.size.size);
            let height = match placed.next() {
                Some(Placed { from, to, rect, .. }) => {
                    self.shift(from.mark, to, 0.0, y - rect.y);
                    if let (Some(h), Some(style)) = (changed, item.style) {
                        // Only the background and border need to change.
                        self.end_box(from.mark.items, item.node, style, Rect { y, h, ..rect });
                    }
                    item.size.size
                }
                None => self.flex_item(item, (*x, y), *width, space, changed).rect.h,
            };
            y += height + item.size.margins[1].unwrap_or(auto_margin) + gap + between;
        }
        self.repeats -= u8::from(repeats.is_some());
        // What is left over after the last item does not count.
        let end = lengths.last().map_or(0.0, |_| gap + between);
        flow.y = (y - end).max(flow.y);
        total
    }

    /// Lays out an item at a position without its margins.
    fn flex_item(
        &mut self,
        item: &FlexItem,
        (x, y): (f32, f32),
        width: f32,
        space: Space,
        height: Option<f32>,
    ) -> Placed {
        let (from, layer) = (self.checkpoint(), self.layer);
        let natural = if let Some(style) = item.style {
            // Here, `z-index` works without `position` too (section 5.4).
            if style.position == Position::Static && style.z_index.is_some() {
                self.enter_layer(item.node, style.z_index);
            }
            self.place_box(item.node, style, (x, y), width, space, height);
            self.layer = layer;
            self.last_box
        } else {
            let mut flow = Flow::new(x, y, width);
            // The style is that of the container, whose alignment is for its
            // own box and not for this one.
            let style = Style { align: Align::Start, ..self.styles.get(item.node).clone() };
            flow.rtl = style.rtl;
            if let Some(span) = self.doc.text_span(item.node) {
                self.text(&mut flow, item.node, span, &style);
            }
            self.finish_flow(&mut flow);
            let height = flow.y - y;
            Natural { width, height, content: height, fills: Fills::Nothing }
        };
        if height.is_none() && !depends_on(item, space) {
            self.naturals.insert(item.node, natural);
        }
        Placed { from, to: self.mark(), rect: Rect::new(x, y, width, natural.height), natural }
    }

    /// What an item was like when it was laid out by itself.
    fn known_natural(&self, item: &FlexItem, width: f32, space: Space) -> Option<Natural> {
        let natural = self.naturals.get(&item.node).filter(|n| n.width == width && !depends_on(item, space));
        natural.copied()
    }

    /// The height of an item in a row, if it is clear without laying it out.
    fn known_height(&self, item: &FlexItem, space: Space) -> Option<f32> {
        let is_control = form::control(self.doc, item.node).is_some();
        let set = item.style.filter(|_| !is_control).and_then(|style| style.definite_height(space));
        set.or_else(|| self.known_natural(item, item.size.size, space).map(|natural| natural.height))
    }

    fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            mark: self.mark(),
            images: self.out.images.len(),
            layers: self.layers.len(),
            waiting: self.containers.last().map_or(0, |c| c.waiting.len()),
            baseline: self.baseline,
        }
    }

    /// Forgets everything since then.
    fn roll_back(&mut self, to: Checkpoint) {
        self.out.items.truncate(to.mark.items);
        self.out.clips.truncate(to.mark.clips);
        self.out.anchors.truncate(to.mark.anchors);
        self.out.images.truncate(to.images);
        self.layers.truncate(to.layers);
        if let Some(container) = self.containers.last_mut() {
            container.waiting.truncate(to.waiting);
        }
        self.baseline = to.baseline;
    }
}

impl<'a> FlexItem<'a> {
    /// The same item with its sizes from top to bottom.
    fn with_height(&self, natural: &Natural, space: Space) -> FlexItem<'a> {
        let Some(style) = self.style else {
            let Natural { height, .. } = *natural;
            let size =
                Size { margins: [Some(0.0); 2], base: height, size: height, min: height, max: f32::MAX, ..self.size };
            return FlexItem { size, ..*self };
        };
        let (min, max) = style.height_limits(space);
        let base = style.resolve_height(style.basis, space).unwrap_or(natural.height);
        let min = match style.min_height {
            Some(_) => min,
            // What cannot be scrolled must not be cut off.
            None if style.clip && !style.scrolls => 0.0,
            None => natural.content.min(natural.height),
        };
        let size = Size {
            margins: [0, 2].map(|side| style.margin[side].map(|m| m.of(space.width))),
            base,
            size: base.min(max).max(min),
            min,
            max: max.max(min),
            ..self.size
        };
        FlexItem { size, ..*self }
    }
}

/// Whether the height of an item follows from that of the container, so that it
/// says nothing about the item itself.
fn depends_on(item: &FlexItem, space: Space) -> bool {
    space.height.is_some() && item.style.is_some_and(Style::has_relative_height)
}

fn vertical_margin(item: &FlexItem, side: usize, space: Space) -> f32 {
    item.style.and_then(|s| s.margin[side]).map_or(0.0, |m| m.of(space.width))
}

fn vertical_margins(item: &FlexItem, space: Space) -> f32 {
    vertical_margin(item, 0, space) + vertical_margin(item, 2, space)
}

/// Where an item in a row goes vertically. `auto` margins take all of the free
/// space, if there is any.
fn align(item: &FlexItem, container: &Style, has_space: bool) -> Distribute {
    match item.style.map(|s| [0, 2].map(|side| has_space && s.margin[side].is_none())) {
        Some([true, true]) => Distribute::Center,
        Some([true, false]) => Distribute::End,
        Some([false, true]) => Distribute::Start,
        _ => item.style.and_then(|s| s.align_self).unwrap_or(container.align_items),
    }
}

/// Whether free space, which can be negative, changes the height of an item
/// that stretches. What would have to be scrolled does not get smaller.
fn changes(item: &FlexItem, free: f32) -> bool {
    free > TOLERANCE || free < -TOLERANCE && item.style.is_some_and(|style| !style.scrolls)
}

/// Whether an item in a row gets as high as the row.
fn stretches(item: &FlexItem, container: &Style) -> bool {
    item.style.is_some_and(|style| style.height.is_none()) && align(item, container, true) == Distribute::Stretch
}

/// Shares the free space of a line. Returns how much goes before the first item,
/// how much more than the gap between two, and the size of `auto` margins.
fn distribute(items: &[FlexItem], available: f32, gap: f32, justify: Distribute) -> (f32, f32, f32) {
    let count = items.len().max(1) as f32;
    let used = items.iter().map(|item| item.size.outer()).sum::<f32>() + gap * (count - 1.0);
    let free = (available - used).max(0.0);
    let auto_margins = items.iter().flat_map(|item| item.size.margins).filter(Option::is_none).count();
    if auto_margins > 0 {
        return (0.0, 0.0, free / auto_margins as f32);
    }
    let (before, between) = match justify {
        Distribute::Start | Distribute::FlexStart | Distribute::Stretch => (0.0, 0.0),
        Distribute::Center => (free / 2.0, 0.0),
        Distribute::End | Distribute::FlexEnd | Distribute::Right => (free, 0.0),
        Distribute::Between if items.len() > 1 => (0.0, free / (count - 1.0)),
        Distribute::Between => (0.0, 0.0),
        Distribute::Around => (free / count / 2.0, free / count),
        Distribute::Evenly => (free / (count + 1.0), free / (count + 1.0)),
    };
    (before, between, 0.0)
}

/// Distributes positive or negative free space (section 9.7). Items that reach
/// a limit are fixed there, and the rest share what is left.
fn resolve_sizes(items: &mut [FlexItem], available: f32) {
    let mut fixed = vec![false; items.len()];
    let grows = items.iter().map(|item| item.size.outer()).sum::<f32>() < available;
    let factor = |size: &Size| if grows { size.grow } else { size.shrink * size.base };
    loop {
        let mut free = available;
        let mut factors = 0.0;
        for (FlexItem { size, .. }, fixed) in items.iter().zip(&fixed) {
            free -= size.margins() + if *fixed { size.size } else { size.base };
            if !fixed {
                factors += factor(size);
            }
        }
        if factors <= 0.0 || (free > 0.0) != grows {
            return;
        }
        if grows && factors < 1.0 {
            free *= factors;
        }
        let mut hit_limit = false;
        for (FlexItem { size, .. }, fixed) in items.iter_mut().zip(&mut fixed) {
            if *fixed {
                continue;
            }
            let ideal = size.base + free * factor(size) / factors;
            size.size = ideal.clamp(size.min, size.max);
            if size.size != ideal {
                *fixed = true;
                hit_limit = true;
            }
        }
        if !hit_limit {
            return;
        }
    }
}
