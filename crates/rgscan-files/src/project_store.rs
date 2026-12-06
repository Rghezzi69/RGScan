// SPDX-License-Identifier: GPL-3.0-or-later
//! Project files in the archive root: `_RGScan\projects\<id>.rgscan.json` (SPECIFICATION §13).
//!
//! - A project is found by the source folder it records, not by its file name.
//! - A project file that cannot be read, or that was made by a newer RGScan, is never changed.
//! - A project is never saved while its scan folder or the scans root is unavailable (the
//!   maintainer's decision, 2026-12-01): what RGScan sees then is not the real folder, so
//!   nothing it concluded may be written.
//! - Saves are atomic, through [`replace_own_file`], and only inside `_RGScan`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rgscan_core::paths::CASE_INSENSITIVE;
use rgscan_core::project::{PROJECT_EXTENSION, ProjectFile};
use thiserror::Error;

use crate::guard::ScansGuard;
use crate::own_file::{OwnAreas, OwnFileError, create_own_file, replace_own_file};

/// RGScan's own folder in the archive root.
pub const RGSCAN_DIR: &str = "_RGScan";

#[derive(Debug, Error)]
pub enum SaveError {
    #[error("the scans root {0} is not available, so the event's project was left as it is")]
    ScansRootUnavailable(PathBuf),
    #[error("the scan folder {0} is not available, so the event's project was left as it is")]
    SourceUnavailable(PathBuf),
    #[error("the project file was made by a newer version of RGScan, so it is not changed")]
    NewerVersion,
    #[error(transparent)]
    Own(#[from] OwnFileError),
}

impl SaveError {
    /// Why the changes were not saved, to follow "because" in a sentence.
    pub fn reason(&self) -> String {
        match self {
            Self::ScansRootUnavailable(p) => {
                format!("the scans root {} is not available", p.display())
            }
            Self::SourceUnavailable(p) => {
                format!("its scan folder {} is not available", p.display())
            }
            Self::NewerVersion => "its project file was made by a newer version of RGScan".into(),
            Self::Own(e) => format!("the project file could not be written ({e})"),
        }
    }
}

/// Everything RGScan needs to save one project.
#[derive(Debug, Clone)]
pub struct SaveRequest {
    pub project: ProjectFile,
    pub path: PathBuf,
    /// True for the first save: the file must not exist yet.
    pub create: bool,
    /// The event's scan folder, and the scans root. Both must be there for the save to happen.
    pub source_dir: PathBuf,
    pub scans_root: PathBuf,
}

/// The project files found in `_RGScan\projects`.
#[derive(Debug, Clone, Default)]
pub struct ProjectIndex {
    /// Readable project files, by file name order.
    pub projects: Vec<(PathBuf, ProjectFile)>,
    /// Files that could not be read, with the reason. They are left as they are.
    pub unreadable: Vec<(PathBuf, String)>,
}

fn folder_key(folder: &str) -> String {
    if CASE_INSENSITIVE { folder.to_lowercase() } else { folder.to_string() }
}

impl ProjectIndex {
    /// The home event's project of a scan folder (its path relative to the scans root, with
    /// `/`).
    pub fn find(&self, folder: &str) -> Option<&(PathBuf, ProjectFile)> {
        let key = folder_key(folder);
        self.projects.iter().find(|(_, p)| p.home.as_deref().is_some_and(|h| folder_key(h) == key))
    }

    /// The project with this id (an event made by moving photos has no home folder).
    pub fn find_id(&self, id: &str) -> Option<&(PathBuf, ProjectFile)> {
        self.projects.iter().find(|(_, p)| p.id == id)
    }
}

#[derive(Debug, Clone)]
pub struct ProjectStore {
    dir: PathBuf,
    areas: OwnAreas,
}

impl ProjectStore {
    pub fn new(archive_root: &Path, guard: ScansGuard) -> Self {
        let own = archive_root.join(RGSCAN_DIR);
        Self { dir: own.join("projects"), areas: OwnAreas::new(guard).with_area(own) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}{PROJECT_EXTENSION}"))
    }

