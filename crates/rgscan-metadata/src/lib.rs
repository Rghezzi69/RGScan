// SPDX-License-Identifier: GPL-3.0-or-later
//! The only part of RGScan that talks to ExifTool (SPECIFICATION §11).
//!
//! - [`locate`] finds ExifTool: the one chosen in Settings, otherwise the bundled copy.
//! - [`ExifTool`] runs it as one persistent process (`-stay_open True -@ -`). Arguments are
//!   always passed as a list, one per line, never through a shell.

#![forbid(unsafe_code)]

mod error;
mod locate;
mod runner;

pub use error::Error;
pub use locate::{ExifToolCommand, bundled_dirs, locate};
pub use runner::{ExifTool, Output};
