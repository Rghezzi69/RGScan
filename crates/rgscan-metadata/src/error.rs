// SPDX-License-Identifier: GPL-3.0-or-later
//! ExifTool errors. The messages are shown to the user, so they say what to do.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("The bundled ExifTool was not found. RGScan looked in: {}. Reinstall RGScan, or choose an ExifTool in Settings.", list(.searched))]
    NotFound { searched: Vec<PathBuf> },
    #[error(
        "The ExifTool chosen in Settings was not found: {0}. Choose another one, or clear the setting to use the bundled ExifTool."
    )]
    OverrideNotFound(PathBuf),
    #[error(
        "Perl was not found. RGScan needs Perl to run its bundled ExifTool on this system. Install Perl, or choose an ExifTool in Settings."
    )]
    PerlNotFound,
    #[error("ExifTool could not be started ({program}): {source}")]
    Start { program: PathBuf, source: io::Error },
    #[error("ExifTool stopped unexpectedly.{}", if .stderr.is_empty() { String::new() } else { format!(" It reported: {}", .stderr) })]
    Exited { stderr: String },
    #[error(
        "ExifTool did not respond within {seconds} seconds, so it was stopped and is being restarted. If the photos are on a slow or disconnected drive, check the drive and try again."
    )]
    Timeout { seconds: u64 },
    #[error("ExifTool's answer could not be read: {0}")]
    BadOutput(String),
    #[error("ExifTool did not report a version (it printed {0:?}).")]
    NoVersion(String),
    #[error("An ExifTool argument contains a line break, which ExifTool cannot accept: {0:?}")]
    LineBreak(String),
    #[error("This path cannot be passed to ExifTool because it is not valid Unicode: {0}")]
    NotUnicode(PathBuf),
    #[error("Communicating with ExifTool failed: {0}")]
    Io(#[from] io::Error),
}

fn list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; ")
}
