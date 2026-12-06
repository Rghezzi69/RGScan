// SPDX-License-Identifier: GPL-3.0-or-later
//! Which event each photo item belongs to, and moving items between events (ROADMAP Phase 5,
//! SPECIFICATION §13).
//!
//! Every photo item belongs to exactly one event. A scan folder's items belong to its home
//! event (the event of that folder) unless another event has them: then the home event lists
//! them as `taken`. Scans directly in the scans root (folder `""`) have no home event and
//! belong to no event until moved to one.
//!
//! Moving items changes two project files. The event they go to is saved first, with a
//! `moving` record; then the event they come from; then the record is cleared. If RGScan
//! stops in between, [`recover`] finishes the move. Nothing here touches the scans: a move
//! only changes project files.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use crate::paths::CASE_INSENSITIVE;
use crate::project::{ItemRecord, ItemRef, Moving, ProjectFile, SourceFolder};

/// An event that has a photo item.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Claimant {
    /// The event of this project.
    Project(String),
    /// The home event of this scan folder, which has no project file yet: it shows every item
    /// of its folder.
    FolderEvent(String),
}

/// Something wrong with which event has which items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MembershipProblem {
    /// The item is in more than one event: exporting both would archive it twice.
    InSeveralEvents { item: ItemRef, events: Vec<Claimant> },
    /// The item was moved out of its home event but no event has it.
    InNoEvent { item: ItemRef, home: String },
}

/// Checks that no item is in two events and none moved out of its home event is lost.
/// `projects` are all the readable project files. Folder names are compared as this
/// platform's file systems compare them ([`CASE_INSENSITIVE`]).
pub fn check(projects: &[&ProjectFile]) -> Vec<MembershipProblem> {
    check_folders(projects, CASE_INSENSITIVE)
}

/// [`check`], with folder names that differ only in letter case taken as the same folder if
/// `case_insensitive` (a folder renamed only by changing case).
pub fn check_folders(projects: &[&ProjectFile], case_insensitive: bool) -> Vec<MembershipProblem> {
    let fold = |folder: &str| folder_key(folder, case_insensitive);
    let mut homes: BTreeMap<String, &ProjectFile> = BTreeMap::new();
    for p in projects {
        if let Some(home) = p.home.as_deref() {
            homes.entry(fold(home)).or_insert(p);
        }
    }
    // By folded folder and file: the item as first named, and who has it.
    let mut claims: BTreeMap<(String, String), (ItemRef, Vec<Claimant>)> = BTreeMap::new();
    for p in projects {
        for r in &p.items {
            let claimant = Claimant::Project(p.id.clone());
            let item = p.item_ref(r);
            let (_, list) = claims
                .entry((fold(&item.folder), item.file.clone()))
                .or_insert_with(|| (item, Vec::new()));
            if !list.contains(&claimant) {
                list.push(claimant);
            }
        }
    }
    // A home event also has every item of its folder that it doesn't list as taken.
    for ((folder, _), (item, list)) in claims.iter_mut() {
        if folder.is_empty() {
            continue;
        }
        let home = match homes.get(folder) {
            Some(h) if h.taken.contains(&item.file) => continue,
            Some(h) => Claimant::Project(h.id.clone()),
            None => Claimant::FolderEvent(item.folder.clone()),
        };
        if !list.contains(&home) {
            list.push(home);
        }
    }
    let mut problems = Vec::new();
    for (item, mut events) in claims.values().cloned() {
        if events.len() > 1 {
            events.sort();
            problems.push(MembershipProblem::InSeveralEvents { item, events });
        }
    }
    for (folder, p) in &homes {
        for file in &p.taken {
            if !claims.contains_key(&(folder.clone(), file.clone())) {
                let home = p.home.clone().unwrap_or_default();
                let item = ItemRef { folder: home, file: file.clone() };
                problems.push(MembershipProblem::InNoEvent { item, home: p.id.clone() });
            }
        }
    }
    problems
}

/// A folder name as the file system compares it.
pub fn folder_key(folder: &str, case_insensitive: bool) -> String {
    if case_insensitive { folder.to_lowercase() } else { folder.to_string() }
}

/// Why items can't be moved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoveError {
    #[error("The photos are already in that event.")]
    SameEvent,
    #[error("{} in {} is not in the event it is moved from.", .0.file, folder_name(&.0.folder))]
    NotInEvent(ItemRef),
    #[error("{} in {} is already in the event it is moved to.", .0.file, folder_name(&.0.folder))]
    AlreadyInEvent(ItemRef),
    #[error("A project was made by a newer version of RGScan, so it can't be changed.")]
    NewerVersion,
}

