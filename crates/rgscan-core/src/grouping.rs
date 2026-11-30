// SPDX-License-Identifier: GPL-3.0-or-later
//! Groups the files of a scan folder into photo items, and sorts them (SPECIFICATION §5.1).
//!
//! `<stem>.<ext>` is the front, `<stem>_a.<ext>` the enhanced copy and `<stem>_b.<ext>` the
//! back. Suffixes and extensions are matched without regard to case, and so are stems, so
//! `IMG_10.JPG` and `img_10_B.jpg` belong together. The extension does not have to match.
//!
//! Nothing is guessed silently: an enhanced copy or back with no front becomes its own item,
//! and several files that would fill the same place (`0001.jpg` and `0001.tif`) stay separate
//! items, each with a warning.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::model::{IgnoreReason, IgnoredEntry, ItemWarning, PhotoItem, Role, ScanFile};

/// Image formats RGScan reads (SPECIFICATION §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Jpeg,
    Tiff,
    Png,
}

/// The kind of image a file name stands for, by its extension (any case).
pub fn image_kind(name: &str) -> Option<ImageKind> {
    let (_, ext) = split_extension(name)?;
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some(ImageKind::Jpeg),
        "tif" | "tiff" => Some(ImageKind::Tiff),
        "png" => Some(ImageKind::Png),
        _ => None,
    }
}

/// `("FastFoto_0001", "jpg")`. A name with no stem (`.jpg`) or no extension has none.
fn split_extension(name: &str) -> Option<(&str, &str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some((stem, ext))
}

/// The stem without its role suffix, and the role. With grouping off, every file is a front.
fn role_of(name: &str, grouping: bool) -> (&str, Role) {
    let (stem, _) = split_extension(name).unwrap_or((name, ""));
    if grouping && stem.len() > 2 && stem.is_char_boundary(stem.len() - 2) {
        let (base, suffix) = stem.split_at(stem.len() - 2);
        match suffix {
            "_a" | "_A" => return (base, Role::Enhanced),
            "_b" | "_B" => return (base, Role::Back),
            _ => {}
        }
    }
    (stem, Role::Front)
}

/// The photo items of a folder, in order, and the files that are not used.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grouped {
    pub items: Vec<PhotoItem>,
    pub ignored: Vec<IgnoredEntry>,
}

/// Groups `files` into photo items. Files that are not supported images are returned as
/// ignored. With `grouping` off (Settings), every image is a photo item of its own.
pub fn group(files: Vec<ScanFile>, grouping: bool) -> Grouped {
    #[derive(Default)]
    struct Slots {
        base: String,
        front: Vec<ScanFile>,
        enhanced: Vec<ScanFile>,
        back: Vec<ScanFile>,
    }

    let mut ignored = Vec::new();
    let mut by_base: BTreeMap<String, Slots> = BTreeMap::new();
    for file in files {
        if image_kind(&file.name).is_none() {
            ignored.push(IgnoredEntry { name: file.name, reason: IgnoreReason::NotAnImage });
            continue;
        }
        let (base, role) = role_of(&file.name, grouping);
        let slots = by_base.entry(base.to_lowercase()).or_default();
        if slots.base.is_empty() || (role == Role::Front && slots.front.is_empty()) {
            slots.base = base.to_string();
        }
        match role {
            Role::Front => slots.front.push(file),
            Role::Enhanced => slots.enhanced.push(file),
            Role::Back => slots.back.push(file),
        }
    }

    // (sort key, item)
    let mut items: Vec<(String, PhotoItem)> = Vec::new();
    for (_, mut s) in by_base {
        for list in [&mut s.front, &mut s.enhanced, &mut s.back] {
            list.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        }
        let names = |list: &[ScanFile], except: &str| -> Vec<String> {
            list.iter().filter(|f| f.name != except).map(|f| f.name.clone()).collect()
        };
        let single = |list: &[ScanFile]| (list.len() == 1).then(|| list[0].clone());

        if s.front.len() == 1 {
            // The usual case. A second enhanced copy or back cannot be matched, so all of
            // that role become items of their own.
            let mut item = PhotoItem { front: single(&s.front), ..PhotoItem::default() };
            item.enhanced = single(&s.enhanced);
            item.back = single(&s.back);
            items.push((s.base.clone(), item));
            for (role, list) in [(Role::Enhanced, &s.enhanced), (Role::Back, &s.back)] {
                if list.len() > 1 {
                    for f in list {
                        items.push((s.base.clone(), alone(f, role, names(list, &f.name))));
                    }
                }
            }
        } else {
            // No front, or several: every file is an item of its own.
            for (role, list) in
                [(Role::Front, &s.front), (Role::Enhanced, &s.enhanced), (Role::Back, &s.back)]
            {
                for f in list {
                    let mut item = alone(f, role, names(list, &f.name));
                    if role != Role::Front && s.front.is_empty() {
                        item.warnings.insert(0, ItemWarning::NoFront(role));
                    }
                    items.push((s.base.clone(), item));
                }
            }
        }
    }

    items.sort_by(|(a_key, a), (b_key, b)| {
        natural_cmp(a_key, b_key)
            .then_with(|| natural_cmp(&a.main_file().name, &b.main_file().name))
    });
    ignored.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    Grouped { items: items.into_iter().map(|(_, item)| item).collect(), ignored }
}

