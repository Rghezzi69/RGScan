// SPDX-License-Identifier: GPL-3.0-or-later
//! Path comparisons: whether one folder is inside another, and the scans/archive root check
//! (SPECIFICATION §4).
//!
//! The paths must already be resolved (absolute, links followed) by the caller. Comparison is
//! by whole components, so `Scans2` is not inside `Scans`. Where the file system ignores
//! letter case (Windows, and macOS by default), so does the comparison.

use std::path::{Component, Path};

use thiserror::Error;

/// Whether this platform's file systems usually ignore letter case.
pub const CASE_INSENSITIVE: bool = cfg!(any(windows, target_os = "macos"));

/// A problem with the chosen scans root and archive root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RootsError {
    #[error("The scans root and the archive root are the same folder.")]
    Same,
    #[error("The archive root is inside the scans root. Choose a folder outside it.")]
    ArchiveInsideScans,
    #[error("The scans root is inside the archive root. Choose a folder outside it.")]
    ScansInsideArchive,
}

fn key(component: Component<'_>, case_insensitive: bool) -> String {
    let text = component.as_os_str().to_string_lossy();
    if case_insensitive { text.to_lowercase() } else { text.into_owned() }
}

/// True if `path` is `root` itself or anywhere below it.
pub fn is_within(path: &Path, root: &Path, case_insensitive: bool) -> bool {
    let mut path = path.components().filter(|c| !matches!(c, Component::CurDir));
    for r in root.components().filter(|c| !matches!(c, Component::CurDir)) {
        match path.next() {
            Some(p) if key(p, case_insensitive) == key(r, case_insensitive) => {}
            _ => return false,
        }
    }
    true
}

/// Checks that neither root is inside the other, and that they are not the same folder.
pub fn check_roots(scans: &Path, archive: &Path, case_insensitive: bool) -> Result<(), RootsError> {
    let archive_in_scans = is_within(archive, scans, case_insensitive);
    let scans_in_archive = is_within(scans, archive, case_insensitive);
    match (archive_in_scans, scans_in_archive) {
        (true, true) => Err(RootsError::Same),
        (true, false) => Err(RootsError::ArchiveInsideScans),
        (false, true) => Err(RootsError::ScansInsideArchive),
        (false, false) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn p(s: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!(r"D:\{}", s.replace('/', r"\")))
        } else {
            PathBuf::from(format!("/d/{s}"))
        }
    }

    #[test]
    fn separate_folders_are_fine() {
        let r = check_roots(&p("Photo Archive/01 Scans"), &p("Photo Archive/02 Archive"), false);
        assert_eq!(r, Ok(()));
    }

    #[test]
    fn same_folder_is_refused() {
        assert_eq!(check_roots(&p("A"), &p("A"), false), Err(RootsError::Same));
    }

    #[test]
    fn archive_inside_scans_is_refused() {
        let r = check_roots(&p("Scans"), &p("Scans/Archive"), false);
        assert_eq!(r, Err(RootsError::ArchiveInsideScans));
    }

    #[test]
    fn scans_inside_archive_is_refused() {
        let r = check_roots(&p("Archive/deep/Scans"), &p("Archive"), false);
        assert_eq!(r, Err(RootsError::ScansInsideArchive));
    }

    #[test]
    fn shared_name_start_is_not_nesting() {
        assert_eq!(check_roots(&p("Scans"), &p("Scans2"), false), Ok(()));
        assert_eq!(check_roots(&p("Scans2"), &p("Scans"), false), Ok(()));
        assert_eq!(check_roots(&p("Photo"), &p("Photo Archive"), false), Ok(()));
    }

    #[test]
    fn letter_case_follows_the_flag() {
        assert_eq!(
            check_roots(&p("Scans"), &p("SCANS/Archive"), true),
            Err(RootsError::ArchiveInsideScans)
        );
        assert_eq!(check_roots(&p("Scans"), &p("scans"), true), Err(RootsError::Same));
        assert_eq!(check_roots(&p("Scans"), &p("SCANS/Archive"), false), Ok(()));
        // Accented letters too.
        assert_eq!(check_roots(&p("Été"), &p("ÉTÉ/x"), true), Err(RootsError::ArchiveInsideScans));
    }

    #[cfg(windows)]
    #[test]
    fn different_drives_are_fine() {
        let r = check_roots(Path::new(r"C:\Scans"), Path::new(r"D:\Scans"), true);
        assert_eq!(r, Ok(()));
        let r = check_roots(Path::new(r"C:\"), Path::new(r"D:\Archive"), true);
        assert_eq!(r, Ok(()));
    }

    #[test]
    fn drive_root_contains_everything_on_it() {
        let root = if cfg!(windows) { PathBuf::from(r"D:\") } else { PathBuf::from("/") };
        assert_eq!(check_roots(&root, &p("Archive"), true), Err(RootsError::ArchiveInsideScans));
    }

    #[test]
    fn is_within_includes_the_root_itself() {
        assert!(is_within(&p("A"), &p("A"), false));
        assert!(is_within(&p("A/b/c.jpg"), &p("A"), false));
        assert!(!is_within(&p("A"), &p("A/b"), false));
        assert!(!is_within(&p("Ab/c"), &p("A"), false));
    }
}
