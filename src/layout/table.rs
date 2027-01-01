//! Tables, with a simple version of automatic column widths (CSS 2 section 17).

use super::flow::Flow;
use super::measure::Extent;
use super::{Layouter, Mark};
use crate::canvas::Rect;
use crate::dom::NodeId;
use crate::style::{Display, Space, Style, Vertical};

/// What is in a cell.
#[derive(Clone)]
enum Contents {
    Element(NodeId),
    /// Neighbours that are not in a cell, but need one (CSS 2 section 17.2.1).
    Loose(Vec<NodeId>),
}

struct Cell {
    contents: Contents,
    row: usize,
    column: usize,
    columns: usize,
    rows: usize,
}

struct Row {
    /// `None` if the cells were not inside a row.
    node: Option<NodeId>,
    cells: Vec<Contents>,
}

#[derive(Clone, Copy, Default)]
struct Column {
    min: f32,
    max: f32,
    /// Has a width in the style sheet.
    is_fixed: bool,
    /// Width as a fraction of the table's.
    fraction: f32,
}

#[derive(Default)]
struct Grid {
    captions: Vec<NodeId>,
    rows: Vec<Row>,
    cells: Vec<Cell>,
    columns: Vec<Column>,
}

/// A cell that has been laid out, but does not have its final height yet.
struct Placed {
    node: NodeId,
    /// The one after the last row it covers.
    end_row: usize,
    from: Mark,
    to: Mark,
    /// Without what is shared with neighbours.
    rect: Rect,
}

