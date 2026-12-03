// SPDX-License-Identifier: GPL-3.0-or-later
//! The preview table (SPECIFICATION §12.1, ROADMAP Phase 3d): one row per photo with its
//! number, source files, existing date, new date and time, archive names, status and
//! warnings. It can be sorted by any column for viewing; the photos' order is changed only in
//! the grid. Rows grow with their number of files or warnings, so their tops are kept here,
//! and only the rows near the view are handed to the window, as for the grid's tiles.

use std::cmp::Ordering;
use std::ops::Range;

use jiff::civil::DateTime;
use rgscan_core::grouping::natural_cmp;

use crate::TableRow;

/// Keep in step with the table's text in main.slint (logical pixels).
pub const LINE_HEIGHT: f32 = 20.0;
pub const ROW_PADDING: f32 = 8.0;
/// Rows kept above and below the view, in screens.
const MARGIN_SCREENS: f32 = 1.0;

/// The table's columns, in the window's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Seq,
    Sources,
    Existing,
    NewDate,
    Destinations,
    Status,
    Warnings,
}

impl Column {
    const ALL: [Column; 7] = [
        Column::Seq,
        Column::Sources,
        Column::Existing,
        Column::NewDate,
        Column::Destinations,
        Column::Status,
        Column::Warnings,
    ];

    pub fn at(index: i32) -> Option<Column> {
        usize::try_from(index).ok().and_then(|i| Self::ALL.get(i)).copied()
    }

    pub fn index(self) -> i32 {
        Self::ALL.iter().position(|c| *c == self).unwrap_or(0) as i32
    }
}

/// A photo's state in the table. The order is the order of a sort by status: what needs
/// attention first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Error,
    Warning,
    /// Its files are missing from the scan folder.
    Missing,
    Ready,
    /// Left out because its existing date is set to Exclude.
    LeftOut,
    Excluded,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Error => "Error",
            Status::Warning => "Warning",
            Status::Missing => "Missing",
            Status::Ready => "Ready",
            Status::LeftOut => "Left out",
            Status::Excluded => "Excluded",
        }
    }

    /// How the window colours it: 0 ready, 1 warning, 2 error, 3 quiet (not archived).
    pub fn kind(self) -> i32 {
        match self {
            Status::Ready => 0,
            Status::Warning | Status::Missing => 1,
            Status::Error => 2,
            Status::LeftOut | Status::Excluded => 3,
        }
    }
}

/// One photo's row, worked out by [`crate::event_view::EventView::table_rows`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowData {
    /// The photo's position in the grid.
    pub pos: usize,
    pub seq: Option<u32>,
    pub sources: Vec<String>,
    /// The existing date and the choice for it; empty if there is none.
    pub existing: String,
    /// The existing date alone, for sorting.
    pub existing_key: String,
    pub new_date: String,
    pub new_key: Option<DateTime>,
    pub destinations: Vec<String>,
    pub status: Status,
    pub warnings: Vec<String>,
}

impl RowData {
    fn lines(&self) -> usize {
        self.sources.len().max(self.destinations.len()).max(self.warnings.len()).max(1)
    }

    fn height(&self) -> f32 {
        self.lines() as f32 * LINE_HEIGHT + ROW_PADDING
    }

    /// True if the row has nothing in `column`: such rows go last, whichever way it is sorted.
    fn is_empty(&self, column: Column) -> bool {
        match column {
            Column::Seq | Column::Status => false,
            Column::Sources => self.sources.is_empty(),
            Column::Existing => self.existing_key.is_empty(),
            Column::NewDate => self.new_key.is_none(),
            Column::Destinations => self.destinations.is_empty(),
            Column::Warnings => self.warnings.is_empty(),
        }
    }

    fn compare(&self, other: &RowData, column: Column) -> Ordering {
        let first = |v: &[String]| v.first().cloned().unwrap_or_default();
        match column {
            // Grid order: excluded photos have no number but keep their place.
            Column::Seq => self.pos.cmp(&other.pos),
            Column::Sources => natural_cmp(&first(&self.sources), &first(&other.sources)),
            Column::Existing => self.existing_key.cmp(&other.existing_key),
            Column::NewDate => self.new_key.cmp(&other.new_key),
            Column::Destinations => {
                natural_cmp(&first(&self.destinations), &first(&other.destinations))
            }
            Column::Status => self.status.cmp(&other.status),
            Column::Warnings => first(&self.warnings).cmp(&first(&other.warnings)),
        }
    }
}

