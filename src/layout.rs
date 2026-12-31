//! Turns the document into positioned items, using block and inline flow plus
//! a simple version of automatic table layout.

use crate::canvas::{Color, Rect};
use crate::dom::{Document, NodeId, Span};
use crate::font::{ASCENT, DESCENT, Face, Fonts};
use crate::form::{self, Control};
use crate::style::{Align, BoxStyle, Display, Style, compute};
use std::collections::HashMap;

/// Something to draw. `node` is what the user is pointing at when over it.
pub struct Item {
    pub rect: Rect,
    pub node: NodeId,
    pub kind: ItemKind,
    /// What separates it from the item before.
    pub gap: Gap,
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
        underline: bool,
        strike: bool,
    },
    Control(Control),
    /// A horizontal rule or a table cell's outline.
    Frame,
}

#[derive(Clone, Copy)]
pub enum Text {
    Document(Span),
    Static(&'static str),
    /// The marker of a numbered list item.
    Number(u32),
}

#[derive(Default)]
pub struct Layout {
    pub items: Vec<Item>,
    pub height: f32,
    /// The positions of elements that a URL fragment can refer to.
    anchors: Vec<(NodeId, f32)>,
}

impl Layout {
    pub fn new(doc: &Document, fonts: &mut Fonts, width: f32, scale: f32) -> Layout {
        let margin = 8.0 * scale;
        let mut layouter = Layouter { doc, fonts, scale, out: Layout::default(), extents: HashMap::new() };
        let mut flow = Flow::new(margin, margin, width - 2.0 * margin);
        layouter.children(&mut flow, crate::dom::ROOT, &Style::root(16.0 * scale));
        layouter.finish_line(&mut flow);
        let mut layout = layouter.out;
        layout.height = flow.y + margin;
        layout.items.shrink_to_fit();
        layout.anchors.shrink_to_fit();
        layout
    }

    pub fn anchor(&self, doc: &Document, name: &str) -> Option<f32> {
        let matches = |n: NodeId| doc.attr(n, "id") == Some(name) || doc.attr(n, "name") == Some(name);
        self.anchors.iter().find(|(n, _)| matches(*n)).map(|(_, y)| *y)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<NodeId> {
        self.items.iter().rfind(|i| !matches!(i.kind, ItemKind::Frame) && i.rect.contains(x, y)).map(|i| i.node)
    }
}

/// A piece of a line that is never broken up.
struct Fragment {
    node: NodeId,
    kind: ItemKind,
    width: f32,
    /// Width of the space before it, which disappears at the start of a line.
    space: f32,
    gap: Gap,
    /// Whether a line can be broken before it.
    can_break: bool,
    /// Extent above and below the baseline.
    ascent: f32,
    descent: f32,
}

/// The state of filling a column with content.
struct Flow {
    left: f32,
    width: f32,
    /// The bottom of what has been placed so far.
    y: f32,
    /// Space owed before the next content. Adjoining margins collapse here.
    margin: f32,
    align: Align,
    line: Vec<Fragment>,
    line_width: f32,
    /// Width of whitespace seen since the last fragment.
    space: Option<f32>,
    /// Line breaks since the last fragment.
    gap: Gap,
    /// Set by `<wbr>`.
    can_break: bool,
    /// A list marker waiting for the first line of its item.
    marker: Option<(NodeId, ItemKind, f32)>,
}

impl Flow {
    fn new(left: f32, y: f32, width: f32) -> Flow {
        Flow {
            left,
            width: width.max(1.0),
            y,
            margin: 0.0,
            align: Align::Left,
            line: Vec::new(),
            line_width: 0.0,
            space: None,
            gap: Gap::Lines(1),
            can_break: false,
            marker: None,
        }
    }

    fn apply_margin(&mut self) {
        self.y += std::mem::take(&mut self.margin);
    }
}

/// The widths content can take: with a break at every opportunity, and with
/// none.
#[derive(Clone, Copy, Default)]
struct Extent {
    min: f32,
    max: f32,
    /// The length of the line being measured.
    line: f32,
}

impl Extent {
    fn add(&mut self, width: f32) {
        self.min = self.min.max(width);
        self.line += width;
        self.max = self.max.max(self.line);
    }

