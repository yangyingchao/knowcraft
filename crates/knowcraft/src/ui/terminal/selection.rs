// SPDX-License-Identifier: MIT

//! The run of cells a drag in the terminal selects, and the text it copies.

/// A cell in the screen's own coordinates, as `vt100` reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct GridPoint {
    pub(super) row: u16,
    pub(super) col: u16,
}

/// An anchored run of cells; the head follows the pointer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Selection {
    anchor: GridPoint,
    head: GridPoint,
}

impl Selection {
    pub(super) fn new(anchor: GridPoint) -> Self {
        Self {
            anchor,
            head: anchor,
        }
    }

    pub(super) fn drag_to(&mut self, head: GridPoint) {
        self.head = head;
    }

    /// Whether the drag covers more than the cell it started on.
    pub(super) fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub(super) fn contains(&self, row: u16, col: u16) -> bool {
        let (start, end) = self.bounds();
        if row < start.row || row > end.row {
            return false;
        }
        let after_start = row > start.row || col >= start.col;
        let before_end = row < end.row || col <= end.col;
        after_start && before_end
    }

    /// The first and last cell the drag covers, in either dragging direction.
    fn bounds(&self) -> (GridPoint, GridPoint) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    /// The selected cells as text, one line per row with trailing blanks cut.
    pub(super) fn text(&self, screen: &vt100::Screen) -> Option<String> {
        let (start, end) = self.bounds();
        let (rows, cols) = screen.size();
        let last_col = cols.get().saturating_sub(1);
        let mut lines = Vec::new();
        for row in start.row..=end.row.min(rows.get().saturating_sub(1)) {
            let first = if row == start.row { start.col } else { 0 };
            let last = if row == end.row { end.col } else { last_col };
            let mut line = String::new();
            for col in first..=last {
                if let Some(cell) = screen.cell(row, col) {
                    line.push_str(cell.contents());
                }
            }
            lines.push(line.trim_end().to_owned());
        }
        let text = lines.join("\n");
        (!text.is_empty()).then_some(text)
    }
}
