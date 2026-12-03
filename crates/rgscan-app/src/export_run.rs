// SPDX-License-Identifier: GPL-3.0-or-later
//! The export run (SPECIFICATION §10; ROADMAP Phase 4c): the frozen plan carried out file by
//! file on a background thread, with the processing logs, stopping at the first failure,
//! and Resume. It joins the steps of `rgscan-files` and `rgscan-metadata`; it decides
//! nothing about names or tags (the plan holds them) and never writes under the scans root
//! (every write goes through the scans guard).
//!
//! The order for each file (§10.2): stamp and hash the scan; clear a temporary file left by
//! an interrupted run; read the scan's tags and image data hash; write the copy with `-o`;
//! read it back and verify; check the scan is unchanged; hash the copy; give it its final
//! name without replacing anything; check the scan again; log it. When every file is done,
//! the folder is renamed from `<folder>.rgscan-incomplete` to its final name.
//!
//! Connected to the window in milestone 4d.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rgscan_core::model::Role;
use rgscan_core::plan::{ExportPlan, FilePlan};
use rgscan_core::project::ExportRecord;
use rgscan_files::ScansGuard;
use rgscan_files::export_folder::ExportFolder;
use rgscan_files::export_log::{
    ExportLog, FileRecord, LogRecord, local_now, local_now_for_name, read_log,
};
use rgscan_files::retry::Retry;
use rgscan_files::source_check::{available_space, sha256_file, space_needed, stamp};
use rgscan_metadata::{
    ExifTool, ReadBack, WriteRequest, read_back, tags_for_log, tags_to_check, verify, write_copy,
};

/// Everything an export needs.
#[derive(Debug, Clone)]
pub struct ExportJob {
    pub plan: ExportPlan,
    /// The event's scan folder: the plan's sources are names in it.
    pub scan_folder: PathBuf,
    pub archive_root: PathBuf,
    /// `<archive root>\_RGScan\logs`.
    pub logs_dir: PathBuf,
    pub guard: ScansGuard,
    /// The interval, for the log.
    pub interval: String,
    pub rgscan_version: String,
    pub exiftool_version: String,
    /// Continue this unfinished export (its JSONL log) instead of starting a new one.
    pub resume: Option<PathBuf>,
    /// For tests: fail (or, with `crash`, stop as a crash would) at a step of a file.
    pub fault: Option<Fault>,
}

/// The steps of one file, in order (for failure injection and messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    HashSource,
    ClearTemp,
    ReadSource,
    Write,
    ReadCopy,
    Verify,
    SourceUnchanged,
    HashCopy,
    Rename,
    SourceStillUnchanged,
    Log,
}

/// A failure injected by a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fault {
    /// The plan's file index.
    pub file: usize,
    pub step: Step,
    /// Stop on the spot, with no cleanup and no closing log line, as a crash or power cut.
    pub crash: bool,
}

/// Where the export is, for the progress line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// From 1.
    pub file: usize,
    pub total: usize,
    /// The file being written (its final name).
    pub name: String,
    pub remaining: Option<Duration>,
}

impl Progress {
    /// "File 123 of 512 · about 4 min left" (the maintainer's request, 2026-12-03).
    pub fn text(&self) -> String {
        let mut text = format!("File {} of {}", self.file, self.total);
        if let Some(left) = self.remaining {
            text.push_str(" · ");
            text.push_str(&time_left(left));
        }
        text
    }
}

/// "about 4 min left", "less than a minute left", "about 1 h 20 min left".
pub fn time_left(left: Duration) -> String {
    let minutes = left.as_secs().div_ceil(60);
    match minutes {
        0 | 1 if left.as_secs() < 60 => "less than a minute left".into(),
        m if m < 60 => format!("about {m} min left"),
        m => format!("about {} h {} min left", m / 60, m % 60),
    }
}

/// Where the time went, for the log and the report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    /// SHA-256 of the scans and of the copies.
    pub hashing: Duration,
    /// ExifTool: reading the scans, writing and reading back the copies.
    pub exiftool: Duration,
    pub total: Duration,
}

