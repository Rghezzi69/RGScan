// SPDX-License-Identifier: GPL-3.0-or-later
//! Renaming without ever replacing anything (SPECIFICATION §10.2 step 6, §10.1 step 6).
//!
//! This module is the one approved exception to "no `unsafe` code" (the maintainer's
//! decision, 2026-12-03): Windows' `MoveFileExW` has no safe wrapper in the standard library,
//! whose `fs::rename` replaces an existing file on Windows. The unsafe part is one call with
//! two NUL-terminated strings. CI allows `unsafe` here and nowhere else.
//!
//! The methods, in order:
//! 1. **Native:** Windows `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`; Linux
//!    `renameat2(RENAME_NOREPLACE)`; macOS `renamex_np(RENAME_EXCL)` (through `rustix`).
//! 2. **Hard link** (files only, if the file system refuses the native call): link the new
//!    name, which fails if it exists, then remove the old one.
//! 3. **Check, then rename** (Linux and macOS, if neither is supported, for example on some
//!    network or FAT drives): rename only if nothing has the new name. A file appearing in
//!    the moment between the two is the only risk, which is why it is last.
//!
//! The method used is reported, so each export can log it (the maintainer's request,
//! 2026-12-03).

#![allow(unsafe_code)]

use std::fmt;
use std::io;
use std::path::Path;

/// How a rename was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameMethod {
    Native,
    HardLink,
    CheckThenRename,
}

impl fmt::Display for RenameMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RenameMethod::Native => "native no-replace rename",
            RenameMethod::HardLink => "hard link",
            RenameMethod::CheckThenRename => "check, then rename",
        })
    }
}

/// What is being renamed: hard links work only for files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    File,
    Folder,
}

/// Renames `from` to `to` (in the same folder or on the same drive), failing with
/// `AlreadyExists` if anything is at `to`. Never replaces anything.
pub fn rename_no_replace(from: &Path, to: &Path, entry: Entry) -> io::Result<RenameMethod> {
    refuse_existing(to)?;
    match native(from, to) {
        Ok(()) => return Ok(RenameMethod::Native),
        Err(e) if !unsupported(&e) => return Err(e),
        Err(_) => {} // Not supported here: try the next method.
    }
    if entry == Entry::File {
        match hard_link_then_remove(from, to) {
            Ok(()) => return Ok(RenameMethod::HardLink),
            Err(e) if !unsupported(&e) => return Err(e),
            Err(_) => {}
        }
    }
    check_then_rename(from, to).map(|()| RenameMethod::CheckThenRename)
}

fn refuse_existing(to: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(to) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", to.display()),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// True if the file system does not support the call (as opposed to refusing it).
fn unsupported(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED.
        matches!(e.raw_os_error(), Some(1 | 50))
    }
    #[cfg(unix)]
    {
        use rustix::io::Errno;
        Errno::from_io_error(e).is_some_and(|n| {
            [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::PERM].contains(&n)
        })
    }
}

