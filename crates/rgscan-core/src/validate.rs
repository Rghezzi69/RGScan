// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks an event before export (SPECIFICATION §7.3, §8.3, §10.1).
//!
//! Errors block export; warnings must be acknowledged. Phase 3 shows them; Phase 4's export
//! refuses to start while there are errors.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::dates::{PartialDate, Precision};
use crate::dating::{Dating, EventProblem, ItemProblem};
use crate::naming::{EventNames, MAX_NAME_CHARS, PATH_LIMIT, PATH_WARNING_UNITS, TemplateError};

pub use crate::dating::ExistingDateDecision;

/// The decision that applies to a photo: its own, or else the event's.
pub fn effective_decision(
    event: Option<ExistingDateDecision>,
    item: Option<ExistingDateDecision>,
) -> Option<ExistingDateDecision> {
    item.or(event)
}

/// What is already in the archive, read by the caller (RGScan only reads it here).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveState {
    /// True if the archive event folder already exists.
    pub folder_exists: bool,
    /// The names of the files in it, if it exists.
    pub files: Vec<String>,
    /// Why the archive root or the event's folder in it could not be read (a drive missing,
    /// access denied, …). Nothing is then known about it, so export is blocked (the
    /// maintainer's decision, 2026-12-03).
    pub unreadable: Option<String>,
    /// True if an unfinished export of the event is in the archive
    /// (`<folder>.rgscan-incomplete`): Export then offers Resume or Finish.
    pub incomplete_exists: bool,
    /// True if the folder of the event's last complete export is there (it may have
    /// another name than the folder the event would be exported to now). Only its presence is
    /// read: its files are not checked, since other programs may have written to them since
    /// (the maintainer's decision, 2026-12-05).
    pub previous_exists: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    // The event.
    Template(TemplateError),
    NoEventName,
    NoStartDate {
        precision: Precision,
    },
    NoStartTime,
    NothingIncluded,
    FolderExists {
        folder: String,
    },
    /// The event was exported, its archive folder is still there, and it has changed since
    /// (SPECIFICATION §10.3).
    ChangedSinceExport,
    ArchiveUnreadable {
        reason: String,
    },
    EventNameShortened {
        event: String,
    },
    // One photo.
    Dating {
        item: usize,
        problem: ItemProblem,
    },
    ExistingDateUndecided {
        item: usize,
    },
    /// Warning: a kept existing date outside the photo's period at the event's precision
    /// (the maintainer's decision, 2026-12-03).
    KeptDateMismatch {
        item: usize,
        kept: PartialDate,
        event: PartialDate,
    },
    DuplicateName {
        item: usize,
        name: String,
    },
    FileExists {
        item: usize,
        name: String,
    },
    LongPath {
        item: usize,
        name: String,
    },
    /// Error: the longest path used while exporting this file is longer than the system
    /// allows.
    PathTooLong {
        item: usize,
        name: String,
    },
    /// Warning: with the IPTC-IIM option on, a value longer than IPTC-IIM allows is
    /// shortened there (XMP keeps it whole).
    IptcShortened {
        field: String,
    },
    /// An included photo whose files are missing from the scan folder cannot be exported.
    FilesMissing {
        item: usize,
    },
    /// The photo is also in other events (named): exporting both would archive it twice
    /// (ROADMAP Phase 5). Blocks export of each of them.
    AlsoInEvents {
        item: usize,
        events: Vec<String>,
    },
    /// Warning: photos moved out of this folder's event are in no event now, so they would
    /// never be archived (their event's project file was removed, for example).
    InNoEvent {
        files: Vec<String>,
    },
}