    /// Reads every project file. A missing folder is an empty index; a folder that cannot be
    /// listed is an error.
    pub fn index(&self) -> io::Result<ProjectIndex> {
        let mut index = ProjectIndex::default();
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(index),
            Err(e) => return Err(e),
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(PROJECT_EXTENSION))
            .collect();
        paths.sort();
        for path in paths {
            match fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| ProjectFile::from_json(&b))
            {
                Ok(project) => index.projects.push((path, project)),
                Err(e) => index.unreadable.push((path, e)),
            }
        }
        Ok(index)
    }

    /// Saves a project, unless its scan folder or the scans root is unavailable, or the file
    /// on disk was made by a newer RGScan.
    pub fn save(&self, request: &SaveRequest) -> Result<(), SaveError> {
        if !request.scans_root.is_dir() {
            return Err(SaveError::ScansRootUnavailable(request.scans_root.clone()));
        }
        if !request.source_dir.is_dir() {
            return Err(SaveError::SourceUnavailable(request.source_dir.clone()));
        }
        if !request.project.can_update() {
            return Err(SaveError::NewerVersion);
        }
        if !request.create
            && let Ok(bytes) = fs::read(&request.path)
            && let Ok(on_disk) = ProjectFile::from_json(&bytes)
            && !on_disk.can_update()
        {
            return Err(SaveError::NewerVersion);
        }
        let text = request.project.to_json();
        if request.create {
            create_own_file(&self.areas, &request.path, text.as_bytes())?;
        } else {
            replace_own_file(&self.areas, &request.path, text.as_bytes())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgscan_core::project::{ItemRecord, PROJECT_SCHEMA_VERSION};

    struct Setup {
        _dir: tempfile::TempDir,
        scans: PathBuf,
        source: PathBuf,
        store: ProjectStore,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("01 Scans");
        let archive = dir.path().join("02 Archive");
        let source = scans.join("2009-06 Queensland Holiday");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&archive).unwrap();
        let store = ProjectStore::new(&archive, ScansGuard::new(Some(scans.clone())));
        Setup { _dir: dir, scans, source, store }
    }

    fn project(folder: &str, items: &[&str]) -> ProjectFile {
        ProjectFile {
            items: items.iter().map(|f| ItemRecord::new(*f)).collect(),
            ..ProjectFile::for_folder(format!("{folder}-00000001"), folder)
        }
    }

    fn request(s: &Setup, p: ProjectFile, create: bool) -> SaveRequest {
        SaveRequest {
            path: s.store.path_for(&p.id),
            project: p,
            create,
            source_dir: s.source.clone(),
            scans_root: s.scans.clone(),
        }
    }

    #[test]
    fn saves_and_finds_by_source_folder() {
        let s = setup();
        assert!(s.store.index().unwrap().projects.is_empty(), "no folder yet is an empty index");
        let p = project("2009-06 Queensland Holiday", &["1.jpg", "2.jpg"]);
        s.store.save(&request(&s, p.clone(), true)).unwrap();
        // The first save never replaces a file.
        assert!(matches!(
            s.store.save(&request(&s, p.clone(), true)),
            Err(SaveError::Own(OwnFileError::Exists(_)))
        ));
        let mut changed = p.clone();
        changed.items.reverse();
        s.store.save(&request(&s, changed.clone(), false)).unwrap();

        let index = s.store.index().unwrap();
        let (path, found) = index.find("2009-06 Queensland Holiday").unwrap();
        assert_eq!(found, &changed);
        assert_eq!(path, &s.store.path_for(&p.id));
        if CASE_INSENSITIVE {
            assert!(index.find("2009-06 QUEENSLAND holiday").is_some());
        }
        assert!(index.find("1987 Christmas").is_none());
        // By project id, for an event made by moving photos, which has no home folder.
        assert_eq!(index.find_id(&p.id).map(|(_, f)| f), Some(&changed));
        assert!(index.find_id("nothing-00000000").is_none());
        // Only the project file is there: no temporary file left behind.
        assert_eq!(fs::read_dir(s.store.dir()).unwrap().count(), 1);
    }

    /// The maintainer's rule: when the scan folder or the whole scans root is unavailable,
    /// the project is not modified at all.
    #[test]
    fn nothing_is_saved_while_the_source_is_unavailable() {
        let s = setup();
        let p = project("2009-06 Queensland Holiday", &["1.jpg", "2.jpg"]);
        s.store.save(&request(&s, p.clone(), true)).unwrap();
        let path = s.store.path_for(&p.id);
        let before = fs::read(&path).unwrap();

        let mut changed = p.clone();
        changed.items.clear();
        // The scan folder is not there (renamed or moved away). The paths are changed rather
        // than the folders, as RGScan never renames (CLAUDE.md); to RGScan it is the same.
        let mut gone = request(&s, changed.clone(), false);
        gone.source_dir = s.scans.join("2009-06 Queensland Holiday (renamed away)");
        let r = s.store.save(&gone);
        assert!(matches!(r, Err(SaveError::SourceUnavailable(_))), "{r:?}");
        assert_eq!(fs::read(&path).unwrap(), before);

        // The whole scans root gone (an unplugged drive).
        let unplugged = s.scans.with_file_name("01 Scans (unplugged)");
        let mut gone = request(&s, changed.clone(), false);
        gone.source_dir = unplugged.join("2009-06 Queensland Holiday");
        gone.scans_root = unplugged.clone();
        let r = s.store.save(&gone);
        assert!(matches!(r, Err(SaveError::ScansRootUnavailable(_))), "{r:?}");
        assert!(r.unwrap_err().reason().starts_with("the scans root "));
        assert_eq!(fs::read(&path).unwrap(), before);
        // Not even a first save.
        let other = project("Other", &[]);
        let mut first = request(&s, other.clone(), true);
        first.scans_root = unplugged;
        assert!(s.store.save(&first).is_err());
        assert!(!s.store.path_for(&other.id).exists());

        // Available again: saving works.
        s.store.save(&request(&s, changed, false)).unwrap();
        assert_ne!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_project_file_with_a_byte_order_mark_is_read() {
        let s = setup();
        fs::create_dir_all(s.store.dir()).unwrap();
        let p = project("2009-06 Queensland Holiday", &["1.jpg", "2.jpg"]);
        let path = s.store.path_for(&p.id);
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend(p.to_json().as_bytes());
        fs::write(&path, &bytes).unwrap();
        let index = s.store.index().unwrap();
        assert!(index.unreadable.is_empty(), "{:?}", index.unreadable);
        assert_eq!(index.projects, vec![(path, p)]);
    }

    #[test]
    fn unreadable_and_newer_files_are_left_alone() {
        let s = setup();
        fs::create_dir_all(s.store.dir()).unwrap();
        let broken = s.store.dir().join("broken-00000002.rgscan.json");
        fs::write(&broken, b"{ not json").unwrap();
        fs::write(s.store.dir().join("notes.txt"), b"x").unwrap();

        let mut newer = project("2009-06 Queensland Holiday", &["1.jpg"]);
        newer.schema_version = PROJECT_SCHEMA_VERSION + 1;
        let newer_path = s.store.path_for(&newer.id);
        fs::write(&newer_path, newer.to_json()).unwrap();

        let index = s.store.index().unwrap();
        assert_eq!(index.unreadable.len(), 1);
        assert_eq!(index.unreadable[0].0, broken);
        assert_eq!(index.projects.len(), 1);

        // Saving over the newer file is refused, whatever this RGScan's version of it says.
        let mut ours = newer.clone();
        ours.schema_version = PROJECT_SCHEMA_VERSION;
        let r = s.store.save(&request(&s, ours, false));
        assert!(matches!(r, Err(SaveError::NewerVersion)), "{r:?}");
        assert_eq!(fs::read(&newer_path).unwrap(), newer.to_json().as_bytes());
        assert_eq!(fs::read(&broken).unwrap(), b"{ not json");
    }

    #[test]
    fn projects_are_only_written_inside_rgscan_folder() {
        let s = setup();
        let p = project("2009-06 Queensland Holiday", &[]);
        let mut r = request(&s, p, true);
        r.path = s.source.join("sneaky.rgscan.json");
        assert!(s.store.save(&r).is_err());
        assert!(!r.path.exists());
    }
}