    fn add_block(&mut self, inner: Extent, indent: f32) {
        self.min = self.min.max(inner.min + indent);
        self.max = self.max.max(inner.max + indent);
        self.line = 0.0;
    }
}

struct Cell {
    node: NodeId,
    style: Style,
    row: usize,
    column: usize,
    columns: usize,
    rows: usize,
}

#[derive(Default)]
struct Table {
    captions: Vec<NodeId>,
    cells: Vec<Cell>,
    rows: usize,
    columns: Vec<Extent>,
}

struct Layouter<'a> {
    doc: &'a Document,
    fonts: &'a mut Fonts,
    scale: f32,
    out: Layout,
    /// Measured tables and cells, so that nesting does not repeat the work.
    extents: HashMap<NodeId, Extent>,
}

impl Layouter<'_> {
    fn children(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let doc = self.doc;
        let list_start = doc.attr(id, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
        let mut number = if doc.tag(id) == "ol" { list_start } else { 0 };
        for child in doc.children(id) {
            if let Some(span) = doc.text_span(child) {
                self.text(flow, child, span, style);
                continue;
            }
            let (child_style, boxed) = compute(doc, child, style);
            if boxed.display == Display::None {
                continue;
            }
            if boxed.display == Display::ListItem {
                self.set_marker(flow, child, &child_style, number);
                number = number.saturating_add(u32::from(number > 0));
            }
            self.element(flow, child, &child_style, &boxed);
        }
    }

    fn set_marker(&mut self, flow: &mut Flow, id: NodeId, style: &Style, number: u32) {
        self.finish_line(flow);
        let (text, width) = match number {
            0 => (Text::Static("•"), self.fonts.width(Face::Regular, style.size, "• ")),
            n => (Text::Number(n), self.fonts.width(Face::Regular, style.size, &format!("{n}. "))),
        };
        flow.marker = Some((id, text_kind(text, &Style { bold: false, italic: false, ..*style }), width));
    }

    fn element(&mut self, flow: &mut Flow, id: NodeId, style: &Style, boxed: &BoxStyle) {
        let doc = self.doc;
        if doc.attr(id, "id").is_some() || doc.attr(id, "name").is_some() {
            self.out.anchors.push((id, flow.y + flow.margin.max(boxed.margin)));
        }
        if let Some(control) = form::control(doc, id) {
            self.control(flow, id, control, style);
            return;
        }
        match (doc.tag(id), boxed.display) {
            ("br", _) => {
                self.line_break(flow, style);
            }
            ("wbr", _) => flow.can_break = true,
            ("img", _) => {
                let kind = match (doc.attr_span(id, "alt"), doc.ancestors(id).any(|a| doc.tag(a) == "a")) {
                    (Some(alt), _) if !doc.str(alt).trim().is_empty() => {
                        self.words(flow, id, alt, style);
                        return;
                    }
                    // Without this, a link around an image could not be followed.
                    (_, true) => text_kind(Text::Static("[image]"), style),
                    _ => return,
                };
                let width = self.fonts.width(style.face(), style.size, "[image]");
                self.place(flow, text_fragment(id, kind, width, style));
            }
            ("hr", _) => {
                self.finish_line(flow);
                flow.margin = flow.margin.max(boxed.margin);
                flow.apply_margin();
                let rect = Rect::new(flow.left, flow.y, flow.width, self.scale.max(1.0));
                self.out.items.push(Item { rect, node: id, kind: ItemKind::Frame, gap: Gap::None });
                flow.y += rect.h;
                flow.margin = boxed.margin;
            }
            (_, Display::Inline) => self.children(flow, id, style),
            (_, display) => {
                self.finish_line(flow);
                flow.margin = flow.margin.max(boxed.margin);
                let (left, width) = (flow.left, flow.width);
                // Never indent so far that nothing fits any more.
                let (before, after) = boxed.indent;
                if width - before - after > 6.0 * style.size {
                    flow.left += before;
                    flow.width -= before + after;
                }
                match display {
                    Display::Table => self.table(flow, id, style),
                    _ => self.children(flow, id, style),
                }
                self.finish_line(flow);
                (flow.left, flow.width) = (left, width);
                flow.margin = flow.margin.max(boxed.margin);
                if display == Display::ListItem {
                    flow.marker = None;
                }
            }
        }
    }

    fn text(&mut self, flow: &mut Flow, id: NodeId, span: Span, style: &Style) {
        if !style.pre {
            self.words(flow, id, span, style);
            return;
        }
        let mut start = span.start;
        for (i, line) in self.doc.str(span).split('\n').enumerate() {
            if i > 0 {
                self.line_break(flow, style);
            }
            let end = start + line.len() as u32;
            self.word(flow, id, Span { start, end }, style);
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
                start = end;
            } else if breaks_anywhere(c) {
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
        flow.align = style.align;
        let text = self.doc.str(span);
        let width = self.fonts.width(style.face(), style.size, text);
        if width <= flow.width {
            let kind = text_kind(Text::Document(span), style);
            self.place(flow, text_fragment(id, kind, width, style));
            return;
        }
        // Too long for any line, so break it between characters.
        let (mut start, mut width) = (span.start, 0.0);
        for (i, c) in text.char_indices() {
            let advance = self.fonts.advance(style.face(), c) * style.size;
            let end = span.start + i as u32;
            if width + advance > flow.width && end > start {
                let kind = text_kind(Text::Document(Span { start, end }), style);
                self.place(flow, text_fragment(id, kind, width, style));
                flow.can_break = true;
                (start, width) = (end, 0.0);
            }
            width += advance;
        }
        let kind = text_kind(Text::Document(Span { start, end: span.end }), style);
        self.place(flow, text_fragment(id, kind, width, style));
    }

    fn control(&mut self, flow: &mut Flow, id: NodeId, control: Control, style: &Style) {
        if control == Control::Hidden {
            return;
        }
        let (width, height) = self.control_size(id, control, style.size);
        flow.align = style.align;
        flow.can_break = true;
        let (ascent, descent) = (height * 0.72, height * 0.28);
        let kind = ItemKind::Control(control);
        let width = width.min(flow.width);
        let fragment = Fragment { node: id, kind, width, space: 0.0, gap: Gap::None, can_break: true, ascent, descent };
        self.place(flow, fragment);
    }

    fn control_size(&mut self, id: NodeId, control: Control, size: f32) -> (f32, f32) {
        let doc = self.doc;
        let number = |attr, default: f32| {
            doc.attr(id, attr).and_then(|v| v.parse().ok()).filter(|v| *v > 0.0).unwrap_or(default)
        };
        let mut width = |text: &str| self.fonts.width(Face::Regular, size, text);
        match control {
            Control::Hidden => (0.0, 0.0),
            Control::Checkbox | Control::Radio => (size, size),
            Control::Text | Control::Password => (number("size", 20.0) * size * 0.65, size * 1.7),
            Control::TextArea => (number("cols", 20.0) * size * 0.65, number("rows", 2.0) * size * 1.3 + size * 0.4),
            Control::Submit | Control::Button => (width(&form::label(doc, id)) + size * 1.2, size * 1.7),
            Control::Select => {
                let widths = form::options(doc, id).into_iter().map(|o| width(&doc.text_content(o)));
                (widths.fold(0.0, f32::max) + size * 2.2, size * 1.7)
            }
        }
    }

    /// Adds a fragment to the current line, starting a new one when it is full.
    fn place(&mut self, flow: &mut Flow, mut fragment: Fragment) {
        let space = flow.space.take();
        fragment.can_break = space.is_some() | std::mem::take(&mut flow.can_break);
        fragment.space = space.unwrap_or(0.0);
        fragment.gap = std::mem::take(&mut flow.gap).max(if space.is_some() { Gap::Space } else { Gap::None });
        let fits = |flow: &Flow, f: &Fragment| flow.line_width + f.space + f.width <= flow.width;
        if !flow.line.is_empty() && !fits(flow, &fragment) {
            // "link" and "," are separate fragments but must stay together, so
            // the break may have to go before earlier fragments.
            let last_break = flow.line.iter().rposition(|f| f.can_break).filter(|i| *i > 0);
            if let (false, Some(i)) = (fragment.can_break, last_break) {
                let mut tail = flow.line.split_off(i);
                self.wrap_line(flow);
                tail[0].space = 0.0;
                flow.line_width = tail.iter().map(|f| f.space + f.width).sum();
                flow.line = tail;
            }
            if fragment.can_break || !fits(flow, &fragment) {
                self.wrap_line(flow);
            }
        }
        if flow.line.is_empty() {
            fragment.space = 0.0;
        }
        flow.line_width += fragment.space + fragment.width;
        flow.line.push(fragment);
    }

    /// Handles `<br>` and line breaks in preformatted text.
    fn line_break(&mut self, flow: &mut Flow, style: &Style) {
        if flow.line.is_empty() {
            flow.apply_margin();
            flow.y += (ASCENT + DESCENT) * style.size;
        }
        self.wrap_line(flow);
        flow.gap = Gap::Lines(if let Gap::Lines(n) = flow.gap { n.saturating_add(1) } else { 1 });
    }

    /// Ends the line at the edge of a block.
    fn finish_line(&mut self, flow: &mut Flow) {
        self.wrap_line(flow);
        flow.gap = flow.gap.max(Gap::Lines(1));
    }

    /// Turns the current line, if there is one, into items.
    fn wrap_line(&mut self, flow: &mut Flow) {
        flow.space = None;
        flow.can_break = false;
        if flow.line.is_empty() {
            return;
        }
        flow.apply_margin();
        let ascent = flow.line.iter().map(|f| f.ascent).fold(0.0, f32::max);
        let descent = flow.line.iter().map(|f| f.descent).fold(0.0, f32::max);
        let baseline = flow.y + ascent;
        let width: f32 = flow.line.iter().map(|f| f.space + f.width).sum();
        let mut x = flow.left
            + match flow.align {
                Align::Left => 0.0,
                Align::Center => (flow.width - width).max(0.0) / 2.0,
                Align::Right => (flow.width - width).max(0.0),
            };
        if let Some((node, kind, width)) = flow.marker.take() {
            let size = if let ItemKind::Text { size, .. } = kind { size } else { 0.0 };
            let rect = Rect::new(flow.left - width, baseline - ASCENT * size, width, (ASCENT + DESCENT) * size);
            self.out.items.push(Item { rect, node, kind, gap: Gap::None });
        }
        let first = self.out.items.len();
        for f in flow.line.drain(..) {
            x += f.space;
            let rect = Rect::new(x, baseline - f.ascent, f.width, f.ascent + f.descent);
            x += f.width;
            // Join words of the same text node into one item.
            if let Some(last) = self.out.items[first..].last_mut()
                && last.node == f.node
                && let ItemKind::Text { text: Text::Document(a), .. } = &mut last.kind
                && let ItemKind::Text { text: Text::Document(b), .. } = f.kind
                && b.start - a.end <= 1
            {
                a.end = b.end;
                last.rect.w = x - last.rect.x;
                continue;
            }
            self.out.items.push(Item { rect, node: f.node, kind: f.kind, gap: f.gap });
        }
        flow.line_width = 0.0;
        flow.y += ascent + descent;
    }

    fn table(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let table = self.read_table(id, style);
        for &caption in &table.captions {
            let (style, boxed) = compute(self.doc, caption, style);
            self.element(flow, caption, &style, &boxed);
        }
        flow.apply_margin();
        let widths = column_widths(&table.columns, flow.width);
        // Where each column starts, and where the last one ends.
        let mut lefts = vec![flow.left];
        lefts.extend(widths.iter().scan(flow.left, |x, w| {
            *x += w;
            Some(*x)
        }));
        let has_border = self.doc.attr(id, "border").is_some_and(|b| b != "0");
        let padding = self.padding();

        let mut row_bottoms = vec![flow.y; table.rows + 1];
        let mut frames = Vec::new();
        let mut cells = table.cells.iter().peekable();
        // Bottoms of cells by the last row they cover.
        let mut spanning: Vec<(usize, f32)> = Vec::new();
        for row in 0..table.rows {
            let top = row_bottoms[row];
            let mut bottom = top;
            while let Some(cell) = cells.next_if(|c| c.row == row) {
                let (left, right) = (lefts[cell.column], lefts[cell.column + cell.columns]);
                if self.doc.attr(cell.node, "id").is_some() {
                    self.out.anchors.push((cell.node, top));
                }
                let mut inner = Flow::new(left + padding, top + padding, right - left - 2.0 * padding);
                self.children(&mut inner, cell.node, &cell.style);
                self.finish_line(&mut inner);
                spanning.push((row + cell.rows - 1, inner.y + padding));
                frames.push((cell, left, right));
            }
            spanning.retain(|(last_row, cell_bottom)| {
                if *last_row == row {
                    bottom = bottom.max(*cell_bottom);
                }
                *last_row > row
            });
            row_bottoms[row + 1] = bottom;
        }
        if has_border {
            for (cell, left, right) in frames {
                let (top, bottom) = (row_bottoms[cell.row], row_bottoms[cell.row + cell.rows]);
                let rect = Rect::new(left, top, right - left + self.scale, bottom - top + self.scale);
                self.out.items.push(Item { rect, node: cell.node, kind: ItemKind::Frame, gap: Gap::None });
            }
        }
        flow.y = row_bottoms[table.rows];
    }

    fn padding(&self) -> f32 {
        3.0 * self.scale
    }

    /// Assigns cells to rows and columns, and measures the columns.
    fn read_table(&mut self, id: NodeId, style: &Style) -> Table {
        let mut table = Table::default();
        let mut rows = Vec::new();
        self.collect_rows(id, style, &mut rows, &mut table.captions);
        table.rows = rows.len();
        // For each column, how many more rows are taken by a cell from above.
        let mut taken: Vec<usize> = Vec::new();
        for (row, (row_id, row_style)) in rows.iter().enumerate() {
            let mut column = 0;
            for node in self.doc.children(*row_id).filter(|n| matches!(self.doc.tag(*n), "td" | "th")) {
                let (style, boxed) = compute(self.doc, node, row_style);
                if boxed.display == Display::None {
                    continue;
                }
                while taken.get(column).is_some_and(|t| *t > 0) {
                    column += 1;
                }
                let span = |attr| self.doc.attr(node, attr).and_then(|s| s.trim().parse::<usize>().ok());
                let columns = span("colspan").unwrap_or(1).clamp(1, 100);
                // 0 means "all remaining rows".
                let remaining = table.rows - row;
                let rows = span("rowspan").filter(|s| *s > 0 && *s < remaining);
                let rows = rows.unwrap_or(if span("rowspan").is_some() { remaining } else { 1 });
                taken.resize(taken.len().max(column + columns), 0);
                taken[column..column + columns].fill(rows);
                table.cells.push(Cell { node, style, row, column, columns, rows });
                column += columns;
            }
            taken.iter_mut().for_each(|t| *t = t.saturating_sub(1));
        }
        table.columns = vec![Extent::default(); taken.len()];
        // Cells spanning several columns only widen them if they have to.
        for wide in [false, true] {
            for cell in table.cells.iter().filter(|c| (c.columns > 1) == wide) {
                let extent = self.cell_extent(cell);
                let columns = &mut table.columns[cell.column..cell.column + cell.columns];
                let missing_min = extent.min - columns.iter().map(|c| c.min).sum::<f32>();
                let missing_max = extent.max - columns.iter().map(|c| c.max).sum::<f32>();
                for column in columns {
                    column.min += missing_min.max(0.0) / cell.columns as f32;
                    column.max += missing_max.max(0.0) / cell.columns as f32;
                }
            }
        }
        table
    }

    fn collect_rows(&self, id: NodeId, style: &Style, rows: &mut Vec<(NodeId, Style)>, captions: &mut Vec<NodeId>) {
        for child in self.doc.children(id) {
            let (style, boxed) = compute(self.doc, child, style);
            match self.doc.tag(child) {
                _ if boxed.display == Display::None => {}
                "caption" => captions.push(child),
                "tr" => rows.push((child, style)),
                _ => self.collect_rows(child, &style, rows, captions),
            }
        }
    }

    fn cell_extent(&mut self, cell: &Cell) -> Extent {
        if let Some(extent) = self.extents.get(&cell.node) {
            return *extent;
        }
        let mut extent = Extent::default();
        self.measure(cell.node, &cell.style, &mut extent);
        // The extra pixel protects against rounding errors.
        let extra = 2.0 * self.padding() + 1.0;
        let extent = Extent { min: extent.min + extra, max: extent.max + extra, line: 0.0 };
        self.extents.insert(cell.node, extent);
        extent
    }

    /// Finds out how wide the contents of an element want to be.
    fn measure(&mut self, id: NodeId, style: &Style, extent: &mut Extent) {
        let doc = self.doc;
        for child in doc.children(id) {
            if let Some(span) = doc.text_span(child) {
                self.measure_text(doc.str(span), style, extent);
                continue;
            }
            let (style, boxed) = compute(doc, child, style);
            if boxed.display == Display::None {
                continue;
            }
            if let Some(control) = form::control(doc, child) {
                extent.add(self.control_size(child, control, style.size).0);
                continue;
            }
            match (doc.tag(child), boxed.display) {
                ("br", _) => extent.line = 0.0,
                ("img", _) => self.measure_text(doc.attr(child, "alt").unwrap_or("[image]"), &style, extent),
                (_, Display::Inline) => self.measure(child, &style, extent),
                (_, Display::Table) => {
                    let inner = match self.extents.get(&child) {
                        Some(inner) => *inner,
                        None => {
                            let columns = self.read_table(child, &style).columns;
                            let sum = |f: fn(&Extent) -> f32| columns.iter().map(f).sum();
                            let inner = Extent { min: sum(|c| c.min), max: sum(|c| c.max), line: 0.0 };
                            self.extents.insert(child, inner);
                            inner
                        }
                    };
                    extent.add_block(inner, 0.0);
                }
                _ => {
                    let mut inner = Extent::default();
                    self.measure(child, &style, &mut inner);
                    extent.add_block(inner, boxed.indent.0 + boxed.indent.1);
                }
            }
        }
    }

    fn measure_text(&mut self, text: &str, style: &Style, extent: &mut Extent) {
        if style.pre {
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    extent.line = 0.0;
                }
                extent.add(self.fonts.width(style.face(), style.size, line));
            }
            return;
        }
        let space = self.fonts.advance(style.face(), ' ') * style.size;
        for word in text.split_inclusive(|c: char| c.is_ascii_whitespace() || breaks_anywhere(c)) {
            let trimmed = word.trim_end_matches(|c: char| c.is_ascii_whitespace());
            if !trimmed.is_empty() {
                extent.add(self.fonts.width(style.face(), style.size, trimmed));
            }
            if trimmed.len() < word.len() {
                extent.line += space;
            }
        }
    }
}

