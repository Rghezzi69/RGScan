// SPDX-License-Identifier: GPL-3.0-or-later
//! The project file of one event (SPECIFICATION §13), and matching it against the event's scan
//! folder as it is now.
//!
//! A project file records the scan folders the event takes photos from (usually one, its home
//! folder), a fingerprint of each (file names and sizes), and the photo items in order with
//! their choices. Items are known by their scan folder and their main file's name (the front,
//! or the enhanced copy or back if there is no front). [`crate::membership`] says which event
//! each item belongs to, and moves items between events.
//!
//! Items are never dropped because their files are missing (the maintainer's decision,
//! 2026-12-01). A missing item keeps its place, exclusion and rotation, and comes back as it
//! was when its files reappear (an external drive reconnected, a folder renamed back).

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::dating::{Anchor, DatingFields, ExistingDateDecision};
use crate::event_info::EventInfo;

/// Version of the project file layout. A file with a higher version was made by a newer RGScan;
/// it is shown but never changed.
///
/// - 1 (0.3.0): order, exclusions and rotations.
/// - 2 (0.4.0): adds the event's fields, its date settings, anchors and existing-date
///   decisions. A version 1 file is read with none of these; they are then taken from the
///   folder name and the settings, and saved as version 2 at the next change.
/// - 3 (0.5.0): adds the last export.
/// - 4 (0.6.0): an event can take photos from several scan folders (`home`, `sources`, each
///   item's `folder`), and records its home-folder items moved to other events (`taken`) and
///   a move still being saved (`moving`). A version 1 to 3 file is read as the home event of
///   its one folder.
pub const PROJECT_SCHEMA_VERSION: u32 = 4;

/// The file name ending of project files.
pub const PROJECT_EXTENSION: &str = ".rgscan.json";

/// A rotation applied by RGScan on top of the file's own orientation, in quarter turns
/// clockwise (0 to 3). Written to the project file as degrees (0, 90, 180 or 270).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rotation(u8);

impl Rotation {
    pub const NONE: Rotation = Rotation(0);

    pub fn from_quarter_turns(turns: i32) -> Self {
        Rotation(turns.rem_euclid(4) as u8)
    }

    pub fn quarter_turns(self) -> u8 {
        self.0
    }

    pub fn degrees(self) -> u16 {
        u16::from(self.0) * 90
    }

    /// This rotation turned further by `turns` quarter turns clockwise (negative: anticlockwise).
    pub fn turned(self, turns: i32) -> Self {
        Rotation::from_quarter_turns(i32::from(self.0) + turns)
    }

    pub fn is_none(&self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Rotation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            0 => "none",
            1 => "90° right",
            2 => "180°",
            _ => "90° left",
        })
    }
}

impl Serialize for Rotation {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u16(self.degrees())
    }
}

impl<'de> Deserialize<'de> for Rotation {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match u16::deserialize(d)? {
            0 => Ok(Rotation(0)),
            90 => Ok(Rotation(1)),
            180 => Ok(Rotation(2)),
            270 => Ok(Rotation(3)),
            other => Err(serde::de::Error::custom(format!(
                "rotation must be 0, 90, 180 or 270, not {other}"
            ))),
        }
    }
}

/// One photo item's choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRecord {
    /// The item's main file name, such as `FastFoto_0001.jpg`.
    pub file: String,
    /// The scan folder it is in, relative to the scans root, if that is not the event's home
    /// folder (version 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub excluded: bool,
    /// Rotation of the front and its enhanced copy.
    #[serde(default, skip_serializing_if = "Rotation::is_none")]
    pub rotate: Rotation,
    /// Rotation of the back.
    #[serde(default, skip_serializing_if = "Rotation::is_none")]
    pub rotate_back: Rotation,
    /// The photo's own date (Day and Exact precision).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    /// The photo's own existing-date decision, over the event's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_date: Option<ExistingDateDecision>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl ItemRecord {
    pub fn new(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            folder: None,
            excluded: false,
            rotate: Rotation::NONE,
            rotate_back: Rotation::NONE,
            anchor: None,
            existing_date: None,
        }
    }

    /// The item's key within its event: its main file name, after its scan folder if that is
    /// not the event's home folder (`folder/file`). Unique within an event.
    pub fn key(&self) -> String {
        match &self.folder {
            None => self.file.clone(),
            Some(folder) => format!("{folder}/{}", self.file),
        }
    }
}

/// A photo item anywhere under the scans root: its scan folder and its main file name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemRef {
    /// The scan folder, relative to the scans root, with `/` between folders; `""` for scans
    /// directly in the scans root.
    pub folder: String,
    /// The item's main file name.
    pub file: String,
}

