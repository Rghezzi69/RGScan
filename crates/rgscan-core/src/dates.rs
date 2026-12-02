// SPDX-License-Identifier: GPL-3.0-or-later
//! Dates as RGScan knows them: a precision, a date that may be only a month or a year, typed
//! dates and times, and the counting interval (SPECIFICATION §3, §7.1).
//!
//! The calendar itself is jiff's (the maintainer's decisions, 2026-12-02 and 2026-12-03):
//! these dates are written permanently into every photo, so they rely on a proven, maintained
//! calendar rather than hand-written arithmetic.

use std::fmt;

use jiff::civil::{Date, Time};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The years RGScan accepts. Scanned prints are from long before 2199; the limits keep typing
/// mistakes (`20009`) out.
pub const YEARS: std::ops::RangeInclusive<i32> = 1800..=2199;

/// How much of an event's date is known (SPECIFICATION §3). Saved by name (`"Day"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Precision {
    /// Date and time.
    Exact,
    Day,
    Month,
    Year,
    Unknown,
}

impl Precision {
    pub const ALL: [Precision; 5] =
        [Precision::Exact, Precision::Day, Precision::Month, Precision::Year, Precision::Unknown];

    pub fn label(self) -> &'static str {
        match self {
            Precision::Exact => "Exact",
            Precision::Day => "Day",
            Precision::Month => "Month",
            Precision::Year => "Year",
            Precision::Unknown => "Unknown",
        }
    }

    /// Anchors are used at Day and Exact precision only (SPECIFICATION §7.2).
    pub fn uses_anchors(self) -> bool {
        matches!(self, Precision::Exact | Precision::Day)
    }

    /// What a start date at this precision looks like, for hints and messages.
    pub fn example(self) -> &'static str {
        match self {
            Precision::Exact | Precision::Day => "2009-06-14",
            Precision::Month => "2009-06",
            Precision::Year => "2009",
            Precision::Unknown => "",
        }
    }
}

/// A date that may be known only to the month or year.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PartialDate {
    pub year: u16,
    pub month: Option<u8>,
    /// Only with a month.
    pub day: Option<u8>,
}

impl PartialDate {
    /// A real calendar date in [`YEARS`], or `None`.
    pub fn new(year: u16, month: Option<u8>, day: Option<u8>) -> Option<Self> {
        if !YEARS.contains(&i32::from(year)) {
            return None;
        }
        let real = match (month, day) {
            (None, None) => true,
            (None, Some(_)) => false,
            (Some(m), None) => (1..=12).contains(&m),
            (Some(m), Some(d)) => Date::new(year as i16, m as i8, d as i8).is_ok(),
        };
        real.then_some(Self { year, month, day })
    }

    /// A whole date.
    pub fn from_date(date: Date) -> Self {
        Self {
            year: date.year() as u16,
            month: Some(date.month() as u8),
            day: Some(date.day() as u8),
        }
    }

    /// Day, Month or Year (never Exact or Unknown).
    pub fn precision(&self) -> Precision {
        match (self.month, self.day) {
            (Some(_), Some(_)) => Precision::Day,
            (Some(_), None) => Precision::Month,
            _ => Precision::Year,
        }
    }

    /// The first day it covers: the day itself, the 1st of the month, or 1 January
    /// (SPECIFICATION §7.2: the Month and Year placeholders).
    pub fn first_day(&self) -> Date {
        Date::new(self.year as i16, self.month.unwrap_or(1) as i8, self.day.unwrap_or(1) as i8)
            .expect("a PartialDate is always a real date")
    }

    /// True if the date falls within it (the same year, and month if known, and day if known).
    pub fn contains(&self, date: Date) -> bool {
        i32::from(date.year()) == i32::from(self.year)
            && self.month.is_none_or(|m| date.month() == m as i8)
            && self.day.is_none_or(|d| date.day() == d as i8)
    }
}

impl fmt::Display for PartialDate {
    /// `2010-08-21`, `2009-06` or `1987`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}", self.year)?;
        if let Some(m) = self.month {
            write!(f, "-{m:02}")?;
        }
        if let Some(d) = self.day {
            write!(f, "-{d:02}")?;
        }
        Ok(())
    }
}

