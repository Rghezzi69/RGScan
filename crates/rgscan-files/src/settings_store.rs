// SPDX-License-Identifier: GPL-3.0-or-later
//! Loads and saves `settings.json` (SPECIFICATION §13).
//!
//! A settings file that cannot be parsed is never overwritten: it is first copied to
//! `settings.broken-N.json` beside it, and RGScan starts as on a first run. If the copy cannot
//! be made, or the file cannot be read at all, RGScan uses the defaults and does not save.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rgscan_core::settings::Settings;
use rgscan_core::text::strip_utf8_bom;

use crate::own_file::{OwnAreas, OwnFileError, create_own_file, replace_own_file};

pub const SETTINGS_FILE: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    /// No settings file yet: first run.
    Missing,
    Loaded(Settings),
    /// The file could not be parsed. It was kept as `kept_as`; the defaults are used.
    Broken {
        problem: String,
        kept_as: PathBuf,
    },
    /// The file could not be read, or could not be kept. The defaults are used and nothing
    /// is saved this session, so the file is left as it is.
    Unreadable {
        problem: String,
    },
}

impl LoadOutcome {
    pub fn settings(&self) -> Settings {
        match self {
            LoadOutcome::Loaded(s) => s.clone(),
            _ => Settings::default(),
        }
    }

    /// False when saving could overwrite a file RGScan could not read.
    pub fn can_save(&self) -> bool {
        !matches!(self, LoadOutcome::Unreadable { .. })
    }
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    dir: PathBuf,
    areas: OwnAreas,
}

impl SettingsStore {
    /// `dir` is the config folder; it must be one of `areas`.
    pub fn new(dir: impl Into<PathBuf>, areas: OwnAreas) -> Self {
        Self { dir: dir.into(), areas }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(SETTINGS_FILE)
    }

    pub fn load(&self) -> LoadOutcome {
        let path = self.path();
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return LoadOutcome::Missing,
            Err(e) => {
                return LoadOutcome::Unreadable { problem: format!("{}: {e}", path.display()) };
            }
        };
        let problem = match serde_json::from_slice::<Settings>(strip_utf8_bom(&bytes)) {
            Ok(s) => return LoadOutcome::Loaded(s),
            Err(e) => e.to_string(),
        };
        match self.keep_broken(&bytes) {
            Ok(kept_as) => LoadOutcome::Broken { problem, kept_as },
            Err(e) => LoadOutcome::Unreadable {
                problem: format!("{problem}; could not keep a copy: {e}"),
            },
        }
    }

    fn keep_broken(&self, bytes: &[u8]) -> Result<PathBuf, OwnFileError> {
        for n in 1..1000 {
            let path = self.dir.join(format!("settings.broken-{n}.json"));
            match create_own_file(&self.areas, &path, bytes) {
                Ok(()) => return Ok(path),
                Err(OwnFileError::Exists(_)) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(OwnFileError::Exists(self.dir.join("settings.broken-999.json")))
    }

    pub fn save(&self, settings: &Settings) -> Result<(), OwnFileError> {
        let mut text = serde_json::to_string_pretty(settings).expect("settings always serialise");
        text.push('\n');
        replace_own_file(&self.areas, &self.path(), text.as_bytes())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::ScansGuard;

    fn store() -> (tempfile::TempDir, SettingsStore) {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("RGScan");
        let areas = OwnAreas::new(ScansGuard::default()).with_area(&config);
        (dir, SettingsStore::new(config, areas))
    }

    #[test]
    fn missing_file_is_first_run() {
        let (_d, s) = store();
        assert_eq!(s.load(), LoadOutcome::Missing);
        assert!(s.load().settings().needs_first_run());
    }

    #[test]
    fn save_then_load() {
        let (_d, s) = store();
        let settings = Settings {
            scans_root: Some(PathBuf::from("D:/Photo Archive/01 Scans")),
            archive_root: Some(PathBuf::from("D:/Photo Archive/02 Archive")),
            ..Settings::default()
        };
        s.save(&settings).unwrap();
        assert_eq!(s.load(), LoadOutcome::Loaded(settings));
    }

    #[test]
    fn a_byte_order_mark_is_accepted() {
        let (_d, s) = store();
        let settings = Settings {
            scans_root: Some(PathBuf::from("D:/Photo Archive/01 Scans")),
            ..Settings::default()
        };
        s.save(&settings).unwrap();
        // As saved by Notepad or PowerShell's Out-File.
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend(fs::read(s.path()).unwrap());
        fs::write(s.path(), &bytes).unwrap();
        assert_eq!(s.load(), LoadOutcome::Loaded(settings));
        assert_eq!(fs::read(s.path()).unwrap(), bytes, "the file is not rewritten by reading");
    }

    #[test]
    fn broken_file_is_kept_not_overwritten() {
        let (_d, s) = store();
        fs::create_dir_all(s.dir()).unwrap();
        fs::write(s.path(), b"{ not json").unwrap();
        let outcome = s.load();
        let LoadOutcome::Broken { kept_as, .. } = &outcome else { panic!("{outcome:?}") };
        assert_eq!(fs::read(kept_as).unwrap(), b"{ not json");
        assert!(outcome.can_save());
        // A second broken file gets the next number.
        let LoadOutcome::Broken { kept_as: second, .. } = s.load() else { panic!() };
        assert_ne!(&second, kept_as);
        assert_eq!(fs::read(kept_as).unwrap(), b"{ not json");
    }

    #[test]
    fn unreadable_file_is_not_saved_over() {
        let (_d, s) = store();
        // A folder where the file should be cannot be read as a file.
        fs::create_dir_all(s.path()).unwrap();
        let outcome = s.load();
        assert!(matches!(outcome, LoadOutcome::Unreadable { .. }), "{outcome:?}");
        assert!(!outcome.can_save());
    }
}
