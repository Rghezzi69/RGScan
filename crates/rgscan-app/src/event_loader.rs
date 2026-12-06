// SPDX-License-Identifier: GPL-3.0-or-later
//! Opens one event (ROADMAP Phase 1; several scan folders from Phase 5): list each of its scan
//! folders, group the files into photo items, read their existing metadata in one ExifTool
//! command, and suggest a name and date from the folder name. Only reads; it runs on a
//! background thread.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use rgscan_core::folder_name::{FolderSuggestion, parse_folder_name};
use rgscan_core::grouping::{group, natural_cmp};
use rgscan_core::membership::folder_key;
use rgscan_core::model::{IgnoredEntry, ItemWarning, PhotoItem};
use rgscan_core::paths::CASE_INSENSITIVE;
use rgscan_core::project::{FingerprintEntry, ProjectFile};
use rgscan_core::scan_metadata::ScanMetadata;
use rgscan_files::scan::{EventFolder, read_event_folder};
use rgscan_metadata::FolderMetadata;

/// Which photo items of a scan folder the event may have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// All of them.
    All,
    /// All but the items with any of these files: a home event without the photos moved to
    /// other events.
    AllBut(HashSet<String>),
    /// Only the items with any of these files: photos of another folder moved into the event.
    Only(HashSet<String>),
}

impl Keep {
    fn keeps(&self, item: &PhotoItem) -> bool {
        let mut files = item.files().map(|(_, f)| f.name.as_str());
        match self {
            Keep::All => true,
            Keep::AllBut(names) => !files.any(|f| names.contains(f)),
            Keep::Only(names) => files.any(|f| names.contains(f)),
        }
    }
}

/// A scan folder to read for an event.
#[derive(Debug, Clone)]
pub struct SourceToLoad {
    pub folder: EventFolder,
    pub keep: Keep,
}

/// One scan folder of an opened event.
#[derive(Debug, Clone)]
pub struct LoadedSource {
    /// Its name is its path relative to the scans root, as in the project file.
    pub folder: EventFolder,
    /// Its items the event may have, as a range of [`LoadedEvent::items`].
    pub items: Range<usize>,
    /// The names of all its scan files.
    pub present: HashSet<String>,
    /// All its scan files (names and sizes), for the project file.
    pub fingerprint: Vec<FingerprintEntry>,
    /// Why it could not be read, if so. Its photos are then shown as missing.
    pub problem: Option<String>,
}

/// An opened event, ready to show.
#[derive(Debug, Clone)]
pub struct LoadedEvent {
    /// The event's main folder: the folder opened from the events list.
    pub folder: EventFolder,
    /// Every folder read, the main folder first.
    pub sources: Vec<LoadedSource>,
    pub suggestion: FolderSuggestion,
    /// The items of every folder, one folder after another.
    pub items: Vec<PhotoItem>,
    /// For each item, its folder (an index into `sources`).
    pub item_source: Vec<usize>,
    /// The main folder's files and folders that are not scans.
    pub ignored: Vec<IgnoredEntry>,
    /// By folder (an index into `sources`) and file name.
    metadata: HashMap<(usize, String), ScanMetadata>,
    /// Why metadata could not be read at all, if so. The items are still shown.
    pub metadata_problem: Option<String>,
}

impl LoadedEvent {
    /// The metadata of the file `name` of the item `item` (an index into `items`).
    pub fn metadata_of(&self, item: usize, name: &str) -> Option<&ScanMetadata> {
        let source = *self.item_source.get(item)?;
        self.metadata.get(&(source, name.to_string()))
    }

    /// The scan folder of the item `item`.
    pub fn source_of(&self, item: usize) -> &LoadedSource {
        &self.sources[self.item_source[item]]
    }

    /// The full path of the file `name` of the item `item`.
    pub fn path_of(&self, item: usize, name: &str) -> PathBuf {
        self.source_of(item).folder.path.join(name)
    }
}

