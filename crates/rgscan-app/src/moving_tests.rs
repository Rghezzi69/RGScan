// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests of moving photos between events with real project files (ROADMAP Phase 5c).

use super::*;
use rgscan_core::dates::Precision;
use rgscan_core::project::{ExportRecord, ItemRecord, Rotation};
use rgscan_files::ScansGuard;
use sha2::{Digest, Sha256};
use std::fs;

const TRIP: &str = "2009-06 Trip";
const BEACH: &str = "2009-07 Beach";

struct Library {
    _dir: tempfile::TempDir,
    root: PathBuf,
    archive: PathBuf,
    store: ProjectStore,
}

/// Two scan folders (three and two photos) and an archive with no projects yet.
fn library() -> Library {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("01 Scans");
    let archive = dir.path().join("02 Archive");
    for (folder, n) in [(TRIP, 3), (BEACH, 2)] {
        fs::create_dir_all(root.join(folder)).unwrap();
        for i in 1..=n {
            let name = format!("FastFoto_000{i}.jpg");
            fs::write(root.join(folder).join(&name), format!("{folder}/{name}")).unwrap();
        }
    }
    fs::create_dir_all(&archive).unwrap();
    let store = ProjectStore::new(&archive, ScansGuard::new(Some(root.clone())));
    Library { _dir: dir, root, archive, store }
}

/// Every file under `dir` with its contents' hash: the scans must stay exactly as they were.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.insert(p.clone(), Sha256::digest(fs::read(&p).unwrap()).to_vec());
            }
        }
    }
    out
}

fn at(folder: &str, file: &str) -> ItemRef {
    ItemRef { folder: folder.into(), file: file.into() }
}

fn folder(lib: &Library, name: &str) -> EventFolder {
    EventFolder { name: name.into(), path: lib.root.join(name) }
}

fn request(lib: &Library, from: Party, to: Party, items: Option<Vec<ItemRef>>) -> MoveRequest {
    MoveRequest {
        from,
        to,
        items,
        store: lib.store.clone(),
        scans_root: lib.root.clone(),
        archive_root: lib.archive.clone(),
        grouping: true,
        stop_after: None,
    }
}

/// The trip's own event as the window has it open, saved once.
fn open_trip(lib: &Library) -> (ProjectFile, PathBuf) {
    let mut p = ProjectFile::for_folder("trip-1", TRIP);
    p.items = (1..=3).map(|i| ItemRecord::new(format!("FastFoto_000{i}.jpg"))).collect();
    p.items[1].rotate = Rotation::from_quarter_turns(1);
    p.event = Some(EventInfo { name: "Trip".into(), ..EventInfo::default() });
    let path = save(&lib.store, &lib.root, &p, None).unwrap();
    (p, path)
}

fn on_disk(lib: &Library) -> Vec<ProjectFile> {
    lib.store.index().unwrap().projects.into_iter().map(|(_, p)| p).collect()
}

fn problems(lib: &Library) -> Vec<MembershipProblem> {
    let projects = on_disk(lib);
    check(&projects.iter().collect::<Vec<_>>())
}

fn counter() -> impl FnMut() -> u32 {
    let mut n = 0;
    move || {
        n += 1;
        n
    }
}

#[test]
fn photos_move_to_a_new_event_and_back() {
    let lib = library();
    let scans = snapshot(&lib.root);
    let (trip, trip_path) = open_trip(&lib);
    let info = EventInfo { name: "Beach day".into(), ..EventInfo::default() };
    let dating = DatingFields { precision: Precision::Day, ..DatingFields::default() };
    let req = request(
        &lib,
        Party::Open { project: Box::new(trip.clone()), path: Some(trip_path.clone()) },
        Party::New { info, dating: Some(dating.clone()) },
        Some(vec![at(TRIP, "FastFoto_0002.jpg"), at(TRIP, "FastFoto_0003.jpg")]),
    );
    let moved = run_move(&req, counter()).unwrap();
    assert_eq!(moved.count, 2);
    let (new_path, new) = &moved.to;
    assert_eq!(new.home, None);
    assert_eq!(new.moving, None, "the record is cleared once both are saved");
    assert_eq!(new.event.as_ref().unwrap().name, "Beach day");
    assert_eq!(new.dating, Some(dating), "the other fields are copied");
    assert_eq!(new.items[0].rotate.degrees(), 90, "choices go with the photo");
    assert_eq!(moved.from.1.taken, ["FastFoto_0002.jpg", "FastFoto_0003.jpg"]);
    assert_eq!(problems(&lib), []);
    assert_eq!(on_disk(&lib).len(), 2);

    // Listed: the new event with its folder, the trip as it is.
    let all = listed(&lib.store.index().unwrap());
    let new_listed = all.iter().find(|l| l.home.is_none()).unwrap();
    assert_eq!(new_listed.name, "Beach day");
    assert_eq!(list_note(Some(new_listed)), ("Photos from 2009-06 Trip".into(), false));
    let trip_listed = all.iter().find(|l| l.home.is_some()).unwrap();
    assert_eq!(list_note(Some(trip_listed)), (String::new(), false));

    // Back again: Add photos from… the new event into the trip.
    let trip_now = moved.from.1.clone();
    let req = request(
        &lib,
        Party::Other(Target::Project(new.id.clone())),
        Party::Open { project: Box::new(trip_now), path: Some(trip_path) },
        None,
    );
    let back = run_move(&req, counter()).unwrap();
    assert_eq!(back.count, 2);
    assert!(back.to.1.taken.is_empty());
    assert_eq!(back.to.1.items.len(), 3);
    assert_eq!(back.to.1.items[1].rotate.degrees(), 90);
    assert!(back.from.1.items.is_empty());
    assert_eq!(back.from.0, *new_path);
    assert_eq!(problems(&lib), []);
    // An event made by moving photos that has none left isn't listed.
    let all = listed(&lib.store.index().unwrap());
    assert!(all.iter().all(|l| l.home.is_some() || l.items == 0));
    assert_eq!(snapshot(&lib.root), scans, "the scans are never touched");
}

