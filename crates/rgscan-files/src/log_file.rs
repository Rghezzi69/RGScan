// SPDX-License-Identifier: GPL-3.0-or-later
//! The application log files (ROADMAP Phase 0): numbered files in the OS data folder,
//! `rgscan-000001.log`, `rgscan-000002.log`, … RGScan appends to the newest file across
//! launches, starts the next one when it reaches 5 MB, and keeps the newest three, as RGView
//! does. Files are never renamed, so rolling over needs no replacing rename.
//!
//! This is a plain [`Write`]; the app wraps it in a background writer so logging never waits
//! for the disk.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::own_file::{OwnAreas, append_own_file, remove_own_file};

/// Start the next file once the current one reaches this size.
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// Number of log files kept, including the current one.
pub const MAX_FILES: u32 = 3;

pub struct RollingLog {
    dir: PathBuf,
    areas: OwnAreas,
    max_bytes: u64,
    max_files: u32,
    file: Option<File>,
    index: u32,
    written: u64,
}

impl RollingLog {
    /// `dir` must be one of `areas`.
    pub fn new(dir: impl Into<PathBuf>, areas: OwnAreas) -> Self {
        Self::with_limits(dir, areas, MAX_FILE_BYTES, MAX_FILES)
    }

    pub fn with_limits(
        dir: impl Into<PathBuf>,
        areas: OwnAreas,
        max_bytes: u64,
        max_files: u32,
    ) -> Self {
        Self {
            dir: dir.into(),
            areas,
            max_bytes,
            max_files: max_files.max(1),
            file: None,
            index: 0,
            written: 0,
        }
    }

    pub fn file_path(dir: &Path, index: u32) -> PathBuf {
        dir.join(format!("rgscan-{index:06}.log"))
    }

    fn index_of(name: &str) -> Option<u32> {
        name.strip_prefix("rgscan-")?.strip_suffix(".log")?.parse().ok()
    }

    fn existing(&self) -> Vec<u32> {
        let mut found: Vec<u32> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Self::index_of(&e.file_name().to_string_lossy()))
            .collect();
        found.sort_unstable();
        found
    }

    fn open(&mut self, index: u32) -> io::Result<()> {
        let path = Self::file_path(&self.dir, index);
        let file = append_own_file(&self.areas, &path).map_err(io::Error::other)?;
        self.written = file.metadata()?.len();
        self.file = Some(file);
        self.index = index;
        for old in self.existing() {
            if old + self.max_files <= index {
                let _ = remove_own_file(&self.areas, &Self::file_path(&self.dir, old));
            }
        }
        Ok(())
    }

    fn ensure_open(&mut self, next_len: u64) -> io::Result<()> {
        if self.file.is_none() {
            let newest = self.existing().last().copied().unwrap_or(0);
            let index = match fs::metadata(Self::file_path(&self.dir, newest)) {
                Ok(m) if newest > 0 && m.len() < self.max_bytes => newest,
                _ => newest + 1,
            };
            self.open(index)?;
        }
        if self.written > 0 && self.written + next_len > self.max_bytes {
            self.file = None;
            self.open(self.index + 1)?;
        }
        Ok(())
    }
}

impl Write for RollingLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.ensure_open(buf.len() as u64)?;
        let file = self.file.as_mut().expect("opened above");
        file.write_all(buf)?;
        self.written += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.file.as_mut() {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::ScansGuard;

    fn areas(dir: &Path) -> OwnAreas {
        OwnAreas::new(ScansGuard::default()).with_area(dir)
    }

    #[test]
    fn rolls_over_and_keeps_three_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("logs");
        let mut log = RollingLog::with_limits(&dir, areas(&dir), 100, 3);
        // Each line is 50 bytes, so every two lines fill a file.
        for i in 0..9 {
            log.write_all(format!("{i}{}\n", "x".repeat(48)).as_bytes()).unwrap();
        }
        log.flush().unwrap();
        drop(log);
        let read = |i| fs::read_to_string(RollingLog::file_path(&dir, i)).unwrap();
        assert!(!RollingLog::file_path(&dir, 2).exists());
        assert!(read(3).starts_with('4'));
        assert!(read(4).starts_with('6'));
        assert!(read(5).starts_with('8'));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    }

    #[test]
    fn appends_to_the_newest_file_across_launches() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("logs");
        RollingLog::new(&dir, areas(&dir)).write_all(b"first\n").unwrap();
        RollingLog::new(&dir, areas(&dir)).write_all(b"second\n").unwrap();
        assert_eq!(fs::read_to_string(RollingLog::file_path(&dir, 1)).unwrap(), "first\nsecond\n");
    }

    #[test]
    fn refuses_a_log_folder_in_the_scans_root() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("logs");
        let guarded =
            OwnAreas::new(ScansGuard::new(Some(tmp.path().to_path_buf()))).with_area(&dir);
        assert!(RollingLog::new(&dir, guarded).write_all(b"x").is_err());
        assert!(!dir.exists());
    }
}
