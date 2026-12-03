// SPDX-License-Identifier: GPL-3.0-or-later
//! What RGScan works out for an open event, from its photos and settings: which photos are
//! archived, their numbers, dates and file names, and every issue (SPECIFICATION §7, §8,
//! §10.1). The selected-photo panel, the status bar and the preview table all show this.
//!
//! Existing capture dates (SPECIFICATION §7.3, the maintainer's decisions, 2026-12-03):
//! - **Exclude** leaves the photo out, as if it were excluded in the grid.
//! - **Keep existing** still gives the photo its place in the count, so switching a photo
//!   between Keep and Replace never moves the others' dates and times. Its file name uses the
//!   calculated date, like every other photo; only its date tags are left as they are.

use jiff::civil::Time;

use crate::dates::PartialDate;
use crate::dating::{Anchor, Dating, DatingFields, DatingItem, ExistingDateDecision, calculate};
use crate::event_info::EventInfo;
use crate::naming::name_event;
use crate::naming::{EventNames, FrontVersions, Naming, NamingItem, Template, TemplateError};
use crate::plan::iptc_shortened;
use crate::validate::{ArchiveState, Checked, Issue, Severity, effective_decision, validate};

/// One photo, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhotoInput {
    /// Excluded in the grid.
    pub excluded: bool,
    pub anchor: Option<Anchor>,
    /// The photo's own existing-date decision, over the event's.
    pub decision: Option<ExistingDateDecision>,
    /// The date part of the capture date already in the scan, if any.
    pub existing: Option<PartialDate>,
    /// Its files (none for a photo whose files are missing).
    pub files: NamingItem,
}

/// The event's settings.
#[derive(Debug, Clone)]
pub struct EventInput<'a> {
    pub name: &'a str,
    pub dating: &'a DatingFields,
    pub default_time: Time,
    pub template: Result<&'a Template, &'a TemplateError>,
    pub front_versions: FrontVersions,
    /// The archive root, as a path string, for the path length warning.
    pub archive_root: &'a str,
    pub archive: &'a ArchiveState,
    /// The event's fields when the IPTC-IIM option is on, to warn about values longer than
    /// IPTC-IIM allows.
    pub iptc_iim: Option<&'a EventInfo>,
}

/// The result, one entry per photo in each list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventPreview {
    /// The existing-date decision that applies to each photo.
    pub decisions: Vec<Option<ExistingDateDecision>>,
    pub dating: Dating,
    /// Empty file lists while the template cannot be used.
    pub names: EventNames,
    pub issues: Vec<Issue>,
}

impl EventPreview {
    /// True if the photo at `pos` is archived (it has a sequence number).
    pub fn included(&self, pos: usize) -> bool {
        self.dating.items.get(pos).is_some_and(|i| i.seq.is_some())
    }

    /// The sequence number of each photo.
    pub fn sequence_numbers(&self) -> Vec<Option<u32>> {
        self.dating.items.iter().map(|i| i.seq).collect()
    }

    /// The issues about the photo at `pos`.
    pub fn issues_of(&self, pos: usize) -> impl Iterator<Item = &Issue> {
        self.issues.iter().filter(move |i| i.item() == Some(pos))
    }

    /// The issues about the event as a whole.
    pub fn event_issues(&self) -> impl Iterator<Item = &Issue> {
        self.issues.iter().filter(|i| i.item().is_none())
    }

    /// The number of errors and of warnings.
    pub fn counts(&self) -> (usize, usize) {
        let errors = self.issues.iter().filter(|i| i.severity() == Severity::Error).count();
        (errors, self.issues.len() - errors)
    }
}