impl Issue {
    pub fn severity(&self) -> Severity {
        match self {
            Issue::EventNameShortened { .. }
            | Issue::LongPath { .. }
            | Issue::KeptDateMismatch { .. }
            | Issue::IptcShortened { .. }
            | Issue::InNoEvent { .. } => Severity::Warning,
            Issue::Dating { problem, .. } if !problem.is_error() => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// The photo it is about, by position, if any.
    pub fn item(&self) -> Option<usize> {
        match self {
            Issue::Dating { item, .. }
            | Issue::ExistingDateUndecided { item }
            | Issue::KeptDateMismatch { item, .. }
            | Issue::DuplicateName { item, .. }
            | Issue::FileExists { item, .. }
            | Issue::LongPath { item, .. }
            | Issue::PathTooLong { item, .. }
            | Issue::FilesMissing { item }
            | Issue::AlsoInEvents { item, .. } => Some(*item),
            _ => None,
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Issue::Template(e) => write!(f, "The filename template cannot be used: {e}"),
            Issue::NoEventName => f.write_str("The event has no name."),
            Issue::NoStartDate { precision } => write!(
                f,
                "The event has no start date. {} precision needs a date like {}.",
                precision.label(),
                precision.example()
            ),
            Issue::NoStartTime => f.write_str(
                "Exact precision needs a start time. The default time is used until one is entered.",
            ),
            Issue::NothingIncluded => f.write_str("No photos are included."),
            Issue::ArchiveUnreadable { reason } => {
                write!(f, "Archive folder can't be read: {reason}.")
            }
            Issue::FolderExists { folder } => {
                write!(f, "The archive already has a folder called \"{folder}\".")
            }
            Issue::ChangedSinceExport => f.write_str(
                "Changed since export. To export again, move or rename the archive folder first.",
            ),
            Issue::EventNameShortened { event } => write!(
                f,
                "The event name is shortened to \"{event}\" in the file names, to keep them within {MAX_NAME_CHARS} characters."
            ),
            Issue::Dating { problem, .. } => match problem {
                ItemProblem::AnchorTooEarly { reached } => write!(
                    f,
                    "The anchor is earlier than the photo before it ({}).",
                    reached.strftime("%Y-%m-%d %H:%M:%S")
                ),
                ItemProblem::PastPeriod => f.write_str(
                    "Counting has run past the event's month or year. Choose a shorter interval.",
                ),
                ItemProblem::NextDay => {
                    f.write_str("Counting has run into the next day. Add an anchor if that is wrong.")
                }
                ItemProblem::AnchorNotUsed => f.write_str(
                    "The anchor is not used: anchors work at Day and Exact precision, on included photos.",
                ),
                ItemProblem::TooMany => f.write_str("An event can have at most 9999 photos."),
                ItemProblem::OutOfRange => f.write_str("The date would be past the year 9999."),
            },
            Issue::ExistingDateUndecided { .. } => f.write_str(
                "The scan already has a capture date: choose Replace, Keep or Exclude.",
            ),
            Issue::KeptDateMismatch { kept, event, .. } => {
                write!(f, "Kept date {kept} doesn't match this event ({event}).")
            }
            Issue::DuplicateName { name, .. } => {
                write!(f, "Another file in this event would also be called \"{name}\".")
            }
            Issue::FileExists { name, .. } => {
                write!(f, "The archive folder already has a file called \"{name}\".")
            }
            Issue::LongPath { name, .. } => write!(
                f,
                "The full path of \"{name}\" while it is exported (in the incomplete folder, under its temporary name) is over {PATH_WARNING_UNITS} characters, which some programs cannot open."
            ),
            Issue::PathTooLong { name, .. } => write!(
                f,
                "The full path of \"{name}\" while it is exported would be longer than {PATH_LIMIT} {}, the most this system allows. Choose an archive root nearer the top of the drive, or a shorter event name.",
                if cfg!(windows) { "characters" } else { "bytes" }
            ),
            Issue::IptcShortened { field } => write!(
                f,
                "The {field} is too long for the older IPTC-IIM fields, so it is shortened there (XMP keeps it whole)."
            ),
            Issue::FilesMissing { .. } => f.write_str(
                "The files of this photo are missing from the scan folder, so it cannot be exported. Exclude it, or bring the files back.",
            ),
            Issue::AlsoInEvents { events, .. } => write!(
                f,
                "This photo is also in {}. A photo can be in only one event: move it out of one of them before exporting.",
                quoted_list(events)
            ),
            Issue::InNoEvent { files } => write!(
                f,
                "{} moved out of this folder's event {} in no event now, so {} never be archived: {}.",
                if files.len() == 1 { "1 photo".to_string() } else { format!("{} photos", files.len()) },
                if files.len() == 1 { "is" } else { "are" },
                if files.len() == 1 { "it would" } else { "they would" },
                files.join(", ")
            ),
        }
    }
}

/// `"A"`, `"A" and "B"`, `"A", "B" and "C"`.
fn quoted_list(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    match quoted.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// An event's state, for checking.
#[derive(Debug, Clone)]
pub struct Checked<'a> {
    pub precision: Precision,
    /// `Err` if the template cannot be used; `names` is then empty.
    pub template: Result<(), &'a TemplateError>,
    pub dating: &'a Dating,
    pub names: &'a EventNames,
    pub archive: &'a ArchiveState,
    /// Per photo, in order: the date part of the capture date the scan already has, if any.
    pub existing_dates: &'a [Option<PartialDate>],
    /// Per photo, in order: the decision that applies ([`effective_decision`]).
    pub decisions: &'a [Option<ExistingDateDecision>],
}

/// Finds every issue: the event's first, then each photo's in order.
pub fn validate(c: &Checked) -> Vec<Issue> {
    let mut issues = Vec::new();
    if let Err(e) = c.template {
        issues.push(Issue::Template(e.clone()));
    }
    if c.names.event.is_empty() {
        issues.push(Issue::NoEventName);
    }
    for problem in &c.dating.problems {
        issues.push(match problem {
            EventProblem::NoStartDate => Issue::NoStartDate { precision: c.precision },
            EventProblem::NoStartTime => Issue::NoStartTime,
        });
    }
    if c.dating.items.iter().all(|i| i.seq.is_none()) {
        issues.push(Issue::NothingIncluded);
    }
    if let Some(reason) = &c.archive.unreadable {
        issues.push(Issue::ArchiveUnreadable { reason: reason.clone() });
    } else if c.archive.folder_exists {
        issues.push(Issue::FolderExists { folder: c.names.folder.clone() });
    }
    if c.names.shortened {
        issues.push(Issue::EventNameShortened { event: c.names.event.clone() });
    }

    // Names compared without regard to case: Windows and macOS would treat them as one.
    let existing: HashSet<String> = c.archive.files.iter().map(|n| n.to_lowercase()).collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for name in c.names.items.iter().flatten() {
        *counts.entry(name.name.to_lowercase()).or_default() += 1;
    }
    for (i, item) in c.dating.items.iter().enumerate() {
        for problem in &item.problems {
            issues.push(Issue::Dating { item: i, problem: problem.clone() });
        }
        let included = item.seq.is_some();
        let existing_date = c.existing_dates.get(i).copied().flatten();
        if included && let Some(kept) = existing_date {
            match c.decisions.get(i).copied().flatten() {
                None => issues.push(Issue::ExistingDateUndecided { item: i }),
                Some(ExistingDateDecision::Keep) => {
                    if let Some(event) = period(c.precision, item.date.map(|d| d.when.date()))
                        && !same_period(kept, event)
                    {
                        issues.push(Issue::KeptDateMismatch { item: i, kept, event });
                    }
                }
                Some(_) => {}
            }
        }
        for d in c.names.items.get(i).into_iter().flatten() {
            let key = d.name.to_lowercase();
            if counts.get(&key).copied().unwrap_or(0) > 1 {
                issues.push(Issue::DuplicateName { item: i, name: d.name.clone() });
            }
            if existing.contains(&key) {
                issues.push(Issue::FileExists { item: i, name: d.name.clone() });
            }
        }
    }
    for (i, name) in &c.names.long_paths {
        issues.push(Issue::LongPath { item: *i, name: name.clone() });
    }
    for (i, name) in &c.names.too_long_paths {
        issues.push(Issue::PathTooLong { item: *i, name: name.clone() });
    }
    issues
}

/// The period a photo's date falls in at the event's precision: its calculated day, or its
/// month or year. `None` at Unknown precision, or with no calculated date.
fn period(precision: Precision, date: Option<jiff::civil::Date>) -> Option<PartialDate> {
    let date = date.map(PartialDate::from_date)?;
    match precision {
        Precision::Exact | Precision::Day => Some(date),
        Precision::Month => Some(PartialDate { day: None, ..date }),
        Precision::Year => Some(PartialDate { month: None, day: None, ..date }),
        Precision::Unknown => None,
    }
}

/// True if the two dates agree as far as both go: `2009` agrees with `2009-06-14`, and
/// `2009-06-14` with `2009-06`, but `2009-06-15` does not agree with `2009-06-14`.
fn same_period(a: PartialDate, b: PartialDate) -> bool {
    let agree = |x: Option<u8>, y: Option<u8>| x.zip(y).is_none_or(|(x, y)| x == y);
    a.year == b.year && agree(a.month, b.month) && agree(a.day, b.day)
}

/// The event's last complete export, as the checks need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousExport {
    /// Its archive event folder.
    pub folder: String,
    /// True if the event's export plan is not the one exported.
    pub changed: bool,
}

/// Where an exported event stands against the archive (SPECIFICATION §10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Unchanged, and its archive folder is there: nothing to export.
    Exported,
    /// Changed since, and its archive folder is there: it must be moved or renamed first.
    ChangedSinceExport,
    /// Its archive folder is no longer there: it can be exported again, with the usual checks.
    FolderNotFound,
}

