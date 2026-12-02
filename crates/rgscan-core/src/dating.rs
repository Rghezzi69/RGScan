// SPDX-License-Identifier: GPL-3.0-or-later
//! Gives each included photo its sequence number and date (SPECIFICATION §7.2).
//!
//! - The first included photo gets the start date and time; each later one gets the previous
//!   time plus the interval. Excluded photos get no number and no date.
//! - Month and Year precision start from a placeholder: the 1st of the month, or 1 January, at
//!   the default time. Unknown precision gives no dates at all.
//! - Anchors (Day and Exact precision only) give a photo its own date, and optionally a time;
//!   counting restarts from each anchor. An anchor earlier than the time counting has already
//!   reached is an error. At other precisions anchors are kept but not used, with a warning
//!   (the maintainer's decision, 2026-12-02).
//! - An anchor with a date but no time: if counting has already reached that day, it carries
//!   on; if counting is still on an earlier day, the photo gets the anchor's date at the
//!   default time; if counting is already past that day, it is an error.
//! - All times are local, without a time zone. The calendar is jiff's.

use jiff::SignedDuration;
use jiff::civil::{Date, DateTime, Time};

use serde::{Deserialize, Serialize};

use crate::dates::{Interval, PartialDate, Precision};
use crate::folder_name::FolderSuggestion;

/// The highest sequence number (four digits, SPECIFICATION §3).
pub const MAX_SEQUENCE: u32 = 9999;

/// An event's date settings (SPECIFICATION §7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDating {
    pub precision: Precision,
    /// To the chosen precision: a whole date for Exact and Day, a month, or a year.
    pub start: Option<PartialDate>,
    /// Exact precision only.
    pub start_time: Option<Time>,
    pub interval: Interval,
    /// Used for the start (except at Exact precision) and for anchors without a time.
    pub default_time: Time,
}

/// A photo's own date, and optionally its time. Saved as `{"date": "2009-06-16", "time":
/// "08:15:00"}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Anchor {
    #[serde(with = "crate::dates::day_text")]
    pub date: Date,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::dates::opt_time_text"
    )]
    pub time: Option<Time>,
}

/// What to do with a photo's existing capture date (SPECIFICATION §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExistingDateDecision {
    /// Write the calculated date over it.
    Replace,
    /// Keep the date already in the scan.
    Keep,
    /// Leave the photo out of the export.
    Exclude,
}

/// An event's date settings as saved in its project file. They are undone and redone together
/// with the photos' changes, since they change every photo's date (the maintainer's decision,
/// 2026-12-02). The default time is a setting, not part of the event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatingFields {
    pub precision: Precision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<PartialDate>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::dates::opt_time_text"
    )]
    pub start_time: Option<Time>,
    #[serde(default)]
    pub interval: Interval,
    /// The decision for every photo with an existing date, unless the photo has its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_dates: Option<ExistingDateDecision>,
}

impl Default for DatingFields {
    fn default() -> Self {
        Self {
            precision: Precision::Unknown,
            start: None,
            start_time: None,
            interval: Interval::default(),
            existing_dates: None,
        }
    }
}

impl DatingFields {
    /// What the folder name suggests (SPECIFICATION §6), with the default interval.
    pub fn suggested(suggestion: &FolderSuggestion, interval: Interval) -> Self {
        Self {
            precision: suggestion.precision(),
            start: suggestion.date,
            interval,
            ..Self::default()
        }
    }

    /// The settings for [`calculate`].
    pub fn event_dating(&self, default_time: Time) -> EventDating {
        EventDating {
            precision: self.precision,
            start: self.start,
            start_time: self.start_time,
            interval: self.interval,
            default_time,
        }
    }
}

/// One photo, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DatingItem {
    pub included: bool,
    pub anchor: Option<Anchor>,
}

/// A problem with the event's date settings. Each one is an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventProblem {
    /// No start date, or one that does not match the precision.
    NoStartDate,
    /// Exact precision with no start time (the default time is used meanwhile).
    NoStartTime,
}

