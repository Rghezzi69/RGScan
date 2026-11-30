// SPDX-License-Identifier: GPL-3.0-or-later
//! The application log (ROADMAP Phase 0): `tracing`, written by a background thread to the
//! rolling log files in the OS data folder (`rgscan_files::log_file`). Messages from libraries
//! that use the `log` crate (Slint, winit) are included too.
//!
//! RGScan's own messages are logged in full (debug and above, including every ExifTool
//! command); libraries only log warnings and errors, which otherwise fill the file quickly.

use std::path::Path;

use rgscan_files::OwnAreas;
use rgscan_files::log_file::RollingLog;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

/// Starts logging. Keep the returned guard until the program ends: dropping it writes out
/// anything still queued.
pub fn init(dir: &Path, areas: OwnAreas) -> Result<WorkerGuard, String> {
    let (writer, guard) = tracing_appender::non_blocking(RollingLog::new(dir, areas));
    let filter =
        Targets::new().with_default(LevelFilter::WARN).with_target("rgscan", LevelFilter::DEBUG);
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_thread_names(true),
        )
        .with(filter)
        .try_init()
        .map_err(|e| e.to_string())?;
    Ok(guard)
}
