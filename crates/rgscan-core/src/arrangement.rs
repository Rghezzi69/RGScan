// SPDX-License-Identifier: GPL-3.0-or-later
//! The order and choices of an open event's photo items, and the event's date settings, with
//! undo and redo (ROADMAP Phase 2 and 3). Each committed change is one step: a move, an
//! exclusion, a rotation, an anchor, an existing-date decision, or a change to the precision,
//! start date or time, interval or the event's existing-date decision (the maintainer's
//! decision, 2026-12-02). The event's text fields are not part of undo.
//!
//! The arrangement holds every entry of the project, including hidden ones (see
//! [`Presence::Hidden`]), but the grid shows and edits only the visible ones (present and
//! missing). Positions in this module's functions are positions among the visible entries.
//! Hidden entries stay where they were relative to their neighbours.

use std::collections::{BTreeSet, HashMap};

use crate::dating::{Anchor, DatingFields, ExistingDateDecision};
use crate::project::{Entry, ItemRecord, Presence, Rotation};

/// How many edits can be undone.
pub const UNDO_LIMIT: usize = 200;

/// Which side of the photo a rotation applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The front and its enhanced copy, which always turn together.
    Front,
    Back,
}

/// What undo and redo restore.
#[derive(Debug, Clone, PartialEq, Default)]
struct Snapshot {
    entries: Vec<Entry>,
    dating: DatingFields,
}

