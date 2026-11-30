// SPDX-License-Identifier: GPL-3.0-or-later
//! Metadata already in a scan, as read by ExifTool, and the capture date it holds
//! (SPECIFICATION §7.3, §11).
//!
//! Dates are kept as ExifTool printed them (with `-n`), and parsed here. A scan can hold a
//! date in several places; the first one found, in this order, is the existing date:
//!
//! 1. `EXIF:DateTimeOriginal`
//! 2. `XMP-exif:DateTimeOriginal`
//! 3. `XMP-photoshop:DateCreated` (may be only a year or month)
//! 4. `IPTC:DateCreated`, with `IPTC:TimeCreated`
//! 5. `EXIF:CreateDate` (often the date the photo was digitised, so last)
//!
//! Empty or zero dates (`0000:00:00 00:00:00`) count as no date.

use std::fmt;

use crate::folder_name::PartialDate;

/// What RGScan reads from each scan. Every field is optional: a scan may have none of them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScanMetadata {
    pub exif_date_time_original: Option<String>,
    pub xmp_date_time_original: Option<String>,
    pub xmp_date_created: Option<String>,
    pub iptc_date_created: Option<String>,
    pub iptc_time_created: Option<String>,
    pub exif_create_date: Option<String>,
    /// EXIF orientation, 1–8.
    pub orientation: Option<u16>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Size of the embedded EXIF thumbnail, if there is one.
    pub thumbnail_length: Option<u64>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: Option<String>,
    /// The format ExifTool found from the contents, such as `JPEG` or `TXT`.
    pub file_type: Option<String>,
    /// ExifTool's error for this file, if it could not read it properly.
    pub error: Option<String>,
    pub warning: Option<String>,
}

impl ScanMetadata {
    /// The capture date the scan already has, if any, and where it came from.
    pub fn existing_date(&self) -> Option<ExistingDate> {
        let candidates = [
            (DateSource::ExifDateTimeOriginal, &self.exif_date_time_original),
            (DateSource::XmpDateTimeOriginal, &self.xmp_date_time_original),
            (DateSource::XmpDateCreated, &self.xmp_date_created),
            (DateSource::IptcDateCreated, &self.iptc_date_created),
            (DateSource::ExifCreateDate, &self.exif_create_date),
        ];
        candidates.into_iter().find_map(|(source, raw)| {
            let mut value = DateTimeValue::parse(raw.as_deref()?)?;
            let mut source = source;
            if source == DateSource::IptcDateCreated
                && value.time.is_none()
                && let Some((time, offset)) = self.iptc_time_created.as_deref().and_then(parse_time)
            {
                value.time = Some(time);
                value.offset = offset;
                source = DateSource::IptcDateTimeCreated;
            }
            Some(ExistingDate { value, source })
        })
    }

    /// Problems reading this file, for the user: ExifTool's error, or contents that are not
    /// an image at all.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if let Some(e) = &self.error {
            problems.push(format!("ExifTool could not read this file: {e}"));
        }
        if let Some(t) = &self.file_type
            && !matches!(t.as_str(), "JPEG" | "TIFF" | "PNG")
        {
            problems.push(format!("The file's contents are {t}, not a JPEG, TIFF or PNG image."));
        }
        problems
    }

    /// Orientation as a short description, if it is not the normal one.
    pub fn orientation_label(&self) -> Option<&'static str> {
        Some(match self.orientation? {
            1 => return None,
            2 => "mirrored",
            3 => "rotated 180°",
            4 => "mirrored, upside down",
            5 => "mirrored, rotated",
            6 => "rotated 90° right",
            7 => "mirrored, rotated",
            8 => "rotated 90° left",
            _ => "unknown value",
        })
    }
}

/// Where an existing date was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateSource {
    ExifDateTimeOriginal,
    XmpDateTimeOriginal,
    XmpDateCreated,
    IptcDateCreated,
    IptcDateTimeCreated,
    ExifCreateDate,
}

