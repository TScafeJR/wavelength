//! A simplified automatic table layout: columns sized from their cells, rows as tall as their tallest cell.

use std::rc::Rc;

use super::block::shift_children;
use super::{BoxFragment, Content, Fragment, LRect, Layout, Model, Sides, Space};
use crate::dom::NodeId;
use crate::engine::style::{ComputedStyle, Display, Size, VerticalAlign};
use crate::units::Lu;

struct Cell {
    node: NodeId,
    column: usize,
    span: usize,
}

struct Row {
    node: NodeId,
    cells: Vec<Cell>,
}

impl Layout<'_> {
    fn table_rows(&self, table: NodeId) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut visit = vec![table];
        let mut pending: Vec<NodeId> = Vec::new();
        while let Some(parent) = visit.pop() {
            for child in self.children(parent) {
                if self.is_text(child) {
                    continue;
                }
                match self.style(child).display {
                    Display::TableRowGroup => pending.push(child),
                    Display::TableRow => rows.push(self.table_row(child)),
                    _ => {}
                }
            }
            // Row groups are walked in document order after their preceding rows.
            visit.extend(pending.drain(..).rev());
        }
        rows.sort_by_key(|row| row.node.index());
        rows
    }

    fn table_row(&self, row: NodeId) -> Row {
        let mut cells = Vec::new();
        let mut column = 0;
        for child in self.children(row) {
            if self.is_text(child) || self.style(child).display != Display::TableCell {
                continue;
            }
            let span = self
                .doc
                .element(child)
                .and_then(|element| element.attribute("colspan"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 1000);
            cells.push(Cell {
                node: child,
                column,
                span,
            });
            column += span;
        }
        Row { node: row, cells }
    }

    /// The minimum and maximum width of each column, and each column's percentage if it has one.
    fn table_columns(&self, rows: &[Row]) -> (Vec<Lu>, Vec<Lu>, Vec<Option<f32>>) {
        let count = rows
            .iter()
            .flat_map(|row| row.cells.iter().map(|cell| cell.column + cell.span))
            .max()
            .unwrap_or(0);
        let (mut min, mut max) = (vec![Lu::ZERO; count], vec![Lu::ZERO; count]);
        let mut percent: Vec<Option<f32>> = vec![None; count];
        for cell in rows
            .iter()
            .flat_map(|row| &row.cells)
            .filter(|cell| cell.span == 1)
        {
            let (cell_min, cell_max) = self.min_max(cell.node);
            min[cell.column] = min[cell.column].max(cell_min);
            max[cell.column] = max[cell.column].max(cell_max);
            if let Size::Length(length) = self.style(cell.node).width
                && length.pct > 0.0
                && length.px == 0.0
            {
                percent[cell.column] =
                    Some(percent[cell.column].map_or(length.pct, |p| p.max(length.pct)));
            }
        }
        // A spanning cell widens its columns evenly when they are too narrow for it.
        for cell in rows
            .iter()
            .flat_map(|row| &row.cells)
            .filter(|cell| cell.span > 1)
        {
            let (cell_min, cell_max) = self.min_max(cell.node);
            let range = cell.column..cell.column + cell.span;
            for (target, wanted) in [(&mut min, cell_min), (&mut max, cell_max)] {
                let have: Lu = target[range.clone()].iter().copied().sum();
                if wanted > have {
                    let share = (wanted - have) / cell.span as i32;
                    for width in &mut target[range.clone()] {
                        *width += share;
                    }
                }
            }
        }
        for index in 0..count {
            max[index] = max[index].max(min[index]);
        }
        (min, max, percent)
    }

    fn table_spacing(&self, style: &ComputedStyle) -> (Lu, Lu) {
        if style.border_collapse {
            (Lu::ZERO, Lu::ZERO)
        } else {
            (
                Lu::from_f32(style.border_spacing.0),
                Lu::from_f32(style.border_spacing.1),
            )
        }
    }

    pub(crate) fn table_min_max(&self, node: NodeId, style: &ComputedStyle) -> (Lu, Lu) {
        let rows = self.table_rows(node);
        let (min, max, _) = self.table_columns(&rows);
        let spacing = self.table_spacing(style).0 * (min.len() as i32 + 1);
        (
            min.iter().copied().sum::<Lu>() + spacing,
            max.iter().copied().sum::<Lu>() + spacing,
        )
    }

    /// Lays out a table's rows and cells into `frag` and returns the content height.
    pub(crate) fn layout_table(
        &self,
        node: NodeId,
        frag: &mut BoxFragment,
        content_w: Lu,
        model: &Model,
    ) -> Lu {
        let style = Rc::clone(&frag.style);
        let rows = self.table_rows(node);
        let (min, max, percent) = self.table_columns(&rows);
        let count = min.len();
        let (spacing_x, spacing_y) = self.table_spacing(&style);
        let available = (content_w - spacing_x * (count as i32 + 1)).clamp_min_zero();

        // Percentage columns first, then the rest between their minimum and maximum.
        let mut widths = vec![Lu::ZERO; count];
        let mut flexible = Vec::new();
        let mut used = Lu::ZERO;
        for index in 0..count {
            match percent[index] {
                Some(pct) => {
                    widths[index] = Lu::from_f32(available.to_f32() * pct / 100.0).max(min[index]);
                    used += widths[index];
                }
                None => flexible.push(index),
            }
        }
        let room = (available - used).clamp_min_zero();
        let (min_sum, max_sum): (Lu, Lu) = (
            flexible.iter().map(|&index| min[index]).sum(),
            flexible.iter().map(|&index| max[index]).sum(),
        );
        for &index in &flexible {
            widths[index] = if room >= max_sum {
                // Spare room is shared in proportion to what each column wanted.
                if max_sum.0 > 0 {
                    max[index] + (room - max_sum).mul_div(max[index], max_sum)
                } else {
                    room / flexible.len() as i32
                }
            } else if room <= min_sum || max_sum == min_sum {
                min[index]
            } else {
                min[index] + (room - min_sum).mul_div(max[index] - min[index], max_sum - min_sum)
            };
        }
        let mut starts = Vec::with_capacity(count);
        let mut x = spacing_x;
        for width in &widths {
            starts.push(x);
            x += *width + spacing_x;
        }

        let origin = (
            model.border.left + model.padding.left,
            model.border.top + model.padding.top,
        );
        let mut y = spacing_y;
        for row in &rows {
            let row_style = self.style(row.node);
            let mut laid_cells = Vec::new();
            let mut row_height = self
                .border_box_size(row_style.height, row_style, None, Lu::ZERO)
                .unwrap_or(Lu::ZERO);
            for cell in &row.cells {
                let end = (cell.column + cell.span).min(count);
                let width: Lu = widths[cell.column..end].iter().copied().sum::<Lu>()
                    + spacing_x * (cell.span as i32 - 1);
                let space = Space {
                    avail_w: width,
                    pct_h: None,
                    force_w: Some(width),
                    force_h: None,
                    shrink: false,
                };
                let laid = self.layout_box(cell.node, &space);
                row_height = row_height.max(laid.frag.rect.h);
                laid_cells.push((cell, laid));
            }
            let mut row_frag = BoxFragment {
                node: row.node,
                style: Rc::clone(row_style),
                rect: LRect {
                    x: origin.0 + spacing_x,
                    y: origin.1 + y,
                    w: (content_w - spacing_x * 2).clamp_min_zero(),
                    h: row_height,
                },
                border: Sides::default(),
                padding: Sides::default(),
                content: Content::None,
                children: Vec::new(),
                first_baseline: None,
                last_baseline: None,
                pending: Vec::new(),
                content_size: (Lu::ZERO, Lu::ZERO),
            };
            for (cell, laid) in laid_cells {
                let mut cell_frag = laid.frag;
                let spare = row_height - cell_frag.rect.h;
                // The cell fills the row; its content moves to where `vertical-align` asks.
                cell_frag.rect.h = row_height;
                let shift = match cell_frag.style.vertical_align {
                    VerticalAlign::Top | VerticalAlign::Baseline | VerticalAlign::TextTop => {
                        Lu::ZERO
                    }
                    VerticalAlign::Bottom | VerticalAlign::TextBottom => spare,
                    _ => spare / 2,
                };
                if shift.0 > 0 {
                    shift_children(&mut cell_frag, 0, Lu::ZERO, shift);
                }
                let x = starts.get(cell.column).copied().unwrap_or(Lu::ZERO) - spacing_x;
                cell_frag.rect.x = x;
                cell_frag.rect.y = Lu::ZERO;
                for mut entry in std::mem::take(&mut cell_frag.pending) {
                    entry.static_x += x;
                    row_frag.pending.push(entry);
                }
                row_frag.children.push(Fragment::Box(cell_frag));
            }
            let (row_x, row_y) = (row_frag.rect.x, row_frag.rect.y);
            self.adopt(frag, row_frag, row_x, row_y);
            y += row_height + spacing_y;
        }
        frag.content_size = (content_w, y);
        y
    }
}
