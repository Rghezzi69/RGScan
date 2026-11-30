// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks a chosen scans root and archive root (SPECIFICATION §4) before they are saved.
//!
//! Both must be existing folders (RGScan creates no folders here). They are resolved
//! (links and junctions followed) and then must not be the same folder or inside each other.
//! The scans root also must not contain RGScan's own settings or log folders, because RGScan
//! never writes under the scans root.

use std::io;
use std::path::{Path, PathBuf};

use rgscan_core::paths::{CASE_INSENSITIVE, RootsError, check_roots, is_within};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RootsProblem {
    #[error("Choose a scans root.")]
    ScansNotChosen,
    #[error("Choose an archive root.")]
    ArchiveNotChosen,
    #[error("The scans root folder was not found: {0}")]
    ScansMissing(PathBuf),
    #[error("The archive root folder was not found: {0}")]
    ArchiveMissing(PathBuf),
    #[error("{path} could not be read: {source}")]
    Unreadable { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Nested(#[from] RootsError),
    #[error(
        "The scans root contains RGScan's own folder {0}. Choose a folder that holds only scans."
    )]
    ContainsAppFolder(PathBuf),
}

/// The two roots, resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    pub scans: PathBuf,
    pub archive: PathBuf,
}

fn resolve_dir(path: &Path, missing: fn(PathBuf) -> RootsProblem) -> Result<PathBuf, RootsProblem> {
    if !path.is_dir() {
        return Err(missing(path.to_path_buf()));
    }
    dunce::canonicalize(path)
        .map_err(|source| RootsProblem::Unreadable { path: path.to_path_buf(), source })
}

/// Checks the roots. `app_dirs` are RGScan's own folders (config and logs).
pub fn validate_roots(
    scans: &Path,
    archive: &Path,
    app_dirs: &[&Path],
) -> Result<Roots, RootsProblem> {
    if scans.as_os_str().is_empty() {
        return Err(RootsProblem::ScansNotChosen);
    }
    if archive.as_os_str().is_empty() {
        return Err(RootsProblem::ArchiveNotChosen);
    }
    let scans = resolve_dir(scans, RootsProblem::ScansMissing)?;
    let archive = resolve_dir(archive, RootsProblem::ArchiveMissing)?;
    check_roots(&scans, &archive, CASE_INSENSITIVE)?;
    for dir in app_dirs {
        let resolved = crate::guard::resolve(dir).unwrap_or_else(|_| dir.to_path_buf());
        if is_within(&resolved, &scans, CASE_INSENSITIVE) {
            return Err(RootsProblem::ContainsAppFolder(dir.to_path_buf()));
        }
    }
    Ok(Roots { scans, archive })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn valid_roots_are_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("Photo Archive/01 Scans");
        let archive = dir.path().join("Photo Archive/02 Archive");
        fs::create_dir_all(&scans).unwrap();
        fs::create_dir_all(&archive).unwrap();
        let roots = validate_roots(&scans.join("."), &archive, &[]).unwrap();
        assert_eq!(roots.scans, dunce::canonicalize(&scans).unwrap());
        assert_eq!(roots.archive, dunce::canonicalize(&archive).unwrap());
    }

    #[test]
    fn missing_or_empty_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().join("there");
        fs::create_dir_all(&there).unwrap();
        let gone = dir.path().join("gone");
        assert!(matches!(
            validate_roots(Path::new(""), &there, &[]),
            Err(RootsProblem::ScansNotChosen)
        ));
        assert!(matches!(
            validate_roots(&there, Path::new(""), &[]),
            Err(RootsProblem::ArchiveNotChosen)
        ));
        assert!(matches!(validate_roots(&gone, &there, &[]), Err(RootsProblem::ScansMissing(_))));
        assert!(matches!(validate_roots(&there, &gone, &[]), Err(RootsProblem::ArchiveMissing(_))));
        // A file is not a folder.
        let file = dir.path().join("file.txt");
        fs::write(&file, b"x").unwrap();
        assert!(matches!(validate_roots(&file, &there, &[]), Err(RootsProblem::ScansMissing(_))));
    }

    #[test]
    fn nesting_is_refused_after_resolving() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("Scans");
        let inner = scans.join("Archive");
        fs::create_dir_all(&inner).unwrap();
        assert!(matches!(
            validate_roots(&scans, &inner, &[]),
            Err(RootsProblem::Nested(RootsError::ArchiveInsideScans))
        ));
        assert!(matches!(
            validate_roots(&inner, &scans, &[]),
            Err(RootsProblem::Nested(RootsError::ScansInsideArchive))
        ));
        // The same folder written two ways.
        assert!(matches!(
            validate_roots(&scans, &inner.join(".."), &[]),
            Err(RootsProblem::Nested(RootsError::Same))
        ));
    }

    #[test]
    fn scans_root_holding_app_folders_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("Home");
        let archive = dir.path().join("Archive");
        fs::create_dir_all(&scans).unwrap();
        fs::create_dir_all(&archive).unwrap();
        let config = scans.join("AppData/RGScan");
        assert!(matches!(
            validate_roots(&scans, &archive, &[&config]),
            Err(RootsProblem::ContainsAppFolder(_))
        ));
    }
}
