// SPDX-License-Identifier: GPL-3.0-or-later
//! Archive file and folder names (SPECIFICATION §5.2, §8).
//!
//! - The template is made of text and the tokens `{date}`, `{time}`, `{event}`, `{seq}`,
//!   `{suffix}` and `{ext}`. It must contain `{seq}` and `{suffix}` (the maintainer's
//!   decision, 2026-12-02), so photos, backs and enhanced copies never share a name, and must
//!   end in `.{ext}`, so every file keeps its extension.
//! - Names are cleaned as in §8.2: characters Windows does not allow are removed (`/` and `:`
//!   become `-`), spaces are collapsed, trailing spaces and dots are trimmed, and reserved
//!   names (`CON`, `NUL`, `COM1` …) get a `_` added.
//! - A file name is at most 180 characters: the event name is shortened, the same for the
//!   whole event, with a warning. A full path over 250 characters gets a warning.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::dates::{PartialDate, Precision};
use crate::dating::ItemDate;
use crate::model::Role;

/// SPECIFICATION §8.1.
pub const DEFAULT_TEMPLATE: &str = "{date} {event} {seq}{suffix}.{ext}";
/// The longest file (or folder) name, in characters.
pub const MAX_NAME_CHARS: usize = 180;
/// Longer paths get a warning (some programs, and Windows without long-path support, cannot
/// open them), counted in UTF-16 units as Windows counts them.
pub const PATH_WARNING_UNITS: usize = 250;
/// The longest path the system allows, and the unit it is counted in: UTF-16 units on
/// Windows (with long-path support, which RGScan and the bundled ExifTool use: confirmed with
/// ExifTool 13.64, 2026-12-03), bytes elsewhere (`PATH_MAX`).
#[cfg(windows)]
pub const PATH_LIMIT: usize = 32_760;
#[cfg(target_os = "macos")]
pub const PATH_LIMIT: usize = 1023;
#[cfg(not(any(windows, target_os = "macos")))]
pub const PATH_LIMIT: usize = 4095;
/// The export writes into `<event folder>` plus this, and renames it to the event folder
/// once every file is verified (the maintainer's decision, 2026-12-03).
pub const INCOMPLETE_SUFFIX: &str = ".rgscan-incomplete";
/// Temporary files are `<final name without extension>` plus this, plus `.<ext>`.
pub const TEMP_MARK: &str = ".rgscan-tmp";

/// The temporary name a file is written under before it is verified.
pub fn temp_name(final_name: &str) -> String {
    match final_name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}{TEMP_MARK}.{ext}"),
        None => format!("{final_name}{TEMP_MARK}"),
    }
}

/// The length of a path as the system limits it: UTF-16 units on Windows, bytes elsewhere.
fn system_length(path_units: usize, path_bytes: usize) -> usize {
    if cfg!(windows) { path_units } else { path_bytes }
}
/// `{date}` at Unknown precision.
pub const UNDATED: &str = "Undated";

/// Characters a file name cannot contain on Windows, besides control characters.
const NOT_ALLOWED: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Token {
    Date,
    Time,
    Event,
    Seq,
    Suffix,
    Ext,
}

impl Token {
    const ALL: [(Token, &'static str); 6] = [
        (Token::Date, "date"),
        (Token::Time, "time"),
        (Token::Event, "event"),
        (Token::Seq, "seq"),
        (Token::Suffix, "suffix"),
        (Token::Ext, "ext"),
    ];

    fn name(self) -> &'static str {
        Token::ALL.iter().find(|(t, _)| *t == self).map(|(_, n)| *n).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Token(Token),
}

/// Why a template was refused. The messages are shown as the user types.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error(
        "{{{0}}} is not a token. The tokens are {{date}}, {{time}}, {{event}}, {{seq}}, {{suffix}} and {{ext}}."
    )]
    UnknownToken(String),
    #[error("A {{ has no closing }}.")]
    Unclosed,
    #[error("A }} has no opening {{.")]
    StrayBrace,
    #[error("The template must contain {{{0}}}, so no two files get the same name.")]
    Missing(&'static str),
    #[error("The template must end in .{{ext}}, so every file keeps its extension.")]
    NoExtension,
    #[error("A file name cannot contain {0}.")]
    NotAllowed(char),
}