/// How an export ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Finished {
        folder: PathBuf,
        files: usize,
        warnings: usize,
        log: PathBuf,
        /// The methods used, for the summary.
        methods: Vec<String>,
        timings: Timings,
    },
    /// Stopped by a failure; finished files stay in the incomplete folder for Resume.
    Failed {
        reason: String,
        files_done: usize,
        log: Option<PathBuf>,
    },
    Cancelled {
        files_done: usize,
        log: PathBuf,
    },
    /// Only with an injected crash.
    Crashed,
}

/// What happens to the project's export record, so the caller can save it.
pub trait Recorder {
    fn record(&mut self, record: &ExportRecord);
}

impl<F: FnMut(&ExportRecord)> Recorder for F {
    fn record(&mut self, record: &ExportRecord) {
        self(record)
    }
}

struct Run<'a> {
    job: &'a ExportJob,
    tool: &'a mut ExifTool,
    log: ExportLog,
    folder: ExportFolder,
    timings: Timings,
    retries: Vec<(String, usize, String)>,
    methods: BTreeMap<String, usize>,
}

fn role_text(role: Role) -> &'static str {
    match role {
        Role::Front => "front",
        Role::Enhanced => "enhanced",
        Role::Back => "back",
    }
}

fn fault(job: &ExportJob, index: usize, step: Step) -> Result<(), Failure> {
    match job.fault {
        Some(f) if f.file == index && f.step == step => {
            if f.crash {
                Err(Failure::Crash)
            } else {
                Err(Failure::Step(step, "injected failure (test)".into()))
            }
        }
        _ => Ok(()),
    }
}

#[derive(Debug)]
enum Failure {
    Step(Step, String),
    Crash,
}

impl Failure {
    fn reason(&self, file: &FilePlan) -> String {
        match self {
            Failure::Step(step, why) => {
                format!("{} ({}): {why} [{step:?}]", file.final_name, file.source)
            }
            Failure::Crash => "crash".into(),
        }
    }
}

fn at(step: Step) -> impl Fn(String) -> Failure {
    move |why| Failure::Step(step, why)
}