/// Add photos from a folder that has no project yet: its project is made with every photo
/// moved out, and the folder shows "All photos moved".
#[test]
fn photos_are_added_from_a_folder_with_no_project() {
    let lib = library();
    let scans = snapshot(&lib.root);
    let (trip, trip_path) = open_trip(&lib);
    let req = request(
        &lib,
        Party::Other(Target::Folder(folder(&lib, BEACH))),
        Party::Open { project: Box::new(trip), path: Some(trip_path) },
        None,
    );
    let moved = run_move(&req, counter()).unwrap();
    assert_eq!(moved.count, 2);
    let keys: Vec<String> = moved.to.1.items.iter().map(ItemRecord::key).collect();
    assert_eq!(
        keys,
        [
            "FastFoto_0001.jpg",
            "FastFoto_0002.jpg",
            "FastFoto_0003.jpg",
            "2009-07 Beach/FastFoto_0001.jpg",
            "2009-07 Beach/FastFoto_0002.jpg"
        ]
    );
    let beach = &moved.from.1;
    assert_eq!(beach.home.as_deref(), Some(BEACH));
    assert!(beach.items.is_empty());
    assert_eq!(problems(&lib), []);
    let all = listed(&lib.store.index().unwrap());
    let b = all.iter().find(|l| l.home.as_deref() == Some(BEACH)).unwrap();
    assert_eq!(list_note(Some(b)), ("All photos moved".into(), false));
    assert_eq!(snapshot(&lib.root), scans);
}

/// RGScan stops after the receiving event is saved, or after both: recovery at the next
/// Refresh gives the same result as a move that wasn't interrupted.
#[test]
fn an_interrupted_move_is_finished_at_the_next_refresh() {
    for stop_after in [1, 2] {
        let lib = library();
        let (trip, trip_path) = open_trip(&lib);
        let mut req = request(
            &lib,
            Party::Open { project: Box::new(trip.clone()), path: Some(trip_path.clone()) },
            Party::Other(Target::Folder(folder(&lib, BEACH))),
            Some(vec![at(TRIP, "FastFoto_0001.jpg")]),
        );
        req.stop_after = Some(stop_after);
        let stopped = run_move(&req, counter()).unwrap_err();
        assert!(stopped.changed);
        let beach = on_disk(&lib).into_iter().find(|p| p.home.as_deref() == Some(BEACH)).unwrap();
        assert!(beach.moving.is_some(), "stopped before the record was cleared");
        if stop_after == 1 {
            assert_eq!(problems(&lib).len(), 1, "in both events until recovered");
        }
        let changed = recover_moves(&lib.store, &lib.root).unwrap();
        assert!(changed.contains(&beach.id), "{stop_after}: {changed:?}");
        assert_eq!(problems(&lib), [], "{stop_after}");
        let projects = on_disk(&lib);
        assert!(projects.iter().all(|p| p.moving.is_none()));
        let trip_now = projects.iter().find(|p| p.id == trip.id).unwrap();
        assert_eq!(trip_now.taken, ["FastFoto_0001.jpg"]);
        assert_eq!(trip_now.items.len(), 2);
        // Nothing left to recover.
        assert_eq!(recover_moves(&lib.store, &lib.root).unwrap(), Vec::<String>::new());
    }

    // The giving event was a folder's own event with no project file yet: recovery makes it,
    // without the photos moved.
    let lib = library();
    let (trip, trip_path) = open_trip(&lib);
    let mut req = request(
        &lib,
        Party::Other(Target::Folder(folder(&lib, BEACH))),
        Party::Open { project: Box::new(trip), path: Some(trip_path) },
        Some(vec![at(BEACH, "FastFoto_0002.jpg")]),
    );
    req.stop_after = Some(1);
    run_move(&req, counter()).unwrap_err();
    assert_eq!(problems(&lib).len(), 1);
    recover_moves(&lib.store, &lib.root).unwrap();
    assert_eq!(problems(&lib), []);
    let beach = on_disk(&lib).into_iter().find(|p| p.home.as_deref() == Some(BEACH)).unwrap();
    assert_eq!(beach.taken, ["FastFoto_0002.jpg"]);
}

