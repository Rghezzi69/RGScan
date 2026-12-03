// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's file access: app folders, the scans-root guard, RGScan's own files (settings,
//! launch state, logs, project files, the thumbnail cache), the scans/archive root check,
//! listing scan folders, and reading what an event's archive folder already holds.
//!
//! Every function here that writes, renames or deletes goes through a [`ScansGuard`], so no
//! code path can change a file under the scans root (CLAUDE.md).

#![forbid(unsafe_code)]

pub mod archive;
pub mod dirs;
pub mod guard;
pub mod launch_store;
pub mod log_file;
pub mod own_file;
pub mod project_store;
pub mod roots;
pub mod scan;
pub mod settings_store;
pub mod thumb_cache;

pub use dirs::AppDirs;
pub use guard::{GuardError, ScansGuard};
pub use own_file::{OwnAreas, OwnFileError, replace_own_file};