impl Run<'_> {
    fn flush_retries(&mut self) {
        for (path, attempt, error) in std::mem::take(&mut self.retries) {
            tracing::info!("waiting for a brief lock on {path} (try {attempt}): {error}");
            let _ = self.log.record(&LogRecord::Retry { time: local_now(), path, attempt, error });
        }
    }

    fn timed<T>(slot: &mut Duration, f: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let out = f();
        *slot += start.elapsed();
        out
    }

    /// Writes, checks and places one file. Returns its log record.
    fn export_file(&mut self, index: usize, f: &FilePlan) -> Result<FileRecord, Failure> {
        let job = self.job;
        let source = job.scan_folder.join(&f.source);
        let temp = self.folder.path_of(&f.temp_name);
        let before = stamp(&source).map_err(|e| at(Step::HashSource)(e.to_string()))?;
        fault(job, index, Step::HashSource)?;
        let source_sha = Self::timed(&mut self.timings.hashing, || sha256_file(&source))
            .map_err(|e| at(Step::HashSource)(e.to_string()))?;

        fault(job, index, Step::ClearTemp)?;
        let mut on_retry = Vec::new();
        let cleared = self.folder.remove_temp(&f.temp_name, |r: &Retry| {
            on_retry.push((temp.display().to_string(), r.attempt, r.error.to_string()))
        });
        self.retries.extend(on_retry);
        cleared.map_err(|e| at(Step::ClearTemp)(e.to_string()))?;

        let tags = tags_to_check(f);
        fault(job, index, Step::ReadSource)?;
        let src: ReadBack =
            Self::timed(&mut self.timings.exiftool, || read_back(self.tool, &source, &tags))
                .map_err(|e| at(Step::ReadSource)(e.to_string()))?;

        fault(job, index, Step::Write)?;
        let request = WriteRequest {
            source: &source,
            output: &temp,
            tags: &f.tags,
            file_date: f.file_date,
            iptc_iim: job.plan.iptc_iim,
        };
        let guard = &job.guard;
        Self::timed(&mut self.timings.exiftool, || write_copy(self.tool, &request, guard))
            .map_err(|e| at(Step::Write)(e.to_string()))?;

        fault(job, index, Step::ReadCopy)?;
        let copy = Self::timed(&mut self.timings.exiftool, || read_back(self.tool, &temp, &tags))
            .map_err(|e| at(Step::ReadCopy)(e.to_string()))?;
        fault(job, index, Step::Verify)?;
        let differences = verify(f, &copy, &src);
        if !differences.is_empty() {
            return Err(at(Step::Verify)(format!(
                "the copy does not match: {}",
                differences.join("; ")
            )));
        }

        fault(job, index, Step::SourceUnchanged)?;
        let unchanged = |step| {
            let now = stamp(&source).map_err(|e| at(step)(e.to_string()))?;
            if now == before {
                Ok(())
            } else {
                Err(at(step)("the scan changed while it was being exported".into()))
            }
        };
        unchanged(Step::SourceUnchanged)?;

        fault(job, index, Step::HashCopy)?;
        let final_sha = Self::timed(&mut self.timings.hashing, || sha256_file(&temp))
            .map_err(|e| at(Step::HashCopy)(e.to_string()))?;

        fault(job, index, Step::Rename)?;
        let mut on_retry = Vec::new();
        let placed = self.folder.place(&f.temp_name, &f.final_name, |r: &Retry| {
            on_retry.push((temp.display().to_string(), r.attempt, r.error.to_string()))
        });
        self.retries.extend(on_retry);
        let method = placed.map_err(|e| at(Step::Rename)(e.to_string()))?;
        *self.methods.entry(format!("files: {method}")).or_default() += 1;

        fault(job, index, Step::SourceStillUnchanged)?;
        unchanged(Step::SourceStillUnchanged)?;

        Ok(FileRecord {
            time: local_now(),
            source_path: source.display().to_string(),
            source_filename: f.source.clone(),
            role: role_text(f.role).into(),
            source_size: before.size,
            source_sha256: source_sha,
            image_data_hash: src.image_data_hash.unwrap_or_default(),
            final_path: job
                .archive_root
                .join(&job.plan.folder)
                .join(&f.final_name)
                .display()
                .to_string(),
            final_filename: f.final_name.clone(),
            final_sha256: final_sha,
            sequence: f.seq,
            precision: format!("{:?}", job.plan.precision),
            assigned_date_time: f.notes.assigned.clone(),
            interval: job.interval.clone(),
            rotation: f.notes.rotation.clone(),
            tags_written: tags_for_log(&f.tags),
            existing_date_decision: f.notes.decision.clone(),
            rgscan_version: job.rgscan_version.clone(),
            exiftool_version: job.exiftool_version.clone(),
            result: "written".into(),
            warnings: f.notes.warnings.clone(),
        })
    }

    /// Resume: a file already given its final name but not logged (a crash between the
    /// rename and the log line) is checked like a new copy, and kept only if it is right.
    fn adopt(&mut self, f: &FilePlan) -> Result<FileRecord, String> {
        let job = self.job;
        let source = job.scan_folder.join(&f.source);
        let placed = self.folder.path_of(&f.final_name);
        let tags = tags_to_check(f);
        let src = read_back(self.tool, &source, &tags).map_err(|e| e.to_string())?;
        let copy = read_back(self.tool, &placed, &tags).map_err(|e| e.to_string())?;
        let differences = verify(f, &copy, &src);
        if !differences.is_empty() {
            return Err(format!(
                "{} is in the unfinished export but is not right ({}). Move the folder \"{}\" aside and export again.",
                f.final_name,
                differences.join("; "),
                job.plan.incomplete_folder
            ));
        }
        let stamp = stamp(&source).map_err(|e| e.to_string())?;
        Ok(FileRecord {
            time: local_now(),
            source_path: source.display().to_string(),
            source_filename: f.source.clone(),
            role: role_text(f.role).into(),
            source_size: stamp.size,
            source_sha256: sha256_file(&source).map_err(|e| e.to_string())?,
            image_data_hash: src.image_data_hash.unwrap_or_default(),
            final_path: job
                .archive_root
                .join(&job.plan.folder)
                .join(&f.final_name)
                .display()
                .to_string(),
            final_filename: f.final_name.clone(),
            final_sha256: sha256_file(&placed).map_err(|e| e.to_string())?,
            sequence: f.seq,
            precision: format!("{:?}", job.plan.precision),
            assigned_date_time: f.notes.assigned.clone(),
            interval: job.interval.clone(),
            rotation: f.notes.rotation.clone(),
            tags_written: tags_for_log(&f.tags),
            existing_date_decision: f.notes.decision.clone(),
            rgscan_version: job.rgscan_version.clone(),
            exiftool_version: job.exiftool_version.clone(),
            result: "written (found after an interruption, checked)".into(),
            warnings: f.notes.warnings.clone(),
        })
    }
}

