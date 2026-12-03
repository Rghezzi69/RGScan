// SPDX-License-Identifier: GPL-3.0-or-later
//! The editing fields of the event panel, the selected photo's anchor and existing-date
//! choice, and the Settings dialog's options (ROADMAP Phase 3c): how the typed text and the
//! choices map to RGScan's settings. The window holds the text; this module checks it.

use jiff::civil::Time;
use rgscan_core::dates::{
    InputError, Interval, PartialDate, Precision, format_time, parse_day, parse_start_date,
    parse_time,
};
use rgscan_core::dating::{Anchor, AssignedDate, DatingFields, ExistingDateDecision};
use rgscan_core::event_info::keyword_being_typed;
use rgscan_core::naming::{FrontVersions, Template};

/// The precision list, in the order the window shows it.
pub fn precision_index(p: Precision) -> i32 {
    Precision::ALL.iter().position(|x| *x == p).unwrap_or(0) as i32
}

pub fn precision_at(index: i32) -> Option<Precision> {
    usize::try_from(index).ok().and_then(|i| Precision::ALL.get(i).copied())
}

/// The interval list: the presets, then "Custom".
pub const CUSTOM_INTERVAL: i32 = Interval::PRESETS.len() as i32;

pub fn interval_labels() -> Vec<String> {
    Interval::PRESETS.iter().map(|i| i.to_string()).chain(["Custom".to_string()]).collect()
}

/// The list entry and the custom seconds for an interval.
pub fn interval_choice(interval: Interval) -> (i32, String) {
    match Interval::PRESETS.iter().position(|p| *p == interval) {
        Some(i) => (i as i32, String::new()),
        None => (CUSTOM_INTERVAL, interval.seconds().to_string()),
    }
}

/// The interval chosen: a preset, or the custom seconds typed.
pub fn interval_from(index: i32, custom: &str) -> Result<Interval, InputError> {
    match usize::try_from(index).ok().and_then(|i| Interval::PRESETS.get(i)) {
        Some(i) => Ok(*i),
        None => Interval::parse(custom),
    }
}

/// What a custom interval reads as, or why it is not accepted, shown beside the field.
pub fn interval_note(index: i32, custom: &str) -> (String, bool) {
    if index != CUSTOM_INTERVAL {
        return (String::new(), false);
    }
    match Interval::parse(custom) {
        Ok(i) => (format!("= {i}"), false),
        Err(e) => (e.to_string(), true),
    }
}

/// Changes the precision. Going to a lower one (Day → Month) shortens the start date to it,
/// so `2009-06-14` becomes `2009-06`; going to a higher one keeps the date, which then needs
/// completing (the field says so). Unknown keeps the date, unused, in case the user goes back.
pub fn change_precision(d: &mut DatingFields, to: Precision) {
    let from = d.precision;
    d.precision = to;
    if let Some(start) = d.start {
        d.start = Some(match (from, to) {
            (_, Precision::Month) => PartialDate { day: None, ..start },
            (_, Precision::Year) => PartialDate { month: None, day: None, ..start },
            _ => start,
        });
    }
}

/// The start date as the field shows it.
pub fn start_text(d: &DatingFields) -> String {
    d.start.map(|s| s.to_string()).unwrap_or_default()
}

/// Checks a typed start date as it is typed: the message to show, or empty. An empty field
/// is allowed while typing; the event's own check says the date is missing.
pub fn start_problem(text: &str, precision: Precision) -> String {
    if text.trim().is_empty() || precision == Precision::Unknown {
        return String::new();
    }
    parse_start_date(text, precision).err().map(|e| e.to_string()).unwrap_or_default()
}

/// A typed start date to commit: `Some(new start)` if it can be used (empty clears it).
pub fn start_from(text: &str, precision: Precision) -> Option<Option<PartialDate>> {
    if text.trim().is_empty() {
        return Some(None);
    }
    parse_start_date(text, precision).ok()
}

/// A typed time (the start time or an anchor's), as typed: `Some(None)` if empty.
pub fn time_from(text: &str) -> Result<Option<Time>, InputError> {
    if text.trim().is_empty() { Ok(None) } else { parse_time(text).map(Some) }
}

pub fn time_problem(text: &str) -> String {
    time_from(text).err().map(|e| e.to_string()).unwrap_or_default()
}

pub fn time_text(t: Option<Time>) -> String {
    t.map(format_time).unwrap_or_default()
}

/// A typed anchor: `Ok(None)` removes it (the date is empty).
pub fn anchor_from(date: &str, time: &str) -> Result<Option<Anchor>, InputError> {
    if date.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(Anchor { date: parse_day(date)?, time: time_from(time)? }))
}

