// SPDX-License-Identifier: GPL-3.0-or-later
//! Opens one event (ROADMAP Phase 1): list the scan folder, group the files into photo items,
//! read their existing metadata in one ExifTool command, and suggest a name and date from the
//! folder name. Only reads; it runs on a background thread.

use std::collections::HashMap;
use std::path::PathBuf;

use rgscan_core::folder_name::{FolderSuggestion, parse_folder_name};
use rgscan_core::grouping::{group, natural_cmp};
use rgscan_core::model::{IgnoredEntry, ItemWarning, PhotoItem};
use rgscan_core::scan_metadata::ScanMetadata;
use rgscan_files::scan::{EventFolder, read_event_folder};
use rgscan_metadata::FolderMetadata;

/// An opened event, ready to show.
#[derive(Debug, Clone)]
pub struct LoadedEvent {
    pub folder: EventFolder,
    pub suggestion: FolderSuggestion,
    pub items: Vec<PhotoItem>,
    pub ignored: Vec<IgnoredEntry>,
    /// By file name.
    pub metadata: HashMap<String, ScanMetadata>,
    /// Why metadata could not be read at all, if so. The items are still shown.
    pub metadata_problem: Option<String>,
}

impl LoadedEvent {
    pub fn metadata_of(&self, name: &str) -> Option<&ScanMetadata> {
        self.metadata.get(name)
    }
}