/// A problem with one photo's date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemProblem {
    /// Error: the anchor is earlier than the time counting had already reached (the previous
    /// photo's time), or, for an anchor without a time, counting had already passed its day.
    AnchorTooEarly { reached: DateTime },
    /// Error: at Month or Year precision, counting has run past the month or year.
    PastPeriod,
    /// Warning: at Day precision, counting has run into a later day than the start or the
    /// last anchor.
    NextDay,
    /// Warning: an anchor that is not used, because the precision is not Day or Exact, or
    /// the photo is excluded.
    AnchorNotUsed,
    /// Error: more than [`MAX_SEQUENCE`] photos.
    TooMany,
    /// Error: the date would be past the year 9999.
    OutOfRange,
}

impl ItemProblem {
    pub fn is_error(&self) -> bool {
        !matches!(self, ItemProblem::NextDay | ItemProblem::AnchorNotUsed)
    }
}

/// A calculated date at the event's precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssignedDate {
    /// The full date and time written into the photo's EXIF dates.
    pub when: DateTime,
    pub precision: Precision,
}

impl AssignedDate {
    /// The date at the precision, for `{date}`: `2009-06-14`, `2009-06` or `2009`.
    pub fn date_text(&self) -> String {
        let d = self.when.date();
        match self.precision {
            Precision::Month => format!("{:04}-{:02}", d.year(), d.month()),
            Precision::Year => format!("{:04}", d.year()),
            _ => d.strftime("%Y-%m-%d").to_string(),
        }
    }

    /// `HHMM`, 24-hour, for `{time}`.
    pub fn time_text(&self) -> String {
        self.when.strftime("%H%M").to_string()
    }

    /// The EXIF form: `2009:06:14 12:01:00`.
    pub fn exif(&self) -> String {
        self.when.strftime("%Y:%m:%d %H:%M:%S").to_string()
    }

    /// The honest partial date for `XMP-photoshop:DateCreated` (SPECIFICATION §9):
    /// `2009-06-14T12:01:00`, `2009-06` or `2009`.
    pub fn xmp_partial(&self) -> String {
        match self.precision {
            Precision::Month | Precision::Year => self.date_text(),
            _ => self.when.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
        }
    }
}

/// One photo's result.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemDate {
    /// From 1, for included photos.
    pub seq: Option<u32>,
    /// `None` for excluded photos, at Unknown precision, and while the start date is missing.
    pub date: Option<AssignedDate>,
    pub problems: Vec<ItemProblem>,
}

/// The result for an event: its problems, and one entry per photo, in the same order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dating {
    pub problems: Vec<EventProblem>,
    pub items: Vec<ItemDate>,
}

/// Numbers and dates the photos.
pub fn calculate(event: &EventDating, items: &[DatingItem]) -> Dating {
    let mut problems = Vec::new();
    let start = start_of(event, &mut problems);
    let anchors_used = event.precision.uses_anchors();
    let step = SignedDuration::from_secs(i64::from(event.interval.seconds()));

    let mut out = Vec::with_capacity(items.len());
    let mut seq = 0u32;
    // The previous included photo's time, and the day its run of counting started on.
    let mut previous: Option<DateTime> = None;
    let mut run_day = start.map(|s| s.date());
    for item in items {
        let mut result = ItemDate::default();
        if !item.included {
            if item.anchor.is_some() {
                result.problems.push(ItemProblem::AnchorNotUsed);
            }
            out.push(result);
            continue;
        }
        seq += 1;
        result.seq = Some(seq);
        if seq > MAX_SEQUENCE {
            result.problems.push(ItemProblem::TooMany);
        }
        if item.anchor.is_some() && !anchors_used {
            result.problems.push(ItemProblem::AnchorNotUsed);
        }
        let Some(start) = start else {
            out.push(result);
            continue;
        };
        // Where counting has got to.
        let counted = match previous {
            None => Some(start),
            Some(p) => p.checked_add(step).ok(),
        };
        let anchor = item.anchor.filter(|_| anchors_used);
        let when = match (anchor, counted) {
            (Some(a), counted) => Some(anchored(a, previous, counted, event, &mut result)),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        };
        let Some(when) = when.filter(|w| w.year() <= 9999) else {
            result.problems.push(ItemProblem::OutOfRange);
            out.push(result);
            continue;
        };
        if anchor.is_some() {
            run_day = Some(when.date());
        }
        match event.precision {
            Precision::Month | Precision::Year
                if event.start.is_some_and(|s| !s.contains(when.date())) =>
            {
                result.problems.push(ItemProblem::PastPeriod);
            }
            Precision::Day if run_day.is_some_and(|d| d != when.date()) => {
                result.problems.push(ItemProblem::NextDay);
            }
            _ => {}
        }
        result.date = Some(AssignedDate { when, precision: event.precision });
        previous = Some(when);
        out.push(result);
    }
    Dating { problems, items: out }
}

