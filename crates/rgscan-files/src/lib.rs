// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan's file access: app folders, the scans-root guard, RGScan's own files (settings,
//! launch state, logs, project files, the thumbnail cache), the scans/archive root check,
//! listing scan folders, and reading what an event's archive folder already holds.
//!
//! Every function here that writes, renames or deletes goes through a [`ScansGuard`], so no
//! code path can change a file under the scans root (CLAUDE.md).

// `deny` rather than `forbid`: no_replace.rs is the one approved exception (the maintainer's
// decision, 2026-12-03), and CI checks that no other file allows `unsafe`.
#![deny(unsafe_code)]

pub mod archive;
pub mod dirs;
pub mod durable;
pub mod export_folder;
pub mod export_log;
pub mod guard;
pub mod launch_store;
pub mod log_file;
pub mod no_replace;
pub mod own_file;
pub mod project_store;
pub mod retry;
pub mod roots;
pub mod scan;
pub mod settings_store;
pub mod source_check;
pub mod thumb_cache;

pub use dirs::AppDirs;
pub use guard::{GuardError, ScansGuard};
pub use own_file::{OwnAreas, OwnFileError, replace_own_file};