/// Loads `folder`. `read` reads the metadata of the files it is given (absolute paths).
pub fn load_event(
    folder: &EventFolder,
    grouping: bool,
    read: impl FnOnce(Vec<PathBuf>) -> Result<FolderMetadata, String>,
) -> Result<LoadedEvent, String> {
    let listing = read_event_folder(&folder.path)
        .map_err(|e| format!("The folder {} could not be read: {e}", folder.path.display()))?;
    let grouped = group(listing.files, grouping);
    let mut ignored = listing.other;
    ignored.extend(grouped.ignored);
    ignored.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    let mut items = grouped.items;

    let paths: Vec<PathBuf> = items
        .iter()
        .flat_map(|i| i.files().map(|(_, f)| folder.path.join(&f.name)).collect::<Vec<_>>())
        .collect();
    let mut metadata = HashMap::new();
    let mut metadata_problem = None;
    if !paths.is_empty() {
        match read(paths) {
            Ok(read) => {
                if !read.errors.is_empty() {
                    tracing::warn!("reading {}: {}", folder.path.display(), read.errors);
                }
                for (path, m) in read.files {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        metadata.insert(name.to_string(), m);
                    }
                }
                for item in &mut items {
                    let mut warnings = Vec::new();
                    for (_, file) in item.files() {
                        match metadata.get(&file.name) {
                            Some(m) => warnings.extend(
                                m.problems()
                                    .into_iter()
                                    .map(|p| ItemWarning::Metadata(format!("{}: {p}", file.name))),
                            ),
                            None => warnings.push(ItemWarning::Metadata(format!(
                                "{}: ExifTool did not read this file.",
                                file.name
                            ))),
                        }
                    }
                    item.warnings.extend(warnings);
                }
            }
            Err(e) => metadata_problem = Some(e),
        }
    }

    Ok(LoadedEvent {
        suggestion: parse_folder_name(&folder.name),
        folder: folder.clone(),
        items,
        ignored,
        metadata,
        metadata_problem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::time::SystemTime;

    use rgscan_core::arrangement::{Arrangement, Side};
    use rgscan_core::folder_name::Precision;
    use rgscan_core::model::IgnoreReason;
    use rgscan_core::project::{PROJECT_SCHEMA_VERSION, ProjectFile, Rotation, Source, reconcile};
    use rgscan_files::project_store::{ProjectStore, SaveRequest};
    use rgscan_files::scan::{list_events, list_scans_root};
    use rgscan_files::thumb_cache::ThumbCache;
    use rgscan_files::{OwnAreas, ScansGuard};
    use std::collections::BTreeSet;

    use crate::thumbnails::{PreviewJob, make_preview, make_thumbnail};
    use rgscan_metadata::{ExifTool, bundled_dirs, locate, read_metadata};
    use rgscan_samples::{Size, make_library};
    use sha2::{Digest, Sha256};

    /// Every file and folder under `root`. Files: size, modified time and SHA-256 of the
    /// contents. Folders are compared by what they hold (the paths): on Windows a folder's
    /// modified time as listed by its parent can be out of date, so it is not compared.
    type Snapshot = BTreeMap<PathBuf, (bool, u64, Option<SystemTime>, Vec<u8>)>;

    fn snapshot(root: &Path) -> Snapshot {
        let mut out = BTreeMap::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let meta = fs::symlink_metadata(&path).unwrap();
                let record = if meta.is_dir() {
                    stack.push(path.clone());
                    (true, 0, None, Vec::new())
                } else {
                    let hash = Sha256::digest(fs::read(&path).unwrap()).to_vec();
                    (false, meta.len(), meta.modified().ok(), hash)
                };
                out.insert(path.strip_prefix(root).unwrap().to_path_buf(), record);
            }
        }
        out
    }

    fn reader(tool: &mut ExifTool) -> impl FnOnce(Vec<PathBuf>) -> Result<FolderMetadata, String> {
        move |paths| read_metadata(tool, &paths).map_err(|e| e.to_string())
    }

    /// The scans are read-only (CLAUDE.md): listing the scans root (with loose scans in it),
    /// loading every event of the sample library with grouping on and off and the real
    /// ExifTool, making every thumbnail and preview, and editing and saving every event's
    /// project, changes nothing under the scans root and adds nothing there (not even
    /// ExifTool's `_original` backups or a cache file).
    #[test]
    fn loading_events_changes_nothing_under_the_scans_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("01 Scans");
        make_library(&root, Size::Tiny).unwrap();
        // Two scans left loose in the scans root, which are only counted.
        let sample = root.join("2010-08-21 Emma 5th Birthday").join("FastFoto_0001.jpg");
        std::fs::copy(&sample, root.join("FastFoto_0101.jpg")).unwrap();
        std::fs::copy(&sample, root.join("FastFoto_0101_b.jpg")).unwrap();
        let before = snapshot(&root);
        assert!(before.len() > 80, "{}", before.len());

        let mut tool = ExifTool::start(&locate(None, &bundled_dirs()).unwrap()).unwrap();
        let listing = list_scans_root(&root).unwrap();
        assert_eq!(listing.loose_scans, 2);
        let events = listing.events;
        assert_eq!(events.len(), 10);
        // Phase 2: thumbnails (cached), previews of every file, edits and project saves.
        let guard = ScansGuard::new(Some(root.clone()));
        let cache_dir = dir.path().join("cache");
        let cache = ThumbCache::new(
            cache_dir.join("thumbs"),
            OwnAreas::new(guard.clone()).with_area(&cache_dir),
        );
        let archive = dir.path().join("02 Archive");
        fs::create_dir(&archive).unwrap();
        let store = ProjectStore::new(&archive, guard.clone());
        let mut saved = 0;
        for grouping in [true, false] {
            for event in &events {
                let loaded = load_event(event, grouping, reader(&mut tool)).unwrap();
                assert_eq!(loaded.metadata_problem, None, "{}", event.name);
                for item in &loaded.items {
                    for (_, file) in item.files() {
                        let path = event.path.join(&file.name);
                        let orientation =
                            loaded.metadata_of(&file.name).and_then(|m| m.orientation);
                        make_thumbnail(Some(&cache), &path, orientation, |_| {}).unwrap();
                        let job = PreviewJob {
                            key: file.name.clone(),
                            role: 0,
                            path,
                            orientation,
                            rotation: Rotation::from_quarter_turns(1),
                            max_width: 64,
                            max_height: 64,
                        };
                        make_preview(&job).unwrap();
                    }
                }
                let (current, present) = crate::event_view::current_items(&loaded);
                let existing = store.index().unwrap();
                let found = existing.find(&event.name).cloned();
                let reconciled = reconcile(
                    found.as_ref().map_or(&[][..], |(_, p)| &p.items),
                    &current,
                    &present,
                );
                let mut arrangement = Arrangement::new(reconciled.entries, Default::default());
                let all: BTreeSet<usize> = (0..arrangement.len()).collect();
                arrangement.rotate(&all, Side::Front, 1);
                arrangement.toggle_excluded(&all);
                arrangement.move_to(&BTreeSet::from([0]), arrangement.len());
                let id = format!("{}-{saved:08x}", event.name.replace('\'', "_"));
                let project = ProjectFile {
                    schema_version: PROJECT_SCHEMA_VERSION,
                    id: id.clone(),
                    source: Source { folder: event.name.clone() },
                    fingerprint: Vec::new(),
                    items: arrangement.records(),
                    event: None,
                    dating: None,
                    export: None,
                    plan_fingerprint: None,
                };
                let (path, create) = match found {
                    Some((path, _)) => (path, false),
                    None => (store.path_for(&id), true),
                };
                store
                    .save(&SaveRequest {
                        project,
                        path,
                        create,
                        source_dir: event.path.clone(),
                        scans_root: root.clone(),
                    })
                    .unwrap();
                saved += 1;
            }
        }
        tool.close();
        assert_eq!(saved, 20);
        assert!(fs::read_dir(cache.dir()).unwrap().count() > 80);
        // A cache or project folder inside the scans root is refused.
        let inside =
            ThumbCache::new(root.join("thumbs"), OwnAreas::new(guard.clone()).with_area(&root));
        assert!(inside.put("k", b"x").is_err());
        assert_eq!(snapshot(&root), before);
    }

    #[test]
    fn the_sample_library_loads_as_expected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("01 Scans");
        make_library(&root, Size::Tiny).unwrap();
        let mut tool = ExifTool::start(&locate(None, &bundled_dirs()).unwrap()).unwrap();
        let events = list_events(&root).unwrap();
        let names: Vec<_> = events.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "1987 Christmas",
                "2003-01 Été à Nouméa",
                "2005 School Photos",
                "2009-06 Queensland Holiday",
                "2010-08-21 Emma 5th Birthday",
                "2011-02-29 Not a date",
                "2012-03_Beach - Day 1",
                "2013 Empty",
                "Grandma's 80th",
                "IMG numbering",
            ]
        );
        let mut load = |name: &str| {
            let event = events.iter().find(|e| e.name == name).unwrap();
            load_event(event, true, reader(&mut tool)).unwrap()
        };
        let count =
            |e: &LoadedEvent, f: fn(&PhotoItem) -> bool| e.items.iter().filter(|i| f(i)).count();

        let e = load("2010-08-21 Emma 5th Birthday");
        assert_eq!(e.items.len(), 12);
        assert_eq!(count(&e, |i| i.enhanced.is_some()), 12);
        assert_eq!(count(&e, |i| i.back.is_some()), 2);
        assert_eq!(e.suggestion.name, "Emma 5th Birthday");
        assert_eq!(e.suggestion.precision(), Precision::Day);
        assert!(e.items.iter().all(|i| i.warnings.is_empty()), "{:?}", e.items);

        let e = load("2009-06 Queensland Holiday");
        assert_eq!(e.items.len(), 15);
        let orphan = &e.items[8];
        assert_eq!(orphan.main_file().name, "FastFoto_0009_b.jpg");
        assert!(orphan.front.is_none() && !orphan.warnings.is_empty());
        assert_eq!(e.items[10].back.as_ref().unwrap().name, "FastFoto_0011_b.jpg");
        let date = |e: &LoadedEvent, i: usize| {
            e.metadata_of(&e.items[i].main_file().name)
                .and_then(|m| m.existing_date())
                .map(|d| d.to_string())
        };
        assert_eq!(date(&e, 0).as_deref(), Some("2009-06 (XMP-photoshop:DateCreated)"));
        assert_eq!(
            date(&e, 4).as_deref(),
            Some("2009-06-20 15:30:00 +10:00 (IPTC:DateCreated + TimeCreated)")
        );
        assert_eq!(e.metadata_of("FastFoto_0004.jpg").unwrap().orientation, Some(6));
        assert_eq!(date(&e, 1), None);

        let e = load("2005 School Photos");
        assert_eq!(date(&e, 0).as_deref(), Some("2026-11-28 14:03:21 (EXIF:DateTimeOriginal)"));

        let e = load("1987 Christmas");
        assert_eq!(e.items.len(), 5);
        assert_eq!(count(&e, |i| i.back.is_some()), 2);
        assert_eq!(e.suggestion.precision(), Precision::Year);

        let e = load("Grandma's 80th");
        assert_eq!(e.items.len(), 7);
        assert_eq!(count(&e, |i| !i.warnings.is_empty()), 2);
        let ignored: Vec<_> =
            e.ignored.iter().map(|i| (i.name.as_str(), i.reason.clone())).collect();
        assert_eq!(
            ignored,
            [
                ("desktop.ini", IgnoreReason::NotAnImage),
                ("Extras", IgnoreReason::Folder),
                ("notes.txt", IgnoreReason::NotAnImage),
                ("Thumbs.db", IgnoreReason::NotAnImage),
            ]
        );
        assert_eq!(e.suggestion.precision(), Precision::Unknown);

        let e = load("IMG numbering");
        let order: Vec<_> = e.items.iter().map(|i| i.main_file().name.as_str()).collect();
        assert_eq!(order, ["IMG_1.jpg", "IMG_2.jpg", "img_3.jpg", "IMG_10.jpg"]);

        let e = load("2011-02-29 Not a date");
        assert_eq!(e.suggestion.name, "2011-02-29 Not a date");
        assert_eq!(e.suggestion.precision(), Precision::Unknown);

        let e = load("2012-03_Beach - Day 1");
        assert_eq!(e.suggestion.name, "Beach - Day 1");

        let e = load("2013 Empty");
        assert!(e.items.is_empty() && e.ignored.is_empty());
        tool.close();
    }

    #[test]
    fn an_unreadable_metadata_read_still_shows_the_items() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.jpg"), b"x").unwrap();
        let event = EventFolder { name: "x".into(), path: dir.path().to_path_buf() };
        let loaded = load_event(&event, true, |_| Err("ExifTool is not available".into())).unwrap();
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(loaded.metadata_problem.as_deref(), Some("ExifTool is not available"));
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let event = EventFolder { name: "gone".into(), path: dir.path().join("gone") };
        assert!(load_event(&event, true, |_| unreachable!()).is_err());
    }
}
