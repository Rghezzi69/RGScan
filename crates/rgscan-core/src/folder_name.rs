// SPDX-License-Identifier: GPL-3.0-or-later
//! Suggests an event name and date from a scan folder's name (SPECIFICATION §6).
//!
//! | Folder name                     | Date        | Precision | Name               |
//! |---------------------------------|-------------|-----------|--------------------|
//! | `2010-08-21 Emma 5th Birthday`  | 21 Aug 2010 | Day       | Emma 5th Birthday  |
//! | `2009-06 Queensland Holiday`    | Jun 2009    | Month     | Queensland Holiday |
//! | `1987 Christmas`                | 1987        | Year      | Christmas          |
//! | `Grandma's 80th`                | —           | Unknown   | Grandma's 80th     |
//!
//! After the date comes a space, `_` or `-` (several are allowed, as in `2009-06 - Trip`).
//! A date that does not exist (`2011-02-29`), or one not followed by a separator
//! (`1987s`), is not a date: the whole folder name becomes the event name.

use std::fmt;

/// How much of an event's date is known (SPECIFICATION §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    Day,
    Month,
    Year,
    Unknown,
}

impl Precision {
    pub fn label(self) -> &'static str {
        match self {
            Precision::Day => "Day",
            Precision::Month => "Month",
            Precision::Year => "Year",
            Precision::Unknown => "Unknown",
        }
    }
}

/// A date that may be known only to the month or year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartialDate {
    pub year: u16,
    pub month: Option<u8>,
    /// Only with a month.
    pub day: Option<u8>,
}

impl PartialDate {
    /// A real calendar date, or `None`. Years run from 1800 to 2199.
    pub fn new(year: u16, month: Option<u8>, day: Option<u8>) -> Option<Self> {
        if !(1800..=2199).contains(&year) {
            return None;
        }
        match (month, day) {
            (None, Some(_)) => return None,
            (Some(m), _) if !(1..=12).contains(&m) => return None,
            (Some(m), Some(d)) if d == 0 || d > days_in_month(year, m) => return None,
            _ => {}
        }
        Some(Self { year, month, day })
    }

