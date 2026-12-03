// SPDX-License-Identifier: GPL-3.0-or-later
//! The processing logs of an export (SPECIFICATION §10.3, §10.4): in `_RGScan\logs\`,
//! `<event folder> <export time>.jsonl` and `.csv`. The JSONL log gets one line per record,
//! synced to disk before the export goes on, so Resume knows exactly which files are done.
//! The CSV has one row per file, starts with a UTF-8 byte-order mark so Excel reads accents
//! correctly, and is for people.
//!
//! Times are local time with the UTC offset, such as `2026-12-01T14:03:12+10:00` (the
//! maintainer's decision, Phase 1). RGScan's own debug log stays in UTC.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::guard::ScansGuard;

/// Now, as local time with the UTC offset: `2026-12-01T14:03:12+10:00`.
pub fn local_now() -> String {
    jiff::ZonedDateTime::now().strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Now, for a file name: `2026-12-01 140312`.
pub fn local_now_for_name() -> String {
    jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H%M%S").to_string()
}

/// One file's record (SPECIFICATION §10.4), with the final file's SHA-256 for Resume.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub time: String,
    pub source_path: String,
    pub source_filename: String,
    /// front, enhanced or back.
    pub role: String,
    pub source_size: u64,
    pub source_sha256: String,
    pub image_data_hash: String,
    pub final_path: String,
    pub final_filename: String,
    pub final_sha256: String,
    pub sequence: u32,
    pub precision: String,
    pub assigned_date_time: String,
    pub interval: String,
    pub rotation: String,
    pub tags_written: Vec<String>,
    pub existing_date_decision: String,
    pub rgscan_version: String,
    pub exiftool_version: String,
    /// "written", or "failed: <reason>".
    pub result: String,
    pub warnings: Vec<String>,
}

/// One line of the JSONL log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogRecord {
    Start {
        time: String,
        event_folder: String,
        plan_fingerprint: String,
        rgscan_version: String,
        exiftool_version: String,
        files: usize,
    },
    /// Resume continues an earlier start.
    Resume {
        time: String,
        plan_fingerprint: String,
    },
    File(Box<FileRecord>),
    /// A brief lock was waited for (SPECIFICATION §10.2).
    Retry {
        time: String,
        path: String,
        attempt: usize,
        error: String,
    },
    /// How files and the folder were renamed (the maintainer's request, 2026-12-03), and
    /// other facts worth keeping.
    Note {
        time: String,
        text: String,
    },
    Finish {
        time: String,
        result: String,
        files_written: usize,
    },
}

const CSV_HEADER: [&str; 20] = [
    "time",
    "source path",
    "source filename",
    "role",
    "source size",
    "source SHA-256",
    "image data hash",
    "final path",
    "final filename",
    "final SHA-256",
    "sequence",
    "precision",
    "assigned date/time",
    "interval",
    "rotation",
    "tags written",
    "existing-date decision",
    "RGScan version",
    "ExifTool version",
    "result; warnings",
];

fn guarded(guard: &ScansGuard, path: &Path) -> io::Result<()> {
    guard.check(path).map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))
}

/// The two log files of one export.
#[derive(Debug)]
pub struct ExportLog {
    jsonl: File,
    csv: csv::Writer<File>,
    pub jsonl_path: PathBuf,
    pub csv_path: PathBuf,
}

impl ExportLog {
    /// Creates `<logs_dir>/<event folder> <stamp>.jsonl` and `.csv`. Never replaces a file.
    pub fn create(
        logs_dir: &Path,
        event_folder: &str,
        stamp: &str,
        guard: &ScansGuard,
    ) -> io::Result<Self> {
        let base = format!("{event_folder} {stamp}");
        let jsonl_path = logs_dir.join(format!("{base}.jsonl"));
        let csv_path = logs_dir.join(format!("{base}.csv"));
        guarded(guard, &jsonl_path)?;
        guarded(guard, &csv_path)?;
        std::fs::create_dir_all(logs_dir)?;
        let new = |p: &Path| OpenOptions::new().write(true).create_new(true).open(p);
        let jsonl = new(&jsonl_path)?;
        let mut csv_file = new(&csv_path)?;
        csv_file.write_all("\u{feff}".as_bytes())?;
        let mut csv = csv::Writer::from_writer(csv_file);
        csv.write_record(CSV_HEADER)?;
        csv.flush()?;
        Ok(Self { jsonl, csv, jsonl_path, csv_path })
    }

    /// Opens an earlier export's logs to add to them (Resume). A line cut off by a crash is
    /// removed first (it is RGScan's own log), so the log reads back cleanly.
    pub fn reopen(jsonl_path: &Path, guard: &ScansGuard) -> io::Result<Self> {
        let csv_path = jsonl_path.with_extension("csv");
        guarded(guard, jsonl_path)?;
        guarded(guard, &csv_path)?;
        let bytes = std::fs::read(jsonl_path)?;
        let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        if complete < bytes.len() {
            OpenOptions::new().write(true).open(jsonl_path)?.set_len(complete as u64)?;
        }
        let append = |p: &Path| OpenOptions::new().append(true).open(p);
        let jsonl = append(jsonl_path)?;
        let csv = csv::WriterBuilder::new().has_headers(false).from_writer(append(&csv_path)?);
        Ok(Self { jsonl, csv, jsonl_path: jsonl_path.to_path_buf(), csv_path })
    }

