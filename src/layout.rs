//! Turns the document into positioned items (CSS 2 visual formatting model,
//! and the basics of Flexible Box Layout).
//!
//! `flow` fills columns with lines and floats, `block` handles the boxes in
//! them, `inline` those on lines, `flex` and `table` arrange boxes in their own
//! ways, `image` is about images, `stack` decides what is on top, and `measure`
//! finds out how wide contents want to be.

mod block;
mod flex;
mod flow;
mod image;
mod inline;
mod measure;
mod stack;
mod table;

use crate::bidi;
use crate::canvas::{Color, Rect, TRANSPARENT};
use crate::dom::{Document, NodeId, ROOT, Span};
use crate::font::{Face, Fonts, QuickHasher, Run};
use crate::form::Control;
use crate::images::Images;
use crate::style::{Length, Styles, Window};
use flex::{Fills, Natural};
use flow::Flow;
pub use image::Placed;
use measure::Extent;
use stack::Layer;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::ops::Range;

/// Something to draw. `node` is what the user is pointing at when over it.
pub struct Item {
    pub rect: Rect,
    pub node: NodeId,
    pub kind: ItemKind,
    /// What separates it from the item before.
    pub gap: Gap,
    /// 0, or 1 more than an index into `Layout::clips`.
    clip: u16,
    /// An index into the layers that there are while the page is laid out.
    layer: u16,
}

impl Item {
    /// The run for its text, which has to be a part of the document.
    pub fn run<'a>(&self, doc: &'a Document, fonts: &mut Fonts) -> Option<Run<'a>> {
        let ItemKind::Text { text, size, face, rtl, justified, .. } = self.kind else { return None };
        let (Text::Document(span) | Text::Generated(span)) = text else { return None };
        let run = bidi::run(doc, self.node, span, face, size, rtl);
        Some(if justified { fonts.justified(run, self.rect.w) } else { run })
    }
}

/// What copied text has between two items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gap {
    #[default]
    None,
    Space,
    /// Line breaks that are part of the page, not those from wrapping.
    Lines(u8),
}

#[derive(Clone, Copy)]
pub enum ItemKind {
    Text {
        text: Text,
        size: f32,
        color: Color,
        face: Face,
        /// Whether it goes from right to left.
        rtl: bool,
        underline: bool,
        strike: bool,
        /// Whether its spaces are as wide as it takes to fill the rectangle.
        justified: bool,
    },
    Control(Control),
    Fill(Color),
    Border {
        width: f32,
        color: Color,
    },
    /// An index into `Layout::images`.
    Image(u32),
}

#[derive(Clone, Copy)]
pub enum Text {
    Document(Span),
    /// Like `Document`, but from a style sheet, so it cannot be selected.
    Generated(Span),
    Static(&'static str),
    /// The marker of a numbered list item.
    Number(i32),
}

pub struct Layout {
    /// In the order of the page.
    pub items: Vec<Item>,
    /// Which of them to draw one after the other.
    order: Vec<Range<u32>>,
    pub height: f32,
    pub background: Color,
    pub images: Vec<Placed>,
    clips: Vec<Rect>,
    /// The positions of elements that a URL fragment can refer to.
    anchors: Vec<(NodeId, f32)>,
}

impl Layout {
    pub fn new(doc: &Document, styles: &Styles, fonts: &mut Fonts, images: &mut Images, window: Window) -> Layout {
        let page = Container { x: 0.0, y: 0.0, width: window.width, height: Some(window.height), waiting: Vec::new() };
        let empty = Layout {
            items: Vec::new(),
            order: Vec::new(),
            height: 0.0,
            background: TRANSPARENT,
            images: Vec::new(),
            clips: Vec::new(),
            anchors: Vec::new(),
        };
        let mut layouter = Layouter {
            doc,
            styles,
            fonts,
            images,
            window,
            out: empty,
            layers: vec![Layer::page()],
            layer: 0,
            extents: PerNode::default(),
            naturals: PerNode::default(),
            repeats: 0,
            fills: Fills::Nothing,
            outgrown: false,
            last_box: Natural::default(),
            containers: vec![page],
            baseline: None,
            last_number: (ROOT, 0),
        };
        let mut flow = Flow::new(0.0, 0.0, window.width);
        flow.height = Some(window.height);
        layouter.children(&mut flow, ROOT);
        layouter.finish_flow(&mut flow);
        layouter.leave_container(window.height);
        layouter.finish(flow.y)
    }

    /// The top of an element that has an id or a name, if it is shown.
    pub fn anchor(&self, node: NodeId) -> Option<f32> {
        self.anchors.iter().find(|(n, _)| *n == node).map(|(_, y)| *y)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        let is_hit = |i: &&Item| i.rect.contains(x, y) && self.clip(i).is_none_or(|c| c.contains(x, y));
        self.painted().map(|(_, item)| item).rfind(is_hit).map(|i| i.node)
    }

    /// The items in the order to draw them, with their numbers.
    pub fn painted(&self) -> impl DoubleEndedIterator<Item = (usize, &Item)> {
        self.order.iter().flat_map(|range| {
            let range = range.start as usize..range.end as usize;
            range.clone().zip(&self.items[range])
        })
    }