impl Layouter<'_> {
    pub(super) fn table(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let grid = self.read_grid(id);
        self.captions(flow, &grid, false);
        flow.apply_margin();
        if grid.rows.is_empty() {
            // Not really a table, only styled as one.
            if grid.captions.is_empty() {
                self.contents(flow, id);
            }
            self.captions(flow, &grid, true);
            return;
        }
        let spacing = if style.collapse_borders { 0.0 } else { style.border_spacing };
        let widths = column_widths(&grid.columns, flow.width - spacing * (grid.columns.len() + 1) as f32);
        // Where each column starts, and where one after the last would.
        let mut lefts = vec![flow.left + spacing];
        for width in &widths {
            lefts.push(lefts[lefts.len() - 1] + width + spacing);
        }

        let is_rtl = style.rtl;
        // The heights of rows are only known in the end.
        let space = Space { width: flow.width, height: None };
        let mut tops = vec![flow.y + spacing; grid.rows.len() + 1];
        let mut placed: Vec<Placed> = Vec::with_capacity(grid.cells.len());
        // Bottoms of cells by the last row they cover.
        let mut spanning: Vec<(usize, f32)> = Vec::new();
        let mut cells = grid.cells.iter().peekable();
        for (index, row) in grid.rows.iter().enumerate() {
            let top = tops[index];
            let start = row.node.map(|node| {
                self.add_anchor(node, top);
                (node, self.begin_box(node, self.styles.get(node)))
            });
            while let Some(cell) = cells.next_if(|c| c.row == index) {
                let left = lefts[cell.column];
                let width = lefts[cell.column + cell.columns] - spacing - left;
                let left = if is_rtl { flow.mirrored(left, width) } else { left };
                let height = match &cell.contents {
                    Contents::Element(node) => {
                        self.add_anchor(*node, top);
                        let from = self.mark();
                        let style = self.styles.get(*node);
                        let height = self.place_box(*node, style, (left, top), width, space, None);
                        let rect = Rect::new(left, top, width, height);
                        placed.push(Placed { node: *node, end_row: index + cell.rows, from, to: self.mark(), rect });
                        height
                    }
                    Contents::Loose(nodes) => {
                        let style = row.node.map_or(style, |row| self.styles.get(row));
                        let mut inner = Flow::new(left, top, width);
                        (inner.strut, inner.rtl) = (self.line_extent(style), style.rtl);
                        self.nodes(&mut inner, nodes.iter().copied());
                        self.finish_flow(&mut inner);
                        inner.y - top
                    }
                };
                spanning.push((index + cell.rows - 1, top + height));
            }
            let row_style = row.node.map(|node| self.styles.get(node));
            let nothing = Space { width: 0.0, height: None };
            let mut bottom = top + row_style.map_or(0.0, |s| s.outer_height(0.0, nothing));
            spanning.retain(|(last_row, cell_bottom)| {
                if *last_row == index {
                    bottom = bottom.max(*cell_bottom);
                }
                *last_row > index
            });
            tops[index + 1] = bottom + spacing;
            if let (Some((node, start)), Some(style)) = (start, row_style) {
                let width = lefts[lefts.len() - 1] - spacing - lefts[0];
                let left = if is_rtl { flow.mirrored(lefts[0], width) } else { lefts[0] };
                self.end_box(start, node, style, Rect::new(left, top, width, bottom - top));
            }
        }
        for cell in placed {
            let bottom = tops[cell.end_row] - spacing;
            self.finish_cell(cell, bottom, style.collapse_borders);
        }
        flow.y = tops[grid.rows.len()];
        self.captions(flow, &grid, true);
    }

    /// Lays out the captions that go above or below the table.
    fn captions(&mut self, flow: &mut Flow, grid: &Grid, below: bool) {
        for &caption in &grid.captions {
            let style = self.styles.get(caption);
            if style.caption_below == below {
                self.block(flow, caption, style);
            }
        }
        self.finish_line(flow);
    }

    /// Extends a cell to the bottom of its row and aligns its contents.
    fn finish_cell(&mut self, placed: Placed, bottom: f32, collapse: bool) {
        let Placed { node, from, to, mut rect, .. } = placed;
        let style = self.styles.get(node);
        let free = bottom - rect.y - rect.h;
        let contents = Mark { items: from.items + self.decoration_count(node, style), ..from };
        match style.vertical {
            Vertical::Top => {}
            Vertical::Middle => self.shift(contents, to, 0.0, (free / 2.0).round()),
            Vertical::Bottom => self.shift(contents, to, 0.0, free),
        }
        rect.h += free;
        if collapse {
            // Neighbouring borders cover each other.
            rect.w += style.border(1);
            rect.h += style.border(2);
        }
        self.end_box(from.items, node, style, rect);
    }

    pub(super) fn table_extent(&mut self, id: NodeId, style: &Style) -> Extent {
        let grid = self.read_grid(id);
        if grid.rows.is_empty() {
            return self.children_extent(id);
        }
        let spacing = if style.collapse_borders { 0.0 } else { style.border_spacing };
        let spacing = spacing * (grid.columns.len() + 1) as f32;
        let min = grid.columns.iter().map(|c| c.min).sum::<f32>();
        let max = grid.columns.iter().map(|c| c.max).sum::<f32>();
        // It is at least as wide as the longest word of a caption.
        let caption = grid.captions.iter().map(|c| self.extent(*c).min).fold(0.0, f32::max);
        Extent { min: (min + spacing).max(caption), max: (max + spacing).max(caption) }
    }

    /// Assigns cells to rows and columns, and measures the columns.
    fn read_grid(&mut self, id: NodeId) -> Grid {
        let mut grid = Grid::default();
        self.collect_rows(id, &mut grid);
        let row_count = grid.rows.len();
        // For each column, how many more rows are taken by a cell from above.
        let mut taken: Vec<usize> = Vec::new();
        for (row, Row { cells, .. }) in grid.rows.iter().enumerate() {
            let mut column = 0;
            for contents in cells {
                while taken.get(column).is_some_and(|t| *t > 0) {
                    column += 1;
                }
                let span = |attr| match contents {
                    Contents::Element(node) => self.doc.attr(*node, attr)?.trim().parse::<usize>().ok(),
                    Contents::Loose(_) => None,
                };
                let columns = span("colspan").unwrap_or(1).clamp(1, 100);
                // 0 means "all remaining rows".
                let rows = match span("rowspan") {
                    Some(0) => row_count - row,
                    Some(rows) => rows.min(row_count - row),
                    None => 1,
                };
                taken.resize(taken.len().max(column + columns), 0);
                taken[column..column + columns].fill(rows);
                grid.cells.push(Cell { contents: contents.clone(), row, column, columns, rows });
                column += columns;
            }
            taken.iter_mut().for_each(|t| *t = t.saturating_sub(1));
        }
        grid.columns = vec![Column::default(); taken.len()];
        self.measure_columns(&mut grid);
        grid
    }

    fn measure_columns(&mut self, grid: &mut Grid) {
        // Cells spanning several columns only widen them if they have to.
        for wide in [false, true] {
            for cell in grid.cells.iter().filter(|c| (c.columns > 1) == wide) {
                let (extent, width) = match &cell.contents {
                    Contents::Element(node) => (self.extent(*node), self.styles.get(*node).width),
                    Contents::Loose(nodes) => (self.nodes_extent(nodes.iter().copied()), None),
                };
                let columns = &mut grid.columns[cell.column..cell.column + cell.columns];
                if !wide && let Some(width) = width {
                    columns[0].is_fixed |= width.fraction == 0.0;
                    columns[0].fraction = columns[0].fraction.max(width.fraction);
                }
                let missing_min = extent.min - columns.iter().map(|c| c.min).sum::<f32>();
                let missing_max = extent.max - columns.iter().map(|c| c.max).sum::<f32>();
                for column in columns {
                    column.min += missing_min.max(0.0) / cell.columns as f32;
                    column.max += missing_max.max(0.0) / cell.columns as f32;
                }
            }
        }
    }

    fn collect_rows(&self, id: NodeId, grid: &mut Grid) {
        // What is not inside a row shares one with its neighbours.
        let mut loose = Vec::new();
        for child in self.doc.children(id) {
            let style = self.styles.get(child);
            if style.display == Display::None {
                continue;
            }
            let is_part = self.doc.text_span(child).is_none() && !style.is_out_of_flow();
            let display = if is_part { style.display } else { Display::Inline };
            match display {
                Display::Caption | Display::Row | Display::RowGroup => {}
                // Wrappers that should not be there, but have rows in them.
                Display::Block if self.has_table_parts(child) => {}
                _ => {
                    loose.push(child);
                    continue;
                }
            }
            self.add_loose_row(&mut loose, grid);
            match display {
                Display::Caption => grid.captions.push(child),
                Display::Row => {
                    let cells = self.cells(self.doc.children(child));
                    grid.rows.push(Row { node: Some(child), cells });
                }
                _ => self.collect_rows(child, grid),
            }
        }
        self.add_loose_row(&mut loose, grid);
    }

    fn has_table_parts(&self, id: NodeId) -> bool {
        self.doc.children(id).any(|child| {
            let is_text = self.doc.text_span(child).is_some();
            !is_text && matches!(self.styles.get(child).display, Display::RowGroup | Display::Row | Display::Cell)
        })
    }

    fn add_loose_row(&self, nodes: &mut Vec<NodeId>, grid: &mut Grid) {
        let cells = self.cells(nodes.drain(..));
        if !cells.is_empty() {
            grid.rows.push(Row { node: None, cells });
        }
    }

    /// The cells of a row. What is between them shares a cell of its own.
    fn cells(&self, nodes: impl Iterator<Item = NodeId>) -> Vec<Contents> {
        let mut cells = Vec::new();
        let mut loose = Vec::new();
        // Whether anything needs the cell to exist.
        let mut has_contents = false;
        for node in nodes {
            let style = self.styles.get(node);
            let text = self.doc.text_span(node);
            if text.is_none() && !style.is_out_of_flow() && style.display == Display::Cell {
                if std::mem::take(&mut has_contents) {
                    cells.push(Contents::Loose(std::mem::take(&mut loose)));
                }
                loose.clear();
                cells.push(Contents::Element(node));
                continue;
            }
            has_contents |= match text {
                Some(span) => !self.doc.str(span).trim_ascii().is_empty(),
                None => style.display != Display::None && !style.is_out_of_flow(),
            };
            loose.push(node);
        }
        if has_contents {
            cells.push(Contents::Loose(loose));
        }
        cells
    }
}

