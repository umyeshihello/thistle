//! Finds out how wide contents want to be, without laying them out.

use super::Layouter;
use super::flow::breaks_anywhere;
use crate::dom::{NodeId, Span};
use crate::font::Face;
use crate::form::{self, Control};
use crate::style::{Display, Length, Style};

/// The widths something can take: with a line break at every opportunity, and
/// with none.
#[derive(Clone, Copy, Debug, Default)]
pub struct Extent {
    pub min: f32,
    pub max: f32,
}

/// Collects the extents of what is inside a box.
#[derive(Default)]
struct Measure {
    extent: Extent,
    /// The length of the current line, if it is not broken.
    line: f32,
    /// The length of what cannot be broken at the end of the line.
    unbroken: f32,
    /// The same for what comes before the last place to break it.
    before_break: f32,
}

impl Measure {
    fn add(&mut self, item: Extent) {
        self.unbroken += item.min;
        self.line += item.max;
        self.extent.min = self.extent.min.max(self.unbroken);
        self.extent.max = self.extent.max.max(self.line);
    }

    /// Adds the end of an inline element, which stays with what is before it.
    fn add_end(&mut self, width: f32) {
        if width != 0.0 {
            self.line += width;
            let part = if self.unbroken > 0.0 { &mut self.unbroken } else { &mut self.before_break };
            *part += width;
            self.extent.min = self.extent.min.max(*part);
            self.extent.max = self.extent.max.max(self.line);
        }
    }

    fn allow_break(&mut self) {
        if self.unbroken > 0.0 {
            self.before_break = std::mem::take(&mut self.unbroken);
        }
    }

    fn end_line(&mut self) {
        (self.line, self.unbroken, self.before_break) = (0.0, 0.0, 0.0);
    }

    fn add_block(&mut self, item: Extent) {
        self.end_line();
        self.add(item);
        self.end_line();
    }
}