/// An item holding only `file`, in its role, warning about any others of the same name.
fn alone(file: &ScanFile, role: Role, others: Vec<String>) -> PhotoItem {
    let mut item = PhotoItem::default();
    match role {
        Role::Front => item.front = Some(file.clone()),
        Role::Enhanced => item.enhanced = Some(file.clone()),
        Role::Back => item.back = Some(file.clone()),
    }
    if !others.is_empty() {
        item.warnings.push(ItemWarning::SameName { role, others });
    }
    item
}

/// Natural order: runs of digits compare by value (`2` before `10`), text compares without
/// regard to case. Names that still compare equal are put in a fixed order, so sorting is
/// always the same.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut x = Chunks(a);
    let mut y = Chunks(b);
    loop {
        match (x.next(), y.next()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => {
                let o = match (p, q) {
                    (Chunk::Digits(p), Chunk::Digits(q)) => {
                        let (pt, qt) = (p.trim_start_matches('0'), q.trim_start_matches('0'));
                        pt.len().cmp(&qt.len()).then_with(|| pt.cmp(qt))
                    }
                    (Chunk::Digits(_), Chunk::Text(_)) => Ordering::Less,
                    (Chunk::Text(_), Chunk::Digits(_)) => Ordering::Greater,
                    (Chunk::Text(p), Chunk::Text(q)) => p
                        .chars()
                        .flat_map(char::to_lowercase)
                        .cmp(q.chars().flat_map(char::to_lowercase)),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
    // Equal apart from case or leading zeros: fall back to a plain comparison.
    a.cmp(b)
}

enum Chunk<'a> {
    Digits(&'a str),
    Text(&'a str),
}

struct Chunks<'a>(&'a str);

impl<'a> Iterator for Chunks<'a> {
    type Item = Chunk<'a>;
    fn next(&mut self) -> Option<Chunk<'a>> {
        let s = self.0;
        let first = s.chars().next()?;
        let digits = first.is_ascii_digit();
        let end = s.find(|c: char| c.is_ascii_digit() != digits).unwrap_or(s.len());
        let (chunk, rest) = s.split_at(end);
        self.0 = rest;
        Some(if digits { Chunk::Digits(chunk) } else { Chunk::Text(chunk) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<ScanFile> {
        names.iter().map(|n| ScanFile::new(*n, 1)).collect()
    }

    fn name(f: &Option<ScanFile>) -> Option<&str> {
        f.as_ref().map(|f| f.name.as_str())
    }

    /// (front, enhanced, back) of each item.
    fn shape(g: &Grouped) -> Vec<(Option<&str>, Option<&str>, Option<&str>)> {
        g.items.iter().map(|i| (name(&i.front), name(&i.enhanced), name(&i.back))).collect()
    }

    #[test]
    fn kinds() {
        for n in ["a.jpg", "a.JPG", "a.jpeg", "a.Jpeg", "a.tif", "a.TIFF", "a.png"] {
            assert!(image_kind(n).is_some(), "{n}");
        }
        for n in
            ["Thumbs.db", "desktop.ini", ".DS_Store", "a.txt", "jpg", ".jpg", "a.", "a.jpg.xmp"]
        {
            assert!(image_kind(n).is_none(), "{n}");
        }
    }

    #[test]
    fn front_enhanced_back() {
        let g = group(
            files(&[
                "FastFoto_0002.jpg",
                "FastFoto_0001_b.jpg",
                "FastFoto_0001.jpg",
                "FastFoto_0001_a.jpg",
                "FastFoto_0002_a.jpg",
                "FastFoto_0003.jpg",
                "FastFoto_0003_b.jpg",
            ]),
            true,
        );
        assert_eq!(
            shape(&g),
            [
                (
                    Some("FastFoto_0001.jpg"),
                    Some("FastFoto_0001_a.jpg"),
                    Some("FastFoto_0001_b.jpg")
                ),
                (Some("FastFoto_0002.jpg"), Some("FastFoto_0002_a.jpg"), None),
                (Some("FastFoto_0003.jpg"), None, Some("FastFoto_0003_b.jpg")),
            ]
        );
        assert!(g.items.iter().all(|i| i.warnings.is_empty()));
        assert!(g.ignored.is_empty());
    }

    #[test]
    fn case_variations() {
        let g = group(files(&["IMG_10.JPG", "img_10_B.jpg", "Img_10_a.Jpeg"]), true);
        assert_eq!(shape(&g), [(Some("IMG_10.JPG"), Some("Img_10_a.Jpeg"), Some("img_10_B.jpg"))]);
    }

    #[test]
    fn orphans_are_their_own_items_in_place() {
        let g = group(
            files(&[
                "FastFoto_0008.jpg",
                "FastFoto_0009_b.jpg",
                "FastFoto_0010.jpg",
                "FastFoto_0011_a.jpg",
            ]),
            true,
        );
        assert_eq!(
            shape(&g),
            [
                (Some("FastFoto_0008.jpg"), None, None),
                (None, None, Some("FastFoto_0009_b.jpg")),
                (Some("FastFoto_0010.jpg"), None, None),
                (None, Some("FastFoto_0011_a.jpg"), None),
            ]
        );
        assert_eq!(g.items[1].warnings, [ItemWarning::NoFront(Role::Back)]);
        assert_eq!(g.items[3].warnings, [ItemWarning::NoFront(Role::Enhanced)]);
        // An orphan enhanced copy and back of the same name are still separate.
        let g = group(files(&["x_a.jpg", "x_b.jpg"]), true);
        assert_eq!(g.items.len(), 2);
    }

    #[test]
    fn two_fronts_with_one_name_stay_separate() {
        let g = group(files(&["0006.jpg", "0006.tif", "0006_b.jpg"]), true);
        assert_eq!(
            shape(&g),
            [
                (Some("0006.jpg"), None, None),
                (Some("0006.tif"), None, None),
                (None, None, Some("0006_b.jpg"))
            ]
        );
        assert_eq!(
            g.items[0].warnings,
            [ItemWarning::SameName { role: Role::Front, others: vec!["0006.tif".into()] }]
        );
        // The back has fronts, just not one it can be matched to: no "no front" warning.
        assert!(g.items[2].warnings.is_empty());
        // Two backs for one front: the front keeps none.
        let g = group(files(&["7.jpg", "7_b.jpg", "7_B.png"]), true);
        assert_eq!(
            shape(&g),
            [
                (Some("7.jpg"), None, None),
                (None, None, Some("7_b.jpg")),
                (None, None, Some("7_B.png"))
            ]
        );
        assert!(matches!(
            g.items[1].warnings[..],
            [ItemWarning::SameName { role: Role::Back, .. }]
        ));
    }

    #[test]
    fn grouping_off() {
        let g = group(files(&["a.jpg", "a_a.jpg", "a_b.jpg"]), false);
        assert_eq!(
            shape(&g),
            [
                (Some("a.jpg"), None, None),
                (Some("a_a.jpg"), None, None),
                (Some("a_b.jpg"), None, None)
            ]
        );
        assert!(g.items.iter().all(|i| i.warnings.is_empty()));
    }

    #[test]
    fn short_and_odd_names() {
        // `_b.jpg` is a front named `_b`; `a_.jpg` and `a_c.jpg` are fronts.
        let g = group(files(&["_b.jpg", "a_.jpg", "a_c.jpg", "é_b.jpg", "é.jpg"]), true);
        assert_eq!(
            shape(&g),
            [
                (Some("_b.jpg"), None, None),
                (Some("a_.jpg"), None, None),
                (Some("a_c.jpg"), None, None),
                (Some("é.jpg"), None, Some("é_b.jpg")),
            ]
        );
    }

    #[test]
    fn other_files_are_ignored() {
        let g = group(files(&["Thumbs.db", "a.jpg", "notes.txt", "desktop.ini"]), true);
        assert_eq!(g.items.len(), 1);
        let names: Vec<_> = g.ignored.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["desktop.ini", "notes.txt", "Thumbs.db"]);
        assert!(g.ignored.iter().all(|i| i.reason == IgnoreReason::NotAnImage));
    }

    #[test]
    fn natural_sort() {
        let mut v = vec![
            "IMG_10.jpg",
            "img_3.jpg",
            "IMG_2.jpg",
            "IMG_1.jpg",
            "IMG_02.jpg",
            "a",
            "B",
            "Été",
            "1",
        ];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            v,
            [
                "1",
                "a",
                "B",
                "IMG_1.jpg",
                "IMG_02.jpg",
                "IMG_2.jpg",
                "img_3.jpg",
                "IMG_10.jpg",
                "Été"
            ]
        );
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
        assert_ne!(natural_cmp("x", "X"), Ordering::Equal);
        assert_eq!(
            natural_cmp("99999999999999999999999", "100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn item_order_follows_the_names_not_the_input() {
        let names = ["IMG_10.jpg", "IMG_2.jpg", "IMG_1.jpg", "IMG_10_b.jpg", "img_3.jpg"];
        let mut reversed = names;
        reversed.reverse();
        let a = group(files(&names), true);
        let b = group(files(&reversed), true);
        assert_eq!(a, b);
        let fronts: Vec<_> = a.items.iter().map(|i| i.main_file().name.as_str()).collect();
        assert_eq!(fronts, ["IMG_1.jpg", "IMG_2.jpg", "img_3.jpg", "IMG_10.jpg"]);
    }
}
