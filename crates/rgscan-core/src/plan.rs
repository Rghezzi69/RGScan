// SPDX-License-Identifier: GPL-3.0-or-later
//! The export plan (SPECIFICATION §9, §10; ROADMAP Phase 4a): the exact list of files an
//! export writes, each with its source, final and temporary names, the tags to write, the
//! tags that must be left as they are, and its file dates. It is worked out here, from the
//! preview, when Export is pressed, and does not change while the export runs. Its
//! fingerprint tells whether the event has changed since it was exported.
//!
//! Tag values are ExifTool's plain values (as read with `-n` and written with `#=`). Text
//! may hold line breaks; the ExifTool runner passes them escaped, as an argument never holds
//! a line break.

use jiff::civil::{DateTime, Time};
use sha2::{Digest, Sha256};

use crate::dates::Precision;
use crate::dating::ExistingDateDecision;
use crate::event_info::EventInfo;
use crate::model::Role;
pub use crate::naming::{INCOMPLETE_SUFFIX, TEMP_MARK, temp_name};
use crate::preview::EventPreview;
use crate::project::Rotation;
use crate::scan_metadata::DateTimeValue;

/// `XMP-iptcExt:DigitalSourceType` for a scanned print: "Digitised from a non-transparent
/// medium" in the IPTC vocabulary (checked 2026-12-03).
pub const DIGITAL_SOURCE_TYPE: &str = "http://cv.iptc.org/newscodes/digitalsourcetype/print";
/// IPTC-IIM limits, in bytes of UTF-8.
pub const IPTC_KEYWORD_BYTES: usize = 64;
pub const IPTC_OBJECT_NAME_BYTES: usize = 64;
pub const IPTC_CAPTION_BYTES: usize = 2000;

/// The capture date tags and the honest partial date (SPECIFICATION §9). All are written,
/// or (Keep existing, Unknown precision) none are, and they must then read back as they
/// were in the scan.
pub const DATE_TAGS: [&str; 6] = [
    "EXIF:DateTimeOriginal",
    "EXIF:CreateDate",
    "EXIF:ModifyDate",
    "XMP-exif:DateTimeOriginal",
    "XMP-xmp:CreateDate",
    "XMP-photoshop:DateCreated",
];

/// One tag assignment. A tag may appear several times (one keyword each).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagValue {
    pub tag: &'static str,
    pub value: String,
}

fn tag(tag: &'static str, value: impl Into<String>) -> TagValue {
    TagValue { tag, value: value.into() }
}

/// One file to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePlan {
    pub seq: u32,
    pub role: Role,
    /// The scan, by its name in the scan folder.
    pub source: String,
    /// The scan folder it is in, relative to the scans root, with `/` between folders (`""`
    /// for scans directly in the scans root).
    pub source_folder: String,
    pub final_name: String,
    /// `<final name without extension>.rgscan-tmp.<ext>`.
    pub temp_name: String,
    pub tags: Vec<TagValue>,
    /// Tags that are not written and must read back as they are in the scan.
    pub unchanged: Vec<&'static str>,
    /// The file's own modified (and created) date, with "set file dates" on.
    pub file_date: Option<DateTime>,
    /// For the processing log only (not part of the fingerprint).
    pub notes: FileNotes,
}

/// Everything an export does, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    /// The archive event folder's final name.
    pub folder: String,
    /// The folder the files are written into first.
    pub incomplete_folder: String,
    /// Front, enhanced copy, back for each photo, in sequence order.
    pub files: Vec<FilePlan>,
    /// Also write IPTC-IIM: the runner then sets IPTC's character set to UTF-8.
    pub iptc_iim: bool,
    /// The event's precision, for the log.
    pub precision: Precision,
    /// A hash of the whole plan: the same plan gives the same fingerprint.
    pub fingerprint: String,
}

/// What the processing log says about a file, beyond its tags (SPECIFICATION §10.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileNotes {
    /// The date and time written, or why none is.
    pub assigned: String,
    /// RGScan's rotation of this file, in degrees.
    pub rotation: String,
    /// The existing-date decision that applies, if the scan has a date.
    pub decision: String,
    /// The photo's warnings in the preview.
    pub warnings: Vec<String>,
}