fn folder_name(folder: &str) -> &str {
    if folder.is_empty() { "the scans root" } else { folder }
}

/// Moves `items` from one event to another, keeping each item's choices (rotations, anchor,
/// existing-date decision, exclusion). They go at the end of `to`, in the order given.
/// `to` gets a `moving` record: save `to`, then `from`, then clear it with [`finish_move`].
pub fn move_items(
    from: &mut ProjectFile,
    to: &mut ProjectFile,
    items: &[ItemRef],
) -> Result<(), MoveError> {
    if from.id == to.id {
        return Err(MoveError::SameEvent);
    }
    if !from.can_update() || !to.can_update() {
        return Err(MoveError::NewerVersion);
    }
    let have: HashSet<(String, String)> =
        to.items.iter().map(|r| folded(&to.item_ref(r))).collect();
    if let Some(item) = items.iter().find(|i| have.contains(&folded(i))) {
        return Err(MoveError::AlreadyInEvent(item.clone()));
    }
    let records = give(from, items, true)?;
    take(to, &from.id, records);
    Ok(())
}

/// The move into `to` has been saved in both projects: clears its record.
pub fn finish_move(to: &mut ProjectFile) {
    to.moving = None;
}

/// Finishes a move interrupted after `to` was saved: removes from `from` the items `to`
/// received (if it still has them), and clears the record. Returns true if `from` changed and
/// must be saved (before `to`).
pub fn recover(to: &mut ProjectFile, from: &mut ProjectFile) -> bool {
    let Some(moving) = to.moving.take() else { return false };
    if moving.from != from.id {
        to.moving = Some(moving);
        return false;
    }
    let before = from.clone();
    give(from, &moving.items, false).expect("lenient");
    *from != before
}

/// Takes `items` out of `from`. A home-folder item is recorded as taken. Strict: each item
/// must be in `from`; otherwise items already gone are passed over.
fn give(
    from: &mut ProjectFile,
    items: &[ItemRef],
    strict: bool,
) -> Result<Vec<ItemRecord>, MoveError> {
    let mut out = Vec::new();
    for item in items {
        let found = from.items.iter().position(|r| folded(&from.item_ref(r)) == folded(item));
        let Some(i) = found else {
            if strict {
                return Err(MoveError::NotInEvent(item.clone()));
            }
            if is_home(from, &item.folder) && !from.taken.contains(&item.file) {
                from.taken.push(item.file.clone());
            }
            continue;
        };
        let mut record = from.items.remove(i);
        record.folder = Some(item.folder.clone());
        if is_home(from, &item.folder) && !from.taken.contains(&item.file) {
            from.taken.push(item.file.clone());
        }
        out.push(record);
    }
    prune_sources(from);
    Ok(out)
}

/// Adds `records` (with their folders filled in) to the end of `to`.
fn take(to: &mut ProjectFile, from_id: &str, records: Vec<ItemRecord>) {
    let mut moved = Vec::new();
    for mut record in records {
        let folder = record.folder.clone().unwrap_or_default();
        moved.push(ItemRef { folder: folder.clone(), file: record.file.clone() });
        if is_home(to, &folder) {
            record.folder = None;
            to.taken.retain(|f| *f != record.file);
        } else if !to.sources.iter().any(|s| same_folder(&s.folder, &folder)) {
            to.sources.push(SourceFolder { folder, fingerprint: Vec::new() });
        }
        to.items.push(record);
    }
    to.moving = Some(Moving { from: from_id.to_string(), items: moved });
}

/// Keeps the home folder and the folders the event still has items from.
fn prune_sources(p: &mut ProjectFile) {
    let used: HashSet<String> =
        p.items.iter().map(|r| folder_key(p.folder_of(r), CASE_INSENSITIVE)).collect();
    let home = p.home.clone();
    p.sources.retain(|s| {
        home.as_deref().is_some_and(|h| same_folder(h, &s.folder))
            || used.contains(&folder_key(&s.folder, CASE_INSENSITIVE))
    });
}

fn same_folder(a: &str, b: &str) -> bool {
    folder_key(a, CASE_INSENSITIVE) == folder_key(b, CASE_INSENSITIVE)
}

fn is_home(p: &ProjectFile, folder: &str) -> bool {
    p.home.as_deref().is_some_and(|h| same_folder(h, folder))
}

/// An item by its folder as the file system compares it, and its file.
fn folded(item: &ItemRef) -> (String, String) {
    (folder_key(&item.folder, CASE_INSENSITIVE), item.file.clone())
}

