// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo run -p rgscan-samples -- "<new folder>" [--tiny]`
//!
//! Makes a sample scans root that mimics FastFoto's output. The folder must be new or empty.

use std::path::PathBuf;
use std::process::ExitCode;

use rgscan_samples::{Size, make_library};

fn main() -> ExitCode {
    let mut folder = None;
    let mut size = Size::Full;
    for arg in std::env::args_os().skip(1) {
        if arg == "--tiny" {
            size = Size::Tiny;
        } else if folder.is_none() {
            folder = Some(PathBuf::from(arg));
        } else {
            folder = None;
            break;
        }
    }
    let Some(folder) = folder else {
        eprintln!("Usage: rgscan-samples <new or empty folder> [--tiny]");
        return ExitCode::from(2);
    };
    match make_library(&folder, size) {
        Ok(made) => {
            println!(
                "Made {} scan folders with {} files in {}",
                made.folders,
                made.files,
                folder.display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