#[derive(Debug, Clone, Default)]
pub struct Arrangement {
    entries: Vec<Entry>,
    dating: DatingFields,
    /// Indexes into `entries` of the visible entries, in order.
    visible: Vec<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl Arrangement {
    pub fn new(entries: Vec<Entry>, dating: DatingFields) -> Self {
        let mut a = Self { entries, dating, ..Self::default() };
        a.reindex();
        a
    }

    fn reindex(&mut self) {
        self.visible = (0..self.entries.len())
            .filter(|&i| self.entries[i].presence != Presence::Hidden)
            .collect();
    }

    /// The number of visible entries.
    pub fn len(&self) -> usize {
        self.visible.len()
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }

    /// The visible entry at `pos`.
    pub fn get(&self, pos: usize) -> Option<&Entry> {
        self.visible.get(pos).map(|&i| &self.entries[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.visible.iter().map(|&i| &self.entries[i])
    }

    /// Positions of the visible entries by [`ItemRecord::key`](crate::project::ItemRecord::key).
    pub fn positions(&self) -> HashMap<String, usize> {
        self.iter().enumerate().map(|(p, e)| (e.record.key(), p)).collect()
    }

    /// All records, hidden ones included, for the project file.
    pub fn records(&self) -> Vec<ItemRecord> {
        self.entries.iter().map(|e| e.record.clone()).collect()
    }

    /// The sequence number of each visible entry: excluded entries have none, and the numbers
    /// after them close up. Missing entries keep their number, so the numbers do not jump when
    /// a disconnected drive comes back.
    pub fn sequence_numbers(&self) -> Vec<Option<u32>> {
        let mut n = 0;
        self.iter()
            .map(|e| {
                (!e.record.excluded).then(|| {
                    n += 1;
                    n
                })
            })
            .collect()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { entries: self.entries.clone(), dating: self.dating.clone() }
    }

    fn restore(&mut self, s: Snapshot) -> Snapshot {
        let now = self.snapshot();
        self.entries = s.entries;
        self.dating = s.dating;
        now
    }

    /// Applies `edit` to the entries; if it changed anything, records the old state for undo.
    fn edit(&mut self, edit: impl FnOnce(&mut Vec<Entry>, &[usize])) -> bool {
        let visible = self.visible.clone();
        self.change(|entries, _| edit(entries, &visible))
    }

    /// Applies a change to the entries or the date settings as one undo step.
    fn change(&mut self, change: impl FnOnce(&mut Vec<Entry>, &mut DatingFields)) -> bool {
        let before = self.snapshot();
        change(&mut self.entries, &mut self.dating);
        if self.snapshot() == before {
            return false;
        }
        self.undo.push(before);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.reindex();
        true
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else { return false };
        let now = self.restore(previous);
        self.redo.push(now);
        self.reindex();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        let now = self.restore(next);
        self.undo.push(now);
        self.reindex();
        true
    }

    /// The event's date settings.
    pub fn dating(&self) -> &DatingFields {
        &self.dating
    }

    /// Changes the event's date settings, as one undo step. Returns false if nothing changed.
    pub fn set_dating(&mut self, f: impl FnOnce(&mut DatingFields)) -> bool {
        self.change(|_, dating| f(dating))
    }

    /// Sets or removes the anchor of the visible entry at `pos`.
    pub fn set_anchor(&mut self, pos: usize, anchor: Option<Anchor>) -> bool {
        self.edit(|entries, visible| {
            if let Some(&i) = visible.get(pos) {
                entries[i].record.anchor = anchor;
            }
        })
    }

    /// Removes the anchors of the selected entries, as one undo step. Works at any precision
    /// (the maintainer's request, 2026-12-03). Returns false if none had an anchor.
    pub fn remove_anchors(&mut self, selected: &BTreeSet<usize>) -> bool {
        self.edit(|entries, visible| {
            for &pos in selected {
                if let Some(&i) = visible.get(pos) {
                    entries[i].record.anchor = None;
                }
            }
        })
    }

    /// Sets the selected entries' own existing-date decision, or clears it (`None`) so the
    /// event's applies.
    pub fn set_existing_date(
        &mut self,
        selected: &BTreeSet<usize>,
        decision: Option<ExistingDateDecision>,
    ) -> bool {
        self.edit(|entries, visible| {
            for &pos in selected {
                if let Some(&i) = visible.get(pos) {
                    entries[i].record.existing_date = decision;
                }
            }
        })
    }

    /// Moves the selected entries, keeping their order, so they sit before the entry now at
    /// visible position `slot` (or at the end if `slot` is the number of entries). This is a
    /// drag and drop onto the gap before `slot`.
    pub fn move_to(&mut self, selected: &BTreeSet<usize>, slot: usize) -> bool {
        let selected: Vec<usize> = selected.iter().copied().filter(|&p| p < self.len()).collect();
        if selected.is_empty() {
            return false;
        }
        let slot = slot.min(self.len());
        self.edit(|entries, visible| {
            let moving: BTreeSet<usize> = selected.iter().map(|&p| visible[p]).collect();
            // The first unselected visible entry at or after `slot` is where they go before.
            let before = visible[slot..].iter().copied().find(|i| !moving.contains(i));
            let mut taken = Vec::new();
            let mut rest = Vec::new();
            for (i, e) in std::mem::take(entries).into_iter().enumerate() {
                if moving.contains(&i) {
                    taken.push(e);
                } else {
                    rest.push((i, e));
                }
            }
            let at = match before {
                Some(b) => rest.iter().position(|(i, _)| *i == b).unwrap_or(rest.len()),
                None => {
                    // After the last visible unselected entry, so hidden ones that follow it
                    // stay after the moved block only if they were already at the end.
                    match visible.iter().rev().find(|i| !moving.contains(i)) {
                        Some(last) => {
                            rest.iter().position(|(i, _)| i == last).map_or(rest.len(), |p| p + 1)
                        }
                        None => rest.len(),
                    }
                }
            };
            let mut out: Vec<Entry> = rest.into_iter().map(|(_, e)| e).collect();
            out.splice(at..at, taken);
            *entries = out;
        })
    }

    /// Moves each run of selected entries one place left (`-1`) or right (`1`), as with
    /// Ctrl+← and Ctrl+→. A run already at the start (or end) stays.
    pub fn nudge(&mut self, selected: &BTreeSet<usize>, step: i32) -> bool {
        let len = self.len();
        let selected: BTreeSet<usize> = selected.iter().copied().filter(|&p| p < len).collect();
        if selected.is_empty() || step == 0 {
            return false;
        }
        // The new visible order, as positions.
        let mut order: Vec<usize> = (0..len).collect();
        let mut sel = vec![false; len];
        for &p in &selected {
            sel[p] = true;
        }
        if step < 0 {
            for p in 1..len {
                if sel[p] && !sel[p - 1] {
                    order.swap(p, p - 1);
                    sel.swap(p, p - 1);
                }
            }
        } else {
            for p in (0..len.saturating_sub(1)).rev() {
                if sel[p] && !sel[p + 1] {
                    order.swap(p, p + 1);
                    sel.swap(p, p + 1);
                }
            }
        }
        self.reorder_visible(&order)
    }

    /// Puts the visible entries in the order given by `order` (old positions); hidden entries
    /// keep their slots.
    fn reorder_visible(&mut self, order: &[usize]) -> bool {
        self.edit(|entries, visible| {
            let moved: Vec<Entry> = order.iter().map(|&p| entries[visible[p]].clone()).collect();
            for (slot, e) in visible.iter().zip(moved) {
                entries[*slot] = e;
            }
        })
    }

    /// Excludes the selected entries, or restores them if they are all excluded already
    /// (the Delete key).
    pub fn toggle_excluded(&mut self, selected: &BTreeSet<usize>) -> bool {
        let targets: Vec<usize> =
            selected.iter().filter_map(|&p| self.visible.get(p).copied()).collect();
        if targets.is_empty() {
            return false;
        }
        let exclude = !targets.iter().all(|&i| self.entries[i].record.excluded);
        self.edit(|entries, _| {
            for i in targets {
                entries[i].record.excluded = exclude;
            }
        })
    }

    /// Turns the selected entries by `turns` quarter turns clockwise.
    pub fn rotate(&mut self, selected: &BTreeSet<usize>, side: Side, turns: i32) -> bool {
        self.set_rotation(selected, side, |r| r.turned(turns))
    }

    /// Undoes RGScan's rotation of the selected entries (the files' own orientation remains).
    pub fn reset_rotation(&mut self, selected: &BTreeSet<usize>, side: Side) -> bool {
        self.set_rotation(selected, side, |_| Rotation::NONE)
    }

    fn set_rotation(
        &mut self,
        selected: &BTreeSet<usize>,
        side: Side,
        f: impl Fn(Rotation) -> Rotation,
    ) -> bool {
        let targets: Vec<usize> =
            selected.iter().filter_map(|&p| self.visible.get(p).copied()).collect();
        self.edit(|entries, _| {
            for i in targets {
                let r = match side {
                    Side::Front => &mut entries[i].record.rotate,
                    Side::Back => &mut entries[i].record.rotate_back,
                };
                *r = f(*r);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ItemRecord;

    fn arrangement(names: &[&str]) -> Arrangement {
        Arrangement::new(
            names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let (name, presence) = match n.strip_prefix('~') {
                        Some(hidden) => (hidden, Presence::Hidden),
                        None => match n.strip_prefix('?') {
                            Some(missing) => (missing, Presence::Missing),
                            None => (*n, Presence::Present(i)),
                        },
                    };
                    Entry { record: ItemRecord::new(name), presence }
                })
                .collect(),
            DatingFields::default(),
        )
    }

    fn names(a: &Arrangement) -> Vec<&str> {
        a.iter().map(|e| e.record.file.as_str()).collect()
    }

    fn all(a: &Arrangement) -> Vec<String> {
        a.records().into_iter().map(|r| r.file).collect()
    }

    fn set(p: &[usize]) -> BTreeSet<usize> {
        p.iter().copied().collect()
    }

    #[test]
    fn drag_and_drop_moves_the_selection_before_the_slot() {
        let mut a = arrangement(&["1", "2", "3", "4", "5"]);
        assert!(a.move_to(&set(&[3, 4]), 1));
        assert_eq!(names(&a), ["1", "4", "5", "2", "3"]);
        // To the end, keeping their order.
        assert!(a.move_to(&set(&[0, 2]), 5));
        assert_eq!(names(&a), ["4", "2", "3", "1", "5"]);
        // Dropping a block onto itself changes nothing and adds no undo step.
        let mut b = arrangement(&["1", "2", "3"]);
        assert!(!b.move_to(&set(&[1]), 1));
        assert!(!b.move_to(&set(&[1]), 2));
        assert!(!b.can_undo());
        // Scattered selection to the start.
        let mut c = arrangement(&["1", "2", "3", "4", "5"]);
        assert!(c.move_to(&set(&[1, 3]), 0));
        assert_eq!(names(&c), ["2", "4", "1", "3", "5"]);
    }

    #[test]
    fn hidden_entries_stay_with_their_neighbours() {
        let mut a = arrangement(&["1", "~1_b", "2", "3"]);
        assert_eq!(names(&a), ["1", "2", "3"]);
        assert!(a.move_to(&set(&[2]), 0));
        assert_eq!(names(&a), ["3", "1", "2"]);
        assert_eq!(all(&a), ["3", "1", "1_b", "2"]);
        assert!(a.nudge(&set(&[2]), -1));
        assert_eq!(names(&a), ["3", "2", "1"]);
        assert_eq!(all(&a).len(), 4);
    }

    #[test]
    fn nudging_moves_runs_one_place() {
        let mut a = arrangement(&["1", "2", "3", "4", "5"]);
        assert!(a.nudge(&set(&[1, 2]), -1));
        assert_eq!(names(&a), ["2", "3", "1", "4", "5"]);
        assert!(!a.clone().nudge(&set(&[0, 1]), -1), "already at the start");
        assert!(a.nudge(&set(&[3]), 1));
        assert_eq!(names(&a), ["2", "3", "1", "5", "4"]);
        assert!(!a.nudge(&set(&[4]), 1), "already at the end");
    }

    #[test]
    fn excluding_and_sequence_numbers() {
        let mut a = arrangement(&["1", "2", "?3", "4"]);
        assert!(a.toggle_excluded(&set(&[1])));
        assert_eq!(a.sequence_numbers(), [Some(1), None, Some(2), Some(3)]);
        // Mixed selection: all are excluded; then all restored.
        assert!(a.toggle_excluded(&set(&[1, 3])));
        assert_eq!(a.sequence_numbers(), [Some(1), None, Some(2), None]);
        assert!(a.toggle_excluded(&set(&[1, 3])));
        assert_eq!(a.sequence_numbers(), [Some(1), Some(2), Some(3), Some(4)]);
    }

    #[test]
    fn rotation_by_side_and_reset() {
        let mut a = arrangement(&["1", "2"]);
        assert!(a.rotate(&set(&[0, 1]), Side::Front, 1));
        assert!(a.rotate(&set(&[0]), Side::Front, 2));
        assert!(a.rotate(&set(&[1]), Side::Back, -1));
        let r: Vec<(u16, u16)> =
            a.iter().map(|e| (e.record.rotate.degrees(), e.record.rotate_back.degrees())).collect();
        assert_eq!(r, [(270, 0), (90, 270)]);
        assert!(a.reset_rotation(&set(&[0, 1]), Side::Front));
        assert!(!a.reset_rotation(&set(&[0, 1]), Side::Front));
        assert_eq!(a.get(1).unwrap().record.rotate_back.degrees(), 270);
    }

    #[test]
    fn undo_and_redo() {
        let mut a = arrangement(&["1", "2", "3"]);
        a.move_to(&set(&[2]), 0);
        a.toggle_excluded(&set(&[0]));
        assert_eq!(names(&a), ["3", "1", "2"]);
        assert!(a.undo());
        assert!(!a.get(0).unwrap().record.excluded);
        assert!(a.undo());
        assert_eq!(names(&a), ["1", "2", "3"]);
        assert!(!a.undo());
        assert!(a.redo());
        assert_eq!(names(&a), ["3", "1", "2"]);
        // A new edit clears what could be redone.
        a.rotate(&set(&[0]), Side::Front, 1);
        assert!(!a.can_redo());
    }

    #[test]
    fn date_settings_anchors_and_decisions_are_undone_step_by_step() {
        use crate::dates::{Interval, Precision, parse_date, parse_day};
        let mut a = arrangement(&["1", "~h", "2", "3"]);
        assert!(a.set_dating(|d| {
            d.precision = Precision::Day;
            d.start = Some(parse_date("2009-06-14").unwrap());
        }));
        assert!(a.set_dating(|d| d.interval = Interval::from_seconds(10).unwrap()));
        // Setting the same value again is not a step.
        assert!(!a.set_dating(|d| d.interval = Interval::from_seconds(10).unwrap()));
        let anchor = Anchor { date: parse_day("2009-06-16").unwrap(), time: None };
        assert!(a.set_anchor(1, Some(anchor)));
        assert_eq!(a.get(1).unwrap().record.file, "2", "visible positions, hidden skipped");
        assert_eq!(a.get(1).unwrap().record.anchor, Some(anchor));
        assert!(a.set_existing_date(&set(&[0, 2]), Some(ExistingDateDecision::Keep)));
        assert!(!a.set_anchor(9, Some(anchor)), "no such photo");

        assert!(a.undo());
        assert_eq!(a.get(0).unwrap().record.existing_date, None);
        assert!(a.undo());
        assert_eq!(a.get(1).unwrap().record.anchor, None);
        assert!(a.undo());
        assert_eq!(a.dating().interval, Interval::default());
        assert_eq!(a.dating().precision, Precision::Day);
        assert!(a.undo());
        assert_eq!(a.dating(), &DatingFields::default());
        assert!(!a.undo());
        assert!(a.redo() && a.redo());
        assert_eq!(a.dating().interval.seconds(), 10);
        // The records saved include the anchor and decision once redone.
        assert!(a.redo() && a.redo());
        let records = a.records();
        assert_eq!(records[2].anchor, Some(anchor));
        assert_eq!(records[3].existing_date, Some(ExistingDateDecision::Keep));
        assert_eq!(records[1].file, "h");
    }

    #[test]
    fn anchors_of_several_photos_are_removed_in_one_step() {
        use crate::dates::parse_day;
        let mut a = arrangement(&["1", "2", "3"]);
        let anchor = Anchor { date: parse_day("2009-06-16").unwrap(), time: None };
        assert!(a.set_anchor(0, Some(anchor)));
        assert!(a.set_anchor(2, Some(anchor)));
        assert!(!a.remove_anchors(&set(&[1])), "no anchor there: not a step");
        assert!(a.remove_anchors(&set(&[0, 1, 2])));
        assert!(a.iter().all(|e| e.record.anchor.is_none()));
        assert!(a.undo());
        assert_eq!(a.get(0).unwrap().record.anchor, Some(anchor));
        assert_eq!(a.get(2).unwrap().record.anchor, Some(anchor));
    }

    #[test]
    fn undo_is_limited() {
        let mut a = arrangement(&["1", "2"]);
        for _ in 0..UNDO_LIMIT + 10 {
            a.rotate(&set(&[0]), Side::Front, 1);
        }
        let mut n = 0;
        while a.undo() {
            n += 1;
        }
        assert_eq!(n, UNDO_LIMIT);
    }

    #[test]
    fn a_thousand_items_edit_quickly() {
        let names: Vec<String> = (0..1000).map(|i| format!("FastFoto_{i:04}.jpg")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut a = arrangement(&refs);
        let start = std::time::Instant::now();
        let every_third: BTreeSet<usize> = (0..1000).step_by(3).collect();
        for slot in [0, 500, 1000, 250] {
            a.move_to(&every_third, slot);
        }
        a.nudge(&every_third, 1);
        a.toggle_excluded(&every_third);
        a.rotate(&every_third, Side::Front, 1);
        while a.undo() {}
        assert_eq!(a.records().iter().map(|r| r.file.as_str()).collect::<Vec<_>>(), refs);
        // Generous, so a slow CI machine passes; typically a few milliseconds.
        assert!(start.elapsed().as_millis() < 2000, "{:?}", start.elapsed());
    }
}
