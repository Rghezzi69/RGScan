// SPDX-License-Identifier: GPL-3.0-or-later
//! The scans-root guard (SPECIFICATION §2, principle 1).
//!
//! Every write, rename or delete in RGScan asks the guard first. It refuses any path that is
//! the scans root or under it, after following links and junctions, so a path that only
//! *looks* different (other letter case, `.` parts, a junction) is refused as well.
//!
//! The guard is shared: clones see the same scans root, so changing the root in Settings
//! takes effect everywhere at once.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use rgscan_core::paths::{CASE_INSENSITIVE, is_within};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GuardError {
    #[error("RGScan never changes files in the scans root: {0}")]
    InsideScans(PathBuf),
    #[error("could not check the path {path}: {source}")]
    Resolve { path: PathBuf, source: io::Error },
}

#[derive(Debug, Clone, Default)]
pub struct ScansGuard {
    root: Arc<RwLock<Option<PathBuf>>>,
}

impl ScansGuard {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self { root: Arc::new(RwLock::new(root)) }
    }

    /// Changes the protected scans root (for every clone).
    pub fn set_root(&self, root: Option<PathBuf>) {
        *self.root.write().unwrap_or_else(|e| e.into_inner()) = root;
    }

    pub fn root(&self) -> Option<PathBuf> {
        self.root.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Ok if RGScan may write to `path`; an error if it is in the scans root.
    pub fn check(&self, path: &Path) -> Result<(), GuardError> {
        let Some(root) = self.root() else { return Ok(()) };
        let refused = || GuardError::InsideScans(path.to_path_buf());
        // As given, then with links followed.
        let plain = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if is_within(&plain, &root, CASE_INSENSITIVE) {
            return Err(refused());
        }
        // A path that cannot be resolved is refused. A scans root that cannot be resolved
        // (its drive is not plugged in) is compared as it is, so RGScan can still save its
        // own settings.
        let resolved_path = resolve(path)?;
        let resolved_root = resolve(&root).unwrap_or_else(|_| root.clone());
        if is_within(&resolved_path, &resolved_root, CASE_INSENSITIVE)
            || is_within(&resolved_path, &root, CASE_INSENSITIVE)
        {
            return Err(refused());
        }
        Ok(())
    }
}

/// Makes `path` absolute and follows links in the part of it that exists. The rest (a file
/// not yet created) is appended unchanged. A `..` in that rest is refused, as it cannot be
/// resolved safely.
pub fn resolve(path: &Path) -> Result<PathBuf, GuardError> {
    let err = |source| GuardError::Resolve { path: path.to_path_buf(), source };
    let absolute = std::path::absolute(path).map_err(err)?;
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    while !existing.exists() {
        // `file_name` is `None` for a path ending in `..`, which is refused here.
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                existing = parent;
            }
            _ => {
                let problem =
                    "no part of the path exists, or it has a `..` that cannot be resolved";
                return Err(err(io::Error::new(io::ErrorKind::InvalidInput, problem)));
            }
        }
    }
    let mut resolved = dunce::canonicalize(existing).map_err(err)?;
    for name in rest.iter().rev() {
        resolved.push(name);
    }
    debug_assert!(!resolved.components().any(|c| matches!(c, Component::ParentDir)));
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_root_allows_everything() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ScansGuard::default().check(&dir.path().join("x")).is_ok());
    }

    #[test]
    fn refuses_the_root_and_below() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("01 Scans");
        std::fs::create_dir_all(scans.join("2009-06 Queensland Holiday")).unwrap();
        let guard = ScansGuard::new(Some(scans.clone()));
        assert!(guard.check(&scans).is_err());
        assert!(guard.check(&scans.join("2009-06 Queensland Holiday/FastFoto_0001.jpg")).is_err());
        assert!(guard.check(&scans.join("not yet/made/file.json")).is_err());
        assert!(guard.check(&scans.join("2009-06 Queensland Holiday/./x.jpg")).is_err());
        assert!(guard.check(&dir.path().join("02 Archive/x.jpg")).is_ok());
        assert!(guard.check(&dir.path().join("01 Scans2/x.jpg")).is_ok());
    }

    #[test]
    fn parent_parts_cannot_escape_or_sneak_in() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("Scans");
        std::fs::create_dir_all(&scans).unwrap();
        std::fs::create_dir_all(dir.path().join("Other")).unwrap();
        let guard = ScansGuard::new(Some(scans.clone()));
        // Other/../Scans/x is inside the scans root.
        assert!(guard.check(&dir.path().join("Other/../Scans/x.jpg")).is_err());
        assert!(guard.check(&dir.path().join("Other/missing/../../Scans/x.jpg")).is_err());
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn letter_case_does_not_matter() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("Scans");
        std::fs::create_dir_all(&scans).unwrap();
        let guard = ScansGuard::new(Some(scans));
        assert!(guard.check(&dir.path().join("SCANS/x.jpg")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed() {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("Scans");
        std::fs::create_dir_all(&scans).unwrap();
        std::os::unix::fs::symlink(&scans, dir.path().join("link")).unwrap();
        let guard = ScansGuard::new(Some(scans));
        assert!(guard.check(&dir.path().join("link/x.jpg")).is_err());
    }

    #[test]
    fn clones_share_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let guard = ScansGuard::default();
        let clone = guard.clone();
        guard.set_root(Some(dir.path().to_path_buf()));
        assert!(clone.check(&dir.path().join("x")).is_err());
    }
}
