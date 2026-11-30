// SPDX-License-Identifier: GPL-3.0-or-later
//! App settings (SPECIFICATION §13), stored as `settings.json` in the OS config folder.
//!
//! Phase 0 holds the two roots, the ExifTool override and the renderer; Phase 1 adds
//! grouping. Later phases add their own fields; every field has a default, and unknown fields
//! are ignored, so an older or newer settings file still loads.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Version of the settings file layout.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Which renderer to start with. Not shown in the Settings dialog; it can be set in
/// `settings.json` for troubleshooting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RendererChoice {
    /// OpenGL first, then software if OpenGL fails (remembered after a failure).
    #[default]
    Auto,
    #[serde(rename = "OpenGL")]
    OpenGl,
    Software,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    /// Folder holding the scan folders. Read-only to RGScan.
    pub scans_root: Option<PathBuf>,
    /// Folder the archive is exported to.
    pub archive_root: Option<PathBuf>,
    /// A different ExifTool to use instead of the bundled one.
    pub exiftool_path: Option<PathBuf>,
    pub renderer: RendererChoice,
    /// Group `_a` (enhanced) and `_b` (back) files with their front (SPECIFICATION §5.1).
    /// Turned off for scanners that use these suffixes differently.
    pub group_suffixes: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            scans_root: None,
            archive_root: None,
            exiftool_path: None,
            renderer: RendererChoice::Auto,
            group_suffixes: true,
        }
    }
}

impl Settings {
    /// True until both roots have been chosen: the first-run dialog is shown.
    pub fn needs_first_run(&self) -> bool {
        self.scans_root.is_none() || self.archive_root.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let s = Settings::default();
        assert_eq!(s.schema_version, SETTINGS_SCHEMA_VERSION);
        assert!(s.needs_first_run());
        assert_eq!(s.exiftool_path, None);
        assert_eq!(s.renderer, RendererChoice::Auto);
    }

    #[test]
    fn round_trip() {
        let s = Settings {
            scans_root: Some(PathBuf::from("D:/Photo Archive/01 Scans")),
            archive_root: Some(PathBuf::from("E:/Grandma's Archive/Été")),
            exiftool_path: Some(PathBuf::from("C:/tools/exiftool.exe")),
            renderer: RendererChoice::Software,
            group_suffixes: false,
            ..Settings::default()
        };
        let text = serde_json::to_string_pretty(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, s);
        assert!(!back.needs_first_run());
    }

    #[test]
    fn missing_and_unknown_fields() {
        let s: Settings = serde_json::from_str(
            r#"{"scans_root":"D:/S","future_field":[1,2],"renderer":"OpenGL"}"#,
        )
        .unwrap();
        assert_eq!(s.scans_root, Some(PathBuf::from("D:/S")));
        assert_eq!(s.archive_root, None);
        assert_eq!(s.renderer, RendererChoice::OpenGl);
        assert!(s.needs_first_run());
        // A Phase 0 settings file has no grouping setting: grouping stays on.
        assert!(s.group_suffixes);
    }

    #[test]
    fn wrong_types_are_an_error() {
        assert!(serde_json::from_str::<Settings>(r#"{"scans_root":42}"#).is_err());
        assert!(serde_json::from_str::<Settings>("not json").is_err());
    }
}
