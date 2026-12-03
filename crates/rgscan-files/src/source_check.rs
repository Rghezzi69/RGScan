// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading what the export needs to know about a scan and a drive (SPECIFICATION §10.1,
//! §10.2): a scan's size, modified time and SHA-256, and the free space on the archive
//! drive. Scans are only ever opened for reading here.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// A file's size and modified time, to tell whether it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    pub modified: SystemTime,
}

/// The size and modified time of `path`.
pub fn stamp(path: &Path) -> io::Result<FileStamp> {
    let meta = std::fs::metadata(path)?;
    Ok(FileStamp { size: meta.len(), modified: meta.modified()? })
}

/// The SHA-256 of a file's contents, as lower-case hex, read in 1 MB pieces. The file is
/// opened read-only.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The bytes free to RGScan on the drive that holds `path`.
pub fn available_space(path: &Path) -> io::Result<u64> {
    fs4::available_space(path)
}

/// The space an export needs: 110% of what it writes (SPECIFICATION §10.1).
pub fn space_needed(bytes_to_write: u64) -> u64 {
    bytes_to_write.saturating_add(bytes_to_write / 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_and_stamps_without_changing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scan.jpg");
        std::fs::write(&path, b"abc").unwrap();
        let before = stamp(&path).unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(stamp(&path).unwrap(), before);
        assert_eq!(before.size, 3);
        // More than one piece.
        let big = vec![7u8; (1 << 20) + 5];
        std::fs::write(&path, &big).unwrap();
        let expected: String = Sha256::digest(&big).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(sha256_file(&path).unwrap(), expected);
    }

    #[test]
    fn read_only_scans_can_be_hashed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scan.jpg");
        std::fs::write(&path, b"abc").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();
        assert!(sha256_file(&path).is_ok());
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
    }

    #[test]
    fn free_space_and_the_margin() {
        let dir = tempfile::tempdir().unwrap();
        assert!(available_space(dir.path()).unwrap() > 0);
        assert_eq!(space_needed(1000), 1100);
        assert_eq!(space_needed(u64::MAX), u64::MAX);
    }
}