/// Works out the event.
pub fn preview(event: &EventInput, photos: &[PhotoInput]) -> EventPreview {
    let decisions: Vec<Option<ExistingDateDecision>> = photos
        .iter()
        .map(|p| effective_decision(event.dating.existing_dates, p.decision))
        .collect();
    let items: Vec<DatingItem> = photos
        .iter()
        .zip(&decisions)
        .map(|(p, d)| DatingItem {
            included: !p.excluded
                && !(p.existing.is_some() && *d == Some(ExistingDateDecision::Exclude)),
            anchor: p.anchor,
        })
        .collect();
    let dating = calculate(&event.dating.event_dating(event.default_time), &items);

    let default = Template::default();
    let naming = Naming {
        template: event.template.unwrap_or(&default),
        event_name: event.name,
        precision: event.dating.precision,
        start: event.dating.start,
        front_versions: event.front_versions,
        archive_root: event.archive_root,
    };
    let names = match event.template {
        Ok(_) => {
            let files: Vec<NamingItem> = photos.iter().map(|p| p.files.clone()).collect();
            name_event(&naming, &files, &dating.items)
        }
        // The folder and event name still show; the files are named once it is fixed.
        Err(_) => {
            EventNames { items: vec![Vec::new(); photos.len()], ..name_event(&naming, &[], &[]) }
        }
    };
    let existing: Vec<Option<PartialDate>> = photos.iter().map(|p| p.existing).collect();
    let mut issues = validate(&Checked {
        precision: event.dating.precision,
        template: event.template.map(|_| ()),
        dating: &dating,
        names: &names,
        archive: event.archive,
        existing_dates: &existing,
        decisions: &decisions,
    });
    for (item, (p, dated)) in photos.iter().zip(&dating.items).enumerate() {
        if dated.seq.is_some() && p.files == NamingItem::default() {
            issues.push(Issue::FilesMissing { item });
        }
    }
    if let Some(info) = event.iptc_iim {
        for field in iptc_shortened(info, event.dating.precision) {
            issues.push(Issue::IptcShortened { field });
        }
    }
    EventPreview { decisions, dating, names, issues }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{Precision, noon, parse_date};
    use crate::dating::ItemProblem;

    fn photos(n: usize) -> Vec<PhotoInput> {
        (1..=n)
            .map(|i| PhotoInput {
                files: NamingItem {
                    front: Some(format!("FastFoto_{i:04}.jpg")),
                    ..NamingItem::default()
                },
                ..PhotoInput::default()
            })
            .collect()
    }

    fn run(dating: &DatingFields, photos: &[PhotoInput]) -> EventPreview {
        let template = Template::default();
        preview(
            &EventInput {
                name: "Queensland Holiday",
                dating,
                default_time: noon(),
                template: Ok(&template),
                front_versions: FrontVersions::Both,
                archive_root: "D:\\Photo Archive\\02 Archive",
                archive: &ArchiveState::default(),
                iptc_iim: None,
            },
            photos,
        )
    }

    fn day() -> DatingFields {
        DatingFields {
            precision: Precision::Day,
            start: Some(parse_date("2009-06-14").unwrap()),
            ..DatingFields::default()
        }
    }

    fn times(p: &EventPreview) -> Vec<Option<String>> {
        p.dating.items.iter().map(|i| i.date.map(|d| d.exif())).collect()
    }

    fn names(p: &EventPreview) -> Vec<String> {
        p.names.items.iter().flatten().map(|d| d.name.clone()).collect()
    }

    /// The maintainer's decision (2026-12-03): a Keep photo still takes its place in the
    /// count, and its file name uses the calculated date.
    #[test]
    fn keep_and_replace_give_the_same_numbers_dates_and_names() {
        let mut photos = photos(3);
        photos[1].existing = Some(parse_date("1990-01-01").unwrap());
        let mut dating = day();
        dating.existing_dates = Some(ExistingDateDecision::Replace);
        let replaced = run(&dating, &photos);
        photos[1].decision = Some(ExistingDateDecision::Keep);
        let kept = run(&dating, &photos);
        assert_eq!(kept.decisions[1], Some(ExistingDateDecision::Keep));
        assert_eq!(kept.sequence_numbers(), [Some(1), Some(2), Some(3)]);
        assert_eq!(times(&kept), times(&replaced));
        assert_eq!(names(&kept), names(&replaced));
        assert_eq!(names(&kept)[1], "2009-06-14 Queensland Holiday 0002.jpg");
        // The kept date is from another day: a warning only.
        assert!(matches!(kept.issues[..], [Issue::KeptDateMismatch { item: 1, .. }]));
        assert_eq!(kept.counts(), (0, 1));
    }

    #[test]
    fn exclude_leaves_the_photo_out_and_the_rest_close_up() {
        let mut photos = photos(3);
        photos[0].existing = Some(parse_date("1990").unwrap());
        let mut dating = day();
        dating.existing_dates = Some(ExistingDateDecision::Exclude);
        let p = run(&dating, &photos);
        assert_eq!(p.sequence_numbers(), [None, Some(1), Some(2)]);
        assert!(!p.included(0) && p.included(1));
        assert_eq!(p.dating.items[1].date.unwrap().exif(), "2009:06:14 12:00:00");
        assert_eq!(p.names.items[0], []);
        assert_eq!(p.issues, []);
        // The event's choice applies only to photos that have a date.
        assert_eq!(p.decisions[1], Some(ExistingDateDecision::Exclude));
        // A photo's own choice wins.
        photos[0].decision = Some(ExistingDateDecision::Replace);
        assert_eq!(run(&dating, &photos).sequence_numbers(), [Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn undecided_existing_dates_and_other_issues_are_counted() {
        let mut photos = photos(2);
        photos[0].existing = Some(parse_date("2009-06-14").unwrap());
        photos[1].anchor =
            Some(Anchor { date: parse_date("2009-06-13").unwrap().first_day(), time: None });
        let p = run(&day(), &photos);
        assert_eq!(p.counts(), (2, 0), "{:?}", p.issues);
        assert!(matches!(
            p.issues_of(0).collect::<Vec<_>>()[..],
            [Issue::ExistingDateUndecided { .. }]
        ));
        assert!(matches!(
            p.issues_of(1).collect::<Vec<_>>()[..],
            [Issue::Dating { problem: ItemProblem::AnchorTooEarly { .. }, .. }]
        ));
        assert_eq!(p.event_issues().count(), 0);
    }

    #[test]
    fn a_template_that_cannot_be_used_names_nothing() {
        let e = TemplateError::Missing("seq");
        let dating = day();
        let p = preview(
            &EventInput {
                name: "Trip",
                dating: &dating,
                default_time: noon(),
                template: Err(&e),
                front_versions: FrontVersions::Both,
                archive_root: "",
                archive: &ArchiveState::default(),
                iptc_iim: None,
            },
            &photos(2),
        );
        assert_eq!(p.names.folder, "2009-06-14 Trip");
        assert_eq!(p.names.items, [vec![], vec![]]);
        assert_eq!(p.issues, [Issue::Template(e)]);
        assert_eq!(p.sequence_numbers(), [Some(1), Some(2)]);
    }
}