fn text_kind(text: Text, style: &Style) -> ItemKind {
    let Style { size, color, underline, strike, .. } = *style;
    ItemKind::Text { text, size, color, face: style.face(), underline, strike }
}

fn text_fragment(node: NodeId, kind: ItemKind, width: f32, style: &Style) -> Fragment {
    let ascent = ASCENT * style.size + style.raise;
    let descent = DESCENT * style.size - style.raise;
    Fragment { node, kind, width, space: 0.0, gap: Gap::None, can_break: false, ascent, descent }
}

/// Chinese and Japanese can be broken between any two characters.
fn breaks_anywhere(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}

fn column_widths(columns: &[Extent], available: f32) -> Vec<f32> {
    let min: f32 = columns.iter().map(|c| c.min).sum();
    let max: f32 = columns.iter().map(|c| c.max).sum();
    let width = |c: &Extent| {
        if max <= available {
            c.max
        } else if min < available {
            // Share the space left over in proportion to what each could use.
            c.min + (c.max - c.min) * (available - min) / (max - min)
        } else {
            c.min * available / min
        }
    };
    columns.iter().map(width).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;

    /// Lays out HTML and describes each item as "text@x,y" in whole pixels.
    fn render(html: &str, width: f32) -> (Vec<String>, Layout) {
        let doc = parse(html);
        let layout = Layout::new(&doc, &mut Fonts::default(), width, 1.0);
        let describe = |item: &Item| {
            let text = match item.kind {
                ItemKind::Text { text: Text::Document(span), .. } => doc.str(span).to_string(),
                ItemKind::Text { text: Text::Static(text), .. } => text.to_string(),
                ItemKind::Text { text: Text::Number(n), .. } => format!("{n}."),
                ItemKind::Control(control) => format!("{control:?}"),
                ItemKind::Frame => "frame".to_string(),
            };
            format!("{text}@{},{}", item.rect.x as i32, item.rect.y as i32)
        };
        (layout.items.iter().map(describe).collect(), layout)
    }

    fn texts(html: &str, width: f32) -> Vec<String> {
        render(html, width).0.into_iter().map(|s| s.split('@').next().unwrap().to_string()).collect()
    }

    #[test]
    fn wraps_lines() {
        assert_eq!(texts("aaa bbb  ccc", 85.0), ["aaa bbb", "ccc"]);
        assert_eq!(texts("aaa <a href=x>bbb</a>, c", 80.0), ["aaa", "bbb", ", c"]);
        // "bbb," moves to the next line as one.
        let (items, _) = render("aaa <a href=x>bbb</a>,", 75.0);
        assert!(items[1].starts_with("bbb@8,28") && items[2].contains(",28"), "{items:?}");
        assert_eq!(texts("wwwwwwwwww", 60.0), ["www", "www", "www", "w"]);
        // Room for two and a half characters, whichever font they come from.
        let character = Fonts::default().width(Face::Regular, 16.0, "日");
        assert_eq!(texts("日本語日本語", 16.0 + 2.5 * character).len(), 3);
    }

    #[test]
    fn blocks_and_margins() {
        let (items, layout) = render("<p>a</p><div><p>b</div>c<br><br>d", 300.0);
        // Lines are 20.32 pixels high and margins of 16 pixels collapse.
        assert_eq!(items, ["a@8,24", "b@8,60", "c@8,96", "d@8,137"]);
        assert_eq!(layout.height as i32, 165);
        assert_eq!(texts("<pre>a  b\n\n c</pre>", 300.0), ["a  b", " c"]);
        assert_eq!(texts("<p hidden>x<title>y</title>z", 300.0), Vec::<String>::new());
    }

    #[test]
    fn lists() {
        let (items, _) = render("<ol start=9><li>a<li>b<ul><li>c</ul></ol>", 300.0);
        let names: Vec<_> = items.iter().map(|i| i.split('@').next().unwrap()).collect();
        assert_eq!(names, ["9.", "a", "10.", "b", "•", "c"]);
        assert!(items[1].starts_with("a@48,") && items[5].starts_with("c@88,"));
    }

    #[test]
    fn tables() {
        let (items, _) =
            render("<table border=1><tr><td rowspan=2>a<td>b<td>c<tr><td colspan=2>d<tr><td>e</table>", 500.0);
        let at = |name: &str| {
            let item = items.iter().find(|i| i.starts_with(&format!("{name}@"))).unwrap();
            let (x, y) = item[2..].split_once(',').unwrap();
            (x.parse::<i32>().unwrap(), y.parse::<i32>().unwrap())
        };
        assert_eq!(at("a").1, at("c").1);
        assert_eq!(at("b").0, at("d").0);
        assert_eq!(at("a").0, at("e").0);
        assert!(at("b").0 > at("a").0 && at("c").0 > at("b").0);
        assert!(at("d").1 > at("b").1 && at("e").1 > at("d").1);
        assert_eq!(items.iter().filter(|i| i.starts_with("frame")).count(), 5);
    }

    #[test]
    fn narrow_tables_stay_inside() {
        let words = "word ".repeat(50);
        let (_, layout) = render(&format!("<table><tr><td>{words}<td>{words}<td>x</table>"), 200.0);
        assert!(layout.items.iter().all(|i| i.rect.x + i.rect.w <= 193.0));
    }

    #[test]
    fn anchors_and_hits() {
        let doc = parse("<p>a<p id=x>b<a name=y href=z>link</a>");
        let layout = Layout::new(&doc, &mut Fonts::default(), 300.0, 1.0);
        assert_eq!(layout.anchor(&doc, "x").unwrap() as i32, 60);
        assert_eq!(layout.anchor(&doc, "y").unwrap() as i32, 60);
        let link = layout.hit(30.0, 70.0).unwrap();
        assert!(doc.ancestors(link).any(|n| doc.tag(n) == "a"));
        assert_eq!(layout.hit(200.0, 70.0), None);
    }

    /// The main thread has only 1 MB of stack on Windows.
    #[test]
    fn deep_nesting_fits_the_stack() {
        for html in ["<div>", "<table><td>", "<b>", "<ul><li>"] {
            let html = html.repeat(1000) + "x";
            let run = move || Layout::new(&parse(&html), &mut Fonts::default(), 500.0, 1.0).height;
            let height = std::thread::Builder::new().stack_size(1 << 20).spawn(run).unwrap().join();
            assert!(height.unwrap() > 0.0);
        }
    }
}