/// A checked filename template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Everything before the final `.{ext}`.
    stem: Vec<Part>,
}

impl Template {
    pub fn parse(text: &str) -> Result<Self, TemplateError> {
        let mut parts = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('{') {
                let end = after.find('}').ok_or(TemplateError::Unclosed)?;
                let name = &after[..end];
                if name.contains('{') {
                    return Err(TemplateError::Unclosed);
                }
                let token = Token::ALL
                    .iter()
                    .find(|(_, n)| *n == name)
                    .map(|(t, _)| *t)
                    .ok_or_else(|| TemplateError::UnknownToken(name.to_string()))?;
                parts.push(Part::Token(token));
                rest = &after[end + 1..];
            } else {
                let end = rest.find('{').unwrap_or(rest.len());
                let literal = &rest[..end];
                if literal.contains('}') {
                    return Err(TemplateError::StrayBrace);
                }
                if let Some(c) = literal.chars().find(|c| NOT_ALLOWED.contains(c) || c.is_control())
                {
                    return Err(TemplateError::NotAllowed(c));
                }
                parts.push(Part::Text(literal.to_string()));
                rest = &rest[end..];
            }
        }
        for required in [Token::Seq, Token::Suffix] {
            if !parts.contains(&Part::Token(required)) {
                return Err(TemplateError::Missing(required.name()));
            }
        }
        // `.{ext}` at the end, and nowhere else.
        let ends_with_ext = matches!(
            parts.as_slice(),
            [.., Part::Text(t), Part::Token(Token::Ext)] if t.ends_with('.')
        );
        let ext_count = parts.iter().filter(|p| **p == Part::Token(Token::Ext)).count();
        if !ends_with_ext || ext_count != 1 {
            return Err(TemplateError::NoExtension);
        }
        parts.pop();
        if let Some(Part::Text(t)) = parts.last_mut() {
            t.pop();
        }
        Ok(Self { stem: parts })
    }

    /// The file name for these values: the stem cleaned (§8.2), then the extension.
    fn render(&self, values: &Values) -> String {
        let mut stem = String::new();
        for part in &self.stem {
            match part {
                Part::Text(t) => stem.push_str(t),
                Part::Token(Token::Date) => stem.push_str(&values.date),
                Part::Token(Token::Time) => stem.push_str(&values.time),
                Part::Token(Token::Event) => stem.push_str(&values.event),
                Part::Token(Token::Seq) => stem.push_str(&format!("{:04}", values.seq)),
                Part::Token(Token::Suffix) => stem.push_str(values.suffix),
                Part::Token(Token::Ext) => {}
            }
        }
        format!("{}.{}", not_reserved(clean(&stem)), values.ext)
    }
}

impl Default for Template {
    fn default() -> Self {
        Template::parse(DEFAULT_TEMPLATE).expect("the default template is valid")
    }
}

impl fmt::Display for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in &self.stem {
            match part {
                Part::Text(t) => f.write_str(t)?,
                Part::Token(t) => write!(f, "{{{}}}", t.name())?,
            }
        }
        f.write_str(".{ext}")
    }
}

struct Values<'a> {
    date: String,
    time: String,
    event: String,
    seq: u32,
    suffix: &'a str,
    ext: String,
}

/// Collapses runs of spaces, and trims spaces at both ends and dots at the end.
fn clean(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.trim_end_matches(['.', ' ']).to_string()
}

/// Removes what a Windows file name cannot contain (§8.2): `/` and `:` become `-`, tabs and
/// line breaks become spaces, and `< > " \ | ? *` and other control characters are removed.
/// Apostrophes, brackets, accents and other letters are kept. Spaces are collapsed and
/// trailing spaces and dots trimmed.
pub fn sanitise(text: &str) -> String {
    let mapped: String = text
        .chars()
        .filter_map(|c| match c {
            '/' | ':' => Some('-'),
            c if c.is_whitespace() => Some(' '),
            c if NOT_ALLOWED.contains(&c) || c.is_control() => None,
            c => Some(c),
        })
        .collect();
    clean(&mapped)
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// True if Windows reserves the name, whatever its case and extension (`con`, `NUL.txt`).
pub fn is_reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default().trim_end();
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(base))
}

