// SPDX-License-Identifier: GPL-3.0-or-later
//! The archive event folder during an export (SPECIFICATION §10.1, §10.2; the maintainer's
//! decision, 2026-12-03). Files are written into `<event folder>.rgscan-incomplete`, and the
//! folder gets its final name only when every file is verified, so the archive never holds
//! a partial event under its final name.
//!
//! Every path written, renamed or deleted here is checked by the scans guard. The only
//! delete is of RGScan's own temporary files (`*.rgscan-tmp.<ext>`), directly inside the
//! export's own incomplete folder.

use std::io;
use std::path::{Path, PathBuf};

use rgscan_core::naming::{INCOMPLETE_SUFFIX, TEMP_MARK};

use crate::guard::{GuardError, ScansGuard};
use crate::no_replace::{Entry, RenameMethod, rename_no_replace};
use crate::retry::{Retry, retrying};

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("the archive already has a folder called \"{0}\"")]
    FinalExists(String),
    #[error("an unfinished export of this event is already in the archive: \"{0}\"")]
    IncompleteExists(String),
    #[error("there is no unfinished export to resume: \"{0}\" is not in the archive")]
    NoIncomplete(String),
    #[error("{0} is not one of RGScan's temporary files in this export's folder")]
    NotOurs(String),
    #[error(transparent)]
    Guard(#[from] GuardError),
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

fn io_at(path: &Path) -> impl FnOnce(io::Error) -> FolderError + '_ {
    move |source| FolderError::Io { path: path.to_path_buf(), source }
}

/// An export's folder, while it is `<event folder>.rgscan-incomplete`.
#[derive(Debug)]
pub struct ExportFolder {
    incomplete: PathBuf,
    final_path: PathBuf,
    guard: ScansGuard,
}

impl ExportFolder {
    fn paths(archive_root: &Path, folder: &str) -> (PathBuf, PathBuf) {
        (archive_root.join(format!("{folder}{INCOMPLETE_SUFFIX}")), archive_root.join(folder))
    }

