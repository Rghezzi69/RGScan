// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads what is already in the archive for an event, for the conflict checks
//! (SPECIFICATION §8.3). Only reads: nothing here creates, opens for writing or changes
//! anything.

use std::fs;
use std::io;
use std::path::Path;

use rgscan_core::validate::ArchiveState;

/// Whether the archive event folder `folder` exists under `archive_root`, and the names in it.
/// A missing folder is not an error: it is the normal case before export. Anything already
/// at that path (a file too) counts as existing, since export could not create the folder.
pub fn read_archive_folder(archive_root: &Path, folder: &str) -> io::Result<ArchiveState> {
    if folder.is_empty() {
        return Ok(ArchiveState::default());
    }
    let path = archive_root.join(folder);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ArchiveState::default()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    if meta.is_dir() {
        for entry in fs::read_dir(&path)? {
            files.push(entry?.file_name().to_string_lossy().into_owned());
        }
        files.sort();
    }
    Ok(ArchiveState { folder_exists: true, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_folder_without_creating_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let none = read_archive_folder(root, "2009-06 Queensland Holiday").unwrap();
        assert_eq!(none, ArchiveState::default());
        assert!(!root.join("2009-06 Queensland Holiday").exists(), "only read");
        assert_eq!(read_archive_folder(root, "").unwrap(), ArchiveState::default());

        let folder = root.join("2009-06 Queensland Holiday");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("b.jpg"), b"x").unwrap();
        fs::write(folder.join("a.jpg"), b"x").unwrap();
        let found = read_archive_folder(root, "2009-06 Queensland Holiday").unwrap();
        assert_eq!(
            found,
            ArchiveState { folder_exists: true, files: vec!["a.jpg".into(), "b.jpg".into()] }
        );

        // A file where the folder would go is in the way too.
        fs::write(root.join("2010 Trip"), b"x").unwrap();
        let file = read_archive_folder(root, "2010 Trip").unwrap();
        assert_eq!(file, ArchiveState { folder_exists: true, files: Vec::new() });
    }

    #[test]
    fn an_unreadable_archive_root_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not a folder");
        fs::write(&file, b"x").unwrap();
        // The "root" is a file, so the folder under it cannot be looked up.
        let result = read_archive_folder(&file, "2009 Trip");
        if cfg!(windows) {
            // Windows reports a missing path here; either way nothing is claimed to exist.
            assert!(result.map(|s| !s.folder_exists).unwrap_or(true));
        } else {
            assert!(result.is_err());
        }
    }
}
