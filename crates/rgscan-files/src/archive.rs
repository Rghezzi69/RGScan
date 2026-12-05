// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads what is already in the archive for an event, for the conflict checks
//! (SPECIFICATION §8.3). Only reads: nothing here creates, opens for writing or changes
//! anything.

use std::fs;
use std::io;
use std::path::Path;

use rgscan_core::naming::INCOMPLETE_SUFFIX;
use rgscan_core::validate::ArchiveState;

/// Whether the archive event folder `folder` exists under `archive_root`, and the names in it.
/// A missing event folder is not a problem: it is the normal case before export. Anything
/// already at that path (a file too) counts as existing, since export could not create the
/// folder there. If the archive root or the folder cannot be read (a drive missing, access
/// denied, …), the state says why in `unreadable`, and the checks treat it as an error rather
/// than as "no folder there" (the maintainer's decision, 2026-12-03).
///
/// `previous` is the folder of the event's last complete export, if any: only whether it is
/// there is read, not what is in it (the maintainer's decision, 2026-12-05).
pub fn read_archive_folder(
    archive_root: &Path,
    folder: &str,
    previous: Option<&str>,
) -> ArchiveState {
    match read(archive_root, folder, previous) {
        Ok(state) => state,
        Err(reason) => ArchiveState { unreadable: Some(reason), ..ArchiveState::default() },
    }
}

fn read(archive_root: &Path, folder: &str, previous: Option<&str>) -> Result<ArchiveState, String> {
    match fs::metadata(archive_root) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return Err(format!("the archive root {} is not a folder", archive_root.display()));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(format!(
                "the archive root {} was not found (if it is on an external drive, check that it is connected)",
                archive_root.display()
            ));
        }
        Err(e) => return Err(describe(&archive_root.display().to_string(), &e)),
    }
    let previous_exists = match previous.filter(|p| !p.is_empty()) {
        Some(name) => match fs::symlink_metadata(archive_root.join(name)) {
            Ok(m) => m.is_dir(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(describe(name, &e)),
        },
        None => false,
    };
    if folder.is_empty() {
        return Ok(ArchiveState { previous_exists, ..ArchiveState::default() });
    }
    let incomplete_name = format!("{folder}{INCOMPLETE_SUFFIX}");
    let incomplete_exists = match fs::symlink_metadata(archive_root.join(&incomplete_name)) {
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(describe(&incomplete_name, &e)),
    };
    let path = archive_root.join(folder);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(ArchiveState {
                incomplete_exists,
                previous_exists,
                ..ArchiveState::default()
            });
        }
        Err(e) => return Err(describe(folder, &e)),
    };
    let mut files = Vec::new();
    if meta.is_dir() {
        let entries = fs::read_dir(&path).map_err(|e| describe(folder, &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| describe(folder, &e))?;
            files.push(entry.file_name().to_string_lossy().into_owned());
        }
        files.sort();
    }
    Ok(ArchiveState {
        folder_exists: true,
        files,
        unreadable: None,
        incomplete_exists,
        previous_exists,
    })
}

fn describe(what: &str, e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => format!("access to {what} is denied"),
        _ => format!("{what}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_folder_without_creating_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let none = read_archive_folder(root, "2009-06 Queensland Holiday", None);
        assert_eq!(none, ArchiveState::default());
        assert!(!root.join("2009-06 Queensland Holiday").exists(), "only read");
        assert_eq!(read_archive_folder(root, "", None), ArchiveState::default());

        let folder = root.join("2009-06 Queensland Holiday");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("b.jpg"), b"x").unwrap();
        fs::write(folder.join("a.jpg"), b"x").unwrap();
        let found = read_archive_folder(root, "2009-06 Queensland Holiday", None);
        assert_eq!(
            found,
            ArchiveState {
                folder_exists: true,
                files: vec!["a.jpg".into(), "b.jpg".into()],
                unreadable: None,
                incomplete_exists: false,
                previous_exists: false,
            }
        );

        // A file where the folder would go is in the way too.
        fs::write(root.join("2010 Trip"), b"x").unwrap();
        let file = read_archive_folder(root, "2010 Trip", None);
        assert_eq!(file, ArchiveState { folder_exists: true, ..ArchiveState::default() });
    }

    #[test]
    fn an_unfinished_export_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("2009 Trip.rgscan-incomplete")).unwrap();
        let state = read_archive_folder(root, "2009 Trip", None);
        assert_eq!(state, ArchiveState { incomplete_exists: true, ..ArchiveState::default() });
        assert!(!read_archive_folder(root, "2010 Trip", None).incomplete_exists);
    }

    /// The last export's folder is only looked for, under its own name: its files are not
    /// read (the maintainer's decision, 2026-12-05).
    #[test]
    fn the_last_exports_folder_is_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = read_archive_folder(root, "2009 Trip", Some("2009 Trip"));
        assert_eq!(state, ArchiveState::default(), "not there");

        fs::create_dir(root.join("2009 Trip")).unwrap();
        fs::write(root.join("2009 Trip").join("a.jpg"), b"x").unwrap();
        let same = read_archive_folder(root, "2009 Trip", Some("2009 Trip"));
        assert!(same.previous_exists && same.folder_exists);

        // The event now has another folder name: the old folder is still found.
        let renamed = read_archive_folder(root, "2009-06 Trip", Some("2009 Trip"));
        assert_eq!(renamed, ArchiveState { previous_exists: true, ..ArchiveState::default() });

        // A file with that name is not the exported folder.
        fs::write(root.join("2010 Trip"), b"x").unwrap();
        assert!(!read_archive_folder(root, "2011 Trip", Some("2010 Trip")).previous_exists);
        assert!(!root.join("2009-06 Trip").exists(), "only read");
    }

    /// The maintainer's decision (2026-12-03): an archive root that is missing or cannot be
    /// read is reported, never taken as "no folder there".
    #[test]
    fn an_unreadable_archive_root_is_reported_not_taken_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("unplugged drive");
        let missing = read_archive_folder(&gone, "2009 Trip", None);
        let reason = missing.unreadable.expect("a missing root is a problem");
        assert!(reason.contains("was not found"), "{reason}");
        assert!(!missing.folder_exists);
        assert!(!gone.exists(), "only read");

        let file = dir.path().join("not a folder");
        fs::write(&file, b"x").unwrap();
        let reason = read_archive_folder(&file, "2009 Trip", None).unreadable.expect("a file root");
        assert!(reason.contains("is not a folder"), "{reason}");
    }
}