    /// Starts an export: creates `<folder>.rgscan-incomplete`. Fails if anything has the
    /// final name or the incomplete name.
    pub fn create(
        archive_root: &Path,
        folder: &str,
        guard: ScansGuard,
    ) -> Result<Self, FolderError> {
        let (incomplete, final_path) = Self::paths(archive_root, folder);
        guard.check(&incomplete)?;
        guard.check(&final_path)?;
        if exists(&final_path).map_err(io_at(&final_path))? {
            return Err(FolderError::FinalExists(folder.to_string()));
        }
        match std::fs::create_dir(&incomplete) {
            Ok(()) => Ok(Self { incomplete, final_path, guard }),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Err(FolderError::IncompleteExists(name_of(&incomplete)))
            }
            Err(e) => Err(FolderError::Io { path: incomplete, source: e }),
        }
    }

    /// Resumes an export: the incomplete folder must be there, and nothing may have the
    /// final name.
    pub fn reopen(
        archive_root: &Path,
        folder: &str,
        guard: ScansGuard,
    ) -> Result<Self, FolderError> {
        let (incomplete, final_path) = Self::paths(archive_root, folder);
        guard.check(&incomplete)?;
        guard.check(&final_path)?;
        if exists(&final_path).map_err(io_at(&final_path))? {
            return Err(FolderError::FinalExists(folder.to_string()));
        }
        if !incomplete.is_dir() {
            return Err(FolderError::NoIncomplete(name_of(&incomplete)));
        }
        Ok(Self { incomplete, final_path, guard })
    }

    /// Where a file of this export is, inside the incomplete folder.
    pub fn path_of(&self, name: &str) -> PathBuf {
        self.incomplete.join(name)
    }

    pub fn incomplete_path(&self) -> &Path {
        &self.incomplete
    }

    /// Deletes a temporary file left by an interrupted or failed export. Only a
    /// `*.rgscan-tmp.<ext>` name directly in this export's incomplete folder is accepted.
    /// Returns false if there was none. Brief locks are retried.
    pub fn remove_temp(
        &self,
        temp_name: &str,
        on_retry: impl FnMut(&Retry),
    ) -> Result<bool, FolderError> {
        let path = self.own_temp(temp_name)?;
        match retrying(|| std::fs::remove_file(&path), on_retry) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(FolderError::Io { path, source: e }),
        }
    }

    fn own_temp(&self, temp_name: &str) -> Result<PathBuf, FolderError> {
        let plain = !temp_name.is_empty()
            && !temp_name.contains(['/', '\\'])
            && temp_name != "."
            && temp_name != ".."
            && Path::new(temp_name).file_name().is_some_and(|n| n == temp_name);
        let marked = temp_name.rsplit_once('.').is_some_and(|(stem, _)| stem.ends_with(TEMP_MARK))
            || temp_name.ends_with(TEMP_MARK);
        if !plain || !marked {
            return Err(FolderError::NotOurs(temp_name.to_string()));
        }
        let path = self.incomplete.join(temp_name);
        self.guard.check(&path)?;
        Ok(path)
    }

    /// Gives a verified temporary file its final name, never replacing anything. Brief locks
    /// are retried.
    pub fn place(
        &self,
        temp_name: &str,
        final_name: &str,
        on_retry: impl FnMut(&Retry),
    ) -> Result<RenameMethod, FolderError> {
        let from = self.own_temp(temp_name)?;
        let to = self.incomplete.join(final_name);
        self.guard.check(&to)?;
        retrying(|| rename_no_replace(&from, &to, Entry::File), on_retry)
            .map_err(|e| FolderError::Io { path: to.clone(), source: e })
    }

    /// Every file verified: the folder gets its final name, never replacing anything.
    pub fn finish(
        self,
        on_retry: impl FnMut(&Retry),
    ) -> Result<(PathBuf, RenameMethod), FolderError> {
        self.guard.check(&self.final_path)?;
        let method = retrying(
            || rename_no_replace(&self.incomplete, &self.final_path, Entry::Folder),
            on_retry,
        )
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => FolderError::FinalExists(name_of(&self.final_path)),
            _ => FolderError::Io { path: self.final_path.clone(), source: e },
        })?;
        Ok((self.final_path, method))
    }
}