/// Why photos can't be moved into or out of an event (the maintainer's decision, 2026-12-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveRefusal {
    NewerVersion,
    ExportUnfinished,
    Exported,
}

impl fmt::Display for MoveRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MoveRefusal::NewerVersion => {
                "Its project was made by a newer version of RGScan, so it can't be changed."
            }
            MoveRefusal::ExportUnfinished => {
                "It has an unfinished export. Resume or finish the export first."
            }
            MoveRefusal::Exported => {
                "It has been exported and its archive folder is still there. To move photos, move or rename the archive folder first."
            }
        })
    }
}

/// Whether photos may be moved into or out of the event of `project`. `archive_folder_there`:
/// its last export's archive folder exists.
pub fn move_refusal(project: &ProjectFile, archive_folder_there: bool) -> Option<MoveRefusal> {
    if !project.can_update() {
        return Some(MoveRefusal::NewerVersion);
    }
    match &project.export {
        Some(r) if !r.complete => Some(MoveRefusal::ExportUnfinished),
        Some(_) if archive_folder_there => Some(MoveRefusal::Exported),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{ExportRecord, PROJECT_SCHEMA_VERSION, Rotation};

    fn at(folder: &str, file: &str) -> ItemRef {
        ItemRef { folder: folder.into(), file: file.into() }
    }

    /// The home event of `folder` with items `1.jpg` … `n.jpg`.
    fn home(id: &str, folder: &str, n: usize) -> ProjectFile {
        let mut p = ProjectFile::for_folder(id, folder);
        p.items = (1..=n).map(|i| ItemRecord::new(format!("{i}.jpg"))).collect();
        p
    }

    /// A new event, as Move to → New event makes it.
    fn new_event(id: &str) -> ProjectFile {
        ProjectFile {
            schema_version: PROJECT_SCHEMA_VERSION,
            id: id.into(),
            ..ProjectFile::default()
        }
    }

    fn refs(p: &ProjectFile) -> Vec<ItemRef> {
        p.items.iter().map(|r| p.item_ref(r)).collect()
    }

    #[test]
    fn moving_to_a_new_event_and_back() {
        let mut trip = home("trip", "2009-06 Trip", 5);
        trip.items[1].rotate = Rotation::from_quarter_turns(1);
        trip.items[2].excluded = true;
        let mut beach = new_event("beach");
        let moved = [at("2009-06 Trip", "2.jpg"), at("2009-06 Trip", "3.jpg")];
        move_items(&mut trip, &mut beach, &moved).unwrap();

        assert_eq!(refs(&beach), moved, "at the end, in the order given");
        assert_eq!(beach.items[0].rotate.degrees(), 90, "choices go with the photo");
        assert!(beach.items[1].excluded);
        assert_eq!(beach.home, None);
        assert_eq!(beach.sources.len(), 1);
        assert_eq!(beach.sources[0].folder, "2009-06 Trip");
        assert_eq!(beach.moving, Some(Moving { from: "trip".into(), items: moved.to_vec() }));
        assert_eq!(trip.taken, ["2.jpg", "3.jpg"]);
        assert_eq!(trip.items.len(), 3);
        finish_move(&mut beach);
        assert_eq!(check(&[&trip, &beach]), []);

        // Back home: the same operation.
        move_items(&mut beach, &mut trip, &moved).unwrap();
        finish_move(&mut trip);
        assert!(trip.taken.is_empty());
        assert!(beach.items.is_empty() && beach.sources.is_empty());
        assert_eq!(trip.items.len(), 5);
        assert!(trip.items.iter().all(|r| r.folder.is_none()), "home items name no folder");
        assert_eq!(trip.items[3].rotate.degrees(), 90, "choices kept both ways");
        assert_eq!(check(&[&trip, &beach]), []);
    }

    #[test]
    fn moving_between_events_of_different_folders() {
        let mut june = home("june", "2009-06", 3);
        let mut july = home("july", "2009-07", 2);
        move_items(&mut june, &mut july, &[at("2009-06", "1.jpg")]).unwrap();
        finish_move(&mut july);
        // The same file name from two folders sits in one event.
        assert_eq!(
            refs(&july),
            [at("2009-07", "1.jpg"), at("2009-07", "2.jpg"), at("2009-06", "1.jpg")]
        );
        assert_eq!(
            july.sources.iter().map(|s| s.folder.as_str()).collect::<Vec<_>>(),
            ["2009-07", "2009-06"]
        );
        assert_eq!(check(&[&june, &july]), []);

        // On to a third event, then back to its home: the home's `taken` follows.
        let mut misc = new_event("misc");
        move_items(&mut july, &mut misc, &[at("2009-06", "1.jpg")]).unwrap();
        finish_move(&mut misc);
        assert_eq!(july.sources.len(), 1, "no items from 2009-06 left");
        assert_eq!(june.taken, ["1.jpg"]);
        assert_eq!(check(&[&june, &july, &misc]), []);
        move_items(&mut misc, &mut june, &[at("2009-06", "1.jpg")]).unwrap();
        finish_move(&mut june);
        assert!(june.taken.is_empty());
        assert_eq!(check(&[&june, &july, &misc]), []);
    }

    #[test]
    fn loose_scans_belong_to_no_event_until_moved() {
        let mut loose = ProjectFile { home: None, ..ProjectFile::for_folder("loose", "") };
        loose.items = vec![ItemRecord { folder: Some(String::new()), ..ItemRecord::new("a.jpg") }];
        let mut event = new_event("e");
        assert_eq!(check(&[&loose]), []);
        move_items(&mut loose, &mut event, &[at("", "a.jpg")]).unwrap();
        finish_move(&mut event);
        assert!(loose.taken.is_empty(), "the scans root has no home event");
        assert_eq!(refs(&event), [at("", "a.jpg")]);
        assert_eq!(check(&[&loose, &event]), []);
    }

    #[test]
    fn moves_that_cannot_happen() {
        let mut trip = home("trip", "2009-06 Trip", 2);
        let mut other = home("other", "2009-07", 1);
        let missing = at("2009-06 Trip", "9.jpg");
        assert_eq!(
            move_items(&mut trip, &mut other, std::slice::from_ref(&missing)),
            Err(MoveError::NotInEvent(missing))
        );
        let mut same = trip.clone();
        assert_eq!(move_items(&mut trip, &mut same, &[]), Err(MoveError::SameEvent));
        let already = at("2009-07", "1.jpg");
        assert_eq!(
            move_items(&mut trip, &mut other, std::slice::from_ref(&already)),
            Err(MoveError::AlreadyInEvent(already))
        );
        let mut newer = other.clone();
        newer.schema_version = PROJECT_SCHEMA_VERSION + 1;
        assert_eq!(
            move_items(&mut trip, &mut newer, &[at("2009-06 Trip", "1.jpg")]),
            Err(MoveError::NewerVersion)
        );
        assert_eq!(trip, home("trip", "2009-06 Trip", 2), "nothing changed");
    }

    /// The save order: `to` (with its record), then `from`, then `to` again. Stopping after
    /// the first save leaves the items in both events until recovery finishes the move.
    #[test]
    fn an_interrupted_move_is_finished() {
        let trip = home("trip", "2009-06 Trip", 3);
        let mut from = trip.clone();
        let mut to = new_event("beach");
        let item = at("2009-06 Trip", "1.jpg");
        move_items(&mut from, &mut to, std::slice::from_ref(&item)).unwrap();
        // On disk: `to` saved with its record; `from` still as it was.
        let mut from_on_disk = trip.clone();
        assert_eq!(
            check(&[&from_on_disk, &to]),
            [MembershipProblem::InSeveralEvents {
                item: item.clone(),
                events: vec![Claimant::Project("beach".into()), Claimant::Project("trip".into())],
            }]
        );
        assert!(recover(&mut to, &mut from_on_disk));
        assert_eq!(from_on_disk, from, "the same as an uninterrupted move");
        assert_eq!(to.moving, None);
        assert_eq!(check(&[&from_on_disk, &to]), []);

        // Stopped after `from` was saved too: recovery only clears the record.
        let mut from = trip.clone();
        let mut to = new_event("beach");
        move_items(&mut from, &mut to, std::slice::from_ref(&item)).unwrap();
        assert!(!recover(&mut to, &mut from));
        assert_eq!(to.moving, None);
        assert_eq!(check(&[&from, &to]), []);
    }

    #[test]
    fn problems_are_found() {
        let trip = home("trip", "2009-06 Trip", 2);
        // A project copied by hand: the same item in two events.
        let mut copy = new_event("copy");
        copy.items =
            vec![ItemRecord { folder: Some("2009-06 Trip".into()), ..ItemRecord::new("2.jpg") }];
        assert_eq!(
            check(&[&trip, &copy]),
            [MembershipProblem::InSeveralEvents {
                item: at("2009-06 Trip", "2.jpg"),
                events: vec![Claimant::Project("copy".into()), Claimant::Project("trip".into())],
            }]
        );
        // A folder with no project yet shows all its items.
        let mut other = new_event("other");
        other.items =
            vec![ItemRecord { folder: Some("2010 Party".into()), ..ItemRecord::new("1.jpg") }];
        assert_eq!(
            check(&[&other]),
            [MembershipProblem::InSeveralEvents {
                item: at("2010 Party", "1.jpg"),
                events: vec![
                    Claimant::Project("other".into()),
                    Claimant::FolderEvent("2010 Party".into())
                ],
            }]
        );
        // Taken from home, but in no event.
        let mut lost = trip.clone();
        lost.items.remove(1);
        lost.taken = vec!["2.jpg".into()];
        assert_eq!(
            check(&[&lost]),
            [MembershipProblem::InNoEvent {
                item: at("2009-06 Trip", "2.jpg"),
                home: "trip".into()
            }]
        );
    }

    /// A folder renamed only by changing its letter case is the same folder where the file
    /// system ignores case, and two folders where it doesn't.
    #[test]
    fn folder_names_differing_only_in_case() {
        let mut trip = home("trip", "2009-06 Trip", 2);
        let mut beach = new_event("beach");
        move_items(&mut trip, &mut beach, &[at("2009-06 Trip", "2.jpg")]).unwrap();
        finish_move(&mut beach);
        // The folder renamed to "2009-06 TRIP", and its event saved since.
        trip.home = Some("2009-06 TRIP".into());
        trip.sources[0].folder = "2009-06 TRIP".into();
        assert_eq!(check_folders(&[&trip, &beach], true), []);
        let problems = check_folders(&[&trip, &beach], false);
        assert!(
            problems.contains(&MembershipProblem::InNoEvent {
                item: at("2009-06 TRIP", "2.jpg"),
                home: "trip".into()
            }),
            "{problems:?}"
        );
        // Moving it back home finds the home folder whatever its case.
        if CASE_INSENSITIVE {
            move_items(&mut beach, &mut trip, &[at("2009-06 Trip", "2.jpg")]).unwrap();
            assert!(trip.taken.is_empty());
            assert_eq!(trip.items[1].folder, None);
            assert_eq!(trip.sources.len(), 1);
        }
    }
    #[test]
    fn exported_events_refuse_moves() {
        let mut p = home("trip", "2009-06 Trip", 1);
        assert_eq!(move_refusal(&p, false), None);
        let record = ExportRecord {
            folder: "2009-06 Trip".into(),
            plan_fingerprint: "a".into(),
            log: "l".into(),
            started: "t".into(),
            finished: None,
            complete: false,
            files: 0,
            folder_pending: false,
        };
        p.export = Some(record.clone());
        assert_eq!(move_refusal(&p, false), Some(MoveRefusal::ExportUnfinished));
        p.export = Some(ExportRecord { complete: true, ..record });
        assert_eq!(move_refusal(&p, true), Some(MoveRefusal::Exported));
        assert_eq!(move_refusal(&p, false), None, "its archive folder has been moved aside");
        p.schema_version = PROJECT_SCHEMA_VERSION + 1;
        assert_eq!(move_refusal(&p, false), Some(MoveRefusal::NewerVersion));
        assert_eq!(
            MoveRefusal::Exported.to_string(),
            "It has been exported and its archive folder is still there. To move photos, move or rename the archive folder first."
        );
    }

    /// Many random moves between four events: every item stays in exactly one event, and the
    /// checks find nothing wrong.
    #[test]
    fn random_moves_never_lose_or_double_an_item() {
        let mut events = [home("a", "A", 6), home("b", "B", 6), new_event("c"), new_event("d")];
        let all: HashSet<ItemRef> = events.iter().flat_map(refs).collect();
        let mut seed: u64 = 0x2026_1205;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n
        };
        for _ in 0..500 {
            let (f, t) = (next(4), next(4));
            if f == t || events[f].items.is_empty() {
                continue;
            }
            let have = refs(&events[f]);
            let count = 1 + next(have.len());
            let chosen: Vec<ItemRef> = (0..count).map(|_| have[next(have.len())].clone()).collect();
            let mut chosen_unique = Vec::new();
            for c in chosen {
                if !chosen_unique.contains(&c) {
                    chosen_unique.push(c);
                }
            }
            let (mut from, mut to) = (events[f].clone(), events[t].clone());
            move_items(&mut from, &mut to, &chosen_unique).unwrap();
            finish_move(&mut to);
            events[f] = from;
            events[t] = to;

            let held: Vec<ItemRef> = events.iter().flat_map(refs).collect();
            assert_eq!(held.len(), all.len(), "none lost or doubled");
            assert_eq!(held.into_iter().collect::<HashSet<_>>(), all);
            let projects: Vec<&ProjectFile> = events.iter().collect();
            assert_eq!(check(&projects), []);
        }
    }
}
