//! What is drawn on top of what (CSS 2 appendix E). Every positioned element has
//! a layer, which `z-index` can move up or down. Items stay in the order of the
//! page, so that text can be selected in it, and only know their layer.

use super::{Item, ItemKind, Layouter, Mark};
use crate::dom::{NodeId, ROOT};
use crate::style::{Position, Space, Style};
use std::ops::Range;

pub(super) struct Layer {
    node: NodeId,
    parent: u16,
    /// With a `z-index`, those of the layers inside only matter in there.
    z_index: Option<i32>,
    /// How far everything in it and in the layers inside gets moved at the end.
    offset: (f32, f32),
}

impl Layer {
    /// The one for everything that is not positioned.
    pub fn page() -> Layer {
        Layer { node: ROOT, parent: 0, z_index: Some(0), offset: (0.0, 0.0) }
    }
}

impl Layouter<'_> {
    /// Starts a layer. The caller has to go back to the one before. Pages with
    /// more layers than fit show some things in the wrong place.
    pub(super) fn enter_layer(&mut self, node: NodeId, z_index: Option<i32>) {
        if let Ok(index) = u16::try_from(self.layers.len()) {
            self.layers.push(Layer { node, parent: self.layer, z_index, offset: (0.0, 0.0) });
            self.layer = index;
        }
    }

    /// Moves a layer, with what belongs to it between two marks.
    pub(super) fn move_layer(&mut self, layer: u16, from: Mark, to: Mark, dx: f32, dy: f32) {
        let offset = &mut self.layers[usize::from(layer)].offset;
        *offset = (offset.0 + dx, offset.1 + dy);
        self.shift_rest(from, to, dx, dy);
    }

    /// Ends the layer of an element with `position: relative`, which started at
    /// a mark, and moves it by the offsets of the element.
    pub(super) fn leave_relative(&mut self, previous: u16, from: Mark, style: &Style, space: Space) {
        debug_assert!(style.position == Position::Relative);
        let layer = std::mem::replace(&mut self.layer, previous);
        if layer == previous || style.inset == [None; 4] {
            return;
        }
        let across = |side: usize| style.inset[side].map(|i| i.of(space.width));
        let down = |side: usize| match space.height {
            Some(height) => style.inset[side].map(|i| i.of(height)),
            None => style.inset[side]?.fixed(),
        };
        let (left, right) = (across(3), across(1).map(|right| -right));
        let parent = self.doc.parent(self.layers[usize::from(layer)].node);
        let dx = if parent.is_some_and(|parent| self.styles.get(parent).rtl) { right.or(left) } else { left.or(right) };
        let dy = down(0).or(down(2).map(|bottom| -bottom));
        self.move_layer(layer, from, self.mark(), dx.unwrap_or(0.0), dy.unwrap_or(0.0));
    }

    /// Moves the items of layers to where they belong.
    pub(super) fn apply_offsets(&mut self) {
        // Layers come after those that they are in.
        for i in 1..self.layers.len() {
            let (x, y) = self.layers[usize::from(self.layers[i].parent)].offset;
            let offset = &mut self.layers[i].offset;
            *offset = (offset.0 + x, offset.1 + y);
        }
        if self.layers.iter().any(|layer| layer.offset != (0.0, 0.0)) {
            for item in &mut self.out.items {
                let (x, y) = self.layers[usize::from(item.layer)].offset;
                (item.rect.x, item.rect.y) = (item.rect.x + x, item.rect.y + y);
            }
        }
    }

    /// The ranges of items in the order to draw them.
    pub(super) fn drawing_order(&self) -> Vec<Range<u32>> {
        let count = self.out.items.len() as u32;
        if self.layers.len() == 1 {
            return std::iter::once(0..count).collect();
        }
        let ranks = ranks(&self.layers);
        let rank = |item: &Item| {
            let layer = usize::from(item.layer);
            let (below, above) = ranks[layer];
            let is_box = || item.node == self.layers[layer].node && !matches!(item.kind, ItemKind::Text { .. });
            if below != above && is_box() { below } else { above }
        };
        let mut runs: Vec<(u32, Range<u32>)> = Vec::new();
        for (i, item) in (0..).zip(&self.out.items) {
            let rank = rank(item);
            match runs.last_mut() {
                Some((last, run)) if *last == rank => run.end = i + 1,
                _ => runs.push((rank, i..i + 1)),
            }
        }
        runs.sort_by_key(|(rank, _)| *rank);
        let mut order: Vec<Range<u32>> = Vec::with_capacity(runs.len());
        for (_, run) in runs {
            match order.last_mut() {
                Some(last) if last.end == run.start => last.end = run.end,
                _ => order.push(run),
            }
        }
        order.shrink_to_fit();
        order
    }
}

/// When the box of each layer is drawn, and when its contents are. Layers below
/// the contents go in between.
fn ranks(layers: &[Layer]) -> Vec<(u32, u32)> {
    // The closest layer around each one that has a `z-index`.
    let mut contexts = vec![0u16; layers.len()];
    for (i, layer) in layers.iter().enumerate().skip(1) {
        let parent = usize::from(layer.parent);
        contexts[i] = if layers[parent].z_index.is_some() { layer.parent } else { contexts[parent] };
    }
    let level = |i: usize| layers[i].z_index.unwrap_or(0);
    let mut sorted: Vec<usize> = (1..layers.len()).collect();
    sorted.sort_by_key(|i| (contexts[*i], level(*i)));

    enum Step {
        Layer(usize),
        Contents(usize),
    }
    let mut ranks = vec![(0, 0); layers.len()];
    let mut steps = vec![Step::Layer(0)];
    let mut next = 0;
    while let Some(step) = steps.pop() {
        match step {
            Step::Layer(i) => {
                ranks[i] = (next, next);
                let start = sorted.partition_point(|l| usize::from(contexts[*l]) < i);
                let inside = &sorted[start..];
                let inside = &inside[..inside.partition_point(|l| usize::from(contexts[*l]) == i)];
                let (below, above) = inside.split_at(inside.partition_point(|l| level(*l) < 0));
                // The last one added is the first to be drawn.
                steps.extend(above.iter().rev().map(|l| Step::Layer(*l)));
                if !below.is_empty() {
                    steps.push(Step::Contents(i));
                    steps.extend(below.iter().rev().map(|l| Step::Layer(*l)));
                }
            }
            Step::Contents(i) => ranks[i].1 = next,
        }
        next += 1;
    }
    ranks
}