/// The first photo's date and time, or `None` at Unknown precision or with no usable start
/// date.
fn start_of(event: &EventDating, problems: &mut Vec<EventProblem>) -> Option<DateTime> {
    if event.precision == Precision::Unknown {
        return None;
    }
    let wanted = match event.precision {
        Precision::Exact => Precision::Day,
        p => p,
    };
    let Some(start) = event.start.filter(|s| s.precision() == wanted) else {
        problems.push(EventProblem::NoStartDate);
        return None;
    };
    let time = if event.precision == Precision::Exact {
        event.start_time.unwrap_or_else(|| {
            problems.push(EventProblem::NoStartTime);
            event.default_time
        })
    } else {
        event.default_time
    };
    Some(start.first_day().to_datetime(time))
}

/// An anchored photo's time. Records an error if it is earlier than counting had reached; the
/// photo still gets the anchor's time, so the photos after it do not move.
fn anchored(
    anchor: Anchor,
    previous: Option<DateTime>,
    counted: Option<DateTime>,
    event: &EventDating,
    result: &mut ItemDate,
) -> DateTime {
    let mut too_early = |reached: DateTime| {
        result.problems.push(ItemProblem::AnchorTooEarly { reached });
    };
    match anchor.time {
        Some(time) => {
            let at = anchor.date.to_datetime(time);
            if let Some(p) = previous.filter(|p| at <= *p) {
                too_early(p);
            }
            at
        }
        None => {
            let at_default = anchor.date.to_datetime(event.default_time);
            match counted {
                // Counting is already on that day: carry on.
                Some(c) if c.date() == anchor.date => c,
                // Counting is still on an earlier day (or this is the first photo).
                Some(c) if c.date() < anchor.date || previous.is_none() => at_default,
                // Counting has passed that day.
                Some(_) => {
                    too_early(previous.expect("checked above"));
                    at_default
                }
                None => at_default,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::{noon, parse_date, parse_time};

    fn date(s: &str) -> Date {
        parse_date(s).unwrap().first_day()
    }

    fn time(s: &str) -> Time {
        parse_time(s).unwrap()
    }

    fn event(precision: Precision, start: &str, interval: u32) -> EventDating {
        EventDating {
            precision,
            start: (!start.is_empty()).then(|| parse_date(start).unwrap()),
            start_time: None,
            interval: Interval::from_seconds(interval).unwrap(),
            default_time: noon(),
        }
    }

    fn included(n: usize) -> Vec<DatingItem> {
        vec![DatingItem { included: true, anchor: None }; n]
    }

    /// The EXIF dates of the photos that have one.
    fn exif(d: &Dating) -> Vec<String> {
        d.items.iter().filter_map(|i| i.date.map(|a| a.exif())).collect()
    }

    fn anchor(date_text: &str, time_text: Option<&str>) -> Option<Anchor> {
        Some(Anchor { date: date(date_text), time: time_text.map(time) })
    }

    #[test]
    fn every_preset_interval_and_a_custom_one() {
        let cases = [
            (1, ["2009:06:14 12:00:00", "2009:06:14 12:00:01", "2009:06:14 12:00:02"]),
            (10, ["2009:06:14 12:00:00", "2009:06:14 12:00:10", "2009:06:14 12:00:20"]),
            (30, ["2009:06:14 12:00:00", "2009:06:14 12:00:30", "2009:06:14 12:01:00"]),
            (60, ["2009:06:14 12:00:00", "2009:06:14 12:01:00", "2009:06:14 12:02:00"]),
            (300, ["2009:06:14 12:00:00", "2009:06:14 12:05:00", "2009:06:14 12:10:00"]),
            (90, ["2009:06:14 12:00:00", "2009:06:14 12:01:30", "2009:06:14 12:03:00"]),
        ];
        for (interval, expected) in cases {
            let d = calculate(&event(Precision::Day, "2009-06-14", interval), &included(3));
            assert_eq!(exif(&d), expected, "interval {interval}");
            assert!(d.problems.is_empty() && d.items.iter().all(|i| i.problems.is_empty()));
        }
    }

    #[test]
    fn crossing_an_hour_and_midnight() {
        let mut e = event(Precision::Exact, "2009-06-14", 60);
        e.start_time = Some(time("10:59"));
        assert_eq!(
            exif(&calculate(&e, &included(2))),
            ["2009:06:14 10:59:00", "2009:06:14 11:00:00"]
        );
        e.start_time = Some(time("23:59:30"));
        let d = calculate(&e, &included(2));
        assert_eq!(exif(&d), ["2009:06:14 23:59:30", "2009:06:15 00:00:30"]);
        // Exact times running past midnight are real times: no warning.
        assert!(d.items.iter().all(|i| i.problems.is_empty()));
        assert_eq!(d.items[1].date.unwrap().date_text(), "2009-06-15");
    }

    #[test]
    fn crossing_month_end_29_february_and_year_end() {
        let mut e = event(Precision::Exact, "2012-02-28", 3600);
        e.start_time = Some(time("23:00"));
        assert_eq!(
            exif(&calculate(&e, &included(3))),
            ["2012:02:28 23:00:00", "2012:02:29 00:00:00", "2012:02:29 01:00:00"]
        );
        e.start = Some(parse_date("2011-02-28").unwrap());
        assert_eq!(
            exif(&calculate(&e, &included(2))),
            ["2011:02:28 23:00:00", "2011:03:01 00:00:00"],
            "no 29 February in 2011"
        );
        e.start = Some(parse_date("2000-02-28").unwrap());
        assert_eq!(exif(&calculate(&e, &included(2)))[1], "2000:02:29 00:00:00");
        e.start = Some(parse_date("1900-02-28").unwrap());
        assert_eq!(exif(&calculate(&e, &included(2)))[1], "1900:03:01 00:00:00");
        e.start = Some(parse_date("2009-04-30").unwrap());
        assert_eq!(exif(&calculate(&e, &included(2)))[1], "2009:05:01 00:00:00");
        e.start = Some(parse_date("2009-12-31").unwrap());
        assert_eq!(exif(&calculate(&e, &included(2)))[1], "2010:01:01 00:00:00");
    }

    #[test]
    fn each_precision() {
        let n = included(2);
        // Exact: the start time.
        let mut e = event(Precision::Exact, "2010-08-21", 60);
        e.start_time = Some(time("15:30"));
        let d = calculate(&e, &n);
        assert_eq!(exif(&d), ["2010:08:21 15:30:00", "2010:08:21 15:31:00"]);
        let a = d.items[0].date.unwrap();
        assert_eq!(
            (a.date_text(), a.time_text(), a.xmp_partial()),
            ("2010-08-21".into(), "1530".into(), "2010-08-21T15:30:00".into())
        );
        // Day: the default time.
        let d = calculate(&event(Precision::Day, "2010-08-21", 60), &n);
        assert_eq!(exif(&d), ["2010:08:21 12:00:00", "2010:08:21 12:01:00"]);
        assert_eq!(d.items[1].date.unwrap().xmp_partial(), "2010-08-21T12:01:00");
        // Month: the 1st of the month at the default time.
        let d = calculate(&event(Precision::Month, "2009-06", 60), &n);
        assert_eq!(exif(&d), ["2009:06:01 12:00:00", "2009:06:01 12:01:00"]);
        let a = d.items[1].date.unwrap();
        assert_eq!((a.date_text(), a.xmp_partial()), ("2009-06".into(), "2009-06".into()));
        // Year: 1 January at the default time.
        let d = calculate(&event(Precision::Year, "1987", 60), &n);
        assert_eq!(exif(&d), ["1987:01:01 12:00:00", "1987:01:01 12:01:00"]);
        let a = d.items[0].date.unwrap();
        assert_eq!((a.date_text(), a.xmp_partial()), ("1987".into(), "1987".into()));
        // Unknown: numbers, but no dates.
        let d = calculate(&event(Precision::Unknown, "", 60), &n);
        assert!(exif(&d).is_empty() && d.problems.is_empty());
        assert_eq!(d.items.iter().map(|i| i.seq).collect::<Vec<_>>(), [Some(1), Some(2)]);
    }

    #[test]
    fn a_changed_default_time_is_used() {
        let mut e = event(Precision::Month, "2009-06", 60);
        e.default_time = time("09:30");
        assert_eq!(exif(&calculate(&e, &included(1))), ["2009:06:01 09:30:00"]);
    }

    #[test]
    fn excluded_photos_get_no_number_or_date() {
        let mut items = included(4);
        items[1].included = false;
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(
            d.items.iter().map(|i| i.seq).collect::<Vec<_>>(),
            [Some(1), None, Some(2), Some(3)]
        );
        assert_eq!(d.items[1].date, None);
        assert_eq!(exif(&d), ["2009:06:14 12:00:00", "2009:06:14 12:01:00", "2009:06:14 12:02:00"]);
    }

    #[test]
    fn missing_start_date_and_time() {
        let d = calculate(&event(Precision::Day, "", 60), &included(2));
        assert_eq!(d.problems, [EventProblem::NoStartDate]);
        assert!(exif(&d).is_empty());
        assert_eq!(d.items[1].seq, Some(2));
        // A start date that does not match the precision is not used.
        let d = calculate(&event(Precision::Day, "2009-06", 60), &included(1));
        assert_eq!(d.problems, [EventProblem::NoStartDate]);
        let d = calculate(&event(Precision::Exact, "2009-06-14", 60), &included(1));
        assert_eq!(d.problems, [EventProblem::NoStartTime]);
        assert_eq!(exif(&d), ["2009:06:14 12:00:00"], "the default time meanwhile");
    }

    #[test]
    fn anchors_restart_counting() {
        // "The first photo from day 3 of the holiday was 16 June."
        let mut items = included(5);
        items[3].anchor = anchor("2009-06-16", None);
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(
            exif(&d),
            [
                "2009:06:14 12:00:00",
                "2009:06:14 12:01:00",
                "2009:06:14 12:02:00",
                "2009:06:16 12:00:00",
                "2009:06:16 12:01:00"
            ]
        );
        assert!(d.items.iter().all(|i| i.problems.is_empty()));
        assert_eq!(d.items[3].date.unwrap().date_text(), "2009-06-16");

        // With a time.
        items[3].anchor = anchor("2009-06-16", Some("08:15"));
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(exif(&d)[3..], ["2009:06:16 08:15:00", "2009:06:16 08:16:00"]);

        // A time later the same day, even within the interval, is fine.
        items[3].anchor = anchor("2009-06-14", Some("12:02:30"));
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(exif(&d)[3], "2009:06:14 12:02:30");
        assert!(d.items.iter().all(|i| i.problems.is_empty()));

        // An anchor without a time on the day counting has reached: counting carries on.
        items[3].anchor = anchor("2009-06-14", None);
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(exif(&d)[3], "2009:06:14 12:03:00");
        assert!(d.items.iter().all(|i| i.problems.is_empty()));

        // On the first photo, an anchor replaces the start.
        let mut items = included(2);
        items[0].anchor = anchor("2009-06-10", Some("09:00"));
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(exif(&d), ["2009:06:10 09:00:00", "2009:06:10 09:01:00"]);
        assert!(d.items.iter().all(|i| i.problems.is_empty()));
    }

    #[test]
    fn anchor_order_errors() {
        let mut items = included(4);
        items[2].anchor = anchor("2009-06-14", Some("12:01:00"));
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        let reached = date("2009-06-14").to_datetime(time("12:01"));
        assert_eq!(d.items[2].problems, [ItemProblem::AnchorTooEarly { reached }]);
        assert!(d.items[2].problems[0].is_error());
        // The photo still gets the anchor's time, and counting continues from it.
        assert_eq!(exif(&d)[2..], ["2009:06:14 12:01:00", "2009:06:14 12:02:00"]);
        assert!(d.items[3].problems.is_empty());

        items[2].anchor = anchor("2009-06-13", Some("18:00"));
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert!(matches!(d.items[2].problems[..], [ItemProblem::AnchorTooEarly { .. }]));

        // Without a time: an earlier day than counting has reached.
        items[2].anchor = anchor("2009-06-13", None);
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert!(matches!(d.items[2].problems[..], [ItemProblem::AnchorTooEarly { .. }]));
        assert_eq!(exif(&d)[2], "2009:06:13 12:00:00");

        // A later anchor before an earlier one.
        let mut items = included(3);
        items[1].anchor = anchor("2009-06-20", None);
        items[2].anchor = anchor("2009-06-18", None);
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert!(d.items[1].problems.is_empty());
        assert!(matches!(d.items[2].problems[..], [ItemProblem::AnchorTooEarly { .. }]));
    }

    #[test]
    fn anchors_at_exact_precision() {
        let mut e = event(Precision::Exact, "2009-06-14", 60);
        e.start_time = Some(time("09:00"));
        let mut items = included(3);
        items[1].anchor = anchor("2009-06-15", Some("07:45"));
        assert_eq!(
            exif(&calculate(&e, &items)),
            ["2009:06:14 09:00:00", "2009:06:15 07:45:00", "2009:06:15 07:46:00"]
        );
    }

    #[test]
    fn anchors_are_kept_but_not_used_below_day_precision() {
        let mut items = included(3);
        items[1].anchor = anchor("2009-06-16", Some("08:00"));
        for (precision, start) in
            [(Precision::Month, "2009-06"), (Precision::Year, "2009"), (Precision::Unknown, "")]
        {
            let d = calculate(&event(precision, start, 60), &items);
            assert_eq!(d.items[1].problems, [ItemProblem::AnchorNotUsed], "{precision:?}");
            assert!(!d.items[1].problems[0].is_error());
            if precision != Precision::Unknown {
                assert_eq!(d.items[1].date.unwrap().when.time(), time("12:01"));
            }
        }
        // An anchor on an excluded photo is not used either.
        items[1].included = false;
        let d = calculate(&event(Precision::Day, "2009-06-14", 60), &items);
        assert_eq!(d.items[1].problems, [ItemProblem::AnchorNotUsed]);
        assert_eq!(exif(&d), ["2009:06:14 12:00:00", "2009:06:14 12:01:00"]);
    }

    #[test]
    fn counting_past_the_day_month_or_year() {
        // Day: a warning on the photos counted into the next day.
        let d = calculate(&event(Precision::Day, "2009-06-14", 21_600), &included(3));
        assert_eq!(exif(&d)[2], "2009:06:15 00:00:00");
        assert_eq!(d.items[1].problems, []);
        assert_eq!(d.items[2].problems, [ItemProblem::NextDay]);
        assert!(!d.items[2].problems[0].is_error());
        assert_eq!(d.items[2].date.unwrap().date_text(), "2009-06-15");
        // ...but not after an anchor on that day.
        let mut items = included(3);
        items[2].anchor = anchor("2009-06-15", None);
        let d = calculate(&event(Precision::Day, "2009-06-14", 21_600), &items);
        assert!(d.items.iter().all(|i| i.problems.is_empty()));

        // Month and Year: an error, since the written date would be outside it.
        let d = calculate(&event(Precision::Month, "2009-06", 86_400), &included(31));
        assert!(d.items[29].problems.is_empty(), "30 June");
        assert_eq!(d.items[30].problems, [ItemProblem::PastPeriod]);
        assert!(d.items[30].problems[0].is_error());
        let d = calculate(&event(Precision::Year, "2009", 86_400), &included(366));
        assert!(d.items[364].problems.is_empty(), "31 December");
        assert_eq!(d.items[365].problems, [ItemProblem::PastPeriod]);
        // A leap year has room for one more.
        let d = calculate(&event(Precision::Year, "2012", 86_400), &included(366));
        assert!(d.items[365].problems.is_empty());
    }

    #[test]
    fn at_most_9999_photos() {
        let d = calculate(&event(Precision::Unknown, "", 1), &included(10_000));
        assert!(d.items[9998].problems.is_empty());
        assert_eq!(d.items[9999].seq, Some(10_000));
        assert_eq!(d.items[9999].problems, [ItemProblem::TooMany]);
    }

    #[test]
    fn years_past_9999_are_refused() {
        let mut items = included(2);
        items[0].anchor = anchor("2199-12-31", Some("23:59:59"));
        let d = calculate(&event(Precision::Day, "2199-12-31", 1), &items);
        assert_eq!(exif(&d), ["2199:12:31 23:59:59", "2200:01:01 00:00:00"]);
        // jiff's civil dates end at 9999 too; the check is also RGScan's own.
        let mut e = event(Precision::Day, "2199-12-31", 86_400);
        e.start = Some(PartialDate { year: 9999, month: Some(12), day: Some(31) });
        let d = calculate(&e, &included(2));
        assert_eq!(d.items[1].problems, [ItemProblem::OutOfRange]);
        assert_eq!(d.items[1].date, None);
    }
}