/// Applies the event's last complete export to the issues found by [`validate`], for the
/// archive read in `archive` (the maintainer's decision, 2026-12-05). Where its folder is
/// still there, the conflicts with it are not listed: an unchanged event is simply exported,
/// and a changed one gets one error instead. Returns `None` if the archive could not be read.
pub fn apply_previous_export(
    issues: &mut Vec<Issue>,
    previous: &PreviousExport,
    folder: &str,
    archive: &ArchiveState,
) -> Option<Standing> {
    if archive.unreadable.is_some() {
        return None;
    }
    if !archive.previous_exists {
        return Some(Standing::FolderNotFound);
    }
    if previous.folder == folder {
        issues.retain(|i| !matches!(i, Issue::FolderExists { .. } | Issue::FileExists { .. }));
    }
    if !previous.changed {
        return Some(Standing::Exported);
    }
    let at = issues.iter().position(|i| i.item().is_some()).unwrap_or(issues.len());
    issues.insert(at, Issue::ChangedSinceExport);
    Some(Standing::ChangedSinceExport)
}

/// True if any issue blocks export.
pub fn blocks_export(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.severity() == Severity::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{Interval, noon, parse_date};
    use crate::dating::{Anchor, DatingItem, EventDating, calculate};
    use crate::naming::{FrontVersions, Naming, NamingItem, Template, name_event};

    struct Case {
        precision: Precision,
        start: &'static str,
        event: String,
        template: Template,
        dating_items: Vec<DatingItem>,
        items: Vec<NamingItem>,
        archive: ArchiveState,
        existing_dates: Vec<Option<PartialDate>>,
        decisions: Vec<Option<ExistingDateDecision>>,
        root: String,
    }

    impl Case {
        /// Three photos at Day precision: nothing to complain about.
        fn new() -> Self {
            Case {
                precision: Precision::Day,
                start: "2009-06-14",
                event: "Queensland Holiday".into(),
                template: Template::default(),
                dating_items: vec![DatingItem { included: true, anchor: None }; 3],
                items: (1..=3)
                    .map(|i| NamingItem {
                        front: Some(format!("FastFoto_{i:04}.jpg")),
                        ..NamingItem::default()
                    })
                    .collect(),
                archive: ArchiveState::default(),
                existing_dates: vec![None; 3],
                decisions: vec![None; 3],
                root: r"D:\Photo Archive\02 Archive".into(),
            }
        }

        fn run(&self) -> Vec<Issue> {
            let event = EventDating {
                precision: self.precision,
                start: (!self.start.is_empty()).then(|| parse_date(self.start).unwrap()),
                start_time: None,
                interval: Interval::default(),
                default_time: noon(),
            };
            let dating = calculate(&event, &self.dating_items);
            let naming = Naming {
                template: &self.template,
                event_name: &self.event,
                precision: self.precision,
                start: event.start,
                front_versions: FrontVersions::Both,
                archive_root: &self.root,
            };
            let names = name_event(&naming, &self.items, &dating.items);
            validate(&Checked {
                precision: self.precision,
                template: Ok(()),
                dating: &dating,
                names: &names,
                archive: &self.archive,
                existing_dates: &self.existing_dates,
                decisions: &self.decisions,
            })
        }
    }

    #[test]
    fn a_good_event_has_no_issues() {
        assert_eq!(Case::new().run(), []);
    }

    #[test]
    fn duplicate_names_block_export() {
        // With {seq} and {suffix} required, one event's names cannot clash yet; they can once
        // events draw from several folders (Phase 5). The check is tested on names directly,
        // including names that differ only in case.
        let mut names = EventNames {
            folder: "f".into(),
            event: "e".into(),
            items: vec![
                vec![crate::naming::Destination {
                    role: crate::model::Role::Front,
                    source: "a.jpg".into(),
                    name: "X 0001.jpg".into(),
                }],
                vec![crate::naming::Destination {
                    role: crate::model::Role::Front,
                    source: "b.jpg".into(),
                    name: "x 0001.JPG".into(),
                }],
            ],
            ..EventNames::default()
        };
        let dating = calculate(
            &EventDating {
                precision: Precision::Unknown,
                start: None,
                start_time: None,
                interval: Interval::default(),
                default_time: noon(),
            },
            &[DatingItem { included: true, anchor: None }; 2],
        );
        let issues = validate(&Checked {
            precision: Precision::Unknown,
            template: Ok(()),
            dating: &dating,
            names: &names,
            archive: &ArchiveState::default(),
            existing_dates: &[None, None],
            decisions: &[None, None],
        });
        assert_eq!(
            issues,
            [
                Issue::DuplicateName { item: 0, name: "X 0001.jpg".into() },
                Issue::DuplicateName { item: 1, name: "x 0001.JPG".into() }
            ]
        );
        assert!(blocks_export(&issues));
        names.items[1][0].name = "X 0002.jpg".into();
        let issues = validate(&Checked {
            precision: Precision::Unknown,
            template: Ok(()),
            dating: &dating,
            names: &names,
            archive: &ArchiveState::default(),
            existing_dates: &[None, None],
            decisions: &[None, None],
        });
        assert_eq!(issues, []);
    }

    #[test]
    fn an_existing_folder_or_file_blocks_export() {
        let mut c = Case::new();
        c.archive = ArchiveState {
            folder_exists: true,
            files: vec!["2009-06-14 queensland holiday 0002.JPG".into(), "other.jpg".into()],
            ..ArchiveState::default()
        };
        let issues = c.run();
        assert_eq!(
            issues,
            [
                Issue::FolderExists { folder: "2009-06-14 Queensland Holiday".into() },
                Issue::FileExists {
                    item: 1,
                    name: "2009-06-14 Queensland Holiday 0002.jpg".into()
                },
            ]
        );
        assert!(issues.iter().all(|i| i.severity() == Severity::Error));
    }

    /// The maintainer's decision (2026-12-05): an exported event's own archive folder is not a
    /// conflict. Unchanged, it is simply exported; changed, it gets one error; with its folder
    /// gone, the usual checks apply.
    #[test]
    fn an_exported_event_and_its_archive_folder() {
        let mut c = Case::new();
        let folder = "2009-06-14 Queensland Holiday".to_string();
        c.archive = ArchiveState {
            folder_exists: true,
            files: (1..=3).map(|i| format!("{folder} {i:04}.jpg")).collect(),
            previous_exists: true,
            ..ArchiveState::default()
        };
        let found = c.run();
        assert_eq!(found.len(), 4, "the folder and its three files, before the export is known");
        let unchanged = PreviousExport { folder: folder.clone(), changed: false };
        let changed = PreviousExport { changed: true, ..unchanged.clone() };

        // 1. Exported and unchanged: no conflicts, and nothing to export.
        let mut issues = found.clone();
        let standing = apply_previous_export(&mut issues, &unchanged, &folder, &c.archive);
        assert_eq!(standing, Some(Standing::Exported));
        assert_eq!(issues, []);

        // 2. Changed since: one error in place of the conflicts.
        let mut issues = found.clone();
        let standing = apply_previous_export(&mut issues, &changed, &folder, &c.archive);
        assert_eq!(standing, Some(Standing::ChangedSinceExport));
        assert_eq!(issues, [Issue::ChangedSinceExport]);
        assert_eq!(
            issues[0].to_string(),
            "Changed since export. To export again, move or rename the archive folder first."
        );
        assert!(blocks_export(&issues));
        assert_eq!(issues[0].item(), None, "about the event, not one photo");

        // Changed to another folder name: the old folder still blocks, and so does anything
        // already under the new name.
        let mut issues = found.clone();
        let renamed = PreviousExport { folder: "2009-06 Queensland".into(), changed: true };
        let standing = apply_previous_export(&mut issues, &renamed, &folder, &c.archive);
        assert_eq!(standing, Some(Standing::ChangedSinceExport));
        assert_eq!(issues.len(), 5);
        assert_eq!(issues[1], Issue::ChangedSinceExport, "after the event's own issues");

        // 3. The archive folder is gone: export again, with the usual checks.
        c.archive = ArchiveState::default();
        let mut issues = c.run();
        let standing = apply_previous_export(&mut issues, &changed, &folder, &c.archive);
        assert_eq!(standing, Some(Standing::FolderNotFound));
        assert_eq!(issues, []);
        assert!(!blocks_export(&issues));

        // Nothing is known if the archive can't be read: that error stays.
        c.archive.unreadable = Some("the archive root was not found".into());
        let mut issues = c.run();
        assert_eq!(apply_previous_export(&mut issues, &unchanged, &folder, &c.archive), None);
        assert!(blocks_export(&issues));
    }

    /// The maintainer's decision (2026-12-03): an archive that cannot be read is an error, not
    /// "no folder there".
    #[test]
    fn an_unreadable_archive_blocks_export() {
        let mut c = Case::new();
        c.archive = ArchiveState {
            unreadable: Some("the archive root was not found".into()),
            ..ArchiveState::default()
        };
        let issues = c.run();
        assert_eq!(
            issues,
            [Issue::ArchiveUnreadable { reason: "the archive root was not found".into() }]
        );
        assert_eq!(
            issues[0].to_string(),
            "Archive folder can't be read: the archive root was not found."
        );
        assert_eq!(issues[0].severity(), Severity::Error);
        assert_eq!(issues[0].item(), None, "about the event, not one photo");
        assert!(blocks_export(&issues));
    }

    #[test]
    fn dating_errors_block_export_and_warnings_do_not() {
        let mut c = Case::new();
        c.dating_items[2].anchor =
            Some(Anchor { date: parse_date("2009-06-13").unwrap().first_day(), time: None });
        let issues = c.run();
        assert!(matches!(
            issues[..],
            [Issue::Dating { item: 2, problem: ItemProblem::AnchorTooEarly { .. } }]
        ));
        assert!(blocks_export(&issues));
        assert_eq!(issues[0].item(), Some(2));
        assert_eq!(
            issues[0].to_string(),
            "The anchor is earlier than the photo before it (2009-06-14 12:01:00)."
        );

        c.precision = Precision::Month;
        c.start = "2009-06";
        let issues = c.run();
        assert_eq!(issues, [Issue::Dating { item: 2, problem: ItemProblem::AnchorNotUsed }]);
        assert!(!blocks_export(&issues));
    }

    #[test]
    fn event_level_errors() {
        let mut c = Case::new();
        c.start = "";
        assert_eq!(c.run(), [Issue::NoStartDate { precision: Precision::Day }]);
        assert_eq!(
            c.run()[0].to_string(),
            "The event has no start date. Day precision needs a date like 2009-06-14."
        );

        let mut c = Case::new();
        c.event = " ?* ".into();
        assert_eq!(c.run(), [Issue::NoEventName]);

        let mut c = Case::new();
        c.dating_items.iter_mut().for_each(|i| i.included = false);
        assert_eq!(c.run(), [Issue::NothingIncluded]);

        let e = TemplateError::Missing("seq");
        let dating = Dating::default();
        let issues = validate(&Checked {
            precision: Precision::Unknown,
            template: Err(&e),
            dating: &dating,
            names: &EventNames { event: "x".into(), ..EventNames::default() },
            archive: &ArchiveState::default(),
            existing_dates: &[],
            decisions: &[],
        });
        assert_eq!(issues, [Issue::Template(e), Issue::NothingIncluded]);
    }

    #[test]
    fn existing_dates_need_a_decision() {
        let mut c = Case::new();
        let date = Some(parse_date("2009-06-14").unwrap());
        c.existing_dates = vec![date, None, date];
        assert_eq!(
            c.run(),
            [Issue::ExistingDateUndecided { item: 0 }, Issue::ExistingDateUndecided { item: 2 }]
        );
        // The event's decision applies to all; a photo's own decision wins.
        let event = Some(ExistingDateDecision::Replace);
        c.decisions = vec![
            effective_decision(event, None),
            None,
            effective_decision(event, Some(ExistingDateDecision::Keep)),
        ];
        assert_eq!(c.decisions[2], Some(ExistingDateDecision::Keep));
        assert_eq!(c.run(), []);
        // Exclude is applied by leaving the photo out; an excluded photo needs no decision.
        let mut c = Case::new();
        c.existing_dates = vec![Some(parse_date("2001").unwrap()), None, None];
        c.dating_items[0].included = false;
        assert_eq!(c.run(), []);
    }

    /// The maintainer's decision (2026-12-03): a kept date outside the photo's period at the
    /// event's precision is a warning, not an error.
    #[test]
    fn a_kept_date_outside_the_event_is_a_warning() {
        let date = |s: &str| Some(parse_date(s).unwrap());
        let keep = Some(ExistingDateDecision::Keep);
        let mut c = Case::new();
        c.decisions = vec![keep; 3];
        // Day precision: photos 1–3 are on 2009-06-14.
        c.existing_dates = vec![date("2009-06-14"), date("2009-06-15"), date("2009")];
        let issues = c.run();
        assert_eq!(
            issues,
            [Issue::KeptDateMismatch {
                item: 1,
                kept: parse_date("2009-06-15").unwrap(),
                event: parse_date("2009-06-14").unwrap()
            }]
        );
        assert!(!blocks_export(&issues));

        // Month precision: a different day in the month is fine; another month is not.
        c.precision = Precision::Month;
        c.start = "2009-06";
        c.existing_dates = vec![date("2009-06-30"), date("2011-03-05"), date("2009-07")];
        let issues = c.run();
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert_eq!(
            issues[0].to_string(),
            "Kept date 2011-03-05 doesn't match this event (2009-06)."
        );
        assert_eq!(issues[1].item(), Some(2));
        assert!(issues.iter().all(|i| i.severity() == Severity::Warning));

        // Year precision.
        c.precision = Precision::Year;
        c.start = "2009";
        c.existing_dates = vec![date("2009-12-31"), date("2010-01-01"), None];
        assert!(matches!(c.run()[..], [Issue::KeptDateMismatch { item: 1, .. }]));

        // Replace, and Unknown precision, have nothing to compare.
        c.decisions = vec![Some(ExistingDateDecision::Replace); 3];
        assert_eq!(c.run(), []);
        c.decisions = vec![keep; 3];
        c.precision = Precision::Unknown;
        c.start = "";
        assert_eq!(c.run(), []);
    }

    #[test]
    fn warnings_for_long_names_and_paths() {
        let mut c = Case::new();
        c.event = "Long ".repeat(50);
        let issues = c.run();
        assert!(matches!(issues[0], Issue::EventNameShortened { .. }));
        assert!(issues.iter().all(|i| i.severity() == Severity::Warning), "{issues:?}");
        assert!(!blocks_export(&issues));
    }

    #[test]
    fn a_path_longer_than_the_system_allows_blocks_export() {
        let mut c = Case::new();
        c.root = format!(r"D:\{}", r"x\".repeat(crate::naming::PATH_LIMIT / 2));
        let issues = c.run();
        assert_eq!(issues.len(), 3, "one for each photo: {issues:?}");
        assert_eq!(
            issues[1],
            Issue::PathTooLong { item: 1, name: "2009-06-14 Queensland Holiday 0002.jpg".into() }
        );
        assert!(blocks_export(&issues));
        assert!(issues[0].to_string().contains("the most this system allows"));
        assert_eq!(issues[1].item(), Some(1));
    }
}
