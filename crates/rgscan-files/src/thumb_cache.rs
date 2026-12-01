// SPDX-License-Identifier: GPL-3.0-or-later
//! The thumbnail cache (SPECIFICATION §12.3), in RGScan's own cache folder, never beside the
//! scans.
//!
//! Each thumbnail is one file named after a hash of the scan's path, size and modified time, so
//! a changed scan gets a new thumbnail. A file holds a short header with the length, then the
//! thumbnail as JPEG. Files are created once and never replaced: a file cut short (RGScan
//! stopped while writing) fails the length check, is deleted, and is made again.
//!
//! When the cache grows past its limit, the oldest thumbnails are deleted until it is at 80% of
//! the limit.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::own_file::{OwnAreas, OwnFileError, create_own_file, remove_own_file};

/// The default size limit (the maintainer's decision, 2026-12-01).
pub const CACHE_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;

const MAGIC: &[u8; 8] = b"RGSCANT1";
const EXTENSION: &str = "thumb";

#[derive(Debug, Clone)]
pub struct ThumbCache {
    dir: PathBuf,
    areas: OwnAreas,
}

/// What [`ThumbCache::prune`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pruned {
    pub files: usize,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

impl ThumbCache {
    /// `dir` must be inside one of `areas`.
    pub fn new(dir: impl Into<PathBuf>, areas: OwnAreas) -> Self {
        Self { dir: dir.into(), areas }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The cache key of a scan: `variant` names how the thumbnail was made (its size), so
    /// changing that makes new thumbnails.
    pub fn key(path: &Path, size: u64, modified: Option<SystemTime>, variant: &str) -> String {
        let nanos =
            modified.and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
        let mut h = Sha256::new();
        h.update(format!("{variant}\0{}\0{size}\0{nanos}", path.to_string_lossy()).as_bytes());
        h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.{EXTENSION}"))
    }

    /// The cached JPEG, if there is a complete one. An incomplete file is deleted.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.path(key);
        let bytes = fs::read(&path).ok()?;
        let complete = bytes.len() >= 16 && &bytes[..8] == MAGIC && {
            let len = u64::from_le_bytes(bytes[8..16].try_into().expect("8 bytes"));
            usize::try_from(len).is_ok_and(|len| bytes.len() == 16 + len)
        };
        if complete {
            Some(bytes[16..].to_vec())
        } else {
            remove_quietly(&self.areas, &path);
            None
        }
    }

    /// Stores a thumbnail. If one is already there (another worker made it), that is kept.
    pub fn put(&self, key: &str, jpeg: &[u8]) -> Result<(), OwnFileError> {
        let mut bytes = Vec::with_capacity(16 + jpeg.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(jpeg.len() as u64).to_le_bytes());
        bytes.extend_from_slice(jpeg);
        match create_own_file(&self.areas, &self.path(key), &bytes) {
            Ok(()) | Err(OwnFileError::Exists(_)) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Deletes the oldest thumbnails if the cache is over `limit` bytes, down to 80% of it.
    pub fn prune(&self, limit: u64) -> io::Result<Pruned> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Pruned::default()),
            Err(e) => return Err(e),
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == EXTENSION))
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                meta.is_file()
                    .then(|| (meta.modified().unwrap_or(UNIX_EPOCH), meta.len(), e.path()))
            })
            .collect();
        let before: u64 = files.iter().map(|f| f.1).sum();
        let mut report = Pruned { files: 0, bytes_before: before, bytes_after: before };
        if before <= limit {
            return Ok(report);
        }
        files.sort();
        let target = limit / 10 * 8;
        for (_, len, path) in files {
            if report.bytes_after <= target {
                break;
            }
            if remove_own_file(&self.areas, &path).is_ok() {
                report.files += 1;
                report.bytes_after -= len;
            }
        }
        Ok(report)
    }
}

/// Removes a broken cache file; failure only means it is tried again next time.
fn remove_quietly(areas: &OwnAreas, path: &Path) {
    let _ = remove_own_file(areas, path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::ScansGuard;
    use std::time::Duration;

    fn cache(dir: &Path) -> ThumbCache {
        let areas = OwnAreas::new(ScansGuard::default()).with_area(dir.join("cache"));
        ThumbCache::new(dir.join("cache").join("thumbs"), areas)
    }

    #[test]
    fn keys_change_with_the_file() {
        let p = Path::new("C:/Scans/a.jpg");
        let t = Some(UNIX_EPOCH + Duration::from_secs(1000));
        let k = ThumbCache::key(p, 10, t, "256");
        assert_eq!(k.len(), 32);
        assert_eq!(k, ThumbCache::key(p, 10, t, "256"));
        assert_ne!(k, ThumbCache::key(p, 11, t, "256"));
        assert_ne!(k, ThumbCache::key(p, 10, Some(UNIX_EPOCH + Duration::from_secs(1001)), "256"));
        assert_ne!(k, ThumbCache::key(Path::new("C:/Scans/b.jpg"), 10, t, "256"));
        assert_ne!(k, ThumbCache::key(p, 10, t, "320"));
    }

    #[test]
    fn stores_and_reads_and_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        assert_eq!(c.get("k"), None);
        c.put("k", b"jpeg one").unwrap();
        c.put("k", b"jpeg two").unwrap();
        assert_eq!(c.get("k").as_deref(), Some(&b"jpeg one"[..]));
    }

    #[test]
    fn a_file_cut_short_is_deleted_and_missed() {
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        c.put("k", b"a whole jpeg").unwrap();
        let path = c.path("k");
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();
        assert_eq!(c.get("k"), None);
        assert!(!path.exists());
        c.put("k", b"again").unwrap();
        assert_eq!(c.get("k").as_deref(), Some(&b"again"[..]));
    }

    #[test]
    fn prune_removes_the_oldest_down_to_80_percent() {
        let dir = tempfile::tempdir().unwrap();
        let c = cache(dir.path());
        for i in 0..10 {
            c.put(&format!("k{i}"), &[0u8; 84]).unwrap(); // 100 bytes each with the header
            let f = fs::File::options().write(true).open(c.path(&format!("k{i}"))).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(1000 + i)).unwrap();
        }
        assert_eq!(c.prune(1000).unwrap().files, 0, "at the limit, nothing goes");
        let r = c.prune(500).unwrap();
        assert_eq!((r.bytes_before, r.bytes_after, r.files), (1000, 400, 6));
        for i in 0..6 {
            assert_eq!(c.get(&format!("k{i}")), None, "oldest go first");
        }
        assert!(c.get("k9").is_some());
        assert_eq!(cache(&dir.path().join("none")).prune(1).unwrap(), Pruned::default());
    }
}