/// The positions in the order the table shows them. `sort` is a column and true for
/// descending; `None` is the grid's order. Ties keep the grid's order.
pub fn sorted(rows: &[RowData], sort: Option<(Column, bool)>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    if let Some((column, descending)) = sort {
        order.sort_by(|&x, &y| {
            let (a, b) = (&rows[x], &rows[y]);
            a.is_empty(column)
                .cmp(&b.is_empty(column))
                .then_with(|| {
                    let o = a.compare(b, column);
                    if descending { o.reverse() } else { o }
                })
                .then(a.pos.cmp(&b.pos))
        });
    }
    order.into_iter().map(|i| rows[i].pos).collect()
}

/// The table of the open event.
#[derive(Debug, Clone, Default)]
pub struct Table {
    /// By position.
    rows: Vec<RowData>,
    /// Positions, top to bottom.
    order: Vec<usize>,
    /// The top of each shown row, and the bottom of the last one at the end.
    tops: Vec<f32>,
    sort: Option<(Column, bool)>,
    /// Scroll offset and height of the view, in logical pixels.
    viewport: (f32, f32),
}

impl Table {
    /// New rows (after any change), sorted as before.
    pub fn set_rows(&mut self, rows: Vec<RowData>) {
        self.rows = rows;
        self.arrange();
    }

    /// A click on a column's heading: sort by it, or the other way if it is already sorted
    /// by it. Sorting by number ascending is the grid's order.
    pub fn sort_by(&mut self, column: Column) {
        self.sort = match (self.sort, column) {
            (None, Column::Seq) => Some((Column::Seq, true)),
            (_, Column::Seq) => None,
            (Some((c, descending)), _) if c == column => Some((column, !descending)),
            _ => Some((column, false)),
        };
        self.arrange();
    }

    /// The sorted column and whether it is descending. The grid's order shows as sorted by
    /// number.
    pub fn sort(&self) -> (i32, bool) {
        match self.sort {
            Some((c, d)) => (c.index(), d),
            None => (Column::Seq.index(), false),
        }
    }

    fn arrange(&mut self) {
        self.order = sorted(&self.rows, self.sort);
        self.tops = Vec::with_capacity(self.order.len() + 1);
        let mut y = 0.0;
        for &pos in &self.order {
            self.tops.push(y);
            y += self.rows.get(pos).map_or(LINE_HEIGHT + ROW_PADDING, RowData::height);
        }
        self.tops.push(y);
    }

    pub fn order(&self) -> &[usize] {
        &self.order
    }