/// Link `to`, which fails if it exists, then remove `from`. If `from` cannot be removed,
/// the new link is removed again, so the rename either happens or does not.
pub(crate) fn hard_link_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)?;
    if let Err(e) = std::fs::remove_file(from) {
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

#[cfg(windows)]
fn native(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |p: &Path| -> io::Result<Vec<u16>> {
        Ok(verbatim(p)?.encode_wide().chain(std::iter::once(0)).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both pointers are to NUL-terminated UTF-16 strings that live until the call
    // returns. Without MOVEFILE_REPLACE_EXISTING, Windows refuses to replace anything; without
    // MOVEFILE_COPY_ALLOWED, it only renames on the same drive.
    let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The `\\?\` form of an absolute path, so paths over 260 characters work.
#[cfg(windows)]
fn verbatim(path: &Path) -> io::Result<std::ffi::OsString> {
    let absolute = std::path::absolute(path)?;
    let text = absolute.to_string_lossy().replace('/', "\\");
    Ok(if text.starts_with(r"\\?\") {
        text.into()
    } else if let Some(unc) = text.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}").into()
    } else {
        format!(r"\\?\{text}").into()
    })
}

#[cfg(windows)]
pub(crate) fn check_then_rename(_from: &Path, _to: &Path) -> io::Result<()> {
    // Windows always has the native call; a file system that refuses it is not used.
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "this drive supports neither a no-replace rename nor hard links",
    ))
}

#[cfg(unix)]
fn native(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(io::Error::from)
}

#[cfg(unix)]
pub(crate) fn check_then_rename(from: &Path, to: &Path) -> io::Result<()> {
    refuse_existing(to)?;
    rustix::fs::renameat(rustix::fs::CWD, from, rustix::fs::CWD, to).map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn renames_a_file_and_never_replaces_one() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.rgscan-tmp.jpg"), dir.path().join("a.jpg"));
        fs::write(&a, b"new").unwrap();
        assert_eq!(rename_no_replace(&a, &b, Entry::File).unwrap(), RenameMethod::Native);
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"new");

        // Something already has the name: refused, and both files are as they were.
        fs::write(&a, b"newer").unwrap();
        let e = rename_no_replace(&a, &b, Entry::File).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&a).unwrap(), b"newer");
        assert_eq!(fs::read(&b).unwrap(), b"new");
    }

    #[test]
    fn the_native_call_itself_refuses_to_replace() {
        // Past the early check: the platform call must refuse on its own.
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        assert_eq!(native(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"b");
    }

    #[test]
    fn renames_a_folder_and_never_replaces_one() {
        let dir = tempfile::tempdir().unwrap();
        let incomplete = dir.path().join("2009 Trip.rgscan-incomplete");
        let done = dir.path().join("2009 Trip");
        fs::create_dir(&incomplete).unwrap();
        fs::write(incomplete.join("1.jpg"), b"x").unwrap();
        assert_eq!(
            rename_no_replace(&incomplete, &done, Entry::Folder).unwrap(),
            RenameMethod::Native
        );
        assert!(done.join("1.jpg").exists());
        fs::create_dir(&incomplete).unwrap();
        let e = rename_no_replace(&incomplete, &done, Entry::Folder).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert!(incomplete.is_dir() && done.join("1.jpg").exists());
        // An empty folder in the way counts too.
        fs::remove_dir_all(&done).unwrap();
        fs::create_dir(&done).unwrap();
        assert!(rename_no_replace(&incomplete, &done, Entry::Folder).is_err());
    }

    #[test]
    fn the_hard_link_fallback_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, b"a").unwrap();
        hard_link_then_remove(&a, &b).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"a");
        fs::write(&a, b"other").unwrap();
        assert_eq!(hard_link_then_remove(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"a");
        assert_eq!(fs::read(&a).unwrap(), b"other");
    }

    #[cfg(unix)]
    #[test]
    fn the_check_then_rename_fallback_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, b"a").unwrap();
        check_then_rename(&a, &b).unwrap();
        fs::write(&a, b"other").unwrap();
        assert_eq!(check_then_rename(&a, &b).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"a");
    }

    /// Paths over Windows' old 260-character limit work (the maintainer's request,
    /// 2026-12-03).
    #[test]
    fn long_paths_work() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a".repeat(120)).join("b".repeat(120));
        fs::create_dir_all(&deep).unwrap();
        let (a, b) = (deep.join("x.rgscan-tmp.jpg"), deep.join("x.jpg"));
        assert!(b.to_string_lossy().len() > 260);
        fs::write(&a, b"x").unwrap();
        assert_eq!(rename_no_replace(&a, &b, Entry::File).unwrap(), RenameMethod::Native);
        assert!(b.exists());
    }

    #[test]
    fn methods_read_well() {
        assert_eq!(RenameMethod::Native.to_string(), "native no-replace rename");
        assert_eq!(RenameMethod::HardLink.to_string(), "hard link");
        assert_eq!(RenameMethod::CheckThenRename.to_string(), "check, then rename");
    }
}