/// One scan folder the event takes photos from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFolder {
    /// The scan folder, relative to the scans root, with `/` between folders (`""` for scans
    /// directly in the scans root). Relative, so the project still matches when the drive
    /// letter changes.
    pub folder: String,
    /// The folder's scan files when the project was last saved (names and sizes), so a
    /// renamed folder can be recognised.
    #[serde(default)]
    pub fingerprint: Vec<FingerprintEntry>,
}

/// One scan file as it was when the project was last saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FingerprintEntry {
    pub name: String,
    pub size: u64,
}

/// A move of photo items into this event that is still being saved (SPECIFICATION §13): the
/// event they came from has not been saved without them yet. Recovery finishes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moving {
    /// The project id of the event they came from.
    pub from: String,
    pub items: Vec<ItemRef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub schema_version: u32,
    /// The project's own name, also its file name without `.rgscan.json`.
    pub id: String,
    /// The scan folder whose own event this is (its photos belong here unless moved to another
    /// event). `None` for an event made by moving photos to a new event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// The scan folders the event takes photos from: the home folder first, if any.
    #[serde(default)]
    pub sources: Vec<SourceFolder>,
    /// The photo items in order. Missing items are kept.
    #[serde(default)]
    pub items: Vec<ItemRecord>,
    /// Main file names of home-folder items moved to other events (version 4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken: Vec<String>,
    /// A move into this event still being saved (version 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<Moving>,
    /// The event's name, description, keywords and place. `None` in a version 1 file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<EventInfo>,
    /// The event's date settings. `None` in a version 1 file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dating: Option<DatingFields>,
    /// The event's last export, finished or not (version 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<ExportRecord>,
    /// The fingerprint of the event's export plan when the file was saved (version 3), kept
    /// once the event has been exported: the events list compares it with the export's to
    /// show "changed since export" without opening the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_fingerprint: Option<String>,
}

/// What [`ProjectFile::to_json`] writes: the project, plus the home folder in the place
/// RGScan 0.5.0 and older read it, so they see a project made by a newer version (and leave
/// it alone) rather than one they cannot read.
#[derive(Serialize)]
struct Written<'a> {
    #[serde(flatten)]
    project: &'a ProjectFile,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<OldSource<'a>>,
}

#[derive(Serialize)]
struct OldSource<'a> {
    folder: &'a str,
}

/// An event's last export (SPECIFICATION §10.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRecord {
    /// The archive event folder's final name.
    pub folder: String,
    /// The fingerprint of the plan exported: a different one now means "changed since
    /// export".
    pub plan_fingerprint: String,
    /// The JSONL processing log's file name, in `_RGScan\logs\`.
    pub log: String,
    /// Local time with the UTC offset.
    pub started: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<String>,
    /// False while the export is unfinished (failed, cancelled or interrupted): it can be
    /// resumed.
    pub complete: bool,
    /// The files written so far.
    pub files: usize,
    /// Every file is written and verified, but the folder could not be given its final name
    /// (it was in use, for example): Finish renames it (the maintainer's request,
    /// 2026-12-04).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folder_pending: bool,
}

/// Where an event stands with export, for the events list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportStatus {
    NotExported,
    /// Started and not finished: it can be resumed if the plan is unchanged.
    Incomplete,
    /// Every file written and verified; only the folder's final name is missing (Finish).
    FolderPending,
    Exported,
    /// Exported, and changed since (SPECIFICATION §10.3).
    ChangedSinceExport,
}

/// The export status of an event whose current plan has `fingerprint`.
pub fn export_status(record: Option<&ExportRecord>, fingerprint: &str) -> ExportStatus {
    match record {
        None => ExportStatus::NotExported,
        Some(r) if !r.complete && r.folder_pending => ExportStatus::FolderPending,
        Some(r) if !r.complete => ExportStatus::Incomplete,
        Some(r) if r.plan_fingerprint == fingerprint => ExportStatus::Exported,
        Some(_) => ExportStatus::ChangedSinceExport,
    }
}

impl ProjectFile {
    /// True if this RGScan may change the file (it was not made by a newer version).
    pub fn can_update(&self) -> bool {
        self.schema_version <= PROJECT_SCHEMA_VERSION
    }

    pub fn to_json(&self) -> String {
        let written = Written {
            project: self,
            source: self.home.as_deref().map(|folder| OldSource { folder }),
        };
        let mut text = serde_json::to_string_pretty(&written).expect("a project always serialises");
        text.push('\n');
        text
    }