#[test]
fn moves_are_refused_and_change_nothing() {
    let lib = library();
    let (mut trip, trip_path) = open_trip(&lib);
    let new = || Party::New {
        info: EventInfo { name: "X".into(), ..EventInfo::default() },
        dating: None,
    };
    let one = || Some(vec![at(TRIP, "FastFoto_0001.jpg")]);
    let before = on_disk(&lib);

    // Exported, with its archive folder there.
    trip.export = Some(ExportRecord {
        folder: "2009-06 Trip".into(),
        plan_fingerprint: "a".into(),
        log: "l".into(),
        started: "t".into(),
        finished: Some("t".into()),
        complete: true,
        files: 3,
        folder_pending: false,
    });
    fs::create_dir(lib.archive.join("2009-06 Trip")).unwrap();
    let open = Party::Open { project: Box::new(trip.clone()), path: Some(trip_path.clone()) };
    let refused = run_move(&request(&lib, open.clone(), new(), one()), counter()).unwrap_err();
    assert_eq!(
        refused.message,
        "Photos can't be moved out of \"Trip\". It has been exported and its archive folder is still there. To move photos, move or rename the archive folder first."
    );
    assert!(!refused.changed);
    // Its archive folder moved aside: allowed.
    fs::remove_dir(lib.archive.join("2009-06 Trip")).unwrap();
    let ok = request(&lib, open, Party::Other(Target::Folder(folder(&lib, BEACH))), one());

    // A folder of the other event isn't there.
    fs::create_dir(lib.root.join("gone")).unwrap();
    let mut elsewhere = ProjectFile::for_folder("gone-2", "gone");
    elsewhere.items = vec![ItemRecord::new("a.jpg")];
    save(&lib.store, &lib.root, &elsewhere, None).unwrap();
    fs::remove_dir(lib.root.join("gone")).unwrap();
    let to_gone =
        request(&lib, ok.from.clone(), Party::Other(Target::Project("gone-2".into())), one());
    let refused = run_move(&to_gone, counter()).unwrap_err();
    assert_eq!(refused.message, "The scan folder gone isn't available, so nothing was moved.");

    // Made by a newer RGScan.
    let mut newer = trip.clone();
    newer.export = None;
    newer.schema_version += 1;
    let from_newer = Party::Open { project: Box::new(newer), path: Some(trip_path.clone()) };
    let refused = run_move(&request(&lib, from_newer, new(), one()), counter()).unwrap_err();
    assert!(refused.message.contains("newer version"), "{}", refused.message);

    // A photo it doesn't have.
    let missing = Some(vec![at(TRIP, "FastFoto_0009.jpg")]);
    let refused = run_move(&request(&lib, ok.from.clone(), new(), missing), counter()).unwrap_err();
    assert!(refused.message.contains("is not in the event"), "{}", refused.message);

    // The scans root isn't there.
    let mut no_root = ok.clone();
    no_root.scans_root = lib.root.join("nowhere");
    assert!(run_move(&no_root, counter()).unwrap_err().message.starts_with("The scans root"));

    let mut after = on_disk(&lib);
    after.retain(|p| p.id != "gone-2");
    assert_eq!(after, before, "nothing changed");
    // And the one that may go ahead does.
    assert_eq!(run_move(&ok, counter()).unwrap().count, 1);
}

/// The maintainer's request (2026-12-06): photos moved out of a folder's event that no event
/// has are counted for the events list, and can be brought back.
#[test]
fn photos_in_no_event_are_listed_and_brought_back() {
    let lib = library();
    let (trip, trip_path) = open_trip(&lib);
    let req = request(
        &lib,
        Party::Open { project: Box::new(trip), path: Some(trip_path.clone()) },
        Party::New {
            info: EventInfo { name: "Gone".into(), ..EventInfo::default() },
            dating: None,
        },
        Some(vec![at(TRIP, "FastFoto_0001.jpg"), at(TRIP, "FastFoto_0003.jpg")]),
    );
    let moved = run_move(&req, counter()).unwrap();
    // The new event's project file is deleted by hand.
    fs::remove_file(&moved.to.0).unwrap();
    let listed_now = listed(&lib.store.index().unwrap());
    let trip_listed = listed_now.iter().find(|l| l.home.is_some()).unwrap();
    assert_eq!(trip_listed.in_no_event, 2);
    assert_eq!(list_note(Some(trip_listed)), ("2 photos in no event".into(), true));

    let trip_now = moved.from.1;
    assert_eq!(bring_back(&lib.store, &lib.root, &trip_now, &trip_path).unwrap(), 2);
    assert_eq!(problems(&lib), []);
    let listed_now = listed(&lib.store.index().unwrap());
    assert_eq!(listed_now[0].in_no_event, 0);
    // Nothing left to bring back.
    let saved = on_disk(&lib).remove(0);
    assert!(saved.taken.is_empty());
    assert_eq!(bring_back(&lib.store, &lib.root, &saved, &trip_path).unwrap(), 0);
}

