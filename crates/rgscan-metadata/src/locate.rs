// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds ExifTool (SPECIFICATION §11).
//!
//! Order:
//! 1. The ExifTool chosen in Settings, if any. It is run directly.
//! 2. The bundled copy, in the first of [`bundled_dirs`] that has it. Its layout is
//!    `windows/exiftool.exe` (the official Windows package) and `perl/exiftool` (the
//!    Image-ExifTool Perl distribution, run with the system `perl` on macOS and Linux).

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::error::Error;

/// How to start ExifTool: the program and the arguments that come before ExifTool's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExifToolCommand {
    pub program: PathBuf,
    pub pre_args: Vec<OsString>,
}

impl ExifToolCommand {
    pub fn direct(program: impl Into<PathBuf>) -> Self {
        Self { program: program.into(), pre_args: Vec::new() }
    }
}

/// Folders that may hold the bundled ExifTool, in search order:
/// `<exe folder>/exiftool` (installed), `<exe folder>/../../tools/exiftool` (a build in
/// `target/<profile>`), and this workspace's `tools/exiftool` (tests and development).
pub fn bundled_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(exe_dir) = env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(exe_dir.join("exiftool"));
        if let Some(up) = exe_dir.parent().and_then(Path::parent) {
            dirs.push(up.join("tools").join("exiftool"));
        }
    }
    dirs.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/exiftool"));
    dirs
}

/// Finds ExifTool for this platform. `override_path` is the Settings choice.
pub fn locate(override_path: Option<&Path>, bundled: &[PathBuf]) -> Result<ExifToolCommand, Error> {
    locate_with(override_path, bundled, env::var_os("PATH").as_deref(), cfg!(windows))
}

pub(crate) fn locate_with(
    override_path: Option<&Path>,
    bundled: &[PathBuf],
    path_env: Option<&OsStr>,
    windows: bool,
) -> Result<ExifToolCommand, Error> {
    if let Some(path) = override_path {
        return if path.is_file() {
            Ok(ExifToolCommand::direct(path))
        } else {
            Err(Error::OverrideNotFound(path.to_path_buf()))
        };
    }
    let relative =
        if windows { Path::new("windows/exiftool.exe") } else { Path::new("perl/exiftool") };
    let mut searched = Vec::new();
    for dir in bundled {
        let candidate = dir.join(relative);
        if candidate.is_file() {
            let candidate = clean(&candidate);
            if windows {
                return Ok(ExifToolCommand::direct(candidate));
            }
            let perl = find_on_path("perl", path_env, windows).ok_or(Error::PerlNotFound)?;
            return Ok(ExifToolCommand {
                program: perl,
                pre_args: vec![candidate.into_os_string()],
            });
        }
        searched.push(clean(dir));
    }
    Err(Error::NotFound { searched })
}

/// A tidier path for messages and logs (`..` resolved where the folder exists).
fn clean(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .map(|p| {
            // Drop Windows' `\\?\` prefix so the path reads normally.
            let text = p.to_string_lossy();
            match text.strip_prefix(r"\\?\") {
                Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
                _ => p,
            }
        })
        .unwrap_or_else(|_| path.to_path_buf())
}

fn find_on_path(name: &str, path_env: Option<&OsStr>, windows: bool) -> Option<PathBuf> {
    let names: Vec<String> = if windows {
        vec![format!("{name}.exe"), name.to_string()]
    } else {
        vec![name.to_string()]
    };
    env::split_paths(path_env?)
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/exiftool")
    }

    #[test]
    fn finds_the_bundled_windows_package() {
        let empty = tempfile::tempdir().unwrap();
        let cmd = locate_with(None, &[empty.path().to_path_buf(), tools()], None, true).unwrap();
        assert!(
            cmd.program.ends_with("windows/exiftool.exe")
                || cmd.program.ends_with(r"windows\exiftool.exe")
        );
        assert!(cmd.pre_args.is_empty());
    }

    #[test]
    fn finds_the_bundled_perl_script_and_perl() {
        let fake_bin = tempfile::tempdir().unwrap();
        std::fs::write(fake_bin.path().join("perl"), b"").unwrap();
        let path_env = env::join_paths([fake_bin.path()]).unwrap();
        let cmd = locate_with(None, &[tools()], Some(&path_env), false).unwrap();
        assert_eq!(cmd.program, fake_bin.path().join("perl"));
        assert_eq!(cmd.pre_args.len(), 1);
        assert!(Path::new(&cmd.pre_args[0]).ends_with("exiftool"));
    }

    #[test]
    fn missing_perl_is_a_clear_error() {
        let empty = tempfile::tempdir().unwrap();
        let path_env = env::join_paths([empty.path()]).unwrap();
        let r = locate_with(None, &[tools()], Some(&path_env), false);
        assert!(matches!(r, Err(Error::PerlNotFound)), "{r:?}");
        assert!(matches!(locate_with(None, &[tools()], None, false), Err(Error::PerlNotFound)));
        assert!(Error::PerlNotFound.to_string().contains("Install Perl"));
    }

    #[test]
    fn missing_exiftool_lists_where_it_looked() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for windows in [true, false] {
            let r =
                locate_with(None, &[a.path().to_path_buf(), b.path().to_path_buf()], None, windows);
            let Err(Error::NotFound { searched }) = r else { panic!("{r:?}") };
            assert_eq!(searched.len(), 2);
        }
    }

    #[test]
    fn override_is_used_directly_or_reported_missing() {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("my exiftool.exe");
        std::fs::write(&mine, b"").unwrap();
        assert_eq!(
            locate_with(Some(&mine), &[tools()], None, false).unwrap(),
            ExifToolCommand::direct(&mine)
        );
        let gone = dir.path().join("gone.exe");
        assert!(matches!(
            locate_with(Some(&gone), &[tools()], None, true),
            Err(Error::OverrideNotFound(_))
        ));
    }

    #[test]
    fn standard_search_includes_the_workspace_copy() {
        let dirs = bundled_dirs();
        assert!(dirs.iter().any(|d| d.join("perl/exiftool").is_file()));
    }
}