    pub fn content_height(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    pub fn set_viewport(&mut self, offset: f32, height: f32) {
        self.viewport = (offset.max(0.0), height);
    }

    /// The shown rows (indices into [`Self::order`]) on screen, with a screen above and below.
    pub fn visible(&self) -> Range<usize> {
        let (offset, height) = self.viewport;
        let margin = height * MARGIN_SCREENS;
        let n = self.order.len();
        let starts = &self.tops[..n];
        // The first row whose bottom is below the top of the range.
        let first = self.tops[1..].partition_point(|&bottom| bottom <= offset - margin);
        let end = starts.partition_point(|&top| top < offset + height + margin);
        first.min(end)..end
    }

    /// The offset that brings the photo at `pos` into view, if it is not in view.
    pub fn scroll_for(&self, pos: usize) -> Option<f32> {
        let row = self.order.iter().position(|&p| p == pos)?;
        let (top, bottom) = (self.tops[row], self.tops[row + 1]);
        let (offset, height) = self.viewport;
        if top < offset {
            Some(top)
        } else if bottom > offset + height && height > 0.0 {
            Some(bottom - height)
        } else {
            None
        }
    }

    /// The window's rows near the view. `selected` and `current` say how each is marked.
    pub fn window_rows(
        &self,
        selected: impl Fn(usize) -> bool,
        current: Option<usize>,
    ) -> Vec<TableRow> {
        self.visible()
            .filter_map(|i| {
                let pos = self.order[i];
                let r = self.rows.get(pos)?;
                Some(TableRow {
                    pos: pos as i32,
                    y: self.tops[i],
                    height: r.height(),
                    seq: r.seq.map(|n| format!("{n:04}")).unwrap_or_else(|| "–".into()).into(),
                    sources: r.sources.join("\n").into(),
                    existing: r.existing.as_str().into(),
                    new_date: r.new_date.as_str().into(),
                    destinations: r.destinations.join("\n").into(),
                    status: r.status.label().into(),
                    kind: r.status.kind(),
                    warnings: r.warnings.join("\n").into(),
                    selected: selected(pos),
                    current: current == Some(pos),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pos: usize, source: &str, status: Status) -> RowData {
        RowData {
            pos,
            seq: Some(pos as u32 + 1),
            sources: vec![source.into()],
            existing: String::new(),
            existing_key: String::new(),
            new_date: String::new(),
            new_key: None,
            destinations: vec![format!("{source} out")],
            status,
            warnings: Vec::new(),
        }
    }

    fn rows() -> Vec<RowData> {
        let mut r = vec![
            row(0, "FastFoto_10.jpg", Status::Ready),
            row(1, "FastFoto_9.jpg", Status::Error),
            row(2, "FastFoto_2.jpg", Status::Warning),
            row(3, "FastFoto_1.jpg", Status::Ready),
        ];
        r[1].existing_key = "2011-03-05".into();
        r[3].existing_key = "2009".into();
        r[2].warnings = vec!["b".into(), "a".into()];
        r[0].warnings = vec!["c".into()];
        r[3].sources.push("FastFoto_1_b.jpg".into());
        r
    }

    #[test]
    fn sorting_is_for_viewing_and_keeps_the_grid_order_for_ties() {
        let r = rows();
        assert_eq!(sorted(&r, None), [0, 1, 2, 3]);
        assert_eq!(sorted(&r, Some((Column::Seq, true))), [3, 2, 1, 0]);
        assert_eq!(sorted(&r, Some((Column::Sources, false))), [3, 2, 1, 0], "natural order");
        assert_eq!(sorted(&r, Some((Column::Status, false))), [1, 2, 0, 3], "errors first");
        // Rows with nothing in the column go last either way.
        assert_eq!(sorted(&r, Some((Column::Existing, false))), [3, 1, 0, 2]);
        assert_eq!(sorted(&r, Some((Column::Existing, true))), [1, 3, 0, 2]);
        assert_eq!(sorted(&r, Some((Column::Warnings, false))), [2, 0, 1, 3]);
    }

    #[test]
    fn headings_toggle_the_direction_and_number_returns_to_the_grid_order() {
        let mut t = Table::default();
        t.set_rows(rows());
        assert_eq!(t.sort(), (0, false));
        t.sort_by(Column::Status);
        assert_eq!((t.sort(), t.order()), ((5, false), &[1, 2, 0, 3][..]));
        t.sort_by(Column::Status);
        assert_eq!((t.sort(), t.order()), ((5, true), &[0, 3, 2, 1][..]), "ties in grid order");
        t.sort_by(Column::Seq);
        assert_eq!((t.sort(), t.order()), ((0, false), &[0, 1, 2, 3][..]));
        t.sort_by(Column::Seq);
        assert_eq!((t.sort(), t.order()), ((0, true), &[3, 2, 1, 0][..]));
        // New rows keep the sort.
        t.set_rows(rows());
        assert_eq!(t.order(), [3, 2, 1, 0]);
    }

    #[test]
    fn rows_grow_with_their_lines_and_only_those_near_the_view_are_shown() {
        let mut t = Table::default();
        t.set_rows(rows());
        let one = LINE_HEIGHT + ROW_PADDING;
        let two = 2.0 * LINE_HEIGHT + ROW_PADDING;
        // Rows 0 (1 line), 1 (1), 2 (2 warnings), 3 (2 sources).
        assert_eq!(t.content_height(), 2.0 * one + 2.0 * two);
        t.set_viewport(0.0, one);
        assert_eq!(t.visible(), 0..2, "the screen and one screen below");
        t.set_viewport(2.0 * one + two, two);
        assert_eq!(t.visible(), 2..4);
        assert_eq!(t.scroll_for(0), Some(0.0));
        assert_eq!(t.scroll_for(3), None);
        t.set_viewport(0.0, one);
        assert_eq!(t.scroll_for(2), Some(2.0 * one + two - one));
        assert_eq!(t.scroll_for(9), None);
        let shown = t.window_rows(|p| p == 1, Some(1));
        assert_eq!(shown.len(), 2);
        assert_eq!(
            (shown[1].pos, shown[1].y, shown[1].selected, shown[1].current),
            (1, one, true, true)
        );
        assert_eq!(shown[0].seq, "0001");
    }

    #[test]
    fn a_thousand_rows_sort_quickly() {
        let many: Vec<RowData> = (0..1000)
            .map(|i| row(i, &format!("FastFoto_{}.jpg", 1000 - i), Status::Ready))
            .collect();
        let start = std::time::Instant::now();
        let mut t = Table::default();
        t.set_rows(many);
        t.sort_by(Column::Sources);
        assert_eq!(t.order()[0], 999);
        assert!(start.elapsed() < std::time::Duration::from_millis(200));
    }
}
