// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's own files: settings, launch state, project files and logs.
//!
//! [`replace_own_file`] is the one place in RGScan where a file may be replaced: an atomic save
//! has to replace the previous `settings.json` or project file (the maintainer's decision, 2026-11-30;
//! see CLAUDE.md). It only works inside the folders registered in [`OwnAreas`] (RGScan's
//! config, log and, from Phase 2, `_RGScan` folders), and never under the scans root. Archive
//! photos are never written with it; export uses the no-replace rename.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rgscan_core::paths::{CASE_INSENSITIVE, is_within};
use thiserror::Error;

use crate::guard::{GuardError, ScansGuard, resolve};

#[derive(Debug, Error)]
pub enum OwnFileError {
    #[error(transparent)]
    Guard(#[from] GuardError),
    #[error("{0} is not in one of RGScan's own folders")]
    NotOwnArea(PathBuf),
    #[error("{0} already exists")]
    Exists(PathBuf),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> OwnFileError + '_ {
    move |source| OwnFileError::Io { path: path.to_path_buf(), source }
}

/// The folders RGScan owns, plus the scans-root guard.
#[derive(Debug, Clone)]
pub struct OwnAreas {
    areas: Vec<PathBuf>,
    guard: ScansGuard,
}

impl OwnAreas {
    pub fn new(guard: ScansGuard) -> Self {
        Self { areas: Vec::new(), guard }
    }

    /// Adds a folder RGScan owns (for example the config folder).
    pub fn with_area(mut self, dir: impl Into<PathBuf>) -> Self {
        self.areas.push(dir.into());
        self
    }

    pub fn guard(&self) -> &ScansGuard {
        &self.guard
    }

    /// Ok if `path` is inside one of the areas and not under the scans root.
    pub fn check(&self, path: &Path) -> Result<(), OwnFileError> {
        self.guard.check(path)?;
        let resolved = resolve(path)?;
        let inside = self.areas.iter().any(|area| {
            let area = resolve(area).unwrap_or_else(|_| area.clone());
            is_within(&resolved, &area, CASE_INSENSITIVE) && resolved != area
        });
        if inside { Ok(()) } else { Err(OwnFileError::NotOwnArea(path.to_path_buf())) }
    }

    /// Creates `dir` (and its parents) if it is inside an area.
    pub fn create_dir(&self, dir: &Path) -> Result<(), OwnFileError> {
        self.check(&dir.join("x"))?;
        fs::create_dir_all(dir).map_err(io_err(dir))
    }
}

/// Atomically replaces (or creates) one of RGScan's own files with `bytes`: writes a
/// temporary file beside it, flushes it to disk, then renames it over the old file.
pub fn replace_own_file(areas: &OwnAreas, path: &Path, bytes: &[u8]) -> Result<(), OwnFileError> {
    areas.check(path)?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".rgscan-tmp");
    let tmp = path.with_file_name(tmp_name);
    areas.check(&tmp)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    let written = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(io_err(&tmp)(e));
    }
    // The single permitted replacing rename (see the module comment).
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(path)(e)
    })
}

/// Creates a new file in an own area; fails if it already exists.
pub fn create_own_file(areas: &OwnAreas, path: &Path, bytes: &[u8]) -> Result<(), OwnFileError> {
    areas.check(path)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            OwnFileError::Exists(path.to_path_buf())
        } else {
            io_err(path)(e)
        }
    })?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(io_err(path))
}

/// Opens one of RGScan's own files for appending, creating it if needed (log files).
pub fn append_own_file(areas: &OwnAreas, path: &Path) -> Result<fs::File, OwnFileError> {
    areas.check(path)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    OpenOptions::new().create(true).append(true).open(path).map_err(io_err(path))
}

/// Deletes one of RGScan's own files (old log files).
pub fn remove_own_file(areas: &OwnAreas, path: &Path) -> Result<(), OwnFileError> {
    areas.check(path)?;
    fs::remove_file(path).map_err(io_err(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, OwnAreas) {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let scans = dir.path().join("scans");
        fs::create_dir_all(&scans).unwrap();
        let areas = OwnAreas::new(ScansGuard::new(Some(scans.clone()))).with_area(&config);
        (dir, config, scans, areas)
    }

    #[test]
    fn creates_and_replaces_without_leaving_a_temporary_file() {
        let (_dir, config, _scans, areas) = setup();
        let file = config.join("settings.json");
        replace_own_file(&areas, &file, b"first").unwrap();
        replace_own_file(&areas, &file, b"second").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"second");
        let names: Vec<_> =
            fs::read_dir(&config).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("settings.json")]);
    }

    #[test]
    fn refuses_files_outside_own_areas() {
        let (dir, _config, _scans, areas) = setup();
        let outside = dir.path().join("archive/2009-06 Queensland Holiday 0001.jpg");
        let r = replace_own_file(&areas, &outside, b"x");
        assert!(matches!(r, Err(OwnFileError::NotOwnArea(_))), "{r:?}");
        assert!(!outside.exists());
        // The area folder itself is not a file RGScan owns.
        assert!(replace_own_file(&areas, &dir.path().join("config"), b"x").is_err());
        assert!(matches!(
            replace_own_file(&areas, &dir.path().join("config/../elsewhere.json"), b"x"),
            Err(OwnFileError::NotOwnArea(_) | OwnFileError::Guard(_))
        ));
    }

    #[test]
    fn refuses_the_scans_root_even_if_registered_as_an_area() {
        let (_dir, _config, scans, areas) = setup();
        let areas = areas.with_area(&scans);
        let original = scans.join("FastFoto_0001.jpg");
        fs::write(&original, b"scan").unwrap();
        for f in [replace_own_file, create_own_file] {
            let r = f(&areas, &original, b"changed");
            assert!(matches!(r, Err(OwnFileError::Guard(_))), "{r:?}");
        }
        assert!(matches!(append_own_file(&areas, &original), Err(OwnFileError::Guard(_))));
        assert!(matches!(remove_own_file(&areas, &original), Err(OwnFileError::Guard(_))));
        assert!(areas.create_dir(&scans.join("new")).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"scan");
        assert!(!scans.join("FastFoto_0001.jpg.rgscan-tmp").exists());
        assert!(!scans.join("new").exists());
    }

    #[test]
    fn create_own_file_never_replaces() {
        let (_dir, config, _scans, areas) = setup();
        let file = config.join("a.json");
        create_own_file(&areas, &file, b"one").unwrap();
        assert!(matches!(create_own_file(&areas, &file, b"two"), Err(OwnFileError::Exists(_))));
        assert_eq!(fs::read(&file).unwrap(), b"one");
    }
}