impl Layouter<'_> {
    /// The extent of an element including border and padding.
    pub(super) fn extent(&mut self, id: NodeId) -> Extent {
        if let Some(extent) = self.extents.get(&id) {
            return *extent;
        }
        let style = self.styles.get(id);
        let extent = match form::control(self.doc, id) {
            Some(control) => {
                let width = self.control_size(id, control, style, None).0;
                Extent { min: width, max: width }
            }
            None => match self.image(id) {
                Some(image) => {
                    let width = self.image_size(style, &image, None).0 + style.frame_width(0.0);
                    // "max-width: 100%" lets images shrink along with the page.
                    let is_flexible = [style.width, style.max_width].iter().flatten().any(|w| w.fraction != 0.0);
                    Extent { min: if is_flexible { 0.0 } else { width }, max: width }
                }
                None => self.box_extent(id, style),
            },
        };
        self.extents.insert(id, extent);
        extent
    }

    fn box_extent(&mut self, id: NodeId, style: &Style) -> Extent {
        // Percentages cannot be known yet and count as nothing.
        let outer = |width: Option<Length>| width.filter(|w| w.fraction == 0.0).map(|w| style.outer_width(w, 0.0));
        let (min, max) = (outer(style.min_width).unwrap_or(0.0), outer(style.max_width).unwrap_or(f32::MAX));
        let limit = |width: f32| width.min(max).max(min);
        let fixed = outer(style.width);
        let fits_contents = matches!(style.display, Display::Table | Display::InlineTable | Display::Cell);
        if let Some(width) = fixed.filter(|_| !fits_contents) {
            return Extent { min: limit(width), max: limit(width) };
        }
        let content = self.content_extent(id, style);
        // Tables and cells are never narrower than their contents.
        let Extent { min, max } = match fixed {
            Some(width) => Extent { min: limit(width).max(content.min), max: limit(width).max(content.min) },
            None => Extent { min: limit(content.min), max: limit(content.max) },
        };
        Extent { min: min.min(max), max }
    }

    /// The least width of the contents, whatever the style sheet says.
    pub(super) fn content_min(&mut self, id: NodeId, style: &Style) -> f32 {
        if form::control(self.doc, id).is_some() || self.image(id).is_some() {
            self.extent(id).min
        } else {
            self.content_extent(id, style).min
        }
    }

    fn content_extent(&mut self, id: NodeId, style: &Style) -> Extent {
        let inner = match style.display {
            Display::Flex | Display::InlineFlex => self.flex_extent(id, style),
            Display::Table | Display::InlineTable => self.table_extent(id, style),
            _ => self.children_extent(id),
        };
        let frame = style.frame_width(0.0);
        Extent { min: inner.min + frame, max: inner.max + frame }
    }

    /// The extent of the contents as lines and blocks.
    pub(super) fn children_extent(&mut self, id: NodeId) -> Extent {
        let mut measure = Measure::default();
        self.measure_children(id, &mut measure);
        measure.extent
    }

    fn margin_extent(&mut self, id: NodeId, style: &Style) -> Extent {
        let extent = self.extent(id);
        let margins = [1, 3].map(|side| style.margin[side].map_or(0.0, |m| m.pixels)).iter().sum::<f32>();
        Extent { min: extent.min + margins, max: extent.max + margins }
    }

    pub(super) fn text_extent(&mut self, id: NodeId) -> Extent {
        self.nodes_extent(std::iter::once(id))
    }

    /// The extent of nodes that are not all there is in their parent.
    pub(super) fn nodes_extent(&mut self, nodes: impl Iterator<Item = NodeId>) -> Extent {
        let mut measure = Measure::default();
        nodes.for_each(|node| self.measure_node(node, &mut measure));
        measure.extent
    }

    fn measure_children(&mut self, id: NodeId, measure: &mut Measure) {
        let doc = self.doc;
        doc.children(id).for_each(|child| self.measure_node(child, measure));
    }

    fn measure_node(&mut self, id: NodeId, measure: &mut Measure) {
        let doc = self.doc;
        let style = self.styles.get(id);
        if let Some(span) = doc.text_span(id) {
            self.measure_text(id, span, style, measure);
            return;
        }
        if style.display == Display::None || style.is_out_of_flow() {
            return;
        }
        if !style.is_inline() && style.float.is_none() {
            let extent = self.margin_extent(id, style);
            measure.add_block(extent);
            return;
        }
        let is_image = self.image(id).is_some();
        match doc.tag(id) {
            "br" => measure.end_line(),
            "wbr" => measure.allow_break(),
            "img" if !is_image => match doc.attr_span(id, "alt") {
                Some(alt) => self.measure_text(id, alt, style, measure),
                None => {
                    let width = self.fonts.width(style.face(), style.size, "[image]");
                    measure.add(Extent { min: width, max: width });
                }
            },
            _ if style.display == Display::Inline && !is_image && !style.has_box => self.measure_children(id, measure),
            _ if style.display == Display::Inline && !is_image => {
                let side = |side: usize| style.margin[side].map_or(0.0, |m| m.pixels) + style.frame(side, 0.0);
                let (start, end) = if style.rtl { (side(1), side(3)) } else { (side(3), side(1)) };
                measure.add(Extent { min: start, max: start });
                self.measure_children(id, measure);
                measure.add_end(end);
            }
            _ => {
                let extent = self.margin_extent(id, style);
                if style.wrap {
                    measure.allow_break();
                }
                measure.add(extent);
                if style.wrap {
                    measure.allow_break();
                }
            }
        }
    }

    fn measure_text(&mut self, id: NodeId, span: Span, style: &Style, measure: &mut Measure) {
        let space = self.fonts.advance(style.face(), ' ') * style.size;
        let mut end = span.start;
        for (i, line) in self.doc.str(span).split('\n').enumerate() {
            if i > 0 {
                end += 1;
                if style.keep_lines {
                    measure.end_line();
                }
            }
            for word in line.split_inclusive(|c: char| c.is_ascii_whitespace() || breaks_anywhere(c)) {
                let trimmed = word.trim_end_matches(|c: char| c.is_ascii_whitespace());
                let start = end;
                end += word.len() as u32;
                let trimmed_span = Span { start, end: start + trimmed.len() as u32 };
                let width = self.text_width(id, trimmed_span, style);
                measure.add(Extent { min: width, max: width });
                if trimmed.len() < word.len() {
                    // Not part of the extent until something follows it, unless
                    // spaces are kept.
                    measure.line += space;
                    if !style.wrap {
                        measure.unbroken += space;
                    }
                    if style.keep_spaces {
                        measure.add(Extent::default());
                    }
                }
                if style.wrap && (trimmed.len() < word.len() || word.ends_with(breaks_anywhere)) {
                    measure.allow_break();
                }
            }
        }
    }

    fn flex_extent(&mut self, id: NodeId, style: &Style) -> Extent {
        let doc = self.doc;
        let gap = style.gap.1.pixels;
        let mut total = Extent::default();
        let mut count = 0;
        for child in doc.children(id) {
            let child_style = self.styles.get(child);
            let extent = match doc.text_span(child) {
                Some(span) if doc.str(span).trim().is_empty() => continue,
                Some(_) => self.text_extent(child),
                None if child_style.display == Display::None || child_style.is_out_of_flow() => continue,
                None => self.margin_extent(child, child_style),
            };
            count += 1;
            if style.column {
                total = Extent { min: total.min.max(extent.min), max: total.max.max(extent.max) };
            } else {
                let min = if style.wrap_items { total.min.max(extent.min) } else { total.min + extent.min };
                total = Extent { min, max: total.max + extent.max };
            }
        }
        if !style.column && count > 1 {
            let gaps = gap * (count - 1) as f32;
            total.max += gaps;
            total.min += if style.wrap_items { 0.0 } else { gaps };
        }
        total
    }

    /// The size of a form control. Percentages need the container's width.
    pub(super) fn control_size(
        &mut self,
        id: NodeId,
        control: Control,
        style: &Style,
        container: Option<f32>,
    ) -> (f32, f32) {
        let (doc, size) = (self.doc, style.size);
        let number = |attr, default: f32| {
            doc.attr(id, attr).and_then(|v| v.parse().ok()).filter(|v| *v > 0.0).unwrap_or(default)
        };
        let mut width = |text: &str| self.fonts.width(Face::REGULAR, size, text);
        let (natural, height) = match control {
            Control::Hidden => return (0.0, 0.0),
            Control::Checkbox | Control::Radio => return (size, size),
            Control::Text | Control::Password => (number("size", 20.0) * size * 0.65, size * 1.7),
            Control::TextArea => (number("cols", 20.0) * size * 0.65, number("rows", 2.0) * size * 1.3 + size * 0.4),
            Control::Submit | Control::Button => (width(&form::label(doc, id)) + size * 1.2, size * 1.7),
            Control::Select => {
                let widths = form::options(doc, id).into_iter().map(|o| width(&doc.text_content(o)));
                (widths.fold(0.0, f32::max) + size * 2.2, size * 1.7)
            }
        };
        let fixed = style.width.filter(|w| w.fraction == 0.0 || container.is_some());
        let fixed = fixed.map(|w| style.outer_width(w, container.unwrap_or(0.0)));
        (style.clamp_width(fixed.unwrap_or(natural), container.unwrap_or(0.0)), height)
    }
}