    pub fn precision(&self) -> Precision {
        match (self.month, self.day) {
            (Some(_), Some(_)) => Precision::Day,
            (Some(_), None) => Precision::Month,
            _ => Precision::Year,
        }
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

pub fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

pub fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// What the folder name suggests. The user can change both later (Phase 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSuggestion {
    /// The event name. Empty if the folder name is only a date.
    pub name: String,
    pub date: Option<PartialDate>,
}

impl FolderSuggestion {
    pub fn precision(&self) -> Precision {
        self.date.map_or(Precision::Unknown, |d| d.precision())
    }
}

fn is_separator(c: char) -> bool {
    c == ' ' || c == '_' || c == '-'
}

/// Reads the event name and date from a folder name.
pub fn parse_folder_name(folder: &str) -> FolderSuggestion {
    let folder = folder.trim();
    match parse_date_prefix(folder) {
        Some((date, rest)) => FolderSuggestion {
            name: rest.trim_start_matches(is_separator).trim().to_string(),
            date: Some(date),
        },
        None => FolderSuggestion { name: folder.to_string(), date: None },
    }
}

/// `YYYY`, `YYYY-MM` or `YYYY-MM-DD` at the start, then the end or a separator.
fn parse_date_prefix(s: &str) -> Option<(PartialDate, &str)> {
    let number = |s: &str, len: usize| -> Option<u16> {
        let part = s.get(..len)?;
        part.bytes().all(|b| b.is_ascii_digit()).then(|| part.parse().ok())?
    };
    let year = number(s, 4)?;
    let mut rest = &s[4..];
    let mut month = None;
    let mut day = None;
    // A two-digit part after `-` that is not followed by another digit.
    let two_digits = |rest: &str| -> Option<u8> {
        let tail = rest.strip_prefix('-')?;
        let n = number(tail, 2)?;
        (!tail[2..].starts_with(|c: char| c.is_ascii_digit())).then_some(n as u8)
    };
    if let Some(m) = two_digits(rest) {
        month = Some(m);
        rest = &rest[3..];
        if let Some(d) = two_digits(rest) {
            day = Some(d);
            rest = &rest[3..];
        }
    }
    if !(rest.is_empty() || rest.starts_with(is_separator)) {
        return None;
    }
    // `2009-6` or `2009-06-1`: a date part that is not two digits, so not a date at all.
    if rest.strip_prefix('-').is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit())) {
        return None;
    }
    Some((PartialDate::new(year, month, day)?, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(folder: &str, date: Option<&str>, precision: Precision, name: &str) {
        let s = parse_folder_name(folder);
        assert_eq!(s.date.map(|d| d.to_string()).as_deref(), date, "{folder}");
        assert_eq!(s.precision(), precision, "{folder}");
        assert_eq!(s.name, name, "{folder}");
    }

    #[test]
    fn the_four_patterns() {
        check(
            "2010-08-21 Emma 5th Birthday",
            Some("2010-08-21"),
            Precision::Day,
            "Emma 5th Birthday",
        );
        check(
            "2009-06 Queensland Holiday",
            Some("2009-06"),
            Precision::Month,
            "Queensland Holiday",
        );
        check("1987 Christmas", Some("1987"), Precision::Year, "Christmas");
        check("Grandma's 80th", None, Precision::Unknown, "Grandma's 80th");
    }

    #[test]
    fn separators() {
        check("2010-08-21_Emma", Some("2010-08-21"), Precision::Day, "Emma");
        check("2010-08-21-Emma", Some("2010-08-21"), Precision::Day, "Emma");
        check("2009-06 - Queensland", Some("2009-06"), Precision::Month, "Queensland");
        check("2009-06__ Beach  ", Some("2009-06"), Precision::Month, "Beach");
        check("1987-Christmas", Some("1987"), Precision::Year, "Christmas");
        check("  1987 Christmas", Some("1987"), Precision::Year, "Christmas");
        // Separators inside the name are kept.
        check("2012-03_Beach - Day 1", Some("2012-03"), Precision::Month, "Beach - Day 1");
    }

    #[test]
    fn date_only() {
        check("2009-06", Some("2009-06"), Precision::Month, "");
        check("1987", Some("1987"), Precision::Year, "");
        check("2010-08-21 ", Some("2010-08-21"), Precision::Day, "");
    }

    #[test]
    fn not_dates() {
        for name in [
            "1987s Photos",
            "19870 Photos",
            "2011-02-29 Not a date",
            "2009-13 Holiday",
            "2009-00 Holiday",
            "2009-06-31 Holiday",
            "2009-06-00 Holiday",
            "0099 Ancient",
            "2300 Future",
            "2009-6 Holiday",
            "2009-06-1 Holiday",
            "2009.06 Holiday",
            "Holiday 2009",
            "",
        ] {
            check(name, None, Precision::Unknown, name.trim());
        }
        // A three-digit day is not a day, and the month alone is not taken instead.
        check("2009-06-123 Holiday", None, Precision::Unknown, "2009-06-123 Holiday");
    }

    #[test]
    fn twenty_ninth_of_february() {
        check("2012-02-29 Leap", Some("2012-02-29"), Precision::Day, "Leap");
        check("2000-02-29 Leap", Some("2000-02-29"), Precision::Day, "Leap");
        check("1900-02-29 No", None, Precision::Unknown, "1900-02-29 No");
    }

    #[test]
    fn apostrophes_brackets_and_accents() {
        check(
            "1995 Grandma's 80th (Nana & Pop)",
            Some("1995"),
            Precision::Year,
            "Grandma's 80th (Nana & Pop)",
        );
        check("2003-01 Été à Nouméa", Some("2003-01"), Precision::Month, "Été à Nouméa");
        check("(1990) Party", None, Precision::Unknown, "(1990) Party");
        check("２００９ Wide digits", None, Precision::Unknown, "２００９ Wide digits");
    }
}