    /// Appends a record and syncs it to disk; a file record also goes into the CSV.
    pub fn record(&mut self, record: &LogRecord) -> io::Result<()> {
        let mut line = serde_json::to_string(record).map_err(io::Error::other)?;
        line.push('\n');
        self.jsonl.write_all(line.as_bytes())?;
        self.jsonl.sync_data()?;
        if let LogRecord::File(f) = record {
            let mut result = f.result.clone();
            if !f.warnings.is_empty() {
                result = format!("{result}; {}", f.warnings.join("; "));
            }
            self.csv.write_record([
                f.time.as_str(),
                &f.source_path,
                &f.source_filename,
                &f.role,
                &f.source_size.to_string(),
                &f.source_sha256,
                &f.image_data_hash,
                &f.final_path,
                &f.final_filename,
                &f.final_sha256,
                &f.sequence.to_string(),
                &f.precision,
                &f.assigned_date_time,
                &f.interval,
                &f.rotation,
                &f.tags_written.join("; "),
                &f.existing_date_decision,
                &f.rgscan_version,
                &f.exiftool_version,
                &result,
            ])?;
            self.csv.flush()?;
            self.csv.get_ref().sync_data()?;
        }
        Ok(())
    }
}

/// Reads a JSONL log back, for Resume. A last line cut off by a crash is ignored; any other
/// unreadable line is an error, never skipped.
pub fn read_log(path: &Path) -> io::Result<Vec<LogRecord>> {
    let lines: Vec<String> = BufReader::new(File::open(path)?).lines().collect::<Result<_, _>>()?;
    let mut records = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str(line) {
            Ok(r) => records.push(r),
            Err(_) if i + 1 == lines.len() => break,
            Err(e) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("line {} of {}: {e}", i + 1, path.display()),
                ));
            }
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_record(name: &str) -> LogRecord {
        LogRecord::File(Box::new(FileRecord {
            time: "2026-12-03T14:03:12+10:00".into(),
            source_filename: "FastFoto_0001.jpg".into(),
            final_filename: name.into(),
            result: "written".into(),
            warnings: vec!["Kept date 2009-06-20 doesn't match this event (2009-06-14).".into()],
            tags_written: vec!["XMP-dc:Title=Été à Nouméa".into(), "XMP-dc:Subject=beach".into()],
            ..FileRecord::default()
        }))
    }

    #[test]
    fn local_times_have_the_utc_offset() {
        let t = local_now();
        // 2026-12-03T14:03:12+10:00
        assert_eq!(t.len(), 25, "{t}");
        assert_eq!(&t[10..11], "T");
        assert!(matches!(&t[19..20], "+" | "-"), "{t}");
        assert_eq!(&t[22..23], ":");
        assert_eq!(local_now_for_name().len(), 17);
    }

    #[test]
    fn records_are_written_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("_RGScan").join("logs");
        let guard = ScansGuard::default();
        let event = "2003-01 Été à Nouméa";
        let mut log = ExportLog::create(&logs, event, "2026-12-03 140312", &guard).unwrap();
        let start = LogRecord::Start {
            time: local_now(),
            event_folder: event.into(),
            plan_fingerprint: "abc".into(),
            rgscan_version: "0.5.0".into(),
            exiftool_version: "13.64".into(),
            files: 1,
        };
        log.record(&start).unwrap();
        log.record(&file_record("2003-01 Été à Nouméa 0001.jpg")).unwrap();
        let note = "rename method: native no-replace rename";
        log.record(&LogRecord::Note { time: local_now(), text: note.into() }).unwrap();
        assert_eq!(log.jsonl_path, logs.join("2003-01 Été à Nouméa 2026-12-03 140312.jsonl"));
        let records = read_log(&log.jsonl_path).unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0], start);
        assert_eq!(records[1], file_record("2003-01 Été à Nouméa 0001.jpg"));

        // The CSV starts with a byte-order mark and keeps accents.
        let csv = std::fs::read(&log.csv_path).unwrap();
        assert!(csv.starts_with("\u{feff}time,source path".as_bytes()));
        let text = String::from_utf8(csv).unwrap();
        assert!(text.contains("XMP-dc:Title=Été à Nouméa; XMP-dc:Subject=beach"), "{text}");
        assert!(text.contains("written; Kept date 2009-06-20"), "{text}");
        assert_eq!(text.lines().count(), 2, "the header and one file");

        // Never replaced.
        let again = ExportLog::create(&logs, event, "2026-12-03 140312", &guard);
        assert_eq!(again.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_line_cut_off_by_a_crash_is_dropped_and_resume_adds_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let guard = ScansGuard::default();
        let mut log = ExportLog::create(dir.path(), "E", "1", &guard).unwrap();
        log.record(&file_record("a.jpg")).unwrap();
        let path = log.jsonl_path.clone();
        drop(log);
        // A crash mid-line.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(br#"{"kind":"file","time":"20"#).unwrap();
        drop(f);
        assert_eq!(read_log(&path).unwrap().len(), 1);
        let mut log = ExportLog::reopen(&path, &guard).unwrap();
        log.record(&file_record("b.jpg")).unwrap();
        assert_eq!(read_log(&path).unwrap(), [file_record("a.jpg"), file_record("b.jpg")]);
        // A damaged line in the middle is reported, never skipped.
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.insert_str(0, "not json\n");
        std::fs::write(&path, text).unwrap();
        assert_eq!(read_log(&path).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn logs_are_never_written_in_the_scans_root() {
        let dir = tempfile::tempdir().unwrap();
        let guard = ScansGuard::new(Some(dir.path().to_path_buf()));
        assert!(ExportLog::create(&dir.path().join("logs"), "E", "1", &guard).is_err());
        assert!(!dir.path().join("logs").exists());
    }
}