/// A `_` is added to a reserved name.
fn not_reserved(name: String) -> String {
    if is_reserved(&name) { format!("{name}_") } else { name }
}

/// Which front versions are archived (SPECIFICATION §5.2). Saved by name (`"Both"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FrontVersions {
    /// Original → `…0001.jpg`, enhanced → `…0001_enhanced.jpg`.
    #[default]
    Both,
    OriginalOnly,
    /// The enhanced copy as `…0001.jpg` if there is one, otherwise the original.
    EnhancedIfPresent,
}

/// One photo's source files, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NamingItem {
    pub front: Option<String>,
    pub enhanced: Option<String>,
    pub back: Option<String>,
}

/// One file to export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub role: Role,
    pub source: String,
    pub name: String,
}

/// What the event's archive files are called.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EventNames {
    /// The archive event folder, `{date} {event}`.
    pub folder: String,
    /// One list per photo, in order; empty for excluded photos.
    pub items: Vec<Vec<Destination>>,
    /// The event name as used in the names: shortened if needed.
    pub event: String,
    /// True if the event name was shortened to keep names within [`MAX_NAME_CHARS`].
    pub shortened: bool,
    /// Destinations whose longest path during export (in the incomplete folder, under the
    /// temporary name) is over [`PATH_WARNING_UNITS`]: (photo index, name).
    pub long_paths: Vec<(usize, String)>,
    /// Destinations whose longest path during export is over [`PATH_LIMIT`]: export is
    /// impossible.
    pub too_long_paths: Vec<(usize, String)>,
}

/// The settings that name an event's files.
#[derive(Debug, Clone)]
pub struct Naming<'a> {
    pub template: &'a Template,
    pub event_name: &'a str,
    pub precision: Precision,
    pub start: Option<PartialDate>,
    pub front_versions: FrontVersions,
    /// The archive root, as a path string, for the length warning.
    pub archive_root: &'a str,
}