/// Why a typed date or time was not accepted. The messages are shown as the user types.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    #[error("Enter a date like {0}.")]
    DateFormat(&'static str),
    #[error("This precision needs a date like {0}.")]
    WrongPrecision(&'static str),
    #[error("There is no such date.")]
    NotADate,
    #[error("Enter a year from 1800 to 2199.")]
    YearOutOfRange,
    #[error("Enter a time like 14:30 or 14:30:15.")]
    TimeFormat,
    #[error("There is no such time.")]
    NotATime,
    #[error("Enter whole seconds, from 1 to 86400 (24 hours).")]
    Interval,
}

/// Reads a typed date: `2009-06-14`, `2009-06` or `2009`, also unpadded (`2009-6-14`), with
/// spaces around it ignored (the maintainer's decision, 2026-12-02). [`PartialDate`]'s
/// `Display` gives the normalised form.
pub fn parse_date(text: &str) -> Result<PartialDate, InputError> {
    let parts: Vec<&str> = text.trim().split('-').collect();
    let digits = |s: &str, max: usize| {
        (!s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u16>().ok())
            .flatten()
    };
    let format = InputError::DateFormat("2009-06-14");
    if parts.len() > 3 || parts[0].len() != 4 {
        return Err(format);
    }
    let year = digits(parts[0], 4).ok_or(format.clone())?;
    let mut numbers = Vec::new();
    for part in &parts[1..] {
        numbers.push(digits(part, 2).ok_or(format.clone())? as u8);
    }
    if !YEARS.contains(&i32::from(year)) {
        return Err(InputError::YearOutOfRange);
    }
    PartialDate::new(year, numbers.first().copied(), numbers.get(1).copied())
        .ok_or(InputError::NotADate)
}

/// Reads a typed start date for a precision: a whole date for Exact and Day, a year and month
/// for Month, a year for Year. Unknown has no start date.
pub fn parse_start_date(
    text: &str,
    precision: Precision,
) -> Result<Option<PartialDate>, InputError> {
    if precision == Precision::Unknown {
        return Ok(None);
    }
    let date = parse_date(text).map_err(|e| match e {
        InputError::DateFormat(_) => InputError::DateFormat(precision.example()),
        e => e,
    })?;
    let wanted = match precision {
        Precision::Exact => Precision::Day,
        p => p,
    };
    if date.precision() == wanted {
        Ok(Some(date))
    } else {
        Err(InputError::WrongPrecision(precision.example()))
    }
}

/// Reads a typed whole date (an anchor's date).
pub fn parse_day(text: &str) -> Result<Date, InputError> {
    let date = parse_date(text)?;
    if date.precision() != Precision::Day {
        return Err(InputError::WrongPrecision(Precision::Day.example()));
    }
    Ok(date.first_day())
}

/// Reads a typed time: `14:30` or `14:30:15`, 24-hour, also unpadded (`9:05`).
pub fn parse_time(text: &str) -> Result<Time, InputError> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return Err(InputError::TimeFormat);
    }
    let mut numbers = [0u32; 3];
    for (i, part) in parts.iter().enumerate() {
        let ok = !part.is_empty()
            && part.len() <= 2
            && part.bytes().all(|b| b.is_ascii_digit())
            && (i == 0 || part.len() == 2);
        if !ok {
            return Err(InputError::TimeFormat);
        }
        numbers[i] = part.parse().map_err(|_| InputError::TimeFormat)?;
    }
    Time::new(numbers[0] as i8, numbers[1] as i8, numbers[2] as i8, 0)
        .map_err(|_| InputError::NotATime)
}

/// A time as RGScan shows it: `14:30:15`.
pub fn format_time(time: Time) -> String {
    format!("{:02}:{:02}:{:02}", time.hour(), time.minute(), time.second())
}

/// The default time: noon, which keeps the calendar date safe if software applies a time
/// zone shift (SPECIFICATION §7.1).
pub fn noon() -> Time {
    Time::new(12, 0, 0, 0).expect("noon is a time")
}

/// The time between one photo and the next (SPECIFICATION §7.1): whole seconds, 1 s to 24 h.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Interval(u32);