/// ROADMAP Phase 5d: scans directly in the scans root belong to no event until moved out of
/// the loose scans; they can't be moved back in, and the scans are never touched.
#[test]
fn loose_scans_are_moved_into_events() {
    let lib = library();
    for name in
        ["FastFoto_0101.jpg", "FastFoto_0101_b.jpg", "FastFoto_0102.jpg", "FastFoto_0103.jpg"]
    {
        fs::write(lib.root.join(name), name).unwrap();
    }
    let scans = snapshot(&lib.root);
    let loose = |lib: &Library| loose_items(&lib.store.index().unwrap(), &lib.root, true).unwrap();
    assert_eq!(
        loose(&lib),
        [
            (
                "FastFoto_0101.jpg".into(),
                vec!["FastFoto_0101.jpg".into(), "FastFoto_0101_b.jpg".into()]
            ),
            ("FastFoto_0102.jpg".into(), vec!["FastFoto_0102.jpg".into()]),
            ("FastFoto_0103.jpg".into(), vec!["FastFoto_0103.jpg".into()]),
        ]
    );

    // Two of them to a new event.
    let new = Party::New {
        info: EventInfo { name: "Picnic".into(), ..EventInfo::default() },
        dating: None,
    };
    let req = request(
        &lib,
        Party::Other(Target::Loose),
        new,
        Some(vec![at("", "FastFoto_0101.jpg"), at("", "FastFoto_0103.jpg")]),
    );
    let moved = run_move(&req, counter()).unwrap();
    assert_eq!(moved.count, 2);
    let keys: Vec<String> = moved.to.1.items.iter().map(ItemRecord::key).collect();
    assert_eq!(keys, ["/FastFoto_0101.jpg", "/FastFoto_0103.jpg"]);
    assert_eq!(moved.to.1.sources[0].folder, "");
    assert_eq!(on_disk(&lib).len(), 1, "the loose scans have no project file");
    assert_eq!(loose(&lib).len(), 1);
    assert_eq!(problems(&lib), []);
    let all = listed(&lib.store.index().unwrap());
    assert_eq!(list_note(all.first()), ("Photos from the scans root".into(), false));

    // The rest to an existing folder's event (Add photos from… the loose scans).
    let (trip, trip_path) = open_trip(&lib);
    let req = request(
        &lib,
        Party::Other(Target::Loose),
        Party::Open { project: Box::new(trip), path: Some(trip_path) },
        None,
    );
    assert_eq!(run_move(&req, counter()).unwrap().count, 1);
    assert!(loose(&lib).is_empty());
    assert_eq!(problems(&lib), []);

    // Nothing can be moved into the loose scans.
    let back = request(
        &lib,
        Party::Other(Target::Project(moved.to.1.id.clone())),
        Party::Other(Target::Loose),
        None,
    );
    let refused = run_move(&back, counter()).unwrap_err();
    assert_eq!(refused.message, "Photos can't be moved into the loose scans.");
    assert_eq!(snapshot(&lib.root), scans, "the scans are never touched");
}

/// A move out of the loose scans stopped after the receiving event was saved: the photo is in
/// that event, and recovery only clears the record.
#[test]
fn an_interrupted_move_from_the_loose_scans_is_finished() {
    let lib = library();
    fs::write(lib.root.join("FastFoto_0101.jpg"), b"x").unwrap();
    let mut req = request(
        &lib,
        Party::Other(Target::Loose),
        Party::New { info: EventInfo { name: "P".into(), ..EventInfo::default() }, dating: None },
        None,
    );
    req.stop_after = Some(1);
    assert!(run_move(&req, counter()).unwrap_err().changed);
    assert!(loose_items(&lib.store.index().unwrap(), &lib.root, true).unwrap().is_empty());
    recover_moves(&lib.store, &lib.root).unwrap();
    let projects = on_disk(&lib);
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].moving, None);
    assert_eq!(projects[0].items.len(), 1);
    assert_eq!(problems(&lib), []);
}
