// SPDX-License-Identifier: GPL-3.0-or-later
//! Which photo items are selected in the grid (SPECIFICATION §12.1, §12.2): click,
//! Ctrl+click, Shift+click, and the arrow keys. Positions are visible positions in the grid.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    selected: BTreeSet<usize>,
    /// Where Shift+click and Shift+arrow ranges start.
    anchor: Option<usize>,
    /// The item with the keyboard focus, shown in the details panel.
    current: Option<usize>,
}

/// A key that moves the current item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
    First,
    Last,
}

impl Selection {
    pub fn selected(&self) -> &BTreeSet<usize> {
        &self.selected
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    pub fn contains(&self, pos: usize) -> bool {
        self.selected.contains(&pos)
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Selects only `pos`.
    pub fn select_only(&mut self, pos: usize) {
        self.selected = BTreeSet::from([pos]);
        self.anchor = Some(pos);
        self.current = Some(pos);
    }

    /// A click: plain selects only `pos`; Ctrl adds or removes it; Shift selects the range
    /// from the anchor (adding to the selection with Ctrl as well).
    pub fn click(&mut self, pos: usize, ctrl: bool, shift: bool) {
        match (ctrl, shift) {
            (_, true) => {
                let anchor = self.anchor.unwrap_or(pos);
                if !ctrl {
                    self.selected.clear();
                }
                self.selected.extend(anchor.min(pos)..=anchor.max(pos));
                self.anchor = Some(anchor);
                self.current = Some(pos);
            }
            (true, false) => {
                if !self.selected.remove(&pos) {
                    self.selected.insert(pos);
                }
                self.anchor = Some(pos);
                self.current = Some(pos);
            }
            (false, false) => self.select_only(pos),
        }
    }

    /// A right-click on `pos`, before its menu is shown (as in Explorer): a photo outside the
    /// selection becomes the only one selected; one inside it keeps the selection and becomes
    /// the current photo, so the menu acts on everything selected.
    pub fn context_click(&mut self, pos: usize) {
        if self.selected.contains(&pos) {
            self.current = Some(pos);
        } else {
            self.select_only(pos);
        }
    }

    pub fn select_all(&mut self, len: usize) {
        self.selected = (0..len).collect();
        if self.current.is_none_or(|c| c >= len) {
            self.current = (len > 0).then_some(0);
        }
        self.anchor = self.current;
    }

    /// Moves the current item with an arrow key (`columns` items per grid row). With `extend`
    /// (Shift), the selection becomes the range from the anchor. Returns the new current item.
    pub fn move_current(
        &mut self,
        mv: Move,
        columns: usize,
        len: usize,
        extend: bool,
    ) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let columns = columns.max(1);
        let to = match self.current.filter(|&c| c < len) {
            None => 0,
            Some(c) => match mv {
                Move::Left => c.saturating_sub(1),
                Move::Right => (c + 1).min(len - 1),
                Move::Up => c.checked_sub(columns).unwrap_or(c),
                Move::Down => {
                    if c + columns < len {
                        c + columns
                    } else {
                        c
                    }
                }
                Move::First => 0,
                Move::Last => len - 1,
            },
        };
        if extend {
            self.click(to, false, true);
        } else {
            self.select_only(to);
        }
        Some(to)
    }

    /// A click in a list shown in another order (the sorted preview table): as [`Self::click`],
    /// but a Shift range runs through `order` (positions, top to bottom).
    pub fn click_in_order(&mut self, order: &[usize], pos: usize, ctrl: bool, shift: bool) {
        if !shift {
            self.click(pos, ctrl, false);
            return;
        }
        let anchor = self.anchor.unwrap_or(pos);
        let row = |p: usize| order.iter().position(|&o| o == p);
        let (Some(a), Some(b)) = (row(anchor), row(pos)) else {
            self.click(pos, ctrl, false);
            return;
        };
        if !ctrl {
            self.selected.clear();
        }
        self.selected.extend(order[a.min(b)..=a.max(b)].iter().copied());
        self.anchor = Some(anchor);
        self.current = Some(pos);
    }

    /// Up, Down, Home or End in a list shown in `order`; Left and Right do nothing. With
    /// `extend` (Shift), the selection becomes the range from the anchor. Returns the new
    /// current item.
    pub fn move_in_order(&mut self, order: &[usize], mv: Move, extend: bool) -> Option<usize> {
        let last = order.len().checked_sub(1)?;
        let row = self.current.and_then(|c| order.iter().position(|&o| o == c));
        let to = match (row, mv) {
            (_, Move::Left | Move::Right) => return None,
            (None, _) | (_, Move::First) => 0,
            (_, Move::Last) => last,
            (Some(r), Move::Up) => r.saturating_sub(1),
            (Some(r), Move::Down) => (r + 1).min(last),
        };
        let pos = order[to];
        if extend {
            self.click_in_order(order, pos, false, true);
        } else {
            self.select_only(pos);
        }
        Some(pos)
    }

    /// Replaces the selection after the items moved (the caller maps the old positions to the
    /// new ones).
    pub fn remap(&mut self, map: impl Fn(usize) -> Option<usize>) {
        self.selected = self.selected.iter().filter_map(|&p| map(p)).collect();
        self.anchor = self.anchor.and_then(&map);
        self.current = self.current.and_then(&map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(s: &Selection) -> Vec<usize> {
        s.selected().iter().copied().collect()
    }

    #[test]
    fn clicks_with_ctrl_and_shift() {
        let mut s = Selection::default();
        s.click(2, false, false);
        assert_eq!(sel(&s), [2]);
        s.click(5, false, true);
        assert_eq!(sel(&s), [2, 3, 4, 5]);
        s.click(0, false, true);
        assert_eq!(sel(&s), [0, 1, 2], "the range is from the anchor, replacing the last");
        s.click(4, true, false);
        assert_eq!(sel(&s), [0, 1, 2, 4]);
        s.click(1, true, false);
        assert_eq!(sel(&s), [0, 2, 4]);
        assert_eq!(s.current(), Some(1));
        s.click(6, true, true);
        assert_eq!(sel(&s), [0, 1, 2, 3, 4, 5, 6], "Ctrl+Shift adds the range from the anchor");
    }

    /// The maintainer's rule (2026-12-01): a right-click on an unselected photo selects only
    /// it; on a selected one it keeps the selection.
    #[test]
    fn right_click_selects_like_explorer() {
        let mut s = Selection::default();
        s.context_click(3);
        assert_eq!(sel(&s), [3], "nothing selected: the photo under the pointer");
        s.click(5, false, true);
        assert_eq!(sel(&s), [3, 4, 5]);
        s.context_click(4);
        assert_eq!(sel(&s), [3, 4, 5], "inside the selection: kept");
        assert_eq!(s.current(), Some(4));
        s.context_click(8);
        assert_eq!(sel(&s), [8], "outside the selection: only that photo");
        assert_eq!(s.current(), Some(8));
        // A Shift+click afterwards runs from the right-clicked photo.
        s.click(6, false, true);
        assert_eq!(sel(&s), [6, 7, 8]);
    }

    #[test]
    fn arrows_move_through_the_grid() {
        let mut s = Selection::default();
        assert_eq!(s.move_current(Move::Right, 4, 10, false), Some(0), "starts at the first");
        assert_eq!(s.move_current(Move::Down, 4, 10, false), Some(4));
        assert_eq!(s.move_current(Move::Down, 4, 10, false), Some(8));
        assert_eq!(s.move_current(Move::Down, 4, 10, false), Some(8), "no row below");
        assert_eq!(s.move_current(Move::Up, 4, 10, false), Some(4));
        assert_eq!(s.move_current(Move::Left, 4, 10, true), Some(3));
        assert_eq!(s.move_current(Move::Left, 4, 10, true), Some(2));
        assert_eq!(sel(&s), [2, 3, 4]);
        assert_eq!(s.move_current(Move::Last, 4, 10, false), Some(9));
        assert_eq!(sel(&s), [9]);
        assert_eq!(s.move_current(Move::Right, 4, 0, false), None);
    }

    #[test]
    fn a_sorted_list_selects_ranges_in_its_own_order() {
        let order = [4, 0, 3, 1, 2];
        let mut s = Selection::default();
        s.click_in_order(&order, 0, false, false);
        s.click_in_order(&order, 1, false, true);
        assert_eq!(sel(&s), [0, 1, 3], "rows 0, 3 and 1 lie between, in the list's order");
        s.click_in_order(&order, 2, true, false);
        assert_eq!(sel(&s), [0, 1, 2, 3]);
        assert_eq!(s.move_in_order(&order, Move::Up, false), Some(1));
        assert_eq!(sel(&s), [1]);
        assert_eq!(s.move_in_order(&order, Move::Up, true), Some(3));
        assert_eq!(sel(&s), [1, 3]);
        assert_eq!(s.move_in_order(&order, Move::First, false), Some(4));
        assert_eq!(s.move_in_order(&order, Move::Up, false), Some(4), "already at the top");
        assert_eq!(s.move_in_order(&order, Move::Last, false), Some(2));
        assert_eq!(s.move_in_order(&order, Move::Down, false), Some(2), "already at the bottom");
        assert_eq!(s.move_in_order(&order, Move::Left, false), None);
        assert_eq!(s.move_in_order(&[], Move::Down, false), None);
    }

    #[test]
    fn select_all_and_remap() {
        let mut s = Selection::default();
        s.select_all(3);
        assert_eq!(sel(&s), [0, 1, 2]);
        assert_eq!(s.current(), Some(0));
        s.remap(|p| (p != 1).then_some(p * 10));
        assert_eq!(sel(&s), [0, 20]);
    }
}