pub fn anchor_problem(date: &str, time: &str) -> String {
    match (date.trim().is_empty(), time.trim().is_empty()) {
        (true, true) => String::new(),
        (true, false) => "Enter the date as well, like 2009-06-14.".into(),
        _ => anchor_from(date, time).err().map(|e| e.to_string()).unwrap_or_default(),
    }
}

/// The anchor `A` sets: the photo's calculated date (and time at Exact precision), so it stays
/// where it is while the photos before it change.
pub fn anchor_at(date: &AssignedDate) -> Anchor {
    Anchor {
        date: date.when.date(),
        time: (date.precision == Precision::Exact).then(|| date.when.time()),
    }
}

/// The existing-date choices, in the order the window shows them. For the event: 0 is "Not
/// chosen"; for a photo: 0 is "The event's choice".
const DECISIONS: [ExistingDateDecision; 3] =
    [ExistingDateDecision::Replace, ExistingDateDecision::Keep, ExistingDateDecision::Exclude];

pub fn decision_index(d: Option<ExistingDateDecision>) -> i32 {
    d.and_then(|d| DECISIONS.iter().position(|x| *x == d)).map_or(0, |i| i as i32 + 1)
}

pub fn decision_at(index: i32) -> Option<ExistingDateDecision> {
    usize::try_from(index - 1).ok().and_then(|i| DECISIONS.get(i).copied())
}

pub fn decision_label(d: Option<ExistingDateDecision>) -> &'static str {
    match d {
        None => "not chosen",
        Some(ExistingDateDecision::Replace) => "Replace",
        Some(ExistingDateDecision::Keep) => "Keep existing",
        Some(ExistingDateDecision::Exclude) => "Exclude",
    }
}

/// The front-version list, in the order the window shows it.
const FRONT_VERSIONS: [FrontVersions; 3] =
    [FrontVersions::Both, FrontVersions::OriginalOnly, FrontVersions::EnhancedIfPresent];

pub fn front_versions_index(f: FrontVersions) -> i32 {
    FRONT_VERSIONS.iter().position(|x| *x == f).unwrap_or(0) as i32
}

pub fn front_versions_at(index: i32) -> FrontVersions {
    usize::try_from(index).ok().and_then(|i| FRONT_VERSIONS.get(i).copied()).unwrap_or_default()
}

/// Checks a typed template: an example name, or why it cannot be used.
pub fn template_check(text: &str) -> Result<String, String> {
    use rgscan_core::dating::{DatingItem, EventDating, calculate};
    use rgscan_core::naming::{Naming, NamingItem, name_event};
    let template = Template::parse(text).map_err(|e| e.to_string())?;
    let start = PartialDate::new(2009, Some(6), Some(14));
    let dating = calculate(
        &EventDating {
            precision: Precision::Day,
            start,
            start_time: None,
            interval: Interval::default(),
            default_time: rgscan_core::dates::noon(),
        },
        &[DatingItem { included: true, anchor: None }],
    );
    let names = name_event(
        &Naming {
            template: &template,
            event_name: "Queensland Holiday",
            precision: Precision::Day,
            start,
            front_versions: FrontVersions::Both,
            archive_root: "",
        },
        &[NamingItem { front: Some("FastFoto_0001.jpg".into()), ..NamingItem::default() }],
        &dating.items,
    );
    Ok(names.items.first().and_then(|d| d.first()).map(|d| d.name.clone()).unwrap_or_default())
}

