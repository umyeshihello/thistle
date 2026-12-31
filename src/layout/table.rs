//! Tables, with a simple version of automatic column widths (CSS 2 section 17).

use super::flow::Flow;
use super::measure::Extent;
use super::{Layouter, Mark};
use crate::canvas::Rect;
use crate::dom::NodeId;
use crate::style::{Display, Style, Vertical};

struct Cell {
    node: NodeId,
    row: usize,
    column: usize,
    columns: usize,
    rows: usize,
}

struct Row {
    /// `None` if the cells were not inside a row.
    node: Option<NodeId>,
    cells: Vec<NodeId>,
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
struct Placed<'a> {
    cell: &'a Cell,
    from: Mark,
    to: Mark,
    /// Without what is shared with neighbours.
    rect: Rect,
}

impl Layouter<'_> {
    pub(super) fn table(&mut self, flow: &mut Flow, id: NodeId, style: &Style) {
        let grid = self.read_grid(id);
        for &caption in &grid.captions {
            self.block(flow, caption, self.styles.get(caption));
        }
        self.finish_line(flow);
        flow.apply_margin();
        if grid.rows.is_empty() {
            // Not really a table, only styled as one.
            if grid.captions.is_empty() {
                self.contents(flow, id);
            }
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
                self.add_anchor(cell.node, top);
                let from = self.mark();
                let height = self.place_box(cell.node, self.styles.get(cell.node), (left, top), width, flow.width);
                let rect = Rect::new(left, top, width, height);
                placed.push(Placed { cell, from, to: self.mark(), rect });
                spanning.push((index + cell.rows - 1, top + height));
            }
            let row_style = row.node.map(|node| self.styles.get(node));
            let mut bottom = top + row_style.map_or(0.0, |s| s.outer_height(0.0, 0.0));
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
            let bottom = tops[cell.cell.row + cell.cell.rows] - spacing;
            self.finish_cell(cell, bottom, style.collapse_borders);
        }
        flow.y = tops[grid.rows.len()];
    }

    /// Extends a cell to the bottom of its row and aligns its contents.
    fn finish_cell(&mut self, placed: Placed, bottom: f32, collapse: bool) {
        let Placed { cell, from, to, mut rect } = placed;
        let style = self.styles.get(cell.node);
        let free = bottom - rect.y - rect.h;
        let contents = Mark { items: from.items + self.decoration_count(cell.node, style), ..from };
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
        self.end_box(from.items, cell.node, style, rect);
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
        Extent { min: min + spacing, max: max + spacing }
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
            for &node in cells {
                while taken.get(column).is_some_and(|t| *t > 0) {
                    column += 1;
                }
                let span = |attr| self.doc.attr(node, attr).and_then(|s| s.trim().parse::<usize>().ok());
                let columns = span("colspan").unwrap_or(1).clamp(1, 100);
                // 0 means "all remaining rows".
                let rows = match span("rowspan") {
                    Some(0) => row_count - row,
                    Some(rows) => rows.min(row_count - row),
                    None => 1,
                };
                taken.resize(taken.len().max(column + columns), 0);
                taken[column..column + columns].fill(rows);
                grid.cells.push(Cell { node, row, column, columns, rows });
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
                let extent = self.extent(cell.node);
                let style = self.styles.get(cell.node);
                let columns = &mut grid.columns[cell.column..cell.column + cell.columns];
                if !wide && let Some(width) = style.width {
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
        // Cells that are not inside a row share one with their neighbours.
        let mut has_loose_row = false;
        for child in self.doc.children(id).filter(|c| self.doc.text_span(*c).is_none()) {
            let style = self.styles.get(child);
            if style.is_out_of_flow() {
                continue;
            }
            match style.display {
                Display::None => continue,
                Display::Cell if has_loose_row => {
                    if let Some(row) = grid.rows.last_mut() {
                        row.cells.push(child);
                    }
                    continue;
                }
                Display::Cell => {
                    grid.rows.push(Row { node: None, cells: vec![child] });
                    has_loose_row = true;
                    continue;
                }
                Display::Caption => grid.captions.push(child),
                Display::Row => {
                    let is_cell = |n: &NodeId| {
                        let style = self.styles.get(*n);
                        self.doc.text_span(*n).is_none() && style.display != Display::None
                    };
                    let cells = self.doc.children(child).filter(is_cell).collect();
                    grid.rows.push(Row { node: Some(child), cells });
                }
                _ => self.collect_rows(child, grid),
            }
            has_loose_row = false;
        }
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