impl DateSource {
    /// The tag name, as ExifTool writes it.
    pub fn tag(self) -> &'static str {
        match self {
            DateSource::ExifDateTimeOriginal => "EXIF:DateTimeOriginal",
            DateSource::XmpDateTimeOriginal => "XMP-exif:DateTimeOriginal",
            DateSource::XmpDateCreated => "XMP-photoshop:DateCreated",
            DateSource::IptcDateCreated => "IPTC:DateCreated",
            DateSource::IptcDateTimeCreated => "IPTC:DateCreated + TimeCreated",
            DateSource::ExifCreateDate => "EXIF:CreateDate",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingDate {
    pub value: DateTimeValue,
    pub source: DateSource,
}

impl fmt::Display for ExistingDate {
    /// `2009-06-14 12:01:00 (EXIF:DateTimeOriginal)`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.value, self.source.tag())
    }
}

/// A date, possibly partial, with the time and time-zone offset if they were given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateTimeValue {
    pub date: PartialDate,
    /// Hours, minutes, seconds. Only with a full date.
    pub time: Option<(u8, u8, u8)>,
    /// Such as `+10:00` or `Z`.
    pub offset: Option<String>,
}

impl DateTimeValue {
    /// Reads ExifTool's date forms: `2009:06:14 12:01:00`, with optional fractions of a second
    /// and offset, `2009-06-14T12:01:00`, `2009:06`, `2009`, and `20090614`.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (date_part, time_part) = match raw.find([' ', 'T']) {
            Some(i) => (&raw[..i], Some(raw[i + 1..].trim())),
            None => (raw, None),
        };
        let date = parse_date(date_part)?;
        let (time, offset) = match time_part {
            Some(t) if date.day.is_some() && !t.is_empty() => {
                parse_time(t).map_or((None, None), |(t, o)| (Some(t), o))
            }
            _ => (None, None),
        };
        Some(Self { date, time, offset })
    }
}

impl fmt::Display for DateTimeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.date)?;
        if let Some((h, m, s)) = self.time {
            write!(f, " {h:02}:{m:02}:{s:02}")?;
        }
        if let Some(o) = &self.offset {
            write!(f, " {o}")?;
        }
        Ok(())
    }
}

