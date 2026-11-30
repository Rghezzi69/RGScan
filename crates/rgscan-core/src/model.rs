// SPDX-License-Identifier: GPL-3.0-or-later
//! The scan files of one event and the photo items they make (SPECIFICATION §3, §5).

use std::fmt;
use std::time::SystemTime;

/// One file in a scan folder, as found on disk. Never modified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanFile {
    /// The file name, such as `FastFoto_0001_b.jpg`.
    pub name: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl ScanFile {
    pub fn new(name: impl Into<String>, size: u64) -> Self {
        Self { name: name.into(), size, modified: None }
    }
}

/// Which side or version of a photograph a scan file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// The original scan of the front.
    Front,
    /// The front, enhanced by FastFoto (`_a`).
    Enhanced,
    /// The back (`_b`).
    Back,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Front => "front",
            Role::Enhanced => "enhanced copy",
            Role::Back => "back",
        }
    }
}

/// Something to check about a photo item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemWarning {
    /// An enhanced copy or back with no front of the same name.
    NoFront(Role),
    /// Several files would be this item's front, enhanced copy or back (for example
    /// `0001.jpg` and `0001.tif`), so they are kept as separate items.
    SameName { role: Role, others: Vec<String> },
    /// ExifTool could not read this file's metadata properly.
    Metadata(String),
}

impl fmt::Display for ItemWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ItemWarning::NoFront(role) => write!(f, "This {} has no matching front.", role.label()),
            ItemWarning::SameName { role, others } => {
                write!(f, "Same name as the {} {} (kept apart).", role.label(), others.join(", "))
            }
            ItemWarning::Metadata(m) => write!(f, "Metadata: {m}"),
        }
    }
}

/// One physical photograph: its front, enhanced copy and back, whichever were scanned.
///
/// Normally `front` is present. An enhanced copy or back with no front becomes an item of its
/// own, with only that file and a [`ItemWarning::NoFront`] warning.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhotoItem {
    pub front: Option<ScanFile>,
    pub enhanced: Option<ScanFile>,
    pub back: Option<ScanFile>,
    pub warnings: Vec<ItemWarning>,
}

impl PhotoItem {
    /// The file that stands for the item: the front, or the enhanced copy or back if there is
    /// no front.
    pub fn main_file(&self) -> &ScanFile {
        self.front
            .as_ref()
            .or(self.enhanced.as_ref())
            .or(self.back.as_ref())
            .expect("a photo item always has a file")
    }

    /// All the item's files, front first.
    pub fn files(&self) -> impl Iterator<Item = (Role, &ScanFile)> {
        [(Role::Front, &self.front), (Role::Enhanced, &self.enhanced), (Role::Back, &self.back)]
            .into_iter()
            .filter_map(|(role, f)| f.as_ref().map(|f| (role, f)))
    }
}

/// Why a file or folder in a scan folder is not used. Ignored entries are listed, never touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreReason {
    /// Not a JPEG, TIFF or PNG file.
    NotAnImage,
    /// A folder inside the scan folder. Its contents are not read.
    Folder,
    /// A shortcut or symbolic link. It is not followed.
    Link,
    /// The name cannot be read as text (only possible on Linux and macOS).
    NameNotUnicode,
    /// Its details could not be read.
    Unreadable(String),
}

impl fmt::Display for IgnoreReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IgnoreReason::NotAnImage => f.write_str("not a JPEG, TIFF or PNG image"),
            IgnoreReason::Folder => f.write_str("folder (its contents are not read)"),
            IgnoreReason::Link => f.write_str("link (not followed)"),
            IgnoreReason::NameNotUnicode => f.write_str("the name contains unreadable characters"),
            IgnoreReason::Unreadable(e) => write!(f, "could not be read: {e}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredEntry {
    pub name: String,
    pub reason: IgnoreReason,
}

/// Where an event is in its life. Phase 1 has only *new*; later phases add the others
/// (SPECIFICATION §12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EventStatus {
    #[default]
    New,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_file_prefers_the_front() {
        let item = PhotoItem {
            front: Some(ScanFile::new("a.jpg", 1)),
            back: Some(ScanFile::new("a_b.jpg", 1)),
            ..PhotoItem::default()
        };
        assert_eq!(item.main_file().name, "a.jpg");
        let orphan = PhotoItem { back: Some(ScanFile::new("b_b.jpg", 1)), ..PhotoItem::default() };
        assert_eq!(orphan.main_file().name, "b_b.jpg");
        assert_eq!(item.files().map(|(r, _)| r).collect::<Vec<_>>(), [Role::Front, Role::Back]);
    }

    #[test]
    fn warnings_read_well() {
        assert_eq!(
            ItemWarning::NoFront(Role::Back).to_string(),
            "This back has no matching front."
        );
        let w = ItemWarning::SameName { role: Role::Front, others: vec!["0001.tif".into()] };
        assert!(w.to_string().contains("0001.tif"));
    }
}