/// The field after a suggestion is picked. For keywords, the word being typed is replaced and
/// a separator added, ready for the next; for a place, the whole field is replaced.
pub fn complete(text: &str, word: &str, keywords: bool) -> String {
    if !keywords {
        return word.to_string();
    }
    let typed = keyword_being_typed(text);
    let before = text[..text.len() - typed.len()].trim_end();
    if before.is_empty() { format!("{word}; ") } else { format!("{before} {word}; ") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgscan_core::dates::parse_date;

    #[test]
    fn precision_and_choices_round_trip() {
        for p in Precision::ALL {
            assert_eq!(precision_at(precision_index(p)), Some(p));
        }
        assert_eq!(precision_at(-1), None);
        for d in [None, Some(ExistingDateDecision::Keep), Some(ExistingDateDecision::Exclude)] {
            assert_eq!(decision_at(decision_index(d)), d);
        }
        for f in FRONT_VERSIONS {
            assert_eq!(front_versions_at(front_versions_index(f)), f);
        }
    }

    #[test]
    fn intervals_from_the_list_or_typed() {
        assert_eq!(interval_labels(), ["1 s", "10 s", "30 s", "1 min", "5 min", "Custom"]);
        assert_eq!(interval_choice(Interval::default()), (3, String::new()));
        let custom = Interval::from_seconds(90).unwrap();
        assert_eq!(interval_choice(custom), (CUSTOM_INTERVAL, "90".into()));
        assert_eq!(interval_from(CUSTOM_INTERVAL, "90"), Ok(custom));
        assert_eq!(interval_from(0, "x"), Ok(Interval::from_seconds(1).unwrap()));
        assert!(interval_from(CUSTOM_INTERVAL, "0").is_err());
        assert_eq!(interval_note(CUSTOM_INTERVAL, "90"), ("= 1 min 30 s".into(), false));
        assert!(interval_note(CUSTOM_INTERVAL, "abc").1);
        assert_eq!(interval_note(3, ""), (String::new(), false));
    }

    #[test]
    fn a_lower_precision_shortens_the_start_date() {
        let mut d = DatingFields {
            precision: Precision::Day,
            start: Some(parse_date("2009-06-14").unwrap()),
            ..DatingFields::default()
        };
        change_precision(&mut d, Precision::Month);
        assert_eq!(start_text(&d), "2009-06");
        change_precision(&mut d, Precision::Day);
        assert_eq!(start_text(&d), "2009-06", "kept, to be completed");
        assert_eq!(
            start_problem("2009-06", Precision::Day),
            "This precision needs a date like 2009-06-14."
        );
        change_precision(&mut d, Precision::Unknown);
        assert_eq!(start_text(&d), "2009-06");
        change_precision(&mut d, Precision::Year);
        assert_eq!(start_text(&d), "2009");
    }

    #[test]
    fn typed_dates_and_times_are_checked() {
        assert_eq!(start_problem("", Precision::Day), "");
        assert_eq!(start_problem("2009-6-1", Precision::Day), "");
        assert_eq!(start_problem("2009-02-30", Precision::Day), "There is no such date.");
        assert_eq!(start_from("2009-6-1", Precision::Day), Some(parse_date("2009-06-01").ok()));
        assert_eq!(start_from(" ", Precision::Day), Some(None));
        assert_eq!(start_from("2009", Precision::Day), None);
        assert_eq!(time_from("9:05"), Ok(Some(Time::new(9, 5, 0, 0).unwrap())));
        assert_eq!(time_from(""), Ok(None));
        assert_eq!(time_problem("25:00"), "There is no such time.");
        assert_eq!(time_text(Some(Time::new(9, 5, 0, 0).unwrap())), "09:05:00");
    }

    #[test]
    fn anchors_are_typed_as_a_date_and_an_optional_time() {
        assert_eq!(anchor_from("", ""), Ok(None));
        let a = anchor_from("2009-6-16", "").unwrap().unwrap();
        assert_eq!((a.date.to_string(), a.time), ("2009-06-16".into(), None));
        let a = anchor_from("2009-06-16", "8:15").unwrap().unwrap();
        assert_eq!(a.time, Some(Time::new(8, 15, 0, 0).unwrap()));
        assert_eq!(anchor_problem("", "8:15"), "Enter the date as well, like 2009-06-14.");
        assert_eq!(anchor_problem("2009-06", ""), "This precision needs a date like 2009-06-14.");
        assert_eq!(anchor_problem("", ""), "");

        let when = parse_date("2009-06-14")
            .unwrap()
            .first_day()
            .to_datetime(Time::new(12, 3, 0, 0).unwrap());
        let day = anchor_at(&AssignedDate { when, precision: Precision::Day });
        assert_eq!(day.time, None);
        let exact = anchor_at(&AssignedDate { when, precision: Precision::Exact });
        assert_eq!(exact.time, Some(when.time()));
    }

    #[test]
    fn the_template_is_checked_with_an_example() {
        assert_eq!(
            template_check("{date} {event} {seq}{suffix}.{ext}").unwrap(),
            "2009-06-14 Queensland Holiday 0001.jpg"
        );
        assert_eq!(
            template_check("{seq}{suffix} {event} {time}.{ext}").unwrap(),
            "0001 Queensland Holiday 1200.jpg"
        );
        assert!(template_check("{date} {event}.{ext}").is_err());
        assert!(template_check("{seq}{suffix}").is_err());
    }

    #[test]
    fn a_picked_suggestion_completes_the_field() {
        assert_eq!(complete("Bea", "Beach", true), "Beach; ");
        assert_eq!(complete("Family; qu", "Queensland", true), "Family; Queensland; ");
        assert_eq!(complete("Family,qu", "Queensland", true), "Family, Queensland; ");
        assert_eq!(complete("bris", "Brisbane", false), "Brisbane");
    }
}