/// The full path of a scan folder given relative to the scans root (`/` between folders, `""`
/// for the root itself).
pub fn folder_path(scans_root: &Path, folder: &str) -> PathBuf {
    folder
        .split('/')
        .filter(|part| !part.is_empty())
        .fold(scans_root.to_path_buf(), |p, part| p.join(part))
}

/// The folders to read for an event. `folder` is its main folder: its home folder, or for an
/// event made by moving photos (no home folder) the first of its folders ([`main_folder`]).
/// `project` is its project, if it has one yet. The home folder is read without the photos
/// moved to other events; every other folder with only the event's photos.
pub fn sources_to_load(
    folder: &EventFolder,
    project: Option<&ProjectFile>,
    scans_root: Option<&Path>,
) -> Vec<SourceToLoad> {
    let fold = |f: &str| folder_key(f, CASE_INSENSITIVE);
    let files_in = |p: &ProjectFile, folder: &str| -> HashSet<String> {
        p.items
            .iter()
            .filter(|r| fold(p.folder_of(r)) == fold(folder))
            .map(|r| r.file.clone())
            .collect()
    };
    let keep = match project {
        Some(p) if p.home.is_none() => Keep::Only(files_in(p, &folder.name)),
        Some(p) if !p.taken.is_empty() => Keep::AllBut(p.taken.iter().cloned().collect()),
        _ => Keep::All,
    };
    let mut sources = vec![SourceToLoad { folder: folder.clone(), keep }];
    let (Some(p), Some(root)) = (project, scans_root) else { return sources };
    for s in &p.sources {
        if fold(&s.folder) == fold(&folder.name)
            || p.home.as_deref().is_some_and(|h| fold(h) == fold(&s.folder))
        {
            continue;
        }
        sources.push(SourceToLoad {
            folder: EventFolder { name: s.folder.clone(), path: folder_path(root, &s.folder) },
            keep: Keep::Only(files_in(p, &s.folder)),
        });
    }
    sources
}

/// The main folder of an event's project: its home folder, or the first of its folders.
pub fn main_folder(project: &ProjectFile, scans_root: &Path) -> Option<EventFolder> {
    let name =
        project.home.clone().or_else(|| project.sources.first().map(|s| s.folder.clone()))?;
    Some(EventFolder { path: folder_path(scans_root, &name), name })
}

/// Loads the event of one scan folder, with all its items.
#[cfg(test)]
pub fn load_event(
    folder: &EventFolder,
    grouping: bool,
    read: impl FnOnce(Vec<PathBuf>) -> Result<FolderMetadata, String>,
) -> Result<LoadedEvent, String> {
    load_sources(&[SourceToLoad { folder: folder.clone(), keep: Keep::All }], grouping, read)
}