fn column_widths(columns: &[Column], available: f32) -> Vec<f32> {
    let available = available.max(0.0);
    // Columns with a percentage come first and the others share the rest.
    let fractions: f32 = columns.iter().map(|c| c.fraction).sum();
    let scale = if fractions > 1.0 { 1.0 / fractions } else { 1.0 };
    let others_min: f32 = columns.iter().filter(|c| c.fraction == 0.0).map(|c| c.min).sum();
    let limit = (available - others_min).max(0.0);
    let mut columns = columns.to_vec();
    for column in columns.iter_mut().filter(|c| c.fraction > 0.0) {
        let width = (column.fraction * scale * available).min(limit).max(column.min);
        (column.min, column.max) = (width, width);
    }

    let min: f32 = columns.iter().map(|c| c.min).sum();
    let max: f32 = columns.iter().map(|c| c.max).sum();
    if min >= available {
        return columns.iter().map(|c| c.min * available / min.max(1.0)).collect();
    }
    if max >= available {
        // Share the space left over in proportion to what each could use.
        let share = (available - min) / (max - min).max(f32::MIN_POSITIVE);
        return columns.iter().map(|c| c.min + (c.max - c.min) * share).collect();
    }
    // There is more than enough. Columns without a set width get it.
    let is_flexible = |c: &Column| c.fraction == 0.0 && !c.is_fixed;
    let any = columns.iter().any(is_flexible);
    let grows = |c: &Column| if !any || is_flexible(c) { c.max.max(1.0) } else { 0.0 };
    let total: f32 = columns.iter().map(grows).sum();
    columns.iter().map(|c| c.max + (available - max) * grows(c) / total).collect()
}
