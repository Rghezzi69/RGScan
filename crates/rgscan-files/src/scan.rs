// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the scans root and its scan folders (SPECIFICATION §4, §5). Only reads: nothing here
//! opens a file for writing, and file contents are not read at all.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rgscan_core::grouping::{image_kind, natural_cmp};
use rgscan_core::model::{IgnoreReason, IgnoredEntry, ScanFile};

/// A scan folder: one subfolder of the scans root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventFolder {
    pub name: String,
    pub path: PathBuf,
}

/// Folders that are never events: hidden ones, and Windows' own folders at a drive's top level
/// (in case the scans root is a whole drive).
fn is_skipped_folder(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("$RECYCLE.BIN")
        || name.eq_ignore_ascii_case("System Volume Information")
}

/// What the scans root holds: its scan folders, and how many scans are loose in it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RootListing {
    /// The scan folders, in natural order.
    pub events: Vec<EventFolder>,
    /// JPEG, TIFF and PNG files directly in the scans root, not in any scan folder. They are
    /// counted so they are not missed, but never opened.
    pub loose_scans: usize,
}

/// The scan folders in the scans root, in natural order. Links to folders are not followed.
pub fn list_events(scans_root: &Path) -> io::Result<Vec<EventFolder>> {
    list_scans_root(scans_root).map(|l| l.events)
}

/// The scan folders in the scans root, and the number of loose scans beside them. Links are
/// neither followed nor counted. Only names and entry types are read.
pub fn list_scans_root(scans_root: &Path) -> io::Result<RootListing> {
    let mut events = Vec::new();
    let mut loose_scans = 0;
    for entry in fs::read_dir(scans_root)? {
        let entry = entry?;
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_file() {
            if image_kind(&entry.file_name().to_string_lossy()).is_some() {
                loose_scans += 1;
            }
            continue;
        }
        if !kind.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_skipped_folder(&name) {
            continue;
        }
        events.push(EventFolder { name, path: entry.path() });
    }
    events.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    Ok(RootListing { events, loose_scans })
}

/// Everything in one scan folder: the files (supported or not, see
/// [`rgscan_core::grouping::group`]) and the entries that are not files at all.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderListing {
    pub files: Vec<ScanFile>,
    pub other: Vec<IgnoredEntry>,
}

/// Lists one scan folder. Subfolders and links are listed but not followed.
pub fn read_event_folder(folder: &Path) -> io::Result<FolderListing> {
    let mut listing = FolderListing::default();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str().map(str::to_string) else {
            listing.other.push(IgnoredEntry {
                name: os_name.to_string_lossy().into_owned(),
                reason: IgnoreReason::NameNotUnicode,
            });
            continue;
        };
        let ignore = |reason| IgnoredEntry { name: name.clone(), reason };
        match entry.file_type() {
            Err(e) => listing.other.push(ignore(IgnoreReason::Unreadable(e.to_string()))),
            Ok(kind) if kind.is_symlink() => listing.other.push(ignore(IgnoreReason::Link)),
            Ok(kind) if kind.is_dir() => listing.other.push(ignore(IgnoreReason::Folder)),
            Ok(_) => match entry.metadata() {
                Ok(meta) if meta.is_file() => listing.files.push(ScanFile {
                    name,
                    size: meta.len(),
                    modified: meta.modified().ok(),
                }),
                Ok(_) => listing.other.push(ignore(IgnoreReason::NotAnImage)),
                Err(e) => listing.other.push(ignore(IgnoreReason::Unreadable(e.to_string()))),
            },
        }
    }
    listing.files.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    listing.other.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_the_subfolders_in_natural_order() {
        let root = tempfile::tempdir().unwrap();
        for d in
            ["2010-08-21 Emma", "1987 Christmas", "Event 10", "Event 9", ".hidden", "$RECYCLE.BIN"]
        {
            fs::create_dir(root.path().join(d)).unwrap();
        }
        fs::write(root.path().join("loose.jpg"), b"x").unwrap();
        let names: Vec<_> = list_events(root.path()).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["1987 Christmas", "2010-08-21 Emma", "Event 9", "Event 10"]);
    }

    #[test]
    fn loose_scans_in_the_root_are_counted() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("2010 Event")).unwrap();
        fs::write(root.path().join("2010 Event").join("inside.jpg"), b"x").unwrap();
        for f in ["a.jpg", "B.JPEG", "c_b.tif", "d.TIFF", "e.png", "notes.txt", "Thumbs.db"] {
            fs::write(root.path().join(f), b"x").unwrap();
        }
        let l = list_scans_root(root.path()).unwrap();
        assert_eq!(l.loose_scans, 5);
        assert_eq!(l.events.len(), 1);

        let tidy = tempfile::tempdir().unwrap();
        fs::create_dir(tidy.path().join("2011 Event")).unwrap();
        assert_eq!(list_scans_root(tidy.path()).unwrap().loose_scans, 0);
    }

    #[cfg(unix)]
    #[test]
    fn links_in_the_root_are_not_counted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(dir.path().join("elsewhere.jpg"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere.jpg"), root.join("link.jpg"))
            .unwrap();
        assert_eq!(list_scans_root(&root).unwrap().loose_scans, 0);
    }

    #[test]
    fn missing_root_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        assert!(list_events(&root.path().join("gone")).is_err());
    }

    #[test]
    fn folder_listing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("FastFoto_0002.jpg"), b"22").unwrap();
        fs::write(dir.path().join("FastFoto_0001.jpg"), b"1").unwrap();
        fs::write(dir.path().join("Thumbs.db"), b"").unwrap();
        fs::create_dir(dir.path().join("Extras")).unwrap();
        fs::write(dir.path().join("Extras").join("inside.jpg"), b"").unwrap();
        let l = read_event_folder(dir.path()).unwrap();
        let files: Vec<_> = l.files.iter().map(|f| (f.name.as_str(), f.size)).collect();
        assert_eq!(files, [("FastFoto_0001.jpg", 1), ("FastFoto_0002.jpg", 2), ("Thumbs.db", 0)]);
        assert_eq!(l.other, [IgnoredEntry { name: "Extras".into(), reason: IgnoreReason::Folder }]);
        assert!(l.files.iter().all(|f| f.modified.is_some()));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("real.jpg"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.path().join("real.jpg"), dir.path().join("link.jpg"))
            .unwrap();
        let l = read_event_folder(dir.path()).unwrap();
        assert_eq!(l.files.len(), 1);
        assert_eq!(l.other, [IgnoredEntry { name: "link.jpg".into(), reason: IgnoreReason::Link }]);
    }
}
