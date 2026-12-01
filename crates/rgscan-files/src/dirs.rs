// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's own folders (SPECIFICATION §13).
//!
//! | | Settings | Application log | Cache (thumbnails) |
//! |---|---|---|---|
//! | Windows | `%APPDATA%\RGScan` | `%LOCALAPPDATA%\RGScan\logs` | `%LOCALAPPDATA%\RGScan\cache` |
//! | macOS | `~/Library/Application Support/RGScan` | `~/Library/Application Support/RGScan/logs` | `~/Library/Caches/RGScan/cache` |
//! | Linux | `~/.config/RGScan` | `~/.local/share/RGScan/logs` | `~/.cache/RGScan/cache` |
//!
//! For development and testing only, the environment variable [`CONFIG_DIR_VAR`]
//! (`RGSCAN_CONFIG_DIR`) puts all three in one folder instead: `<dir>\config`, `<dir>\logs`
//! and `<dir>\cache`. This keeps a test run away from the real settings.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment variable that moves RGScan's settings and logs, for development and testing.
pub const CONFIG_DIR_VAR: &str = "RGSCAN_CONFIG_DIR";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    /// Holds `settings.json` and `launch-state.json`.
    pub config: PathBuf,
    /// Holds the application log files.
    pub logs: PathBuf,
    /// Holds caches that can be rebuilt at any time (thumbnails).
    pub cache: PathBuf,
    /// The folder given by `RGSCAN_CONFIG_DIR`, if that is where these are.
    pub overridden_by: Option<PathBuf>,
}

impl AppDirs {
    /// The folders for this run: under `RGSCAN_CONFIG_DIR` if it is set (and not empty),
    /// otherwise the OS folders for the current user. `None` if neither is available.
    pub fn for_this_run() -> Option<Self> {
        Self::from_env(|name| std::env::var_os(name))
    }

    /// As [`AppDirs::for_this_run`], with the environment given by `var` (for tests).
    pub fn from_env(var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        Self::choose(var(CONFIG_DIR_VAR)).or_else(Self::from_os)
    }

    /// The folders under the `RGSCAN_CONFIG_DIR` value, if it names one. A relative path is taken
    /// from the current folder.
    pub fn choose(value: Option<OsString>) -> Option<Self> {
        let value = value.filter(|v| !v.is_empty())?;
        let dir = std::path::absolute(Path::new(&value)).unwrap_or_else(|_| value.into());
        Some(Self { overridden_by: Some(dir.clone()), ..Self::under(dir) })
    }

    /// The folders for the current user, or `None` if the OS does not say where they are.
    pub fn from_os() -> Option<Self> {
        let base = directories::BaseDirs::new()?;
        Some(Self {
            config: base.config_dir().join("RGScan"),
            logs: base.data_local_dir().join("RGScan").join("logs"),
            cache: base.cache_dir().join("RGScan").join("cache"),
            overridden_by: None,
        })
    }

    /// Folders under one directory.
    pub fn under(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            config: dir.join("config"),
            logs: dir.join("logs"),
            cache: dir.join("cache"),
            overridden_by: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_moves_settings_and_logs() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = AppDirs::choose(Some(dir.path().as_os_str().to_owned())).unwrap();
        assert_eq!(dirs.config, dir.path().join("config"));
        assert_eq!(dirs.logs, dir.path().join("logs"));
        assert_eq!(dirs.cache, dir.path().join("cache"));
        assert_eq!(dirs.overridden_by.as_deref(), Some(dir.path()));
        // Nothing is created just by choosing.
        assert!(!dirs.config.exists());

        let from_env = AppDirs::from_env(|name| {
            (name == "RGSCAN_CONFIG_DIR").then(|| dir.path().as_os_str().to_owned())
        });
        assert_eq!(from_env, Some(dirs));
    }

    #[test]
    fn unset_or_empty_means_the_os_folders() {
        assert_eq!(AppDirs::choose(None), None);
        assert_eq!(AppDirs::choose(Some(OsString::new())), None);
        assert_eq!(AppDirs::from_env(|_| None), AppDirs::from_os());
        assert_eq!(AppDirs::from_env(|_| Some(OsString::new())), AppDirs::from_os());
        if let Some(os) = AppDirs::from_os() {
            assert_eq!(os.overridden_by, None);
            assert!(os.config.ends_with("RGScan"));
        }
    }

    #[test]
    fn a_relative_value_is_made_absolute() {
        let dirs = AppDirs::choose(Some("rgscan-test-config".into())).unwrap();
        assert!(dirs.config.is_absolute());
        assert!(dirs.config.ends_with("rgscan-test-config/config"));
    }
}