/// The files an earlier run finished, by final name, from its log, each checked against the
/// file in the folder.
fn finished_earlier(
    job: &ExportJob,
    log: &Path,
    folder: &ExportFolder,
) -> Result<HashSet<String>, String> {
    let records = read_log(log)
        .map_err(|e| format!("The log of the unfinished export could not be read: {e}"))?;
    let fingerprint = records.iter().find_map(|r| match r {
        LogRecord::Start { plan_fingerprint, .. } => Some(plan_fingerprint.clone()),
        _ => None,
    });
    if fingerprint.as_deref() != Some(job.plan.fingerprint.as_str()) {
        return Err(format!(
            "The event has changed since this export started, so it cannot be resumed. Move the folder \"{}\" aside and export again.",
            job.plan.incomplete_folder
        ));
    }
    let mut done = HashSet::new();
    for r in records {
        let LogRecord::File(f) = r else { continue };
        if !f.result.starts_with("written") {
            continue;
        }
        let path = folder.path_of(&f.final_filename);
        let ok = sha256_file(&path).is_ok_and(|h| h == f.final_sha256);
        if !ok {
            return Err(format!(
                "{} is missing or changed since it was exported, so the export cannot be resumed. Move the folder \"{}\" aside and export again.",
                f.final_filename, job.plan.incomplete_folder
            ));
        }
        done.insert(f.final_filename);
    }
    Ok(done)
}