fn exists(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup() -> (tempfile::TempDir, PathBuf, ScansGuard) {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("01 Scans");
        let archive = dir.path().join("02 Archive");
        fs::create_dir_all(&scans).unwrap();
        fs::create_dir_all(&archive).unwrap();
        (dir, archive, ScansGuard::new(Some(scans)))
    }

    #[test]
    fn an_export_is_written_incomplete_and_renamed_at_the_end() {
        let (_dir, archive, guard) = setup();
        let folder = ExportFolder::create(&archive, "2009 Trip", guard).unwrap();
        let incomplete = archive.join("2009 Trip.rgscan-incomplete");
        assert!(incomplete.is_dir());
        assert!(!archive.join("2009 Trip").exists(), "never a partial event under its name");
        fs::write(folder.path_of("2009 Trip 0001.rgscan-tmp.jpg"), b"x").unwrap();
        let method =
            folder.place("2009 Trip 0001.rgscan-tmp.jpg", "2009 Trip 0001.jpg", |_| {}).unwrap();
        assert_eq!(method, RenameMethod::Native);
        let (done, method) = folder.finish(|_| {}).unwrap();
        assert_eq!(done, archive.join("2009 Trip"));
        assert_eq!(method, RenameMethod::Native);
        assert!(done.join("2009 Trip 0001.jpg").exists());
        assert!(!incomplete.exists());
    }

    #[test]
    fn nothing_starts_over_an_existing_folder() {
        let (_dir, archive, guard) = setup();
        fs::create_dir(archive.join("2009 Trip")).unwrap();
        assert!(matches!(
            ExportFolder::create(&archive, "2009 Trip", guard.clone()),
            Err(FolderError::FinalExists(_))
        ));
        assert!(!archive.join("2009 Trip.rgscan-incomplete").exists());
        fs::create_dir(archive.join("2010 Trip.rgscan-incomplete")).unwrap();
        assert!(matches!(
            ExportFolder::create(&archive, "2010 Trip", guard),
            Err(FolderError::IncompleteExists(_))
        ));
    }

    #[test]
    fn resume_reopens_only_an_incomplete_folder() {
        let (_dir, archive, guard) = setup();
        assert!(matches!(
            ExportFolder::reopen(&archive, "2009 Trip", guard.clone()),
            Err(FolderError::NoIncomplete(_))
        ));
        let first = ExportFolder::create(&archive, "2009 Trip", guard.clone()).unwrap();
        drop(first);
        let again = ExportFolder::reopen(&archive, "2009 Trip", guard.clone()).unwrap();
        assert_eq!(again.incomplete_path(), archive.join("2009 Trip.rgscan-incomplete"));
        // A final folder that appeared meanwhile stops it: finish would fail anyway.
        fs::create_dir(archive.join("2009 Trip")).unwrap();
        assert!(matches!(
            ExportFolder::reopen(&archive, "2009 Trip", guard),
            Err(FolderError::FinalExists(_))
        ));
        assert!(matches!(again.finish(|_| {}), Err(FolderError::FinalExists(_))));
        assert!(archive.join("2009 Trip.rgscan-incomplete").is_dir(), "left as it was");
    }

    #[test]
    fn only_our_own_temporary_files_are_deleted() {
        let (_dir, archive, guard) = setup();
        let folder = ExportFolder::create(&archive, "2009 Trip", guard).unwrap();
        fs::write(folder.path_of("a.rgscan-tmp.jpg"), b"x").unwrap();
        fs::write(folder.path_of("a.jpg"), b"final").unwrap();
        assert!(folder.remove_temp("a.rgscan-tmp.jpg", |_| {}).unwrap());
        assert!(!folder.remove_temp("a.rgscan-tmp.jpg", |_| {}).unwrap(), "none left");
        for not_ours in
            ["a.jpg", "../a.rgscan-tmp.jpg", "sub/a.rgscan-tmp.jpg", "", "..", "rgscan-tmp.jpg"]
        {
            assert!(
                matches!(folder.remove_temp(not_ours, |_| {}), Err(FolderError::NotOurs(_))),
                "{not_ours}"
            );
        }
        assert_eq!(fs::read(folder.path_of("a.jpg")).unwrap(), b"final");
    }

    #[test]
    fn placing_never_replaces_a_final_file() {
        let (_dir, archive, guard) = setup();
        let folder = ExportFolder::create(&archive, "2009 Trip", guard).unwrap();
        fs::write(folder.path_of("a.rgscan-tmp.jpg"), b"new").unwrap();
        fs::write(folder.path_of("a.jpg"), b"old").unwrap();
        let e = folder.place("a.rgscan-tmp.jpg", "a.jpg", |_| {}).unwrap_err();
        assert!(
            matches!(e, FolderError::Io { ref source, .. } if source.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(fs::read(folder.path_of("a.jpg")).unwrap(), b"old");
        // Only temporary files are placed.
        assert!(matches!(folder.place("a.jpg", "b.jpg", |_| {}), Err(FolderError::NotOurs(_))));
    }

    #[test]
    fn never_in_the_scans_root() {
        let (dir, _archive, guard) = setup();
        let scans = dir.path().join("01 Scans");
        let e = ExportFolder::create(&scans, "2009 Trip", guard).unwrap_err();
        assert!(matches!(e, FolderError::Guard(GuardError::InsideScans(_))), "{e}");
        assert!(!scans.join("2009 Trip.rgscan-incomplete").exists());
    }
}
