// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's own folders (SPECIFICATION §13).
//!
//! | | Settings | Application log |
//! |---|---|---|
//! | Windows | `%APPDATA%\RGScan` | `%LOCALAPPDATA%\RGScan\logs` |
//! | macOS | `~/Library/Application Support/RGScan` | `~/Library/Application Support/RGScan/logs` |
//! | Linux | `~/.config/RGScan` | `~/.local/share/RGScan/logs` |

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    /// Holds `settings.json` and `launch-state.json`.
    pub config: PathBuf,
    /// Holds the application log files.
    pub logs: PathBuf,
}

impl AppDirs {
    /// The folders for the current user, or `None` if the OS does not say where they are.
    pub fn from_os() -> Option<Self> {
        let base = directories::BaseDirs::new()?;
        Some(Self {
            config: base.config_dir().join("RGScan"),
            logs: base.data_local_dir().join("RGScan").join("logs"),
        })
    }

    /// Folders under one directory, for tests.
    pub fn under(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self { config: dir.join("config"), logs: dir.join("logs") }
    }
}