/// Runs the export. `progress` is told before each file; `recorder` gets the project's
/// export record when the export starts and when it ends. `cancel` stops it after the file
/// being written.
pub fn run(
    job: &ExportJob,
    tool: &mut ExifTool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(&Progress),
    mut recorder: impl Recorder,
) -> Outcome {
    let started_at = Instant::now();
    let plan = &job.plan;
    let fail = |reason: String, log: Option<PathBuf>| {
        tracing::warn!("export of {} failed: {reason}", plan.folder);
        Outcome::Failed { reason, files_done: 0, log }
    };

    // The folder and the logs: new, or the unfinished ones (Resume).
    let (folder, log, done, mut record) = match &job.resume {
        None => {
            // Free space for what will be written (§10.1 step 3).
            let mut bytes = 0u64;
            for f in &plan.files {
                match stamp(&job.scan_folder.join(&f.source)) {
                    Ok(s) => bytes += s.size,
                    Err(e) => return fail(format!("{} cannot be read: {e}", f.source), None),
                }
            }
            match available_space(&job.archive_root) {
                Ok(free) if free >= space_needed(bytes) => {}
                Ok(free) => {
                    return fail(
                        format!(
                            "Not enough free space on the archive drive: the export needs {} MB (110% of {} MB) and {} MB are free.",
                            space_needed(bytes) / 1_000_000,
                            bytes / 1_000_000,
                            free / 1_000_000
                        ),
                        None,
                    );
                }
                Err(e) => {
                    return fail(
                        format!("The free space on the archive drive could not be read: {e}"),
                        None,
                    );
                }
            }
            let folder =
                match ExportFolder::create(&job.archive_root, &plan.folder, job.guard.clone()) {
                    Ok(f) => f,
                    Err(e) => {
                        return fail(format!("The archive folder could not be created: {e}"), None);
                    }
                };
            let mut log = match ExportLog::create(
                &job.logs_dir,
                &plan.folder,
                &local_now_for_name(),
                &job.guard,
            ) {
                Ok(l) => l,
                Err(e) => {
                    return fail(format!("The processing log could not be created: {e}"), None);
                }
            };
            let start = LogRecord::Start {
                time: local_now(),
                event_folder: plan.folder.clone(),
                plan_fingerprint: plan.fingerprint.clone(),
                rgscan_version: job.rgscan_version.clone(),
                exiftool_version: job.exiftool_version.clone(),
                files: plan.files.len(),
            };
            if let Err(e) = log.record(&start) {
                return fail(
                    format!("The processing log could not be written: {e}"),
                    Some(log.jsonl_path),
                );
            }
            let record = ExportRecord {
                folder: plan.folder.clone(),
                plan_fingerprint: plan.fingerprint.clone(),
                log: log
                    .jsonl_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                started: local_now(),
                finished: None,
                complete: false,
                files: 0,
            };
            (folder, log, HashSet::new(), record)
        }
        Some(log_path) => {
            let folder =
                match ExportFolder::reopen(&job.archive_root, &plan.folder, job.guard.clone()) {
                    Ok(f) => f,
                    Err(e) => {
                        return fail(format!("The unfinished export cannot be resumed: {e}"), None);
                    }
                };
            let done = match finished_earlier(job, log_path, &folder) {
                Ok(d) => d,
                Err(reason) => return fail(reason, Some(log_path.clone())),
            };
            let mut log = match ExportLog::reopen(log_path, &job.guard) {
                Ok(l) => l,
                Err(e) => {
                    return fail(format!("The processing log could not be opened: {e}"), None);
                }
            };
            let resume =
                LogRecord::Resume { time: local_now(), plan_fingerprint: plan.fingerprint.clone() };
            if let Err(e) = log.record(&resume) {
                return fail(
                    format!("The processing log could not be written: {e}"),
                    Some(log.jsonl_path),
                );
            }
            let record = ExportRecord {
                folder: plan.folder.clone(),
                plan_fingerprint: plan.fingerprint.clone(),
                log: log_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                started: local_now(),
                finished: None,
                complete: false,
                files: done.len(),
            };
            (folder, log, done, record)
        }
    };
    recorder.record(&record);

    let mut run = Run {
        job,
        tool,
        log,
        folder,
        timings: Timings::default(),
        retries: Vec::new(),
        methods: BTreeMap::new(),
    };
    let total = plan.files.len();
    let mut written = done.len();
    let mut warnings = 0;
    let mut timed_files = 0u32;
    let run_started = Instant::now();
    for (index, f) in plan.files.iter().enumerate() {
        if done.contains(&f.final_name) {
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = run.log.record(&LogRecord::Finish {
                time: local_now(),
                result: "cancelled".into(),
                files_written: written,
            });
            record.files = written;
            recorder.record(&record);
            return Outcome::Cancelled { files_done: written, log: run.log.jsonl_path.clone() };
        }
        let remaining = (timed_files > 0).then(|| {
            let per_file = run_started.elapsed() / timed_files;
            per_file * (total - written) as u32
        });
        progress(&Progress { file: written + 1, total, name: f.final_name.clone(), remaining });

        // A final file already there and not logged: an interruption after its rename.
        let file_record = if job.resume.is_some() && run.folder.path_of(&f.final_name).exists() {
            run.adopt(f).map_err(|why| Failure::Step(Step::Verify, why))
        } else {
            run.export_file(index, f)
        };
        run.flush_retries();
        let outcome = file_record.and_then(|r| {
            fault(job, index, Step::Log)?;
            run.log
                .record(&LogRecord::File(Box::new(r.clone())))
                .map_err(|e| at(Step::Log)(e.to_string()))?;
            Ok(r)
        });
        match outcome {
            Ok(r) => {
                written += 1;
                warnings += r.warnings.len();
                timed_files += 1;
            }
            Err(Failure::Crash) => return Outcome::Crashed,
            Err(failure) => {
                let reason = failure.reason(f);
                let mut on_retry = Vec::new();
                let _ = run.folder.remove_temp(&f.temp_name, |r: &Retry| on_retry.push(r.attempt));
                let failed = FileRecord {
                    time: local_now(),
                    source_filename: f.source.clone(),
                    final_filename: f.final_name.clone(),
                    sequence: f.seq,
                    role: role_text(f.role).into(),
                    result: format!("failed: {reason}"),
                    rgscan_version: job.rgscan_version.clone(),
                    exiftool_version: job.exiftool_version.clone(),
                    ..FileRecord::default()
                };
                let _ = run.log.record(&LogRecord::File(Box::new(failed)));
                let _ = run.log.record(&LogRecord::Finish {
                    time: local_now(),
                    result: format!("failed: {reason}"),
                    files_written: written,
                });
                record.files = written;
                recorder.record(&record);
                tracing::warn!("export of {} stopped: {reason}", plan.folder);
                return Outcome::Failed {
                    reason,
                    files_done: written,
                    log: Some(run.log.jsonl_path.clone()),
                };
            }
        }
    }

    // Every file verified: the folder gets its final name (§10.1 step 6).
    let Run { mut log, folder, mut timings, methods, .. } = run;
    let mut folder_retries = Vec::new();
    let finished = folder.finish(|r: &Retry| folder_retries.push((r.attempt, r.error.to_string())));
    for (attempt, error) in folder_retries {
        let path = job.archive_root.join(&plan.incomplete_folder).display().to_string();
        let _ = log.record(&LogRecord::Retry { time: local_now(), path, attempt, error });
    }
    let (final_folder, folder_method) = match finished {
        Ok(f) => f,
        Err(e) => {
            let reason = format!(
                "Every file was written, but the folder could not be given its final name: {e}"
            );
            let _ = log.record(&LogRecord::Finish {
                time: local_now(),
                result: format!("failed: {reason}"),
                files_written: written,
            });
            record.files = written;
            recorder.record(&record);
            return Outcome::Failed {
                reason,
                files_done: written,
                log: Some(log.jsonl_path.clone()),
            };
        }
    };
    let mut method_lines: Vec<String> = methods.iter().map(|(m, n)| format!("{m} ({n})")).collect();
    method_lines.push(format!("folder: {folder_method}"));
    timings.total = started_at.elapsed();
    let notes = [
        format!("rename methods: {}", method_lines.join("; ")),
        format!(
            "time: {:.1} s in all; hashing {:.1} s; ExifTool {:.1} s",
            timings.total.as_secs_f64(),
            timings.hashing.as_secs_f64(),
            timings.exiftool.as_secs_f64()
        ),
    ];
    for text in notes {
        let _ = log.record(&LogRecord::Note { time: local_now(), text });
    }
    let _ = log.record(&LogRecord::Finish {
        time: local_now(),
        result: "complete".into(),
        files_written: written,
    });
    record.files = written;
    record.complete = true;
    record.finished = Some(local_now());
    recorder.record(&record);
    tracing::info!("exported {} files to {}", written, final_folder.display());
    Outcome::Finished {
        folder: final_folder,
        files: written,
        warnings,
        log: log.jsonl_path.clone(),
        methods: method_lines,
        timings,
    }
}

#[cfg(test)]
#[path = "export_run_tests.rs"]
mod tests;