/// A photo's own information for the plan, in the preview's order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanPhoto {
    /// The scan folder the photo's files are in, relative to the scans root, with `/`
    /// between folders (`""` for scans directly in the scans root).
    pub source_folder: String,
    pub rotation: Rotation,
    pub back_rotation: Rotation,
    /// The files' own EXIF orientation (1–8), by role.
    pub front_orientation: Option<u16>,
    pub enhanced_orientation: Option<u16>,
    pub back_orientation: Option<u16>,
    /// The capture date already in the scan, if any.
    pub existing: Option<DateTimeValue>,
}

/// The settings the plan uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOptions {
    pub default_time: Time,
    pub creator: String,
    pub copyright: String,
    pub set_file_dates: bool,
    pub write_iptc_iim: bool,
}

/// Why an export cannot start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlanError {
    #[error("The event has {0} error(s) to fix first.")]
    HasErrors(usize),
}

/// The note appended to the description when the event's box is ticked (SPECIFICATION §9).
pub fn accuracy_note(precision: Precision) -> &'static str {
    match precision {
        Precision::Exact => "Date accuracy: date and time",
        Precision::Day => "Date accuracy: day only",
        Precision::Month => "Date accuracy: month only",
        Precision::Year => "Date accuracy: year only",
        Precision::Unknown => "Date accuracy: unknown",
    }
}

/// The description written: the event's, with the accuracy note if ticked.
pub fn full_description(info: &EventInfo, precision: Precision) -> String {
    let description = info.description.trim();
    if !info.date_accuracy_note {
        return description.to_string();
    }
    let note = accuracy_note(precision);
    if description.is_empty() { note.to_string() } else { format!("{description}\n\n{note}") }
}

/// The title: the event name, and "(back)" for a back.
pub fn title(info: &EventInfo, role: Role) -> String {
    let name = info.name.trim();
    if role == Role::Back { format!("{name} (back)") } else { name.to_string() }
}