impl Interval {
    pub const MAX_SECONDS: u32 = 86_400;
    /// 1 s, 10 s, 30 s, 1 min and 5 min.
    pub const PRESETS: [Interval; 5] =
        [Interval(1), Interval(10), Interval(30), Interval(60), Interval(300)];

    pub fn from_seconds(seconds: u32) -> Option<Self> {
        (1..=Self::MAX_SECONDS).contains(&seconds).then_some(Self(seconds))
    }

    /// Reads a typed custom interval in whole seconds.
    pub fn parse(text: &str) -> Result<Self, InputError> {
        let text = text.trim();
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return Err(InputError::Interval);
        }
        text.parse().ok().and_then(Self::from_seconds).ok_or(InputError::Interval)
    }

    pub fn seconds(self) -> u32 {
        self.0
    }
}

impl Default for Interval {
    /// 1 minute (SPECIFICATION §7.1).
    fn default() -> Self {
        Self(60)
    }
}

impl fmt::Display for Interval {
    /// `10 s`, `1 min`, `1 min 30 s`, `2 h`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (h, m, s) = (self.0 / 3600, self.0 / 60 % 60, self.0 % 60);
        let mut parts = Vec::new();
        if h > 0 {
            parts.push(format!("{h} h"));
        }
        if m > 0 {
            parts.push(format!("{m} min"));
        }
        if s > 0 {
            parts.push(format!("{s} s"));
        }
        f.write_str(&parts.join(" "))
    }
}

impl Serialize for PartialDate {
    /// As typed: `"2009-06-14"`, `"2009-06"` or `"2009"`.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PartialDate {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        parse_date(&text).map_err(|e| serde::de::Error::custom(format!("date {text:?}: {e}")))
    }
}

impl Serialize for Interval {
    /// In seconds.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let seconds = u32::deserialize(d)?;
        Interval::from_seconds(seconds).ok_or_else(|| {
            serde::de::Error::custom(format!("interval must be 1 to 86400 seconds, not {seconds}"))
        })
    }
}

/// Saves a time as `"14:30:00"`: `#[serde(with = "crate::dates::time_text")]`.
pub mod time_text {
    use super::*;

    pub fn serialize<S: Serializer>(t: &Time, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format_time(*t))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Time, D::Error> {
        let text = String::deserialize(d)?;
        parse_time(&text).map_err(|e| serde::de::Error::custom(format!("time {text:?}: {e}")))
    }
}

/// Saves an optional time as `"14:30:00"`, or leaves it out.
pub mod opt_time_text {
    use super::*;

