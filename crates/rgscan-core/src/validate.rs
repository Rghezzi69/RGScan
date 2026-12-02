// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks an event before export (SPECIFICATION §7.3, §8.3, §10.1).
//!
//! Errors block export; warnings must be acknowledged. Phase 3 shows them; Phase 4's export
//! refuses to start while there are errors.

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::dates::Precision;
use crate::dating::{Dating, EventProblem, ItemProblem};
use crate::naming::{EventNames, MAX_NAME_CHARS, PATH_WARNING_UNITS, TemplateError};

/// What to do with a photo's existing capture date (SPECIFICATION §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExistingDateDecision {
    /// Write the calculated date over it.
    Replace,
    /// Keep the date already in the scan.
    Keep,
    /// Leave the photo out of the export.
    Exclude,
}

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
    NoStartDate { precision: Precision },
    NoStartTime,
    NothingIncluded,
    FolderExists { folder: String },
    EventNameShortened { event: String },
    // One photo.
    Dating { item: usize, problem: ItemProblem },
    ExistingDateUndecided { item: usize },
    DuplicateName { item: usize, name: String },
    FileExists { item: usize, name: String },
    LongPath { item: usize, name: String },
}

impl Issue {
    pub fn severity(&self) -> Severity {
        match self {
            Issue::EventNameShortened { .. } | Issue::LongPath { .. } => Severity::Warning,
            Issue::Dating { problem, .. } if !problem.is_error() => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// The photo it is about, by position, if any.
    pub fn item(&self) -> Option<usize> {
        match self {
            Issue::Dating { item, .. }
            | Issue::ExistingDateUndecided { item }
            | Issue::DuplicateName { item, .. }
            | Issue::FileExists { item, .. }
            | Issue::LongPath { item, .. } => Some(*item),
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
            Issue::FolderExists { folder } => {
                write!(f, "The archive already has a folder called \"{folder}\".")
            }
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
            Issue::DuplicateName { name, .. } => {
                write!(f, "Another file in this event would also be called \"{name}\".")
            }
            Issue::FileExists { name, .. } => {
                write!(f, "The archive folder already has a file called \"{name}\".")
            }
            Issue::LongPath { name, .. } => write!(
                f,
                "The full path of \"{name}\" is over {PATH_WARNING_UNITS} characters, which some programs cannot open."
            ),
        }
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
    /// Per photo, in order: true if the scan already has a capture date.
    pub has_existing_date: &'a [bool],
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
    if c.archive.folder_exists {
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
        if included
            && c.has_existing_date.get(i).copied().unwrap_or(false)
            && c.decisions.get(i).copied().flatten().is_none()
        {
            issues.push(Issue::ExistingDateUndecided { item: i });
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
    issues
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
        has_existing_date: Vec<bool>,
        decisions: Vec<Option<ExistingDateDecision>>,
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
                has_existing_date: vec![false; 3],
                decisions: vec![None; 3],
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
                archive_root: "D:\\Photo Archive\\02 Archive",
            };
            let names = name_event(&naming, &self.items, &dating.items);
            validate(&Checked {
                precision: self.precision,
                template: Ok(()),
                dating: &dating,
                names: &names,
                archive: &self.archive,
                has_existing_date: &self.has_existing_date,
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
            has_existing_date: &[false, false],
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
            has_existing_date: &[false, false],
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
            has_existing_date: &[],
            decisions: &[],
        });
        assert_eq!(issues, [Issue::Template(e), Issue::NothingIncluded]);
    }

    #[test]
    fn existing_dates_need_a_decision() {
        let mut c = Case::new();
        c.has_existing_date = vec![true, false, true];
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
        c.has_existing_date = vec![true, false, false];
        c.dating_items[0].included = false;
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
}