/// `text` cut to at most `bytes` bytes of UTF-8, on a character boundary.
pub fn cut_to_bytes(text: &str, bytes: usize) -> &str {
    if text.len() <= bytes {
        return text;
    }
    let mut end = bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The IPTC-IIM fields that would be shortened to fit IPTC's limits: "title",
/// "description" or a keyword.
pub fn iptc_shortened(info: &EventInfo, precision: Precision) -> Vec<String> {
    let mut shortened = Vec::new();
    // The back's title is the longest.
    if title(info, Role::Back).len() > IPTC_OBJECT_NAME_BYTES {
        shortened.push("title".to_string());
    }
    if full_description(info, precision).len() > IPTC_CAPTION_BYTES {
        shortened.push("description".to_string());
    }
    for k in &info.keywords {
        if k.len() > IPTC_KEYWORD_BYTES {
            shortened.push(format!("keyword \"{k}\""));
        }
    }
    shortened
}

/// The orientation that shows the file as RGScan shows it: its own orientation with
/// RGScan's rotation on top. EXIF orientations are a mirror (or not) followed by quarter
/// turns clockwise.
pub fn combined_orientation(own: Option<u16>, rotation: Rotation) -> u16 {
    // (mirrored, quarter turns clockwise) for orientations 1–8.
    const PARTS: [(bool, u8); 8] = [
        (false, 0), // 1
        (true, 0),  // 2 mirrored horizontally
        (false, 2), // 3 rotated 180°
        (true, 2),  // 4 mirrored vertically
        (true, 3),  // 5 mirrored, rotated 270° clockwise
        (false, 1), // 6 rotated 90° clockwise
        (true, 1),  // 7 mirrored, rotated 90° clockwise
        (false, 3), // 8 rotated 270° clockwise
    ];
    let own = own.filter(|o| (1..=8).contains(o)).unwrap_or(1);
    let (mirrored, turns) = PARTS[usize::from(own - 1)];
    let turns = (turns + rotation.quarter_turns()) % 4;
    let index = PARTS.iter().position(|&p| p == (mirrored, turns)).expect("all eight are listed");
    index as u16 + 1
}

/// The date and time of a kept existing date, for the file's own dates: a date with no time
/// gets the default time, and a partial date the 1st of its month or year (the maintainer's
/// decision, 2026-12-03).
pub fn kept_date_time(value: &DateTimeValue, default_time: Time) -> DateTime {
    let time = value
        .time
        .and_then(|(h, m, s)| Time::new(h as i8, m as i8, s as i8, 0).ok())
        .unwrap_or(default_time);
    value.date.first_day().to_datetime(time)
}

/// Checks that the event can be exported: no errors (with nothing included, the checks
/// report that as an error).
pub fn check_ready(preview: &EventPreview) -> Result<(), PlanError> {
    match preview.counts().0 {
        0 => Ok(()),
        n => Err(PlanError::HasErrors(n)),
    }
}

/// Works out the plan. `photos` is in the preview's order. The plan is made even while the
/// event has errors (for its fingerprint); [`check_ready`] says whether it may run.
pub fn build_plan(
    preview: &EventPreview,
    info: &EventInfo,
    precision: Precision,
    photos: &[PlanPhoto],
    options: &ExportOptions,
) -> ExportPlan {
    let description = full_description(info, precision);
    let mut files = Vec::new();
    for (pos, dated) in preview.dating.items.iter().enumerate() {
        let Some(seq) = dated.seq else { continue };
        let photo = photos.get(pos).cloned().unwrap_or_default();
        let decision = preview.decisions.get(pos).copied().flatten();
        let kept = photo.existing.is_some() && decision == Some(ExistingDateDecision::Keep);
        let date = dated.date.filter(|_| !kept);
        for d in preview.names.items.get(pos).into_iter().flatten() {
            let mut tags = Vec::new();
            if let Some(date) = date {
                let exif = date.exif();
                for t in &DATE_TAGS[..5] {
                    tags.push(tag(t, exif.clone()));
                }
                tags.push(tag(DATE_TAGS[5], date.xmp_partial()));
            }
            let title = title(info, d.role);
            tags.push(tag("XMP-dc:Title", title.clone()));
            tags.push(tag("XMP-iptcExt:Event", info.name.trim()));
            if !description.is_empty() {
                tags.push(tag("XMP-dc:Description", description.clone()));
                tags.push(tag("EXIF:ImageDescription", description.clone()));
            }
            for k in &info.keywords {
                tags.push(tag("XMP-dc:Subject", k.clone()));
            }
            let place = &info.place;
            for (t, v) in [
                ("XMP-iptcCore:Location", &place.location),
                ("XMP-photoshop:City", &place.city),
                ("XMP-photoshop:State", &place.state),
                ("XMP-photoshop:Country", &place.country),
            ] {
                if !v.trim().is_empty() {
                    tags.push(tag(t, v.trim()));
                }
            }
            tags.push(tag("XMP-iptcExt:DigitalSourceType", DIGITAL_SOURCE_TYPE));
            tags.push(tag("XMP-xmpMM:PreservedFileName", d.source.clone()));
            tags.push(tag("XMP-dc:Source", source_path(&photo.source_folder, &d.source)));
            let (rotation, own) = match d.role {
                Role::Front => (photo.rotation, photo.front_orientation),
                Role::Enhanced => (photo.rotation, photo.enhanced_orientation),
                Role::Back => (photo.back_rotation, photo.back_orientation),
            };
            if !rotation.is_none() {
                tags.push(tag("EXIF:Orientation", combined_orientation(own, rotation).to_string()));
            }
            let (creator, copyright) = (options.creator.trim(), options.copyright.trim());
            if !creator.is_empty() {
                tags.push(tag("XMP-dc:Creator", creator));
                tags.push(tag("EXIF:Artist", creator));
            }
            if !copyright.is_empty() {
                tags.push(tag("XMP-dc:Rights", copyright));
                tags.push(tag("EXIF:Copyright", copyright));
            }
            if options.write_iptc_iim {
                tags.push(tag("IPTC:ObjectName", cut_to_bytes(&title, IPTC_OBJECT_NAME_BYTES)));
                if !description.is_empty() {
                    tags.push(tag(
                        "IPTC:Caption-Abstract",
                        cut_to_bytes(&description, IPTC_CAPTION_BYTES),
                    ));
                }
                for k in &info.keywords {
                    tags.push(tag("IPTC:Keywords", cut_to_bytes(k, IPTC_KEYWORD_BYTES)));
                }
            }
            let file_date = if !options.set_file_dates {
                None
            } else if kept {
                photo.existing.as_ref().map(|e| kept_date_time(e, options.default_time))
            } else {
                date.map(|d| d.when)
            };
            files.push(FilePlan {
                seq,
                role: d.role,
                source: d.source.clone(),
                source_folder: photo.source_folder.clone(),
                final_name: d.name.clone(),
                temp_name: temp_name(&d.name),
                tags,
                unchanged: if date.is_none() { DATE_TAGS.to_vec() } else { Vec::new() },
                file_date,
                notes: FileNotes {
                    assigned: match (date, kept) {
                        (Some(d), _) => d.exif(),
                        (None, true) => "kept: the scan's own date".to_string(),
                        (None, false) => "none (Unknown precision)".to_string(),
                    },
                    rotation: rotation.degrees().to_string(),
                    decision: match (photo.existing.is_some(), decision) {
                        (false, _) => String::new(),
                        (true, Some(ExistingDateDecision::Replace)) => "Replace".into(),
                        (true, Some(ExistingDateDecision::Keep)) => "Keep existing".into(),
                        (true, Some(ExistingDateDecision::Exclude)) => "Exclude".into(),
                        (true, None) => "not chosen".into(),
                    },
                    warnings: preview
                        .issues_of(pos)
                        .filter(|i| i.severity() == crate::validate::Severity::Warning)
                        .map(ToString::to_string)
                        .collect(),
                },
            });
        }
    }
    let folder = preview.names.folder.clone();
    let fingerprint = fingerprint(&folder, &files, options.write_iptc_iim);
    ExportPlan {
        incomplete_folder: format!("{folder}{INCOMPLETE_SUFFIX}"),
        folder,
        files,
        iptc_iim: options.write_iptc_iim,
        precision,
        fingerprint,
    }
}

/// A scan's path relative to the scans root, with `/` between folders, for `XMP-dc:Source`:
/// file names repeat across folders, so the name alone does not trace a photo (the
/// maintainer's decision, 2026-12-05).
pub fn source_path(folder: &str, file: &str) -> String {
    if folder.is_empty() { file.to_string() } else { format!("{folder}/{file}") }
}

/// SHA-256 of the plan's contents, as hex.
fn fingerprint(folder: &str, files: &[FilePlan], iptc_iim: bool) -> String {
    let canonical: Vec<serde_json::Value> = files
        .iter()
        .map(|f| {
            serde_json::json!([
                f.seq,
                format!("{:?}", f.role),
                f.source,
                f.final_name,
                f.tags.iter().map(|t| [t.tag, t.value.as_str()]).collect::<Vec<_>>(),
                f.unchanged,
                f.file_date.map(|d| d.to_string()),
            ])
        })
        .collect();
    let text = serde_json::json!({ "folder": folder, "iptc_iim": iptc_iim, "files": canonical })
        .to_string();
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{noon, parse_date, parse_time};
    use crate::dating::DatingFields;
    use crate::naming::{FrontVersions, NamingItem, Template};
    use crate::preview::{EventInput, PhotoInput, preview};
    use crate::validate::ArchiveState;

    fn options() -> ExportOptions {
        ExportOptions {
            default_time: noon(),
            creator: String::new(),
            copyright: String::new(),
            set_file_dates: false,
            write_iptc_iim: false,
        }
    }

    fn info() -> EventInfo {
        EventInfo { name: "Queensland Holiday".into(), ..EventInfo::default() }
    }

    struct Event {
        dating: DatingFields,
        info: EventInfo,
        inputs: Vec<PhotoInput>,
        photos: Vec<PlanPhoto>,
        options: ExportOptions,
    }

    impl Event {
        /// Two photos at Day precision; the first has a back.
        fn new() -> Self {
            let file = |n: u32, back: bool| NamingItem {
                front: Some(format!("FastFoto_{n:04}.jpg")),
                back: back.then(|| format!("FastFoto_{n:04}_b.jpg")),
                ..NamingItem::default()
            };
            Event {
                dating: DatingFields {
                    precision: Precision::Day,
                    start: Some(parse_date("2009-06-14").unwrap()),
                    ..DatingFields::default()
                },
                info: info(),
                inputs: vec![
                    PhotoInput { files: file(1, true), ..PhotoInput::default() },
                    PhotoInput { files: file(2, false), ..PhotoInput::default() },
                ],
                photos: vec![
                    PlanPhoto {
                        source_folder: "2009-06 Queensland Holiday".into(),
                        ..PlanPhoto::default()
                    };
                    2
                ],
                options: options(),
            }
        }

        fn preview(&self) -> EventPreview {
            let template = Template::default();
            preview(
                &EventInput {
                    name: &self.info.name,
                    dating: &self.dating,
                    default_time: noon(),
                    template: Ok(&template),
                    front_versions: FrontVersions::Both,
                    archive_root: "D:\\Archive",
                    archive: &ArchiveState::default(),
                    iptc_iim: self.options.write_iptc_iim.then_some(&self.info),
                },
                &self.inputs,
            )
        }

        fn plan(&self) -> ExportPlan {
            build_plan(
                &self.preview(),
                &self.info,
                self.dating.precision,
                &self.photos,
                &self.options,
            )
        }
    }

    fn values<'a>(f: &'a FilePlan, name: &str) -> Vec<&'a str> {
        f.tags.iter().filter(|t| t.tag == name).map(|t| t.value.as_str()).collect()
    }

    #[test]
    fn every_file_in_order_with_its_names_and_tags() {
        let mut e = Event::new();
        e.info.description = "At the beach.".into();
        e.info.keywords = vec!["beach".into(), "family".into()];
        e.info.place.city = "Brisbane".into();
        let p = e.plan();
        assert_eq!(check_ready(&e.preview()), Ok(()));
        assert_eq!(p.folder, "2009-06-14 Queensland Holiday");
        assert_eq!(p.incomplete_folder, "2009-06-14 Queensland Holiday.rgscan-incomplete");
        let names: Vec<(&str, &str, Role)> =
            p.files.iter().map(|f| (f.source.as_str(), f.final_name.as_str(), f.role)).collect();
        assert_eq!(
            names,
            [
                ("FastFoto_0001.jpg", "2009-06-14 Queensland Holiday 0001.jpg", Role::Front),
                ("FastFoto_0001_b.jpg", "2009-06-14 Queensland Holiday 0001_back.jpg", Role::Back),
                ("FastFoto_0002.jpg", "2009-06-14 Queensland Holiday 0002.jpg", Role::Front),
            ]
        );
        assert_eq!(p.files[1].temp_name, "2009-06-14 Queensland Holiday 0001_back.rgscan-tmp.jpg");
        let back = &p.files[1];
        assert_eq!(values(back, "EXIF:DateTimeOriginal"), ["2009:06:14 12:00:00"]);
        assert_eq!(values(back, "XMP-photoshop:DateCreated"), ["2009-06-14T12:00:00"]);
        assert_eq!(values(back, "XMP-dc:Title"), ["Queensland Holiday (back)"]);
        assert_eq!(values(back, "XMP-iptcExt:Event"), ["Queensland Holiday"]);
        assert_eq!(values(back, "XMP-dc:Description"), ["At the beach."]);
        assert_eq!(values(back, "EXIF:ImageDescription"), ["At the beach."]);
        assert_eq!(values(back, "XMP-dc:Subject"), ["beach", "family"]);
        assert_eq!(values(back, "XMP-photoshop:City"), ["Brisbane"]);
        assert_eq!(values(back, "XMP-photoshop:State"), Vec::<&str>::new(), "only if entered");
        assert_eq!(values(back, "XMP-iptcExt:DigitalSourceType"), [DIGITAL_SOURCE_TYPE]);
        assert_eq!(values(back, "XMP-xmpMM:PreservedFileName"), ["FastFoto_0001_b.jpg"]);
        // The maintainer's decision (2026-12-05): the path in the scans root, as names repeat.
        assert_eq!(
            values(back, "XMP-dc:Source"),
            ["2009-06 Queensland Holiday/FastFoto_0001_b.jpg"]
        );
        assert_eq!(back.source_folder, "2009-06 Queensland Holiday");
        assert_eq!(source_path("", "FastFoto_0001.jpg"), "FastFoto_0001.jpg", "loose scans");
        assert_eq!(source_path("Box 1/2009-06", "a.jpg"), "Box 1/2009-06/a.jpg");
        assert_eq!(values(back, "EXIF:Orientation"), Vec::<&str>::new(), "not rotated");
        assert_eq!(values(back, "XMP-dc:Creator"), Vec::<&str>::new());
        assert!(back.unchanged.is_empty());
        assert_eq!(back.file_date, None);
        assert_eq!(values(&p.files[2], "EXIF:CreateDate"), ["2009:06:14 12:01:00"]);
        assert_eq!(values(&p.files[0], "XMP-dc:Title"), ["Queensland Holiday"]);
    }

    #[test]
    fn dates_at_every_precision() {
        let cases = [
            (
                Precision::Exact,
                Some("2009-06-14"),
                Some("2009:06:14 14:30:00"),
                Some("2009-06-14T14:30:00"),
            ),
            (
                Precision::Day,
                Some("2009-06-14"),
                Some("2009:06:14 12:00:00"),
                Some("2009-06-14T12:00:00"),
            ),
            (Precision::Month, Some("2009-06"), Some("2009:06:01 12:00:00"), Some("2009-06")),
            (Precision::Year, Some("2009"), Some("2009:01:01 12:00:00"), Some("2009")),
            (Precision::Unknown, None, None, None),
        ];
        for (precision, start, exif, partial) in cases {
            let mut e = Event::new();
            e.dating.precision = precision;
            e.dating.start = start.map(|s| parse_date(s).unwrap());
            e.dating.start_time = Some(parse_time("14:30").unwrap());
            e.options.set_file_dates = true;
            let p = e.plan();
            let f = &p.files[0];
            for t in &DATE_TAGS[..5] {
                assert_eq!(values(f, t).first().copied(), exif, "{precision:?} {t}");
            }
            assert_eq!(values(f, DATE_TAGS[5]).first().copied(), partial, "{precision:?}");
            if precision == Precision::Unknown {
                assert_eq!(f.unchanged, DATE_TAGS, "dates left as they are");
                assert_eq!(f.file_date, None);
                assert!(p.folder.starts_with("Undated"));
            } else {
                assert!(f.unchanged.is_empty());
                assert_eq!(
                    f.file_date.map(|d| d.strftime("%Y:%m:%d %H:%M:%S").to_string()).as_deref(),
                    exif
                );
            }
        }
    }

    /// The maintainer's decisions (2026-12-03): Keep existing writes no date tags at all,
    /// and with "set file dates" the file dates use the kept date; everything else is
    /// written as usual.
    #[test]
    fn keep_existing_writes_no_dates_and_its_file_dates_are_the_kept_date() {
        let mut e = Event::new();
        let existing = DateTimeValue::parse("2009:06:20 15:30:00+10:00").unwrap();
        e.inputs[1].existing = Some(existing.date);
        e.inputs[1].decision = Some(ExistingDateDecision::Keep);
        e.photos[1].existing = Some(existing);
        e.options.set_file_dates = true;
        let p = e.plan();
        let kept = &p.files[2];
        assert!(kept.tags.iter().all(|t| !DATE_TAGS.contains(&t.tag)), "{:?}", kept.tags);
        assert_eq!(kept.unchanged, DATE_TAGS);
        assert_eq!(kept.file_date.unwrap().to_string(), "2009-06-20T15:30:00");
        assert_eq!(values(kept, "XMP-dc:Title"), ["Queensland Holiday"]);
        assert_eq!(kept.final_name, "2009-06-14 Queensland Holiday 0002.jpg", "calculated date");
        // The other photos are dated as usual.
        assert_eq!(values(&p.files[0], "EXIF:DateTimeOriginal"), ["2009:06:14 12:00:00"]);
        // Replace writes the calculated date.
        e.inputs[1].decision = Some(ExistingDateDecision::Replace);
        assert_eq!(values(&e.plan().files[2], "EXIF:DateTimeOriginal"), ["2009:06:14 12:01:00"]);
    }

    /// The maintainer's decision (2026-12-03): a partial kept date gives the 1st of its
    /// period at the default time; a date with no time, the default time.
    #[test]
    fn kept_dates_for_file_dates() {
        let at =
            |raw: &str| kept_date_time(&DateTimeValue::parse(raw).unwrap(), noon()).to_string();
        assert_eq!(at("2009"), "2009-01-01T12:00:00");
        assert_eq!(at("2009:06"), "2009-06-01T12:00:00");
        assert_eq!(at("2009:06:20"), "2009-06-20T12:00:00");
        assert_eq!(at("2009:06:20 07:05:09"), "2009-06-20T07:05:09");
    }

    #[test]
    fn orientation_is_written_only_when_rotated_and_combines_with_the_files_own() {
        let mut e = Event::new();
        e.photos[0].rotation = Rotation::from_quarter_turns(1);
        e.photos[0].front_orientation = Some(6);
        e.photos[0].back_rotation = Rotation::from_quarter_turns(-1);
        let p = e.plan();
        assert_eq!(values(&p.files[0], "EXIF:Orientation"), ["3"], "90° + 90° = 180°");
        assert_eq!(values(&p.files[1], "EXIF:Orientation"), ["8"], "the back's own rotation");
        assert_eq!(values(&p.files[2], "EXIF:Orientation"), Vec::<&str>::new());
    }

    #[test]
    fn orientations_combine_like_the_preview() {
        let r = Rotation::from_quarter_turns;
        // Turning four times returns to the start, for every orientation.
        for own in 1..=8 {
            let mut o = own;
            for _ in 0..4 {
                o = combined_orientation(Some(o), r(1));
            }
            assert_eq!(o, own);
        }
        assert_eq!(combined_orientation(None, r(1)), 6);
        assert_eq!(combined_orientation(Some(1), r(2)), 3);
        assert_eq!(combined_orientation(Some(1), r(3)), 8);
        assert_eq!(combined_orientation(Some(8), r(1)), 1);
        assert_eq!(combined_orientation(Some(2), r(1)), 7, "mirrored stays mirrored");
        assert_eq!(combined_orientation(Some(5), r(1)), 2);
        assert_eq!(combined_orientation(Some(0), r(0)), 1, "an invalid value counts as 1");
    }

    #[test]
    fn creator_copyright_and_the_accuracy_note() {
        let mut e = Event::new();
        e.dating.precision = Precision::Month;
        e.dating.start = Some(parse_date("2009-06").unwrap());
        e.info.description = "Line one\nLine two".into();
        e.info.date_accuracy_note = true;
        e.options.creator = " A. Person ".into();
        e.options.copyright = "© the family".into();
        let f = &e.plan().files[0];
        assert_eq!(
            values(f, "XMP-dc:Description"),
            ["Line one\nLine two\n\nDate accuracy: month only"]
        );
        assert_eq!(values(f, "XMP-dc:Creator"), ["A. Person"]);
        assert_eq!(values(f, "EXIF:Artist"), ["A. Person"]);
        assert_eq!(values(f, "XMP-dc:Rights"), ["© the family"]);
        assert_eq!(values(f, "EXIF:Copyright"), ["© the family"]);
        // The note alone, with no description.
        e.info.description.clear();
        assert_eq!(values(&e.plan().files[0], "XMP-dc:Description"), ["Date accuracy: month only"]);
    }

    #[test]
    fn iptc_iim_is_written_only_when_chosen_and_cut_to_its_limits() {
        let mut e = Event::new();
        e.info.keywords = vec!["é".repeat(40), "beach".into()];
        e.info.description = "x".repeat(2100);
        assert!(e.plan().files[0].tags.iter().all(|t| !t.tag.starts_with("IPTC:")));
        e.options.write_iptc_iim = true;
        let p = e.plan();
        assert!(p.iptc_iim);
        let f = &p.files[1];
        assert_eq!(values(f, "IPTC:ObjectName"), ["Queensland Holiday (back)"]);
        let keywords = values(f, "IPTC:Keywords");
        assert_eq!(keywords, ["é".repeat(32), "beach".to_string()], "64 bytes, whole characters");
        assert_eq!(values(f, "IPTC:Caption-Abstract")[0].len(), 2000);
        assert_eq!(values(f, "XMP-dc:Description")[0].len(), 2100, "XMP has no limit");
        assert_eq!(
            iptc_shortened(&e.info, Precision::Day),
            ["description".to_string(), format!("keyword \"{}\"", "é".repeat(40))]
        );
        // And the preview warns about it.
        let issues = e.preview().issues;
        assert!(issues.iter().any(|i| matches!(i, crate::validate::Issue::IptcShortened { .. })));
    }

    #[test]
    fn excluded_photos_are_not_in_the_plan() {
        let mut e = Event::new();
        e.inputs[0].excluded = true;
        let p = e.plan();
        assert_eq!(p.files.len(), 1);
        assert_eq!((p.files[0].seq, p.files[0].source.as_str()), (1, "FastFoto_0002.jpg"));
        e.inputs[1].excluded = true;
        assert_eq!(check_ready(&e.preview()), Err(PlanError::HasErrors(1)));
        assert_eq!(e.preview().issues, [crate::validate::Issue::NothingIncluded]);
    }

    #[test]
    fn errors_stop_the_export() {
        let mut e = Event::new();
        e.inputs[0].existing = Some(parse_date("1990").unwrap());
        assert_eq!(check_ready(&e.preview()), Err(PlanError::HasErrors(1)));
    }

    /// A photo whose files are missing keeps its place (Phase 2), but cannot be exported:
    /// an error until it is excluded or its files come back.
    #[test]
    fn missing_files_stop_the_export() {
        let mut e = Event::new();
        e.inputs[1].files = NamingItem::default();
        let issues = e.preview().issues;
        assert_eq!(issues, [crate::validate::Issue::FilesMissing { item: 1 }]);
        assert_eq!(check_ready(&e.preview()), Err(PlanError::HasErrors(1)));
        e.inputs[1].excluded = true;
        assert_eq!(check_ready(&e.preview()), Ok(()));
    }

    #[test]
    fn the_fingerprint_changes_with_any_change_to_what_is_written() {
        let e = Event::new();
        let base = e.plan().fingerprint;
        assert_eq!(base.len(), 64);
        assert_eq!(e.plan().fingerprint, base, "the same plan, the same fingerprint");
        let changed = |f: &dyn Fn(&mut Event)| {
            let mut e = Event::new();
            f(&mut e);
            e.plan().fingerprint
        };
        assert_ne!(changed(&|e| e.info.keywords.push("x".into())), base);
        assert_ne!(changed(&|e| e.photos[1].rotation = Rotation::from_quarter_turns(2)), base);
        assert_ne!(changed(&|e| e.options.set_file_dates = true), base);
        assert_ne!(changed(&|e| e.options.write_iptc_iim = true), base);
        assert_ne!(changed(&|e| e.dating.start = Some(parse_date("2009-06-15").unwrap())), base);
        assert_ne!(changed(&|e| e.inputs.swap(0, 1)), base);
    }

    #[test]
    fn cutting_keeps_whole_characters() {
        assert_eq!(cut_to_bytes("abc", 5), "abc");
        assert_eq!(cut_to_bytes("abcdef", 3), "abc");
        assert_eq!(cut_to_bytes("aé", 2), "a", "é is two bytes");
        assert_eq!(cut_to_bytes("", 0), "");
    }
}