    pub fn serialize<S: Serializer>(t: &Option<Time>, s: S) -> Result<S::Ok, S::Error> {
        match t {
            Some(t) => time_text::serialize(t, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Time>, D::Error> {
        #[derive(Deserialize)]
        struct Wrapped(#[serde(with = "time_text")] Time);
        Ok(Option::<Wrapped>::deserialize(d)?.map(|w| w.0))
    }
}

/// Saves a whole date as `"2009-06-16"`.
pub mod day_text {
    use super::*;

    pub fn serialize<S: Serializer>(date: &Date, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&PartialDate::from_date(*date))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Date, D::Error> {
        let text = String::deserialize(d)?;
        parse_day(&text).map_err(|e| serde::de::Error::custom(format!("date {text:?}: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_dates_are_normalised() {
        let norm = |t: &str| parse_date(t).map(|d| d.to_string());
        assert_eq!(norm("2009-06-14").as_deref(), Ok("2009-06-14"));
        assert_eq!(norm("2009-6-14").as_deref(), Ok("2009-06-14"));
        assert_eq!(norm(" 2009-6-4 ").as_deref(), Ok("2009-06-04"));
        assert_eq!(norm("2009-6").as_deref(), Ok("2009-06"));
        assert_eq!(norm("2009").as_deref(), Ok("2009"));
        assert_eq!(norm("2012-2-29").as_deref(), Ok("2012-02-29"));
    }

    #[test]
    fn typed_dates_that_are_refused() {
        let format = Err(InputError::DateFormat("2009-06-14"));
        for text in ["", "09-06-14", "2009/06/14", "2009-06-14-1", "2009-006", "2009--14", "abcd"] {
            assert_eq!(parse_date(text), format, "{text:?}");
        }
        assert_eq!(parse_date("2011-02-29"), Err(InputError::NotADate));
        assert_eq!(parse_date("1900-02-29"), Err(InputError::NotADate));
        assert_eq!(parse_date("2009-13"), Err(InputError::NotADate));
        assert_eq!(parse_date("2009-06-31"), Err(InputError::NotADate));
        assert_eq!(parse_date("2009-0"), Err(InputError::NotADate));
        assert_eq!(parse_date("1799"), Err(InputError::YearOutOfRange));
        assert_eq!(parse_date("2200-01-01"), Err(InputError::YearOutOfRange));
    }

    #[test]
    fn start_dates_must_match_the_precision() {
        let p = |t: &str, pr| parse_start_date(t, pr).map(|d| d.map(|d| d.to_string()));
        assert_eq!(p("2009-6-14", Precision::Exact), Ok(Some("2009-06-14".into())));
        assert_eq!(p("2009-6-14", Precision::Day), Ok(Some("2009-06-14".into())));
        assert_eq!(p("2009-6", Precision::Month), Ok(Some("2009-06".into())));
        assert_eq!(p("2009", Precision::Year), Ok(Some("2009".into())));
        assert_eq!(p("anything", Precision::Unknown), Ok(None));
        assert_eq!(p("2009-06", Precision::Day), Err(InputError::WrongPrecision("2009-06-14")));
        assert_eq!(p("2009-06-14", Precision::Month), Err(InputError::WrongPrecision("2009-06")));
        assert_eq!(p("2009-06", Precision::Year), Err(InputError::WrongPrecision("2009")));
        assert_eq!(p("June", Precision::Month), Err(InputError::DateFormat("2009-06")));
        assert_eq!(
            parse_day("2009-06"),
            Err(InputError::WrongPrecision("2009-06-14")),
            "an anchor needs a whole date"
        );
    }

    #[test]
    fn typed_times() {
        let t = |s: &str| parse_time(s).map(format_time);
        assert_eq!(t("14:30").as_deref(), Ok("14:30:00"));
        assert_eq!(t("9:05").as_deref(), Ok("09:05:00"));
        assert_eq!(t(" 23:59:59 ").as_deref(), Ok("23:59:59"));
        assert_eq!(t("0:00").as_deref(), Ok("00:00:00"));
        for bad in ["", "14", "14:3", "14:30:5", "14.30", "1:2:3:4", "x:30", "123:00"] {
            assert_eq!(parse_time(bad), Err(InputError::TimeFormat), "{bad:?}");
        }
        assert_eq!(parse_time("24:00"), Err(InputError::NotATime));
        assert_eq!(parse_time("12:60"), Err(InputError::NotATime));
    }

    #[test]
    fn intervals() {
        let labels: Vec<String> = Interval::PRESETS.iter().map(|i| i.to_string()).collect();
        assert_eq!(labels, ["1 s", "10 s", "30 s", "1 min", "5 min"]);
        assert_eq!(Interval::default().seconds(), 60);
        assert_eq!(Interval::parse("90").map(|i| i.to_string()).as_deref(), Ok("1 min 30 s"));
        assert_eq!(Interval::parse("86400").map(|i| i.to_string()).as_deref(), Ok("24 h"));
        assert_eq!(Interval::parse("3661").map(|i| i.to_string()).as_deref(), Ok("1 h 1 min 1 s"));
        for bad in ["0", "86401", "", "-5", "1.5", "1 min"] {
            assert_eq!(Interval::parse(bad), Err(InputError::Interval), "{bad:?}");
        }
    }

    #[test]
    fn partial_dates() {
        let d = PartialDate::new(2009, Some(6), None).unwrap();
        assert_eq!(d.first_day(), Date::new(2009, 6, 1).unwrap());
        assert!(d.contains(Date::new(2009, 6, 30).unwrap()));
        assert!(!d.contains(Date::new(2009, 7, 1).unwrap()));
        let y = PartialDate::new(1987, None, None).unwrap();
        assert_eq!(y.first_day(), Date::new(1987, 1, 1).unwrap());
        assert!(PartialDate::new(2009, None, Some(1)).is_none());
        assert_eq!(
            PartialDate::from_date(Date::new(2010, 8, 21).unwrap()).to_string(),
            "2010-08-21"
        );
    }
}