    /// Reads a project file of any version. Versions 1 to 3 had one `source` folder and its
    /// `fingerprint`: that folder becomes the home folder and the only source.
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let mut value: serde_json::Value =
            serde_json::from_slice(crate::text::strip_utf8_bom(bytes))
                .map_err(|e| e.to_string())?;
        if let Some(map) = value.as_object_mut()
            && !map.contains_key("sources")
            && let Some(source) = map.remove("source")
        {
            let folder = source.get("folder").cloned().ok_or("the source has no folder")?;
            let fingerprint = map.remove("fingerprint").unwrap_or_else(|| serde_json::json!([]));
            map.insert("home".into(), folder.clone());
            map.insert(
                "sources".into(),
                serde_json::json!([{ "folder": folder, "fingerprint": fingerprint }]),
            );
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// A new, empty project for the home event of `folder`.
    pub fn for_folder(id: impl Into<String>, folder: impl Into<String>) -> Self {
        let folder = folder.into();
        Self {
            schema_version: PROJECT_SCHEMA_VERSION,
            id: id.into(),
            home: Some(folder.clone()),
            sources: vec![SourceFolder { folder, fingerprint: Vec::new() }],
            ..Self::default()
        }
    }

    /// The scan folder of one of this event's items.
    pub fn folder_of<'a>(&'a self, item: &'a ItemRecord) -> &'a str {
        item.folder
            .as_deref()
            .or(self.home.as_deref())
            .or_else(|| self.sources.first().map(|s| s.folder.as_str()))
            .unwrap_or("")
    }

    /// The item an item record stands for.
    pub fn item_ref(&self, item: &ItemRecord) -> ItemRef {
        ItemRef { folder: self.folder_of(item).to_string(), file: item.file.clone() }
    }

    /// The source folder entry for `folder`, if the event takes photos from it.
    pub fn source(&self, folder: &str) -> Option<&SourceFolder> {
        self.sources.iter().find(|s| s.folder == folder)
    }
}

/// A project id for a scan folder: its name made safe as a file name, plus a random suffix so
/// that two folders with similar names never share a file.
pub fn project_id(folder_name: &str, random: u32) -> String {
    let mut safe: String = folder_name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') { c } else { '_' })
        .take(60)
        .collect();
    safe = safe.trim_matches([' ', '.', '_']).to_string();
    if safe.is_empty() {
        safe = "event".into();
    }
    format!("{safe}-{random:08x}")
}

/// One photo item of the folder as it is now: its main file name, then all its file names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentItem {
    pub key: String,
    pub files: Vec<String>,
}

/// Whether an entry's files are there now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// An item of the folder now; the index is into the current items.
    Present(usize),
    /// Its main file is not in the folder. Kept, with its place and choices.
    Missing,
    /// Its file is in the folder but is no longer an item's main file (for example after
    /// grouping was turned on, a `_b` file joined its front). Kept but not shown, so it comes
    /// back if grouping is turned off again.
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub record: ItemRecord,
    pub presence: Presence,
}

/// What matching a saved project against the folder found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reconciled {
    /// In the saved order, with new items at the end in the folder's order.
    pub entries: Vec<Entry>,
    /// Items not in the saved project, added at the end.
    pub added: Vec<String>,
    /// Saved items whose files are not in the folder now.
    pub missing: Vec<String>,
}

/// Matches the saved items against the folder's current items.
///
/// `present` holds the names of all scan files in the folder now. A saved item matches the
/// current item with the same main file name; failing that, a current item that contains its
/// file (an orphan back whose front has appeared). A saved item whose file is not in `present`
/// is missing; one whose file is there but belongs to another item is hidden.
pub fn reconcile(
    saved: &[ItemRecord],
    current: &[CurrentItem],
    present: &HashSet<String>,
) -> Reconciled {
    let by_key: HashMap<&str, usize> =
        current.iter().enumerate().map(|(i, c)| (c.key.as_str(), i)).collect();
    let by_file: HashMap<&str, usize> = current
        .iter()
        .enumerate()
        .flat_map(|(i, c)| c.files.iter().map(move |f| (f.as_str(), i)))
        .collect();
    let mut used = vec![false; current.len()];
    let mut out = Reconciled::default();

    // Exact matches first, so an item that kept its name is never taken by another.
    let mut matched: Vec<Option<usize>> = saved
        .iter()
        .map(|r| {
            let i = *by_key.get(r.file.as_str())?;
            (!std::mem::replace(&mut used[i], true)).then_some(i)
        })
        .collect();
    for (r, m) in saved.iter().zip(matched.iter_mut()) {
        if m.is_none()
            && let Some(&i) = by_file.get(r.file.as_str())
            && !used[i]
        {
            used[i] = true;
            *m = Some(i);
        }
    }

    for (record, m) in saved.iter().zip(matched) {
        let mut record = record.clone();
        let presence = match m {
            Some(i) => {
                record.file = current[i].key.clone();
                Presence::Present(i)
            }
            None if present.contains(&record.file) => Presence::Hidden,
            None => {
                out.missing.push(record.file.clone());
                Presence::Missing
            }
        };
        out.entries.push(Entry { record, presence });
    }
    for (i, c) in current.iter().enumerate() {
        if !used[i] {
            out.added.push(c.key.clone());
            out.entries.push(Entry {
                record: ItemRecord::new(c.key.clone()),
                presence: Presence::Present(i),
            });
        }
    }
    out
}

