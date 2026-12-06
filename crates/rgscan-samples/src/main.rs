// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo run -p rgscan-samples -- "<new folder>" [--tiny] [--large] [--loose]`
//!
//! Makes a sample scans root that mimics FastFoto's output. The folder must be new or empty.
//! `--large` adds a 1,000-photo event, for checking that a large event stays responsive.
//! `--loose` puts 6 loose scans (one with a back) directly in the scans root (Phase 5d).

use std::path::PathBuf;
use std::process::ExitCode;

use rgscan_samples::{Size, make_large_event, make_library, make_loose_scans};

fn main() -> ExitCode {
    let mut folder = None;
    let mut size = Size::Full;
    let mut large = false;
    let mut loose = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--tiny" {
            size = Size::Tiny;
        } else if arg == "--loose" {
            loose = true;
        } else if arg == "--large" {
            large = true;
        } else if folder.is_none() {
            folder = Some(PathBuf::from(arg));
        } else {
            folder = None;
            break;
        }
    }
    let Some(folder) = folder else {
        eprintln!("Usage: rgscan-samples <new or empty folder> [--tiny] [--large] [--loose]");
        return ExitCode::from(2);
    };
    let made = make_library(&folder, size).and_then(|mut made| {
        if large {
            let more = make_large_event(&folder, 1000, size)?;
            made.folders += more.folders;
            made.files += more.files;
        }
        if loose {
            made.files += make_loose_scans(&folder, 6, size)?.files;
        }
        Ok(made)
    });
    match made {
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