    /// The area outside of which an item must not be drawn.
    pub fn clip(&self, item: &Item) -> Option<Rect> {
        self.clips.get(usize::from(item.clip).checked_sub(1)?).copied()
    }
}

/// The nearest positioned ancestor, which offsets like `top` refer to.
struct Container {
    x: f32,
    y: f32,
    width: f32,
    /// `None` if it is only known in the end.
    height: Option<f32>,
    /// The layers to move once the height is known, and by how much.
    waiting: Vec<(u16, Mark, Mark, Length)>,
}

/// How much output there was at some point, to move what came after it.
#[derive(Clone, Copy, Default)]
struct Mark {
    items: usize,
    clips: usize,
    anchors: usize,
}

/// What is known about some of the elements.
type PerNode<T> = HashMap<NodeId, T, BuildHasherDefault<QuickHasher>>;

struct Layouter<'a> {
    doc: &'a Document,
    styles: &'a Styles,
    fonts: &'a mut Fonts,
    images: &'a mut Images,
    window: Window,
    out: Layout,
    layers: Vec<Layer>,
    /// The one that new items are in.
    layer: u16,
    /// Measured elements, so that nesting does not repeat the work.
    extents: PerNode<Extent>,
    containers: Vec<Container>,
    /// The heights of flex items by themselves, so that nesting does not repeat
    /// the work.
    naturals: PerNode<Natural>,
    /// How many of the boxes around are being laid out for the second time.
    repeats: u8,
    /// What in the current box depends on the height of that box.
    fills: Fills,
    /// Whether something in the current box would have to be scrolled.
    outgrown: bool,
    /// About the last box that was placed.
    last_box: Natural,
    /// The baseline of the last line, which inline blocks are aligned by.
    baseline: Option<f32>,
    /// The last numbered list item and its number.
    last_number: (NodeId, i32),
}

impl Layouter<'_> {
    fn finish(mut self, height: f32) -> Layout {
        self.apply_offsets();
        let out = &mut self.out;
        // The background of the body covers the whole page.
        let page = ["html", "body"].map(|tag| self.doc.find(tag));
        let backgrounds = page.map(|node| node.map(|n| self.styles.get(n).background));
        let is_set = |color: &Color| *color != TRANSPARENT;
        out.background = backgrounds.into_iter().flatten().find(is_set).unwrap_or(0xffffff);
        let is_background = |item: &Item| {
            page.contains(&Some(item.node)) && matches!(item.kind, ItemKind::Fill(color) if color == out.background)
        };
        out.items.retain(|item| !is_background(item));

        // Text hidden for screen readers is clipped to almost nothing.
        let clips = std::mem::take(&mut out.clips);
        out.items.retain(|item| {
            let clip = usize::from(item.clip).checked_sub(1).map(|i| clips[i]);
            clip.is_none_or(|clip| {
                let shown = item.rect.intersect(clip);
                shown.w > self.window.scale && shown.h > self.window.scale
                    || clip.w > self.window.scale && item.rect == shown
            })
        });
        out.clips = clips;
        let order = self.drawing_order();
        let mut out = self.out;
        out.order = order;
        for item in &mut out.items {
            // Generated nodes are only known in here.
            while self.doc.is_generated(item.node) {
                item.node = self.doc.parent(item.node).unwrap_or(ROOT);
            }
            if let ItemKind::Text { text, .. } = &mut item.kind
                && let Text::Document(span) = *text
                && self.doc.is_generated_text(span)
            {
                *text = Text::Generated(span);
            }
        }
        let bottom = out.items.iter().map(|i| i.rect.y + i.rect.h).fold(height, f32::max);
        out.height = bottom;
        out.items.shrink_to_fit();
        out.images.shrink_to_fit();
        out.clips.shrink_to_fit();
        out.anchors.shrink_to_fit();
        out
    }

    fn mark(&self) -> Mark {
        Mark { items: self.out.items.len(), clips: self.out.clips.len(), anchors: self.out.anchors.len() }
    }

    /// Moves everything that was added between two marks.
    fn shift(&mut self, from: Mark, to: Mark, dx: f32, dy: f32) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        shift_items(&mut self.out.items[from.items..to.items], dx, dy);
        self.shift_rest(from, to, dx, dy);
    }

    /// The same without the items.
    fn shift_rest(&mut self, from: Mark, to: Mark, dx: f32, dy: f32) {
        for clip in &mut self.out.clips[from.clips..to.clips] {
            (clip.x, clip.y) = (clip.x + dx, clip.y + dy);
        }
        for (_, y) in &mut self.out.anchors[from.anchors..to.anchors] {
            *y += dy;
        }
    }

    /// Hides the parts of what was added after a mark that are outside `rect`.
    fn clip_since(&mut self, from: Mark, rect: Rect) {
        for clip in &mut self.out.clips[from.clips..] {
            *clip = clip.intersect(rect);
        }
        self.out.clips.push(rect);
        // Pages with more clips than fit show some things that they should not.
        let Ok(index) = u16::try_from(self.out.clips.len()) else { return };
        self.out.items[from.items..].iter_mut().filter(|i| i.clip == 0).for_each(|i| i.clip = index);
    }

    fn push(&mut self, rect: Rect, node: NodeId, kind: ItemKind, gap: Gap) {
        self.out.items.push(Item { rect, node, kind, gap, clip: 0, layer: self.layer });
    }
}

fn shift_items(items: &mut [Item], dx: f32, dy: f32) {
    for item in items {
        (item.rect.x, item.rect.y) = (item.rect.x + dx, item.rect.y + dy);
    }
}

#[cfg(test)]
mod tests;