/// One scan folder of an event as it is now, for [`reconcile_sources`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderNow {
    /// The folder, relative to the scans root, as in the project.
    pub folder: String,
    /// Its items that may be in the event: for the home folder, all but those moved to other
    /// events; for another folder, those the event has.
    pub current: Vec<CurrentItem>,
    /// The names of all scan files in the folder now.
    pub present: HashSet<String>,
    /// Items not in the saved project are added at the end (the home folder only: new scans
    /// in a folder go to its home event, the maintainer's decision of 2026-12-05).
    pub adds_new: bool,
}

/// Matches the saved items of an event against each of its scan folders as they are now
/// ([`reconcile`] for each folder). The entries keep the saved order; new items go at the
/// end. `Presence::Present` indexes the folders' current items taken one folder after
/// another, in the order given. A saved item whose folder is not given is missing. Added and
/// missing items are named by [`ItemRecord::key`].
pub fn reconcile_sources(
    home: Option<&str>,
    saved: &[ItemRecord],
    folders: &[FolderNow],
) -> Reconciled {
    let folder_of = |r: &ItemRecord| r.folder.as_deref().or(home).map(str::to_string);
    let mut slots: Vec<Option<Entry>> = vec![None; saved.len()];
    let mut out = Reconciled::default();
    let mut added = Vec::new();
    let mut offset = 0;
    for f in folders {
        let mine: Vec<usize> = (0..saved.len())
            .filter(|&i| folder_of(&saved[i]).as_deref() == Some(f.folder.as_str()))
            .collect();
        let subset: Vec<ItemRecord> = mine.iter().map(|&i| saved[i].clone()).collect();
        let r = reconcile(&subset, &f.current, &f.present);
        let in_home = home == Some(f.folder.as_str());
        let name =
            |file: &str| if in_home { file.to_string() } else { format!("{}/{file}", f.folder) };
        for (k, mut entry) in r.entries.into_iter().enumerate() {
            if let Presence::Present(i) = entry.presence {
                entry.presence = Presence::Present(i + offset);
            }
            if k < mine.len() {
                slots[mine[k]] = Some(entry);
            } else if f.adds_new {
                if !in_home {
                    entry.record.folder = Some(f.folder.clone());
                }
                added.push(entry);
            }
        }
        if f.adds_new {
            out.added.extend(r.added.iter().map(|a| name(a)));
        }
        out.missing.extend(r.missing.iter().map(|m| name(m)));
        offset += f.current.len();
    }
    for (slot, record) in slots.into_iter().zip(saved) {
        out.entries.push(slot.unwrap_or_else(|| {
            out.missing.push(record.key());
            Entry { record: record.clone(), presence: Presence::Missing }
        }));
    }
    out.entries.extend(added);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, others: &[&str]) -> CurrentItem {
        let mut files = vec![key.to_string()];
        files.extend(others.iter().map(|s| s.to_string()));
        CurrentItem { key: key.into(), files }
    }

    fn present(items: &[CurrentItem]) -> HashSet<String> {
        items.iter().flat_map(|i| i.files.iter().cloned()).collect()
    }

    fn rec(file: &str, excluded: bool, rotate: i32) -> ItemRecord {
        ItemRecord {
            file: file.into(),
            excluded,
            rotate: Rotation::from_quarter_turns(rotate),
            ..ItemRecord::new(file)
        }
    }

    fn files(r: &Reconciled) -> Vec<(&str, Presence)> {
        r.entries.iter().map(|e| (e.record.file.as_str(), e.presence)).collect()
    }

    #[test]
    fn rotation_turns_and_round_trips_as_degrees() {
        assert_eq!(Rotation::NONE.turned(-1).degrees(), 270);
        assert_eq!(Rotation::from_quarter_turns(5).degrees(), 90);
        assert_eq!(Rotation::from_quarter_turns(2).turned(2), Rotation::NONE);
        assert_eq!(Rotation::from_quarter_turns(1).to_string(), "90° right");
        let r: ItemRecord =
            serde_json::from_str(r#"{"file":"a.jpg","rotate":270,"rotate_back":180}"#).unwrap();
        assert_eq!(r.rotate.quarter_turns(), 3);
        assert_eq!(r.rotate_back.quarter_turns(), 2);
        assert!(serde_json::from_str::<ItemRecord>(r#"{"file":"a.jpg","rotate":45}"#).is_err());
        // Defaults are left out of the file.
        assert_eq!(
            serde_json::to_string(&ItemRecord::new("a.jpg")).unwrap(),
            r#"{"file":"a.jpg"}"#
        );
    }

    #[test]
    fn project_file_round_trip_and_newer_versions() {
        let p = ProjectFile {
            schema_version: PROJECT_SCHEMA_VERSION,
            id: "2009-06 Queensland Holiday-0000abcd".into(),
            home: Some("2009-06 Queensland Holiday".into()),
            sources: vec![SourceFolder {
                folder: "2009-06 Queensland Holiday".into(),
                fingerprint: vec![FingerprintEntry { name: "FastFoto_0001.jpg".into(), size: 10 }],
            }],
            taken: Vec::new(),
            moving: None,
            items: vec![rec("FastFoto_0002.jpg", true, 1), rec("FastFoto_0001.jpg", false, 0)],
            event: None,
            dating: None,
            export: None,
            plan_fingerprint: None,
        };
        let back = ProjectFile::from_json(p.to_json().as_bytes()).unwrap();
        assert_eq!(back, p);
        assert!(back.can_update());
        let newer = p.to_json().replace("\"schema_version\": 4", "\"schema_version\": 5");
        assert!(!ProjectFile::from_json(newer.as_bytes()).unwrap().can_update());
        assert!(ProjectFile::from_json(b"{ not json").is_err());
    }

    #[test]
    fn export_status_from_the_last_export() {
        let record = |complete: bool| ExportRecord {
            folder: "f".into(),
            plan_fingerprint: "aaa".into(),
            log: "l.jsonl".into(),
            started: "t".into(),
            finished: complete.then(|| "t2".to_string()),
            complete,
            files: 1,
            folder_pending: false,
        };
        assert_eq!(export_status(None, "aaa"), ExportStatus::NotExported);
        assert_eq!(export_status(Some(&record(false)), "aaa"), ExportStatus::Incomplete);
        assert_eq!(export_status(Some(&record(true)), "aaa"), ExportStatus::Exported);
        assert_eq!(export_status(Some(&record(true)), "bbb"), ExportStatus::ChangedSinceExport);
        assert_eq!(export_status(Some(&record(false)), "bbb"), ExportStatus::Incomplete);
        let pending = ExportRecord { folder_pending: true, ..record(false) };
        assert_eq!(export_status(Some(&pending), "bbb"), ExportStatus::FolderPending);
    }

    #[test]
    fn a_version_1_file_is_read_without_the_new_fields() {
        // As written by RGScan 0.3.0.
        let v1 = r#"{
  "schema_version": 1,
  "id": "2009-06 Queensland Holiday-0000abcd",
  "source": { "folder": "2009-06 Queensland Holiday" },
  "fingerprint": [ { "name": "FastFoto_0001.jpg", "size": 10 } ],
  "items": [ { "file": "FastFoto_0001.jpg", "rotate": 90 } ]
}"#;
        let p = ProjectFile::from_json(v1.as_bytes()).unwrap();
        assert!(p.can_update());
        assert_eq!((p.event, p.dating), (None, None));
        assert_eq!((p.items[0].anchor, p.items[0].existing_date), (None, None));
    }

    #[test]
    fn version_2_fields_round_trip() {
        use crate::dates::{Interval, Precision, parse_date, parse_day, parse_time};
        use crate::event_info::Place;
        let mut anchored = rec("FastFoto_0002.jpg", false, 0);
        anchored.anchor = Some(Anchor {
            date: parse_day("2009-06-16").unwrap(),
            time: Some(parse_time("08:15").unwrap()),
        });
        anchored.existing_date = Some(ExistingDateDecision::Keep);
        let p = ProjectFile {
            schema_version: PROJECT_SCHEMA_VERSION,
            id: "x".into(),
            home: Some("2009-06 Queensland Holiday".into()),
            sources: vec![SourceFolder {
                folder: "2009-06 Queensland Holiday".into(),
                fingerprint: Vec::new(),
            }],
            taken: Vec::new(),
            moving: None,
            items: vec![rec("FastFoto_0001.jpg", false, 0), anchored],
            event: Some(EventInfo {
                name: "Queensland Holiday".into(),
                keywords: vec!["Beach".into(), "Family".into()],
                place: Place { city: "Noosa".into(), ..Place::default() },
                ..EventInfo::default()
            }),
            dating: Some(DatingFields {
                precision: Precision::Exact,
                start: Some(parse_date("2009-06-14").unwrap()),
                start_time: Some(parse_time("9:30").unwrap()),
                interval: Interval::from_seconds(90).unwrap(),
                existing_dates: Some(ExistingDateDecision::Replace),
            }),
            export: Some(ExportRecord {
                folder: "2009-06-14 Queensland Holiday".into(),
                plan_fingerprint: "ab12".into(),
                log: "2009-06-14 Queensland Holiday 2026-12-03 140312.jsonl".into(),
                started: "2026-12-03T14:03:12+10:00".into(),
                finished: None,
                complete: false,
                files: 3,
                folder_pending: true,
            }),
            plan_fingerprint: Some("cd34".into()),
        };
        let text = p.to_json();
        assert!(text.contains(r#""complete": false"#), "{text}");
        assert_eq!(ProjectFile::from_json(text.as_bytes()).unwrap(), p);
        // Readable values in the file.
        for part in [
            r#""precision": "Exact""#,
            r#""start": "2009-06-14""#,
            r#""start_time": "09:30:00""#,
            r#""interval": 90"#,
            r#""existing_dates": "Replace""#,
            r#""date": "2009-06-16""#,
            r#""time": "08:15:00""#,
            r#""existing_date": "Keep""#,
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        // Values that cannot be right are refused, so the file is left alone.
        for (good, bad) in [
            (r#""start": "2009-06-14""#, r#""start": "2009-02-30""#),
            (r#""interval": 90"#, r#""interval": 0"#),
            (r#""start_time": "09:30:00""#, r#""start_time": "25:00:00""#),
            (r#""precision": "Exact""#, r#""precision": "Week""#),
        ] {
            assert!(ProjectFile::from_json(text.replace(good, bad).as_bytes()).is_err(), "{bad}");
        }
    }

    /// Version 4 (0.6.0): a version 3 file is read as the home event of its one folder.
    #[test]
    fn a_version_3_file_is_the_home_event_of_its_folder() {
        // As written by RGScan 0.5.0.
        let v3 = r#"{
  "schema_version": 3,
  "id": "2009-06 Queensland Holiday-0000abcd",
  "source": { "folder": "2009-06 Queensland Holiday" },
  "fingerprint": [ { "name": "FastFoto_0001.jpg", "size": 10 } ],
  "items": [ { "file": "FastFoto_0001.jpg", "rotate": 90 } ],
  "plan_fingerprint": "ab12"
}"#;
        let p = ProjectFile::from_json(v3.as_bytes()).unwrap();
        assert!(p.can_update());
        assert_eq!(p.home.as_deref(), Some("2009-06 Queensland Holiday"));
        assert_eq!(
            p.sources,
            [SourceFolder {
                folder: "2009-06 Queensland Holiday".into(),
                fingerprint: vec![FingerprintEntry { name: "FastFoto_0001.jpg".into(), size: 10 }],
            }]
        );
        assert_eq!(p.folder_of(&p.items[0]), "2009-06 Queensland Holiday");
        assert!(p.taken.is_empty() && p.moving.is_none());
        assert_eq!(p.plan_fingerprint.as_deref(), Some("ab12"));
        assert!(ProjectFile::from_json(br#"{"schema_version":3,"id":"x","source":{}}"#).is_err());
    }

    /// A version 4 file round-trips, and keeps the home folder where RGScan 0.5.0 reads it, so
    /// 0.5.0 sees a project made by a newer version and leaves it alone.
    #[test]
    fn version_4_round_trips_and_older_versions_leave_it_alone() {
        let mut p = ProjectFile::for_folder("home-1", "2009-06 Queensland Holiday");
        p.items = vec![
            rec("FastFoto_0001.jpg", false, 0),
            ItemRecord {
                folder: Some("2009-07 Brisbane".into()),
                ..rec("FastFoto_0001.jpg", true, 2)
            },
        ];
        p.sources.push(SourceFolder { folder: "2009-07 Brisbane".into(), fingerprint: Vec::new() });
        p.taken = vec!["FastFoto_0002.jpg".into()];
        p.moving = Some(Moving {
            from: "brisbane-2".into(),
            items: vec![ItemRef {
                folder: "2009-07 Brisbane".into(),
                file: "FastFoto_0001.jpg".into(),
            }],
        });
        let text = p.to_json();
        assert_eq!(ProjectFile::from_json(text.as_bytes()).unwrap(), p);
        assert_eq!(p.folder_of(&p.items[1]), "2009-07 Brisbane");

        // What RGScan 0.5.0 needs to read it: the schema version, the id and `source`.
        #[derive(Deserialize)]
        struct Old {
            schema_version: u32,
            source: OldFolder,
        }
        #[derive(Deserialize)]
        struct OldFolder {
            folder: String,
        }
        let old: Old = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (old.schema_version, old.source.folder.as_str()),
            (4, "2009-06 Queensland Holiday")
        );

        // An event made by moving photos has no home folder, and no `source` for 0.5.0, which
        // then lists it as unreadable and leaves it alone.
        let mut split = ProjectFile { home: None, ..ProjectFile::for_folder("split-3", "x") };
        split.sources[0].folder = "2009-07 Brisbane".into();
        split.items = vec![ItemRecord {
            folder: Some("2009-07 Brisbane".into()),
            ..ItemRecord::new("a.jpg")
        }];
        let text = split.to_json();
        assert!(!text.contains("\"source\""), "{text}");
        assert_eq!(ProjectFile::from_json(text.as_bytes()).unwrap(), split);
    }

    /// ROADMAP Phase 5b: an event's items from several folders keep the saved order; only the
    /// home folder adds new items, and a folder that isn't there leaves its items missing.
    #[test]
    fn items_of_several_folders_are_matched_in_the_saved_order() {
        let other = |file: &str| ItemRecord { folder: Some("B".into()), ..rec(file, false, 0) };
        let saved = [rec("2.jpg", false, 0), other("1.jpg"), rec("1.jpg", true, 0), other("9.jpg")];
        let home = [item("1.jpg", &[]), item("2.jpg", &[]), item("3.jpg", &[])];
        let b = [item("1.jpg", &["1_b.jpg"])];
        let folders = [
            FolderNow {
                folder: "A".into(),
                current: home.to_vec(),
                present: present(&home),
                adds_new: true,
            },
            FolderNow {
                folder: "B".into(),
                current: b.to_vec(),
                present: present(&b),
                adds_new: false,
            },
        ];
        let r = reconcile_sources(Some("A"), &saved, &folders);
        let keys: Vec<(String, Presence)> =
            r.entries.iter().map(|e| (e.record.key(), e.presence)).collect();
        assert_eq!(
            keys,
            [
                ("2.jpg".into(), Presence::Present(1)),
                ("B/1.jpg".into(), Presence::Present(3)),
                ("1.jpg".into(), Presence::Present(0)),
                ("B/9.jpg".into(), Presence::Missing),
                ("3.jpg".into(), Presence::Present(2)),
            ]
        );
        assert!(r.entries[2].record.excluded, "choices kept");
        assert_eq!((r.added, r.missing), (vec!["3.jpg".to_string()], vec!["B/9.jpg".to_string()]));

        // Folder B not given (not read): its items are missing, nothing else changes.
        let r = reconcile_sources(Some("A"), &saved, &folders[..1]);
        assert_eq!(r.entries[1].presence, Presence::Missing);
        assert_eq!(r.missing, ["B/1.jpg", "B/9.jpg"]);
        assert_eq!(r.entries.len(), 5);

        // One folder, no moves: the same as `reconcile`.
        let single = reconcile_sources(Some("A"), &saved[..1], &folders[..1]);
        assert_eq!(single, reconcile(&saved[..1], &home, &present(&home)));
    }
    #[test]
    fn project_ids_are_safe_file_names() {
        assert_eq!(
            project_id("2009-06 Queensland Holiday", 0xabc),
            "2009-06 Queensland Holiday-00000abc"
        );
        assert_eq!(project_id("Grandma's 80th", 1), "Grandma_s 80th-00000001");
        assert_eq!(project_id("2003-01 Été à Nouméa", 2), "2003-01 Été à Nouméa-00000002");
        assert_eq!(project_id("...", 3), "event-00000003");
        assert_eq!(project_id(&"x".repeat(100), 4).len(), 60 + 9);
    }

    #[test]
    fn a_new_project_takes_the_folder_order() {
        let current = [item("1.jpg", &["1_b.jpg"]), item("2.jpg", &[])];
        let r = reconcile(&[], &current, &present(&current));
        assert_eq!(files(&r), [("1.jpg", Presence::Present(0)), ("2.jpg", Presence::Present(1))]);
        assert_eq!(r.added, ["1.jpg", "2.jpg"]);
        assert!(r.missing.is_empty());
    }

    #[test]
    fn saved_order_and_choices_are_kept_and_new_items_go_last() {
        let current =
            [item("1.jpg", &[]), item("2.jpg", &[]), item("3.jpg", &[]), item("4.jpg", &[])];
        let saved = [rec("3.jpg", false, 1), rec("1.jpg", true, 0), rec("2.jpg", false, 2)];
        let r = reconcile(&saved, &current, &present(&current));
        assert_eq!(
            files(&r),
            [
                ("3.jpg", Presence::Present(2)),
                ("1.jpg", Presence::Present(0)),
                ("2.jpg", Presence::Present(1)),
                ("4.jpg", Presence::Present(3)),
            ]
        );
        assert!(r.entries[1].record.excluded);
        assert_eq!(r.entries[0].record.rotate.degrees(), 90);
        assert_eq!(r.added, ["4.jpg"]);
    }

    /// Never dropped: a missing item keeps its place and choices, and comes back as it was
    /// when its files reappear.
    #[test]
    fn missing_items_are_kept_and_restored() {
        let saved = [rec("1.jpg", false, 0), rec("2.jpg", true, 3), rec("3.jpg", false, 0)];
        let without_2 = [item("1.jpg", &[]), item("3.jpg", &[])];
        let r = reconcile(&saved, &without_2, &present(&without_2));
        assert_eq!(
            files(&r),
            [
                ("1.jpg", Presence::Present(0)),
                ("2.jpg", Presence::Missing),
                ("3.jpg", Presence::Present(1)),
            ]
        );
        assert_eq!(r.missing, ["2.jpg"]);
        assert!(r.added.is_empty());
        assert!(r.entries[1].record.excluded);
        assert_eq!(r.entries[1].record.rotate.degrees(), 270);

        // Saved again while missing, then the file comes back.
        let saved_again: Vec<ItemRecord> = r.entries.iter().map(|e| e.record.clone()).collect();
        assert_eq!(saved_again, saved);
        let all = [item("1.jpg", &[]), item("2.jpg", &[]), item("3.jpg", &[])];
        let back = reconcile(&saved_again, &all, &present(&all));
        assert_eq!(
            back.entries.iter().map(|e| &e.record).collect::<Vec<_>>(),
            saved.iter().collect::<Vec<_>>()
        );
        assert!(back.missing.is_empty() && back.added.is_empty());
    }

    #[test]
    fn every_item_missing_still_keeps_them_all() {
        let saved = [rec("1.jpg", false, 0), rec("2.jpg", true, 0)];
        let r = reconcile(&saved, &[], &HashSet::new());
        assert_eq!(r.missing, ["1.jpg", "2.jpg"]);
        assert_eq!(r.entries.len(), 2);
    }

    #[test]
    fn an_orphan_back_keeps_its_place_when_its_front_appears() {
        let saved = [rec("1.jpg", false, 0), rec("2_b.jpg", false, 1), rec("3.jpg", false, 0)];
        let current = [item("1.jpg", &[]), item("2.jpg", &["2_b.jpg"]), item("3.jpg", &[])];
        let r = reconcile(&saved, &current, &present(&current));
        assert_eq!(
            files(&r),
            [
                ("1.jpg", Presence::Present(0)),
                ("2.jpg", Presence::Present(1)),
                ("3.jpg", Presence::Present(2)),
            ]
        );
        assert_eq!(r.entries[1].record.rotate.degrees(), 90);
        assert!(r.added.is_empty() && r.missing.is_empty());
    }

    #[test]
    fn items_merged_by_grouping_are_hidden_not_dropped() {
        // Saved with grouping off: the back was its own item.
        let saved = [rec("1.jpg", false, 0), rec("1_b.jpg", true, 0)];
        let grouped = [item("1.jpg", &["1_b.jpg"])];
        let r = reconcile(&saved, &grouped, &present(&grouped));
        assert_eq!(files(&r), [("1.jpg", Presence::Present(0)), ("1_b.jpg", Presence::Hidden)]);
        assert!(r.missing.is_empty());
        // Grouping off again: it is back, still excluded.
        let saved: Vec<ItemRecord> = r.entries.iter().map(|e| e.record.clone()).collect();
        let ungrouped = [item("1.jpg", &[]), item("1_b.jpg", &[])];
        let r = reconcile(&saved, &ungrouped, &present(&ungrouped));
        assert_eq!(files(&r), [("1.jpg", Presence::Present(0)), ("1_b.jpg", Presence::Present(1))]);
        assert!(r.entries[1].record.excluded);
    }
}