fn digits(s: &str, len: usize) -> Option<u16> {
    (s.len() == len && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

fn parse_date(s: &str) -> Option<PartialDate> {
    if s.len() == 8 && !s.contains([':', '-']) {
        // IPTC's own form, `20090614`.
        return parse_date(&format!("{}:{}:{}", &s[..4], &s[4..6], &s[6..]));
    }
    let parts: Vec<&str> = s.split([':', '-']).collect();
    let year = digits(parts.first()?, 4)?;
    let month = parts.get(1).map(|m| digits(m, 2).map(|m| m as u8)).unwrap_or(Some(0));
    let day = parts.get(2).map(|d| digits(d, 2).map(|d| d as u8)).unwrap_or(Some(0));
    if parts.len() > 3 {
        return None;
    }
    let (month, day) = (month?, day?);
    if year == 0 {
        return None;
    }
    let month = (parts.len() > 1).then_some(month);
    let day = (parts.len() > 2).then_some(day);
    PartialDate::new(year, month, day)
}

/// `12:01:00`, `12:01`, `12:01:00.50+10:00`, `12:01:00Z` or `120100+1000`.
fn parse_time(s: &str) -> Option<((u8, u8, u8), Option<String>)> {
    let s = s.trim();
    let (clock, offset) = match s.find(['+', '-', 'Z']) {
        Some(i) => (&s[..i], Some(s[i..].to_string())),
        None => (s, None),
    };
    let clock = clock.split('.').next()?;
    let parts: Vec<u16> = if clock.contains(':') {
        clock.split(':').map(|p| digits(p, 2)).collect::<Option<_>>()?
    } else if clock.len() == 6 {
        vec![digits(&clock[..2], 2)?, digits(&clock[2..4], 2)?, digits(&clock[4..], 2)?]
    } else {
        return None;
    };
    let (h, m, sec) = match parts[..] {
        [h, m] => (h, m, 0),
        [h, m, s] => (h, m, s),
        _ => return None,
    };
    (h < 24 && m < 60 && sec < 60).then_some(((h as u8, m as u8, sec as u8), offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(raw: &str) -> Option<String> {
        DateTimeValue::parse(raw).map(|d| d.to_string())
    }

    #[test]
    fn exiftool_date_forms() {
        assert_eq!(parsed("2009:06:14 12:01:00").as_deref(), Some("2009-06-14 12:01:00"));
        assert_eq!(parsed("2009:06:14 12:01:00.25").as_deref(), Some("2009-06-14 12:01:00"));
        assert_eq!(
            parsed("2009:06:14 12:01:00+10:00").as_deref(),
            Some("2009-06-14 12:01:00 +10:00")
        );
        assert_eq!(parsed("2009:06:14 12:01:00Z").as_deref(), Some("2009-06-14 12:01:00 Z"));
        assert_eq!(parsed("2009-06-14T12:01:00").as_deref(), Some("2009-06-14 12:01:00"));
        assert_eq!(parsed("2009:06:14 12:01").as_deref(), Some("2009-06-14 12:01:00"));
        assert_eq!(parsed("2009:06:14").as_deref(), Some("2009-06-14"));
        assert_eq!(parsed("2009:06").as_deref(), Some("2009-06"));
        assert_eq!(parsed("2009").as_deref(), Some("2009"));
        assert_eq!(parsed("20090614").as_deref(), Some("2009-06-14"));
        // A time that cannot be read leaves the date.
        assert_eq!(parsed("2009:06:14 25:00:00").as_deref(), Some("2009-06-14"));
    }

    #[test]
    fn empty_and_zero_dates_are_no_date() {
        for raw in [
            "",
            "    :  :     :  :  ",
            "0000:00:00 00:00:00",
            "2009:13:01",
            "2009:02:30",
            "junk",
            "2009:06:14:01",
        ] {
            assert_eq!(parsed(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn the_first_date_found_is_used() {
        let mut m = ScanMetadata {
            exif_create_date: Some("2026:11:28 14:03:12".into()),
            iptc_date_created: Some("2001:02:03".into()),
            iptc_time_created: Some("04:05:06+10:00".into()),
            xmp_date_created: Some("1999:12".into()),
            ..ScanMetadata::default()
        };
        assert_eq!(m.existing_date().unwrap().to_string(), "1999-12 (XMP-photoshop:DateCreated)");
        m.xmp_date_created = None;
        assert_eq!(
            m.existing_date().unwrap().to_string(),
            "2001-02-03 04:05:06 +10:00 (IPTC:DateCreated + TimeCreated)"
        );
        m.iptc_time_created = None;
        assert_eq!(m.existing_date().unwrap().to_string(), "2001-02-03 (IPTC:DateCreated)");
        m.iptc_date_created = None;
        assert_eq!(m.existing_date().unwrap().source, DateSource::ExifCreateDate);
        m.xmp_date_time_original = Some("2005:01:01 10:00:00".into());
        assert_eq!(m.existing_date().unwrap().source, DateSource::XmpDateTimeOriginal);
        m.exif_date_time_original = Some("0000:00:00 00:00:00".into());
        assert_eq!(m.existing_date().unwrap().source, DateSource::XmpDateTimeOriginal);
        m.exif_date_time_original = Some("1987:12:25 09:30:00".into());
        assert_eq!(
            m.existing_date().unwrap().to_string(),
            "1987-12-25 09:30:00 (EXIF:DateTimeOriginal)"
        );
        assert_eq!(ScanMetadata::default().existing_date(), None);
    }

    #[test]
    fn problems() {
        assert!(ScanMetadata::default().problems().is_empty());
        let ok = ScanMetadata { file_type: Some("JPEG".into()), ..ScanMetadata::default() };
        assert!(ok.problems().is_empty());
        let text = ScanMetadata { file_type: Some("TXT".into()), ..ScanMetadata::default() };
        assert_eq!(
            text.problems(),
            ["The file's contents are TXT, not a JPEG, TIFF or PNG image."]
        );
        let bad = ScanMetadata { error: Some("Corrupted JPEG".into()), ..ScanMetadata::default() };
        assert_eq!(bad.problems().len(), 1);
    }

    #[test]
    fn orientation_labels() {
        let m = |o| ScanMetadata { orientation: Some(o), ..ScanMetadata::default() };
        assert_eq!(m(1).orientation_label(), None);
        assert_eq!(m(6).orientation_label(), Some("rotated 90° right"));
        assert_eq!(ScanMetadata::default().orientation_label(), None);
    }
}