/// The source extension, lower case (§5).
fn extension(source: &str) -> String {
    source.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

/// The files exported for a photo, with their suffixes (§5.2). An enhanced copy with no
/// original is never dropped (the maintainer's decision, 2026-12-03): under "Enhanced if
/// present" it is the main photo and gets the plain name; under "Both" and "Original only" it
/// keeps `_enhanced`.
fn files_of(item: &NamingItem, policy: FrontVersions) -> Vec<(Role, &str, &'static str)> {
    let mut files = Vec::new();
    match (&item.front, &item.enhanced, policy) {
        (Some(f), Some(e), FrontVersions::Both) => {
            files.push((Role::Front, f.as_str(), ""));
            files.push((Role::Enhanced, e.as_str(), "_enhanced"));
        }
        (Some(_), Some(e), FrontVersions::EnhancedIfPresent) => {
            files.push((Role::Enhanced, e.as_str(), ""));
        }
        (Some(f), _, _) => files.push((Role::Front, f.as_str(), "")),
        (None, Some(e), FrontVersions::EnhancedIfPresent) => {
            files.push((Role::Enhanced, e.as_str(), ""));
        }
        (None, Some(e), _) => files.push((Role::Enhanced, e.as_str(), "_enhanced")),
        (None, None, _) => {}
    }
    if let Some(b) = &item.back {
        files.push((Role::Back, b.as_str(), "_back"));
    }
    files
}

/// `{date}` for the folder or a photo: the date at the precision, or `Undated`.
fn date_text(precision: Precision, date: Option<String>) -> String {
    match (precision, date) {
        (Precision::Unknown, _) | (_, None) => UNDATED.to_string(),
        (_, Some(d)) => d,
    }
}

/// Names the event's folder and files. `dates` is the dating result, in the same order as
/// `items`.
pub fn name_event(naming: &Naming, items: &[NamingItem], dates: &[ItemDate]) -> EventNames {
    let full = sanitise(naming.event_name);
    let mut event: Vec<char> = full.chars().collect();
    loop {
        let name: String = clean(&event.iter().collect::<String>());
        let names = name_with(naming, &name, items, dates);
        let longest = std::iter::once(&names.folder)
            .chain(names.items.iter().flatten().map(|d| &d.name))
            .map(|n| n.chars().count())
            .max()
            .unwrap_or(0);
        if longest <= MAX_NAME_CHARS || event.is_empty() {
            return EventNames { shortened: name != full, ..names };
        }
        let cut = (longest - MAX_NAME_CHARS).min(event.len());
        event.truncate(event.len() - cut);
    }
}

fn name_with(naming: &Naming, event: &str, items: &[NamingItem], dates: &[ItemDate]) -> EventNames {
    let folder_date = date_text(naming.precision, naming.start.map(|s| s.to_string()));
    let folder = not_reserved(clean(&format!("{folder_date} {event}")));
    let root = naming.archive_root.trim_end_matches(['\\', '/']);
    let mut long_paths = Vec::new();
    let mut too_long_paths = Vec::new();
    let mut out = Vec::with_capacity(items.len());
    for (i, (item, date)) in items.iter().zip(dates).enumerate() {
        let Some(seq) = date.seq else {
            out.push(Vec::new());
            continue;
        };
        let assigned = date.date.filter(|_| naming.precision != Precision::Unknown);
        let mut files = Vec::new();
        for (role, source, suffix) in files_of(item, naming.front_versions) {
            let values = Values {
                date: date_text(naming.precision, assigned.map(|a| a.date_text())),
                time: assigned.map(|a| a.time_text()).unwrap_or_default(),
                event: event.to_string(),
                seq,
                suffix,
                ext: extension(source),
            };
            let name = naming.template.render(&values);
            // The longest path used: the temporary name in the incomplete folder.
            let longest = format!("{root}/{folder}{INCOMPLETE_SUFFIX}/{}", temp_name(&name));
            let units = longest.encode_utf16().count();
            if system_length(units, longest.len()) > PATH_LIMIT {
                too_long_paths.push((i, name.clone()));
            } else if units > PATH_WARNING_UNITS {
                long_paths.push((i, name.clone()));
            }
            files.push(Destination { role, source: source.to_string(), name });
        }
        out.push(files);
    }
    EventNames {
        folder,
        items: out,
        event: event.to_string(),
        shortened: false,
        long_paths,
        too_long_paths,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{Interval, noon, parse_date};
    use crate::dating::{Anchor, DatingItem, EventDating, calculate};

    fn photo(front: &str) -> NamingItem {
        NamingItem { front: Some(front.into()), ..NamingItem::default() }
    }

    fn full(front: &str, enhanced: &str, back: &str) -> NamingItem {
        NamingItem {
            front: Some(front.into()),
            enhanced: Some(enhanced.into()),
            back: Some(back.into()),
        }
    }

    fn dated(precision: Precision, start: &str, items: &[DatingItem]) -> Vec<ItemDate> {
        let event = EventDating {
            precision,
            start: (!start.is_empty()).then(|| parse_date(start).unwrap()),
            start_time: None,
            interval: Interval::default(),
            default_time: noon(),
        };
        calculate(&event, items).items
    }

    fn all_included(n: usize) -> Vec<DatingItem> {
        vec![DatingItem { included: true, anchor: None }; n]
    }

    fn naming<'a>(
        t: &'a Template,
        event: &'a str,
        precision: Precision,
        start: &str,
    ) -> Naming<'a> {
        Naming {
            template: t,
            event_name: event,
            precision,
            start: (!start.is_empty()).then(|| parse_date(start).unwrap()),
            front_versions: FrontVersions::Both,
            archive_root: "D:\\Photo Archive\\02 Archive",
        }
    }

    fn names(e: &EventNames) -> Vec<&str> {
        e.items.iter().flatten().map(|d| d.name.as_str()).collect()
    }

    #[test]
    fn the_spec_examples() {
        let t = Template::default();
        let items = [full("FastFoto_0001.jpg", "FastFoto_0001_a.jpg", "FastFoto_0001_b.jpg")];
        let n = naming(&t, "Emma 5th Birthday", Precision::Day, "2010-08-21");
        let e = name_event(&n, &items, &dated(Precision::Day, "2010-08-21", &all_included(1)));
        assert_eq!(e.folder, "2010-08-21 Emma 5th Birthday");
        assert_eq!(
            names(&e),
            [
                "2010-08-21 Emma 5th Birthday 0001.jpg",
                "2010-08-21 Emma 5th Birthday 0001_enhanced.jpg",
                "2010-08-21 Emma 5th Birthday 0001_back.jpg"
            ]
        );
        assert_eq!(
            e.items[0].iter().map(|d| (d.role, d.source.as_str())).collect::<Vec<_>>(),
            [
                (Role::Front, "FastFoto_0001.jpg"),
                (Role::Enhanced, "FastFoto_0001_a.jpg"),
                (Role::Back, "FastFoto_0001_b.jpg")
            ]
        );

        let items: Vec<NamingItem> = (1..=42).map(|i| photo(&format!("F_{i}.jpg"))).collect();
        let n = naming(&t, "Queensland Holiday", Precision::Month, "2009-06");
        let e = name_event(&n, &items, &dated(Precision::Month, "2009-06", &all_included(42)));
        assert_eq!(e.folder, "2009-06 Queensland Holiday");
        assert_eq!(names(&e)[41], "2009-06 Queensland Holiday 0042.jpg");

        let n = naming(&t, "Christmas", Precision::Year, "1987");
        let e = name_event(&n, &items[..1], &dated(Precision::Year, "1987", &all_included(1)));
        assert_eq!(
            (e.folder.as_str(), names(&e)[0]),
            ("1987 Christmas", "1987 Christmas 0001.jpg")
        );

        let n = naming(&t, "Grandma's 80th", Precision::Unknown, "");
        let e = name_event(&n, &items[..7], &dated(Precision::Unknown, "", &all_included(7)));
        assert_eq!(e.folder, "Undated Grandma's 80th");
        assert_eq!(names(&e)[6], "Undated Grandma's 80th 0007.jpg");
    }

    #[test]
    fn each_photo_uses_its_own_anchored_date() {
        let t = Template::default();
        let mut d = all_included(3);
        d[2].anchor =
            Some(Anchor { date: parse_date("2009-06-16").unwrap().first_day(), time: None });
        let items: Vec<NamingItem> = (1..=3).map(|i| photo(&format!("F_{i}.jpg"))).collect();
        let n = naming(&t, "Queensland Holiday", Precision::Day, "2009-06-14");
        let e = name_event(&n, &items, &dated(Precision::Day, "2009-06-14", &d));
        assert_eq!(e.folder, "2009-06-14 Queensland Holiday", "the folder uses the start date");
        assert_eq!(names(&e)[2], "2009-06-16 Queensland Holiday 0003.jpg");
    }

    #[test]
    fn excluded_photos_get_no_files_and_the_numbers_close_up() {
        let t = Template::default();
        let mut d = all_included(3);
        d[1].included = false;
        let items: Vec<NamingItem> = (1..=3).map(|i| photo(&format!("F_{i}.JPG"))).collect();
        let e = name_event(
            &naming(&t, "Beach", Precision::Year, "2012"),
            &items,
            &dated(Precision::Year, "2012", &d),
        );
        assert!(e.items[1].is_empty());
        assert_eq!(
            names(&e),
            ["2012 Beach 0001.jpg", "2012 Beach 0002.jpg"],
            "extension in lower case"
        );
    }

    #[test]
    fn the_time_token() {
        let t = Template::parse("{date} {time} {event} {seq}{suffix}.{ext}").unwrap();
        let items = [photo("a.jpg"), photo("b.jpeg")];
        let e = name_event(
            &naming(&t, "Trip", Precision::Day, "2009-06-14"),
            &items,
            &dated(Precision::Day, "2009-06-14", &all_included(2)),
        );
        assert_eq!(names(&e), ["2009-06-14 1200 Trip 0001.jpg", "2009-06-14 1201 Trip 0002.jpeg"]);
        // Undated: no time, and no double space.
        let e = name_event(
            &naming(&t, "Trip", Precision::Unknown, ""),
            &items,
            &dated(Precision::Unknown, "", &all_included(2)),
        );
        assert_eq!(names(&e)[0], "Undated Trip 0001.jpg");
    }

    #[test]
    fn front_version_policies() {
        let t = Template::default();
        let items = [
            full("1.jpg", "1_a.jpg", "1_b.jpg"),
            photo("2.jpg"),
            NamingItem { enhanced: Some("3_a.jpg".into()), ..NamingItem::default() },
            NamingItem { back: Some("4_b.tif".into()), ..NamingItem::default() },
        ];
        let d = dated(Precision::Year, "1987", &all_included(4));
        let run = |policy| {
            let mut n = naming(&t, "X", Precision::Year, "1987");
            n.front_versions = policy;
            name_event(&n, &items, &d)
                .items
                .iter()
                .map(|files| {
                    files.iter().map(|f| format!("{}>{}", f.source, f.name)).collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            run(FrontVersions::Both),
            [
                vec![
                    "1.jpg>1987 X 0001.jpg",
                    "1_a.jpg>1987 X 0001_enhanced.jpg",
                    "1_b.jpg>1987 X 0001_back.jpg"
                ],
                vec!["2.jpg>1987 X 0002.jpg"],
                vec!["3_a.jpg>1987 X 0003_enhanced.jpg"],
                vec!["4_b.tif>1987 X 0004_back.tif"],
            ]
        );
        assert_eq!(
            run(FrontVersions::OriginalOnly)[0],
            ["1.jpg>1987 X 0001.jpg", "1_b.jpg>1987 X 0001_back.jpg"]
        );
        assert_eq!(
            run(FrontVersions::EnhancedIfPresent)[0],
            ["1_a.jpg>1987 X 0001.jpg", "1_b.jpg>1987 X 0001_back.jpg"]
        );
        assert_eq!(run(FrontVersions::EnhancedIfPresent)[1], ["2.jpg>1987 X 0002.jpg"]);
    }

    #[test]
    fn an_enhanced_copy_with_no_original_is_never_dropped() {
        let t = Template::default();
        let items = [NamingItem {
            enhanced: Some("3_a.jpg".into()),
            back: Some("3_b.jpg".into()),
            ..NamingItem::default()
        }];
        let d = dated(Precision::Year, "1987", &all_included(1));
        let run = |policy| {
            let mut n = naming(&t, "X", Precision::Year, "1987");
            n.front_versions = policy;
            name_event(&n, &items, &d).items[0]
                .iter()
                .map(|f| (f.role, format!("{}>{}", f.source, f.name)))
                .collect::<Vec<_>>()
        };
        let expect = |enhanced: &str| {
            vec![
                (Role::Enhanced, format!("3_a.jpg>{enhanced}")),
                (Role::Back, "3_b.jpg>1987 X 0001_back.jpg".to_string()),
            ]
        };
        assert_eq!(run(FrontVersions::Both), expect("1987 X 0001_enhanced.jpg"));
        assert_eq!(run(FrontVersions::OriginalOnly), expect("1987 X 0001_enhanced.jpg"));
        // The main photo under this policy: the plain name.
        assert_eq!(run(FrontVersions::EnhancedIfPresent), expect("1987 X 0001.jpg"));
    }

    #[test]
    fn templates_that_are_refused() {
        let err = |t: &str| Template::parse(t).unwrap_err();
        assert_eq!(err("{date} {event}{suffix}.{ext}"), TemplateError::Missing("seq"));
        assert_eq!(err("{date} {event} {seq}.{ext}"), TemplateError::Missing("suffix"));
        assert_eq!(err("{date} {event} {seq}{suffix}"), TemplateError::NoExtension);
        assert_eq!(err("{date} {event} {seq}{suffix}{ext}"), TemplateError::NoExtension);
        assert_eq!(err("{ext} {seq}{suffix}.{ext}"), TemplateError::NoExtension);
        assert_eq!(
            err("{date} {name} {seq}{suffix}.{ext}"),
            TemplateError::UnknownToken("name".into())
        );
        assert_eq!(err("{date {seq}{suffix}.{ext}"), TemplateError::Unclosed);
        assert_eq!(err("{date} {seq}{suffix}.{ext"), TemplateError::Unclosed);
        assert_eq!(err("date} {seq}{suffix}.{ext}"), TemplateError::StrayBrace);
        assert_eq!(err("{date}/{seq}{suffix}.{ext}"), TemplateError::NotAllowed('/'));
        assert_eq!(err("{date}: {seq}{suffix}.{ext}"), TemplateError::NotAllowed(':'));
        assert_eq!(err(""), TemplateError::Missing("seq"));
        // Accepted, and shown back as typed.
        for ok in [DEFAULT_TEMPLATE, "{seq}{suffix}.{ext}", "Scan {seq} ({event}){suffix}.{ext}"] {
            assert_eq!(Template::parse(ok).unwrap().to_string(), ok);
        }
        assert_eq!(
            TemplateError::Missing("seq").to_string(),
            "The template must contain {seq}, so no two files get the same name."
        );
    }

    #[test]
    fn sanitising() {
        assert_eq!(sanitise("Mum & Dad: 25 Years"), "Mum & Dad- 25 Years");
        assert_eq!(sanitise("AC/DC"), "AC-DC");
        assert_eq!(sanitise("What? <Party> \"Fun\" * | \\"), "What Party Fun");
        assert_eq!(sanitise("  Too   many    spaces  "), "Too many spaces");
        assert_eq!(sanitise("Trailing dots..."), "Trailing dots");
        assert_eq!(sanitise("Tab\there\u{7}"), "Tab here");
        // Kept: apostrophes, brackets, accents and other letters.
        assert_eq!(
            sanitise("Grandma's 80th (Nana & Pop) [1995]"),
            "Grandma's 80th (Nana & Pop) [1995]"
        );
        assert_eq!(sanitise("Été à Nouméa"), "Été à Nouméa");
        assert_eq!(sanitise("東京 Ελλάδα"), "東京 Ελλάδα");
        assert_eq!(sanitise("..."), "");
    }

    #[test]
    fn reserved_names() {
        for r in ["CON", "con", "Nul", "COM1", "lpt9", "AUX.txt", "PRN .jpg"] {
            assert!(is_reserved(r), "{r}");
        }
        for ok in ["CONSOLE", "COM10", "COM0", "Con Trip", "2009 CON 0001.jpg"] {
            assert!(!is_reserved(ok), "{ok}");
        }
        // A template that can produce a reserved name gets a `_`.
        let t = Template::parse("{event}{seq}{suffix}.{ext}").unwrap();
        let e = name_event(
            &naming(&t, "COM", Precision::Unknown, ""),
            &[photo("a.jpg")],
            &dated(Precision::Unknown, "", &all_included(1)),
        );
        assert_eq!(names(&e), ["COM0001.jpg"], "not reserved: COM0001");
        let t = Template::parse("{event}{suffix}{seq}.{ext}").unwrap();
        let e = name_event(
            &naming(&t, "LPT", Precision::Unknown, ""),
            &[photo("a.jpg")],
            &dated(Precision::Unknown, "", &all_included(1)),
        );
        assert_eq!(names(&e), ["LPT0001.jpg"]);
        assert_eq!(not_reserved("NUL".into()), "NUL_");
    }

    #[test]
    fn long_event_names_are_shortened_for_the_whole_event() {
        let t = Template::default();
        let long = "A very long event name ".repeat(10);
        let items = [full("1.jpg", "1_a.jpg", "1_b.jpg"), photo("2.jpg")];
        let e = name_event(
            &naming(&t, &long, Precision::Day, "2009-06-14"),
            &items,
            &dated(Precision::Day, "2009-06-14", &all_included(2)),
        );
        assert!(e.shortened);
        let lengths: Vec<usize> = names(&e).iter().map(|n| n.chars().count()).collect();
        assert_eq!(lengths.iter().max(), Some(&MAX_NAME_CHARS), "the longest one just fits");
        // The same shortened name everywhere, with no trailing space.
        assert!(!e.event.ends_with(' '));
        assert!(names(&e).iter().all(|n| n.contains(&format!("{} 0", e.event))));
        assert!(e.folder.ends_with(&e.event));
        // Characters, not bytes.
        let accented = "é".repeat(200);
        let e = name_event(
            &naming(&t, &accented, Precision::Year, "1987"),
            &[photo("1.jpg")],
            &dated(Precision::Year, "1987", &all_included(1)),
        );
        assert_eq!(names(&e)[0].chars().count(), MAX_NAME_CHARS);
        // A short name is not shortened.
        let e = name_event(
            &naming(&t, "Trip", Precision::Year, "1987"),
            &[photo("1.jpg")],
            &dated(Precision::Year, "1987", &all_included(1)),
        );
        assert!(!e.shortened);
    }

    #[test]
    fn long_paths_get_a_warning() {
        let t = Template::default();
        let mut n = naming(&t, "Trip", Precision::Year, "1987");
        let root = format!("D:\\{}", "Archive\\".repeat(28));
        n.archive_root = &root;
        let e = name_event(
            &n,
            &[photo("1.jpg"), photo("2.jpg")],
            &dated(Precision::Year, "1987", &all_included(2)),
        );
        // Root 226 + \ + folder 9 + \ + name 18 = 255 units.
        assert_eq!(e.long_paths.len(), 2);
        assert_eq!(e.long_paths[0], (0, "1987 Trip 0001.jpg".into()));
        n.archive_root = "D:\\Photo Archive\\02 Archive";
        let e =
            name_event(&n, &[photo("1.jpg")], &dated(Precision::Year, "1987", &all_included(1)));
        assert!(e.long_paths.is_empty());
        assert!(e.too_long_paths.is_empty());
    }

    /// The maintainer's request (2026-12-03): lengths are measured on the longest path the
    /// export uses, the temporary name inside `<folder>.rgscan-incomplete`.
    #[test]
    fn paths_are_measured_where_the_export_writes_them() {
        assert_eq!(temp_name("1987 Trip 0001.jpg"), "1987 Trip 0001.rgscan-tmp.jpg");
        assert_eq!(temp_name("noext"), "noext.rgscan-tmp");
        let t = Template::default();
        let mut n = naming(&t, "Trip", Precision::Year, "1987");
        // Final path: root + \ + "1987 Trip" (9) + \ + "1987 Trip 0001.jpg" (18) = 250 with
        // a root of 221 units: no warning for the final path alone. During export it is
        // 221 + 1 + 9 + 18 + 1 + 29 = 279.
        let root = format!("D:\\{}", "x".repeat(218));
        assert_eq!(root.encode_utf16().count(), 221);
        n.archive_root = &root;
        let one = [photo("1.jpg")];
        let dates = dated(Precision::Year, "1987", &all_included(1));
        let e = name_event(&n, &one, &dates);
        assert_eq!(e.long_paths, [(0, "1987 Trip 0001.jpg".to_string())]);
        assert!(e.too_long_paths.is_empty());
        // Beyond what the system allows: an error, not a warning.
        let huge = format!("D:\\{}", "x\\".repeat(PATH_LIMIT / 2));
        n.archive_root = &huge;
        let e = name_event(&n, &one, &dates);
        assert_eq!(e.too_long_paths, [(0, "1987 Trip 0001.jpg".to_string())]);
        assert!(e.long_paths.is_empty(), "reported once, as the error");
    }
}