/// Loads an event from its scan folders, the main folder first. `read` reads the metadata of
/// the files it is given (absolute paths), once for all the folders. The main folder must be
/// readable; another folder that is not is reported in its [`LoadedSource::problem`].
pub fn load_sources(
    sources: &[SourceToLoad],
    grouping: bool,
    read: impl FnOnce(Vec<PathBuf>) -> Result<FolderMetadata, String>,
) -> Result<LoadedEvent, String> {
    let main = &sources.first().ok_or("The event has no scan folder.")?.folder;
    let mut items = Vec::new();
    let mut item_source = Vec::new();
    let mut loaded_sources = Vec::new();
    let mut ignored = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let folder = &source.folder;
        let listing = match read_event_folder(&folder.path) {
            Ok(l) => l,
            Err(e) if index == 0 => {
                return Err(format!("The folder {} could not be read: {e}", folder.path.display()));
            }
            Err(e) => {
                tracing::warn!("reading {}: {e}", folder.path.display());
                loaded_sources.push(LoadedSource {
                    folder: folder.clone(),
                    items: items.len()..items.len(),
                    present: HashSet::new(),
                    fingerprint: Vec::new(),
                    problem: Some(e.to_string()),
                });
                continue;
            }
        };
        let grouped = group(listing.files, grouping);
        if index == 0 {
            ignored = listing.other;
            ignored.extend(grouped.ignored);
            ignored.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        }
        let mut fingerprint: Vec<FingerprintEntry> = grouped
            .items
            .iter()
            .flat_map(|i| {
                i.files().map(|(_, f)| FingerprintEntry { name: f.name.clone(), size: f.size })
            })
            .collect();
        fingerprint.sort_by(|a, b| a.name.cmp(&b.name));
        let present = fingerprint.iter().map(|f| f.name.clone()).collect();
        let start = items.len();
        for item in grouped.items.into_iter().filter(|i| source.keep.keeps(i)) {
            items.push(item);
            item_source.push(index);
        }
        loaded_sources.push(LoadedSource {
            folder: folder.clone(),
            items: start..items.len(),
            present,
            fingerprint,
            problem: None,
        });
    }

    // One ExifTool command for every folder's files.
    let mut wanted: HashMap<PathBuf, (usize, String)> = HashMap::new();
    let mut paths = Vec::new();
    for (item, &source) in items.iter().zip(&item_source) {
        for (_, f) in item.files() {
            let path = loaded_sources[source].folder.path.join(&f.name);
            wanted.insert(path.clone(), (source, f.name.clone()));
            paths.push(path);
        }
    }
    let mut metadata = HashMap::new();
    let mut metadata_problem = None;
    if !paths.is_empty() {
        match read(paths) {
            Ok(read) => {
                if !read.errors.is_empty() {
                    tracing::warn!("reading {}: {}", main.path.display(), read.errors);
                }
                for (path, m) in read.files {
                    if let Some(key) = wanted.remove(&path) {
                        metadata.insert(key, m);
                    }
                }
                for (item, &source) in items.iter_mut().zip(&item_source) {
                    let mut warnings = Vec::new();
                    for (_, file) in item.files() {
                        match metadata.get(&(source, file.name.clone())) {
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
        suggestion: parse_folder_name(&main.name),
        folder: main.clone(),
        sources: loaded_sources,
        items,
        item_source,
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
    use rgscan_core::project::{ProjectFile, Rotation};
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
                for (index, item) in loaded.items.iter().enumerate() {
                    for (_, file) in item.files() {
                        let path = event.path.join(&file.name);
                        let orientation =
                            loaded.metadata_of(index, &file.name).and_then(|m| m.orientation);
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
                let existing = store.index().unwrap();
                let found = existing.find(&event.name).cloned();
                let reconciled = crate::event_view::reconcile_loaded(
                    &loaded,
                    true,
                    found.as_ref().map_or(&[][..], |(_, p)| &p.items),
                );
                let mut arrangement = Arrangement::new(reconciled.entries, Default::default());
                let all: BTreeSet<usize> = (0..arrangement.len()).collect();
                arrangement.rotate(&all, Side::Front, 1);
                arrangement.toggle_excluded(&all);
                arrangement.move_to(&BTreeSet::from([0]), arrangement.len());
                let id = format!("{}-{saved:08x}", event.name.replace('\'', "_"));
                let project = ProjectFile {
                    items: arrangement.records(),
                    ..ProjectFile::for_folder(id.clone(), event.name.clone())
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
            e.metadata_of(i, &e.items[i].main_file().name)
                .and_then(|m| m.existing_date())
                .map(|d| d.to_string())
        };
        assert_eq!(date(&e, 0).as_deref(), Some("2009-06 (XMP-photoshop:DateCreated)"));
        assert_eq!(
            date(&e, 4).as_deref(),
            Some("2009-06-20 15:30:00 +10:00 (IPTC:DateCreated + TimeCreated)")
        );
        assert_eq!(e.metadata_of(3, "FastFoto_0004.jpg").unwrap().orientation, Some(6));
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
