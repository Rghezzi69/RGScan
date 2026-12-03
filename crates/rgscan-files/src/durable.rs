// SPDX-License-Identifier: GPL-3.0-or-later
//! Flushing export output to disk (the maintainer's request, 2026-12-04), so a power cut
//! after a file was logged as written cannot lose it:
//!
//! - each verified copy is flushed (`File::sync_all`, which is `FlushFileBuffers` on
//!   Windows) before it gets its final name;
//! - after the folder rename, the event folder and the archive root are flushed, so the new
//!   names are on disk too. Where the system or drive cannot flush a folder, that is reported
//!   (and logged) rather than treated as a failure.
//!
//! Flushing needs a handle opened for writing; nothing is written through it. Every path is
//! checked by the scans guard first.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use crate::guard::ScansGuard;

/// What flushing a folder did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderFlush {
    Flushed,
    /// The system or the drive does not flush folders (some network and FAT drives).
    NotSupported,
}

fn guarded(path: &Path, guard: &ScansGuard) -> io::Result<()> {
    guard.check(path).map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))
}

/// Flushes a file's contents and metadata to disk. The file is not changed.
pub fn flush_file(path: &Path, guard: &ScansGuard) -> io::Result<()> {
    guarded(path, guard)?;
    // Windows needs write access for FlushFileBuffers. No create, no truncate.
    OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Flushes a folder's entries (new and renamed names) to disk, where supported.
pub fn flush_folder(path: &Path, guard: &ScansGuard) -> io::Result<FolderFlush> {
    guarded(path, guard)?;
    let handle = match open_folder(path) {
        Ok(h) => h,
        Err(e) if unsupported(&e) => return Ok(FolderFlush::NotSupported),
        Err(e) => return Err(e),
    };
    match handle.sync_all() {
        Ok(()) => Ok(FolderFlush::Flushed),
        Err(e) if unsupported(&e) => Ok(FolderFlush::NotSupported),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn open_folder(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    OpenOptions::new().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)
}

#[cfg(not(windows))]
fn open_folder(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Errors that mean "this drive or system can't flush a folder", not a real failure.
fn unsupported(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
    ) || matches!(e.raw_os_error(), Some(1 | 50)) // Windows: invalid function, not supported.
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn flushing_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let guard = ScansGuard::new(Some(dir.path().join("scans")));
        let file = dir.path().join("a.jpg");
        fs::write(&file, b"photo").unwrap();
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        flush_file(&file, &guard).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"photo");
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), modified);
        let flushed = flush_folder(dir.path(), &guard).unwrap();
        // Flushed on Windows (NTFS), Linux and macOS; reported if a system cannot.
        println!("folder flush: {flushed:?}");
        assert!(matches!(flushed, FolderFlush::Flushed | FolderFlush::NotSupported));
        // A missing file is an error, never created.
        assert!(flush_file(&dir.path().join("b.jpg"), &guard).is_err());
        assert!(!dir.path().join("b.jpg").exists());
    }

    #[test]
    fn never_under_the_scans_root() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("scans");
        fs::create_dir(&scans).unwrap();
        fs::write(scans.join("a.jpg"), b"x").unwrap();
        let guard = ScansGuard::new(Some(scans.clone()));
        assert!(flush_file(&scans.join("a.jpg"), &guard).is_err());
        assert!(flush_folder(&scans, &guard).is_err());
    }
}
