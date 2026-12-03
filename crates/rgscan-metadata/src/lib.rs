// SPDX-License-Identifier: GPL-3.0-or-later
//! The only part of RGScan that talks to ExifTool (SPECIFICATION §11).
//!
//! - [`locate`] finds ExifTool: the one chosen in Settings, otherwise the bundled copy.
//! - [`ExifTool`] runs it as one persistent process (`-stay_open True -@ -`). Arguments are
//!   always passed as a list, one per line, never through a shell. Every command has a time
//!   limit.
//! - [`read_metadata`] reads a scan folder's existing metadata in one command.
//! - [`write_copy`] writes an archive copy with `-o` (never changing the scan), and
//!   [`read_back`] and [`verify`] check it.

#![forbid(unsafe_code)]

mod error;
mod locate;
mod read;
mod runner;
mod write;

pub use error::Error;
pub use locate::{ExifToolCommand, bundled_dirs, locate};
pub use read::{FolderMetadata, read_metadata};
pub use runner::{ExifTool, Output, command_timeout};
pub use write::{
    ReadBack, Refused, WriteError, WriteRequest, escape, exiftool_date, read_back, tags_for_log,
    tags_to_check, values_of, verify, write_args, write_copy,
};
