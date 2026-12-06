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

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rgscan_core::model::Role;
use rgscan_core::plan::{ExportPlan, FilePlan};
use rgscan_core::project::ExportRecord;
use rgscan_files::ScansGuard;
use rgscan_files::durable::{FolderFlush, flush_file, flush_folder};
use rgscan_files::export_folder::{ExportFolder, FolderError};
use rgscan_files::export_log::{
    ExportLog, FileRecord, LogRecord, local_now, local_now_for_name, read_log,
};
use rgscan_files::retry::{Retry, is_transient};
use rgscan_files::source_check::{available_space, sha256_file, space_needed, stamp};
use rgscan_metadata::{
    ExifTool, ReadBack, WriteRequest, read_back, tags_for_log, tags_to_check, verify, write_copy,
};

/// Everything an export needs.
#[derive(Debug, Clone)]
pub struct ExportJob {
    pub plan: ExportPlan,
    /// The event's scan folders, by their names in the plan (relative to the scans root): each
    /// file is read from its own folder.
    pub scan_folders: BTreeMap<String, PathBuf>,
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

impl ExportJob {
    /// The scan a file of the plan is made from.
    pub fn source_path(&self, f: &FilePlan) -> Result<PathBuf, String> {
        match self.scan_folders.get(&f.source_folder) {
            Some(folder) => Ok(folder.join(&f.source)),
            None => Err(format!(
                "{} is in the folder \"{}\", which is not one of the event's scan folders.",
                f.source, f.source_folder
            )),
        }
    }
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
    /// Flush the verified copy to disk (the maintainer's request, 2026-12-04).
    Flush,
    Rename,
    SourceStillUnchanged,
    Log,
    /// The folder's final name, after every file (for injection only; `file` is ignored).
    FolderRename,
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

/// What to say when every file is done but the folder rename failed. `in_use`: the error was
/// a lock (sharing violation or access denied), the usual cause being a window showing it.
pub fn folder_message(files: usize, in_use: bool, reason: &str) -> String {
    let all =
        format!("All {files} {} exported and verified.", if files == 1 { "file" } else { "files" });
    if in_use {
        format!(
            "{all} The folder couldn't be renamed because it's in use — close any windows showing it, then press Finish."
        )
    } else {
        format!(
            "{all} The folder couldn't be renamed: {reason}. Put that right, then press Finish."
        )
    }
}

/// Where the time went, for the log and the report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timings {
    /// SHA-256 of the scans and of the copies.
    pub hashing: Duration,
    /// ExifTool: reading the scans, writing and reading back the copies.
    pub exiftool: Duration,
    /// Flushing the copies to disk before their rename.
    pub flushing: Duration,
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
    /// Every file is written and verified, but the folder could not be given its final name
    /// even after the retries (Explorer or digiKam has it open, for example). Not a failure:
    /// Finish tries the folder rename again (the maintainer's request, 2026-12-04).
    FolderNotRenamed {
        files: usize,
        warnings: usize,
        log: PathBuf,
        /// What to tell the user ([`folder_message`]).
        message: String,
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
        let source = job.source_path(f).map_err(at(Step::HashSource))?;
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

        fault(job, index, Step::Flush)?;
        Self::timed(&mut self.timings.flushing, || flush_file(&temp, &job.guard))
            .map_err(|e| at(Step::Flush)(format!("the copy could not be flushed to disk: {e}")))?;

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
        let source = job.source_path(f)?;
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
                let stamped = job.source_path(f).and_then(|p| stamp(&p).map_err(|e| e.to_string()));
                match stamped {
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
                folder_pending: false,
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
                folder_pending: false,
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
    let mut method_lines: Vec<String> = methods.iter().map(|(m, n)| format!("{m} ({n})")).collect();
    let folder_fault = job.fault.is_some_and(|f| f.step == Step::FolderRename);
    let incomplete = job.archive_root.join(&plan.incomplete_folder);
    let closed = close_folder(folder, incomplete, folder_fault, &job.guard, &mut log);
    timings.total = started_at.elapsed();
    let time_note = format!(
        "time: {:.1} s in all; hashing {:.1} s; ExifTool {:.1} s; flushing to disk {:.1} s",
        timings.total.as_secs_f64(),
        timings.hashing.as_secs_f64(),
        timings.exiftool.as_secs_f64(),
        timings.flushing.as_secs_f64()
    );
    record.files = written;
    let final_folder = match closed {
        Ok((final_folder, folder_method)) => {
            method_lines.push(format!("folder: {folder_method}"));
            final_folder
        }
        Err((reason, in_use)) => {
            let message = folder_message(written, in_use, &reason);
            let notes = [
                format!("rename methods: {}", method_lines.join("; ")),
                time_note,
                message.clone(),
            ];
            for text in notes {
                let _ = log.record(&LogRecord::Note { time: local_now(), text });
            }
            let _ = log.record(&LogRecord::Finish {
                time: local_now(),
                result: format!("folder not renamed: {reason}"),
                files_written: written,
            });
            record.folder_pending = true;
            recorder.record(&record);
            tracing::warn!("exported {written} files, but {}: {reason}", plan.incomplete_folder);
            return Outcome::FolderNotRenamed {
                files: written,
                warnings,
                log: log.jsonl_path.clone(),
                message,
            };
        }
    };
    for text in [format!("rename methods: {}", method_lines.join("; ")), time_note] {
        let _ = log.record(&LogRecord::Note { time: local_now(), text });
    }
    let _ = log.record(&LogRecord::Finish {
        time: local_now(),
        result: "complete".into(),
        files_written: written,
    });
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

/// Gives the folder its final name (with the brief-lock retries, each logged), then flushes
/// the folder and the archive root to disk where the drive supports it. On failure, returns
/// the reason and whether it was a lock.
fn close_folder(
    folder: ExportFolder,
    incomplete: PathBuf,
    injected: bool,
    guard: &ScansGuard,
    log: &mut ExportLog,
) -> Result<(PathBuf, String), (String, bool)> {
    let mut retries = Vec::new();
    let finished = if injected {
        // A test: as if Explorer had the folder open through every retry.
        drop(folder);
        Err(FolderError::Io {
            path: incomplete.clone(),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "in use (test)"),
        })
    } else {
        folder.finish(|r: &Retry| retries.push((r.attempt, r.error.to_string())))
    };
    for (attempt, error) in retries {
        let path = incomplete.display().to_string();
        let _ = log.record(&LogRecord::Retry { time: local_now(), path, attempt, error });
    }
    let (final_folder, method) = match finished {
        Ok(done) => done,
        Err(e) => {
            let in_use = matches!(&e, FolderError::Io { source, .. } if is_transient(source));
            return Err((e.to_string(), in_use));
        }
    };
    let parent = final_folder.parent().map(Path::to_path_buf);
    let mut flushes = Vec::new();
    for dir in std::iter::once(final_folder.clone()).chain(parent) {
        flushes.push(match flush_folder(&dir, guard) {
            Ok(FolderFlush::Flushed) => "flushed".to_string(),
            Ok(FolderFlush::NotSupported) => "not supported by this drive".to_string(),
            Err(e) => format!("could not be flushed ({e})"),
        });
    }
    let text = format!(
        "folder names flushed to disk: event folder {}; archive root {}",
        flushes[0],
        flushes.get(1).map_or("-", String::as_str)
    );
    let _ = log.record(&LogRecord::Note { time: local_now(), text });
    Ok((final_folder, method.to_string()))
}

/// Finish: every file of an export was written and verified, and only the folder rename
/// failed. Tries the folder rename again, and nothing else (the maintainer's request,
/// 2026-12-04).
#[derive(Debug, Clone)]
pub struct FinishJob {
    pub archive_root: PathBuf,
    /// The event folder's final name.
    pub folder: String,
    /// The export's JSONL log.
    pub log: PathBuf,
    pub guard: ScansGuard,
    /// The project's record of the export, updated and handed to the recorder.
    pub record: ExportRecord,
    /// For tests: the rename fails as if the folder were still in use.
    pub fault: bool,
}

pub fn finish_folder(job: &FinishJob, mut recorder: impl Recorder) -> Outcome {
    let fail = |reason: String| {
        tracing::warn!("finishing the export of {} failed: {reason}", job.folder);
        Outcome::Failed { reason, files_done: job.record.files, log: Some(job.log.clone()) }
    };
    let lines = match read_log(&job.log) {
        Ok(l) => l,
        Err(e) => return fail(format!("The processing log could not be read: {e}")),
    };
    let planned = lines.iter().find_map(|l| match l {
        LogRecord::Start { files, .. } => Some(*files),
        _ => None,
    });
    let written: Vec<&FileRecord> = lines
        .iter()
        .filter_map(|l| match l {
            LogRecord::File(f) if f.result.starts_with("written") => Some(f.as_ref()),
            _ => None,
        })
        .collect();
    if planned != Some(written.len()) {
        return fail(format!(
            "Not every file of this export was written ({} of {}), so it can't be finished. Resume it instead.",
            written.len(),
            planned.unwrap_or_default()
        ));
    }
    let warnings = written.iter().map(|f| f.warnings.len()).sum();
    let folder = match ExportFolder::reopen(&job.archive_root, &job.folder, job.guard.clone()) {
        Ok(f) => f,
        Err(e) => return fail(format!("The export can't be finished: {e}")),
    };
    let mut log = match ExportLog::reopen(&job.log, &job.guard) {
        Ok(l) => l,
        Err(e) => return fail(format!("The processing log could not be opened: {e}")),
    };
    let _ = log.record(&LogRecord::Note {
        time: local_now(),
        text: "Finish: renaming the folder again".into(),
    });
    let incomplete = folder.incomplete_path().to_path_buf();
    let mut record = job.record.clone();
    record.files = written.len();
    match close_folder(folder, incomplete, job.fault, &job.guard, &mut log) {
        Ok((final_folder, method)) => {
            let method_line = format!("folder: {method}");
            let _ = log.record(&LogRecord::Note {
                time: local_now(),
                text: format!("rename methods: {method_line}"),
            });
            let _ = log.record(&LogRecord::Finish {
                time: local_now(),
                result: "complete".into(),
                files_written: written.len(),
            });
            record.complete = true;
            record.folder_pending = false;
            record.finished = Some(local_now());
            recorder.record(&record);
            tracing::info!("finished the export to {}", final_folder.display());
            Outcome::Finished {
                folder: final_folder,
                files: written.len(),
                warnings,
                log: log.jsonl_path.clone(),
                methods: vec![method_line],
                timings: Timings::default(),
            }
        }
        Err((reason, in_use)) => {
            let message = folder_message(written.len(), in_use, &reason);
            let _ = log.record(&LogRecord::Note { time: local_now(), text: message.clone() });
            let _ = log.record(&LogRecord::Finish {
                time: local_now(),
                result: format!("folder not renamed: {reason}"),
                files_written: written.len(),
            });
            record.folder_pending = true;
            recorder.record(&record);
            Outcome::FolderNotRenamed {
                files: written.len(),
                warnings,
                log: log.jsonl_path.clone(),
                message,
            }
        }
    }
}

#[cfg(test)]
#[path = "export_run_tests.rs"]
mod tests;
