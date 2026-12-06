// SPDX-License-Identifier: GPL-3.0-or-later
//! Tests of the export run, with the real bundled ExifTool (SPECIFICATION §16).

use super::*;
use crate::event_loader::load_event;
use crate::event_view::{EventView, ProjectLink, Rules, reconcile_loaded};
use rgscan_core::dates::{noon, parse_date};
use rgscan_core::dating::DatingFields;
use rgscan_core::event_info::EventInfo;
use rgscan_core::plan::ExportOptions;
use rgscan_files::scan::EventFolder;
use rgscan_metadata::{bundled_dirs, locate, read_metadata};
use std::fs;
use std::time::SystemTime;

pub(crate) fn start_tool() -> ExifTool {
    ExifTool::start(&locate(None, &bundled_dirs()).unwrap()).unwrap()
}

pub(crate) struct Library {
    pub _dir: tempfile::TempDir,
    pub scans_root: PathBuf,
    pub scan_folder: PathBuf,
    pub archive: PathBuf,
}

/// A scan folder with a front and back, a front and enhanced copy, a TIFF and a PNG, with
/// accents in the folder name.
pub(crate) fn library() -> Library {
    let dir = tempfile::tempdir().unwrap();
    let scans_root = dir.path().join("01 Scans");
    let scan_folder = scans_root.join("2003-01 Été à Nouméa");
    let archive = dir.path().join("02 Archive");
    fs::create_dir_all(&scan_folder).unwrap();
    fs::create_dir_all(&archive).unwrap();
    let names = [
        "FastFoto_0001.jpg",
        "FastFoto_0001_b.jpg",
        "FastFoto_0002.jpg",
        "FastFoto_0002_a.jpg",
        "FastFoto_0003.tif",
        "FastFoto_0004.png",
    ];
    for (i, name) in names.iter().enumerate() {
        let img = image::RgbImage::from_fn(24, 16, |x, y| {
            image::Rgb([i as u8 * 40, x as u8 * 9, y as u8 * 13])
        });
        img.save(scan_folder.join(name)).unwrap();
    }
    Library { _dir: dir, scans_root, scan_folder, archive }
}

/// Every file's path, size, modified time and SHA-256 under `dir`.
pub(crate) fn snapshot(dir: &Path) -> Vec<(String, u64, SystemTime, String)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(snapshot(&p));
            continue;
        }
        let m = fs::metadata(&p).unwrap();
        out.push((
            p.display().to_string(),
            m.len(),
            m.modified().unwrap(),
            sha256_file(&p).unwrap(),
        ));
    }
    out.sort();
    out
}

/// The job for an event folder, as the window will make it.
pub(crate) fn job_for_folder(
    scans_root: &Path,
    scan_folder: &Path,
    archive: &Path,
    tool: &mut ExifTool,
    name: &str,
    keywords: &[&str],
) -> ExportJob {
    let folder = EventFolder {
        name: scan_folder.file_name().unwrap().to_string_lossy().into_owned(),
        path: scan_folder.to_path_buf(),
    };
    let loaded =
        load_event(&folder, true, |paths| read_metadata(tool, &paths).map_err(|e| e.to_string()))
            .unwrap();
    let reconciled = reconcile_loaded(&loaded, true, &[]);
    let info = EventInfo {
        name: name.into(),
        description: "Grandma's trip; \"the big one\"\nSecond line".into(),
        keywords: keywords.iter().map(|k| k.to_string()).collect(),
        ..EventInfo::default()
    };
    let dating = DatingFields {
        precision: rgscan_core::dates::Precision::Month,
        start: Some(parse_date("2003-01").unwrap()),
        ..DatingFields::default()
    };
    let settings = rgscan_core::settings::Settings {
        archive_root: Some(archive.to_path_buf()),
        ..Default::default()
    };
    let rules = Rules::from_settings(&settings);
    let link = ProjectLink { can_update: true, ..ProjectLink::default() };
    let view = EventView::new(loaded, reconciled, link, info, dating, rules, 1);
    job_from_view(&view, scans_root, archive, tool)
}

/// The job for an opened event, as the window makes it.
pub(crate) fn job_from_view(
    view: &EventView,
    scans_root: &Path,
    archive: &Path,
    tool: &mut ExifTool,
) -> ExportJob {
    assert_eq!(view.issue_counts().0, 0, "{:?}", view.checked.issues);
    let options = ExportOptions {
        default_time: noon(),
        creator: "A. Person".into(),
        copyright: String::new(),
        set_file_dates: true,
        write_iptc_iim: true,
    };
    ExportJob {
        plan: view.export_plan(&options),
        scan_folders: view
            .loaded
            .sources
            .iter()
            .map(|s| (s.folder.name.clone(), s.folder.path.clone()))
            .collect(),
        archive_root: archive.to_path_buf(),
        logs_dir: archive.join("_RGScan").join("logs"),
        guard: ScansGuard::new(Some(scans_root.to_path_buf())),
        interval: "60 s".into(),
        rgscan_version: "0.5.0-test".into(),
        exiftool_version: tool.version().to_string(),
        resume: None,
        fault: None,
    }
}

fn job_for(lib: &Library, tool: &mut ExifTool, keywords: &[&str]) -> ExportJob {
    job_for_folder(&lib.scans_root, &lib.scan_folder, &lib.archive, tool, "Été à Nouméa", keywords)
}

type Ran = (Outcome, Vec<ExportRecord>, Vec<Progress>);

fn run_job(job: &ExportJob, tool: &mut ExifTool) -> Ran {
    let mut records = Vec::new();
    let mut progress = Vec::new();
    let outcome = run(
        job,
        tool,
        &AtomicBool::new(false),
        |p: &Progress| progress.push(p.clone()),
        |r: &ExportRecord| records.push(r.clone()),
    );
    (outcome, records, progress)
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// ROADMAP Phase 5b: an event with photos from two scan folders, with the same file names in
/// both, exports each file from its own folder, with the real ExifTool, and the scans are
/// byte for byte unchanged.
#[test]
fn an_event_from_two_folders_is_exported() {
    use crate::event_loader::{load_sources, sources_to_load};
    use crate::event_view::Membership;
    use rgscan_core::membership::{finish_move, move_items};
    use rgscan_core::project::{ItemRecord, ItemRef, ProjectFile};

    let dir = tempfile::tempdir().unwrap();
    let scans_root = dir.path().join("01 Scans");
    let archive = dir.path().join("02 Archive");
    fs::create_dir_all(&archive).unwrap();
    const TRIP: &str = "2009-06 Trip";
    const BEACH: &str = "2009-07 Beach";
    for (folder, shade) in [(TRIP, 0u8), (BEACH, 120)] {
        fs::create_dir_all(scans_root.join(folder)).unwrap();
        for n in 1..=2u8 {
            let img = image::RgbImage::from_fn(24, 16, |x, y| {
                image::Rgb([shade + n * 40, x as u8 * 9, y as u8 * 13])
            });
            img.save(scans_root.join(folder).join(format!("FastFoto_000{n}.jpg"))).unwrap();
        }
    }
    let project = |id: &str, folder: &str| {
        let mut p = ProjectFile::for_folder(id, folder);
        p.items = vec![ItemRecord::new("FastFoto_0001.jpg"), ItemRecord::new("FastFoto_0002.jpg")];
        p
    };
    let (mut trip, mut beach) = (project("trip", TRIP), project("beach", BEACH));
    let moved = ItemRef { folder: BEACH.into(), file: "FastFoto_0001.jpg".into() };
    move_items(&mut beach, &mut trip, &[moved]).unwrap();
    finish_move(&mut trip);

    let mut tool = start_tool();
    let open = |p: &ProjectFile, folder: &str, tool: &mut ExifTool| {
        let event = EventFolder { name: folder.into(), path: scans_root.join(folder) };
        let sources = sources_to_load(&event, Some(p), Some(&scans_root));
        let loaded = load_sources(&sources, true, |paths| {
            read_metadata(tool, &paths).map_err(|e| e.to_string())
        })
        .unwrap();
        let reconciled = reconcile_loaded(&loaded, true, &p.items);
        let info = EventInfo { name: folder[8..].into(), ..EventInfo::default() };
        let dating = DatingFields {
            precision: rgscan_core::dates::Precision::Month,
            start: Some(parse_date(&folder[..7]).unwrap()),
            ..DatingFields::default()
        };
        let settings = rgscan_core::settings::Settings {
            archive_root: Some(archive.clone()),
            ..Default::default()
        };
        let link = ProjectLink { can_update: true, ..ProjectLink::default() };
        let rules = Rules::from_settings(&settings);
        let mut view = EventView::new(loaded, reconciled, link, info, dating, rules, 1);
        view.membership = Membership::of(p);
        view.recalculate();
        view
    };
    let before = snapshot(&scans_root);

    let view = open(&trip, TRIP, &mut tool);
    let job = job_from_view(&view, &scans_root, &archive, &mut tool);
    let (outcome, _, _) = run_job(&job, &mut tool);
    let Outcome::Finished { folder, files, log, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!(files, 3);
    assert_eq!(
        names_in(&folder),
        ["2009-06 Trip 0001.jpg", "2009-06 Trip 0002.jpg", "2009-06 Trip 0003.jpg"]
    );
    // Each file from its own folder: the log names it, and its contents match that scan.
    let lines = read_log(&log).unwrap();
    let written: Vec<&FileRecord> = lines
        .iter()
        .filter_map(|l| if let LogRecord::File(f) = l { Some(&**f) } else { None })
        .collect();
    let expected =
        [(TRIP, "FastFoto_0001.jpg"), (TRIP, "FastFoto_0002.jpg"), (BEACH, "FastFoto_0001.jpg")];
    for (record, (from, name)) in written.iter().zip(expected) {
        let scan = scans_root.join(from).join(name);
        assert_eq!(record.source_path, scan.display().to_string());
        assert_eq!(record.source_sha256, sha256_file(&scan).unwrap(), "{from}/{name}");
        let tag = format!("XMP-dc:Source={from}/{name}");
        assert!(record.tags_written.contains(&tag), "{tag} in {:?}", record.tags_written);
    }
    assert_ne!(written[0].image_data_hash, written[2].image_data_hash, "two different scans");

    // The beach exports what it has left: its second photo only.
    let view = open(&beach, BEACH, &mut tool);
    let job = job_from_view(&view, &scans_root, &archive, &mut tool);
    let (outcome, _, _) = run_job(&job, &mut tool);
    let Outcome::Finished { folder, log, .. } = outcome else { panic!("{outcome:?}") };
    assert_eq!(names_in(&folder), ["2009-07 Beach 0001.jpg"]);
    let lines = read_log(&log).unwrap();
    let only = lines.iter().find_map(|l| if let LogRecord::File(f) = l { Some(f) } else { None });
    assert_eq!(
        only.unwrap().source_path,
        scans_root.join(BEACH).join("FastFoto_0002.jpg").display().to_string()
    );

    assert_eq!(snapshot(&scans_root), before, "the scans are byte for byte as they were");
    // A file whose folder isn't one of the job's is refused before anything is written.
    let mut stray = job.clone();
    stray.scan_folders.clear();
    fs::remove_dir_all(&folder).unwrap();
    let (outcome, _, _) = run_job(&stray, &mut tool);
    let refused = matches!(&outcome, Outcome::Failed { reason, .. } if reason.contains("not one of the event's scan folders"));
    assert!(refused, "{outcome:?}");
    tool.close();
}

const INCOMPLETE: &str = "2003-01 Été à Nouméa.rgscan-incomplete";
const DONE: &str = "2003-01 Été à Nouméa";

/// SPECIFICATION §16: a whole export with the real ExifTool, the scans byte for byte
/// unchanged, and the archive folder under its final name only at the end.
#[test]
fn an_event_is_exported_and_the_scans_are_untouched() {
    let lib = library();
    let mut tool = start_tool();
    let job = job_for(&lib, &mut tool, &["beach", "Noël"]);
    assert_eq!(job.plan.files.len(), 6);
    let before = snapshot(&lib.scans_root);
    let (outcome, records, progress) = run_job(&job, &mut tool);
    let Outcome::Finished { folder, files, log, methods, timings, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(files, 6);
    assert_eq!(folder, lib.archive.join(DONE));
    assert_eq!(
        names_in(&folder),
        [
            "2003-01 Été à Nouméa 0001.jpg",
            "2003-01 Été à Nouméa 0001_back.jpg",
            "2003-01 Été à Nouméa 0002.jpg",
            "2003-01 Été à Nouméa 0002_enhanced.jpg",
            "2003-01 Été à Nouméa 0003.tif",
            "2003-01 Été à Nouméa 0004.png",
        ]
    );
    assert!(!lib.archive.join(INCOMPLETE).exists());
    assert_eq!(snapshot(&lib.scans_root), before, "the scans are byte for byte as they were");
    assert!(methods.iter().any(|m| m.starts_with("folder: ")), "{methods:?}");
    assert!(timings.total >= timings.hashing + timings.exiftool);

    // The project record: started, then complete.
    assert_eq!(records.len(), 2);
    assert!(!records[0].complete && records[1].complete);
    assert_eq!(records[1].files, 6);
    assert_eq!(records[1].plan_fingerprint, job.plan.fingerprint);

    // Progress before each file.
    assert_eq!(progress.len(), 6);
    assert_eq!(progress[0].text(), "File 1 of 6");
    assert!(progress[5].text().starts_with("File 6 of 6 · "), "{}", progress[5].text());
    assert_eq!(progress[1].name, "2003-01 Été à Nouméa 0001_back.jpg");

    // The log: start, six files, the rename methods and timings, finish.
    let lines = read_log(&log).unwrap();
    assert!(matches!(lines.first(), Some(LogRecord::Start { files: 6, .. })));
    assert_eq!(lines.iter().filter(|l| matches!(l, LogRecord::File(_))).count(), 6);
    let has_methods = lines.iter().any(|l| {
        matches!(l, LogRecord::Note { text, .. } if text.starts_with("rename methods: files: native"))
    });
    assert!(has_methods, "{lines:?}");
    let finished = matches!(lines.last(),
        Some(LogRecord::Finish { result, files_written: 6, .. }) if result == "complete");
    assert!(finished, "{lines:?}");
    let LogRecord::File(first) = &lines[1] else { panic!() };
    assert_eq!(first.source_filename, "FastFoto_0001.jpg");
    let scan = sha256_file(&lib.scan_folder.join("FastFoto_0001.jpg")).unwrap();
    assert_eq!(first.source_sha256, scan);
    let copy = sha256_file(&folder.join("2003-01 Été à Nouméa 0001.jpg")).unwrap();
    assert_eq!(first.final_sha256, copy);
    assert_eq!(first.assigned_date_time, "2003:01:01 12:00:00");
    assert!(first.time.len() == 25 && first.time.contains('T'), "{}", first.time);

    // Exporting again stops before writing anything: the folder exists.
    let (again, _, _) = run_job(&job, &mut tool);
    let refused = matches!(again, Outcome::Failed { ref reason, .. } if reason.contains("already has a folder"));
    assert!(refused, "{again:?}");
    tool.close();
}

/// A failure at any step stops the export with the finished files kept, nothing under the
/// final name, no temporary file left and the scans untouched; Resume then finishes it.
#[test]
fn a_failure_at_every_step_stops_cleanly_and_resume_finishes() {
    let steps = [
        Step::HashSource,
        Step::ClearTemp,
        Step::ReadSource,
        Step::Write,
        Step::ReadCopy,
        Step::Verify,
        Step::SourceUnchanged,
        Step::HashCopy,
        Step::Flush,
        Step::Rename,
        Step::SourceStillUnchanged,
        Step::Log,
    ];
    let mut tool = start_tool();
    for step in steps {
        let lib = library();
        let mut job = job_for(&lib, &mut tool, &[]);
        let before = snapshot(&lib.scans_root);
        job.fault = Some(Fault { file: 2, step, crash: false });
        let (outcome, records, _) = run_job(&job, &mut tool);
        let Outcome::Failed { files_done, log: Some(log), .. } = outcome else {
            panic!("{step:?}: {outcome:?}")
        };
        let incomplete = lib.archive.join(INCOMPLETE);
        assert!(!lib.archive.join(DONE).exists(), "{step:?}");
        let left = names_in(&incomplete);
        assert!(left.iter().all(|n| !n.contains(".rgscan-tmp.")), "{step:?}: {left:?}");
        // A failure after the rename leaves that file placed (it is checked on Resume).
        let placed = if matches!(step, Step::SourceStillUnchanged | Step::Log) { 3 } else { 2 };
        assert_eq!(left.len(), placed, "{step:?}: {left:?}");
        assert_eq!(files_done, 2, "{step:?}");
        assert!(!records.last().unwrap().complete);
        assert_eq!(snapshot(&lib.scans_root), before, "{step:?}");
        let lines = read_log(&log).unwrap();
        let failed = matches!(lines.last(),
            Some(LogRecord::Finish { result, .. }) if result.starts_with("failed"));
        assert!(failed, "{step:?}");

        // Resume.
        job.fault = None;
        job.resume = Some(log.clone());
        let (outcome, records, progress) = run_job(&job, &mut tool);
        let Outcome::Finished { files, folder, .. } = outcome else {
            panic!("{step:?}: resume: {outcome:?}")
        };
        assert_eq!(files, 6, "{step:?}");
        assert_eq!(names_in(&folder).len(), 6, "{step:?}");
        assert!(!incomplete.exists());
        assert!(records.last().unwrap().complete);
        assert_eq!(progress.first().unwrap().file, 3, "{step:?}: resumes at the third file");
        assert_eq!(snapshot(&lib.scans_root), before, "{step:?}");
    }
    tool.close();
}

/// A crash (no cleanup, no closing log line) at the worst moments: with a temporary file
/// left, and after a rename that was never logged. Resume checks and finishes.
#[test]
fn resume_after_a_crash() {
    let mut tool = start_tool();
    for step in [Step::ReadCopy, Step::SourceStillUnchanged, Step::Log] {
        let lib = library();
        let mut job = job_for(&lib, &mut tool, &[]);
        let before = snapshot(&lib.scans_root);
        job.fault = Some(Fault { file: 1, step, crash: true });
        let (outcome, records, _) = run_job(&job, &mut tool);
        assert_eq!(outcome, Outcome::Crashed);
        let log = lib.archive.join("_RGScan").join("logs").join(&records[0].log);
        job.fault = None;
        job.resume = Some(log.clone());
        let (outcome, _, _) = run_job(&job, &mut tool);
        let Outcome::Finished { files, folder, .. } = outcome else {
            panic!("{step:?}: {outcome:?}")
        };
        assert_eq!(files, 6);
        assert!(names_in(&folder).iter().all(|n| !n.contains(".rgscan-tmp.")));
        let lines = read_log(&log).unwrap();
        let written = lines
            .iter()
            .filter(|l| matches!(l, LogRecord::File(f) if f.result.starts_with("written")))
            .count();
        assert_eq!(written, 6, "{step:?}: every file logged once");
        assert_eq!(snapshot(&lib.scans_root), before);
    }
    tool.close();
}

#[test]
fn resume_is_refused_when_the_event_changed_or_a_file_did() {
    let lib = library();
    let mut tool = start_tool();
    let mut job = job_for(&lib, &mut tool, &[]);
    job.fault = Some(Fault { file: 3, step: Step::Write, crash: false });
    let (Outcome::Failed { log: Some(log), .. }, _, _) = run_job(&job, &mut tool) else { panic!() };
    // The event changed: another plan.
    let mut changed = job_for(&lib, &mut tool, &["new keyword"]);
    changed.resume = Some(log.clone());
    let (outcome, _, _) = run_job(&changed, &mut tool);
    let refused = matches!(outcome,
        Outcome::Failed { ref reason, .. } if reason.contains("has changed since this export started"));
    assert!(refused, "{outcome:?}");
    // A finished file was changed in the incomplete folder.
    let incomplete = lib.archive.join(INCOMPLETE);
    fs::write(incomplete.join("2003-01 Été à Nouméa 0001.jpg"), b"tampered").unwrap();
    job.fault = None;
    job.resume = Some(log);
    let (outcome, _, _) = run_job(&job, &mut tool);
    let refused = matches!(outcome, Outcome::Failed { ref reason, .. } if reason.contains("missing or changed"));
    assert!(refused, "{outcome:?}");
    assert!(!lib.archive.join(DONE).exists());
    tool.close();
}

#[test]
fn cancel_stops_after_the_current_file_and_resume_finishes() {
    let lib = library();
    let mut tool = start_tool();
    let mut job = job_for(&lib, &mut tool, &[]);
    let cancel = AtomicBool::new(false);
    let mut records = Vec::new();
    let outcome = run(
        &job,
        &mut tool,
        &cancel,
        |p: &Progress| {
            if p.file == 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        |r: &ExportRecord| records.push(r.clone()),
    );
    let Outcome::Cancelled { files_done, log } = outcome else { panic!("{outcome:?}") };
    assert_eq!(files_done, 3, "the third file was finished");
    assert!(!records.last().unwrap().complete);
    job.resume = Some(log);
    let (outcome, _, _) = run_job(&job, &mut tool);
    assert!(matches!(outcome, Outcome::Finished { files: 6, .. }), "{outcome:?}");
    tool.close();
}

fn finish_job(lib: &Library, log: &Path, record: &ExportRecord, fault: bool) -> FinishJob {
    FinishJob {
        archive_root: lib.archive.clone(),
        folder: DONE.into(),
        log: log.to_path_buf(),
        guard: ScansGuard::new(Some(lib.scans_root.clone())),
        record: record.clone(),
        fault,
    }
}

/// The maintainer's request (2026-12-04): every file written and verified, but the folder
/// can't be renamed (in use). Not a failure: the project records it, and Finish renames the
/// folder and does nothing else.
#[test]
fn a_folder_in_use_is_finished_later() {
    let lib = library();
    let mut tool = start_tool();
    let mut job = job_for(&lib, &mut tool, &[]);
    let before = snapshot(&lib.scans_root);
    job.fault = Some(Fault { file: 0, step: Step::FolderRename, crash: false });
    let (outcome, records, _) = run_job(&job, &mut tool);
    let Outcome::FolderNotRenamed { files, log, message, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(files, 6);
    assert_eq!(
        message,
        "All 6 files exported and verified. The folder couldn't be renamed because it's in use — close any windows showing it, then press Finish."
    );
    let record = records.last().unwrap().clone();
    assert!(record.folder_pending && !record.complete && record.files == 6, "{record:?}");
    assert_eq!(
        rgscan_core::project::export_status(Some(&record), &job.plan.fingerprint),
        rgscan_core::project::ExportStatus::FolderPending
    );
    let incomplete = lib.archive.join(INCOMPLETE);
    assert_eq!(names_in(&incomplete).len(), 6, "every file is there");
    assert!(!lib.archive.join(DONE).exists());
    let last = read_log(&log).unwrap().pop();
    let noted = matches!(&last,
        Some(LogRecord::Finish { result, files_written: 6, .. }) if result.starts_with("folder not renamed"));
    assert!(noted, "{last:?}");

    // Still in use: Finish says so again and changes nothing.
    let mut saved = Vec::new();
    let again = finish_folder(&finish_job(&lib, &log, &record, true), |r: &ExportRecord| {
        saved.push(r.clone())
    });
    assert!(matches!(again, Outcome::FolderNotRenamed { files: 6, .. }), "{again:?}");
    assert!(saved.last().unwrap().folder_pending);
    assert!(incomplete.is_dir());

    // Finish: only the folder rename. The files are not written again.
    let modified: Vec<_> = fs::read_dir(&incomplete)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().modified().unwrap())
        .collect();
    let mut saved = Vec::new();
    let done = finish_folder(&finish_job(&lib, &log, &record, false), |r: &ExportRecord| {
        saved.push(r.clone())
    });
    let Outcome::Finished { folder, files: 6, .. } = done else { panic!("{done:?}") };
    assert_eq!(folder, lib.archive.join(DONE));
    assert!(!incomplete.exists());
    let after: Vec<_> = fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().modified().unwrap())
        .collect();
    assert_eq!(after, modified, "the files were not touched");
    let finished = saved.last().unwrap();
    assert!(finished.complete && !finished.folder_pending && finished.finished.is_some());
    let lines = read_log(&log).unwrap();
    let complete = matches!(lines.last(),
        Some(LogRecord::Finish { result, files_written: 6, .. }) if result == "complete");
    assert!(complete, "{lines:?}");
    assert!(lines.iter().any(
        |l| matches!(l, LogRecord::Note { text, .. } if text.starts_with("folder names flushed to disk"))
    ));
    assert_eq!(snapshot(&lib.scans_root), before);
    tool.close();
}

/// Finish refuses an export that did not write every file (that needs Resume).
#[test]
fn finish_needs_every_file_written() {
    let lib = library();
    let mut tool = start_tool();
    let mut job = job_for(&lib, &mut tool, &[]);
    job.fault = Some(Fault { file: 3, step: Step::Write, crash: false });
    let (Outcome::Failed { log: Some(log), .. }, records, _) = run_job(&job, &mut tool) else {
        panic!()
    };
    let outcome = finish_folder(
        &finish_job(&lib, &log, records.last().unwrap(), false),
        |_: &ExportRecord| {},
    );
    let refused = matches!(outcome, Outcome::Failed { ref reason, .. } if reason.contains("Resume it instead"));
    assert!(refused, "{outcome:?}");
    assert!(lib.archive.join(INCOMPLETE).is_dir());
    tool.close();
}

/// A real lock on Windows: a file in the folder held open without sharing, as a viewer
/// might. The rename is retried, then reported as "in use"; Finish works once it is closed.
#[cfg(windows)]
#[test]
fn a_real_lock_on_the_folder() {
    use std::os::windows::fs::OpenOptionsExt;
    let lib = library();
    let mut tool = start_tool();
    let job = job_for(&lib, &mut tool, &[]);
    let incomplete = lib.archive.join(INCOMPLETE);
    let lock = std::cell::RefCell::new(None);
    let outcome = run(
        &job,
        &mut tool,
        &AtomicBool::new(false),
        |p: &Progress| {
            // Before the last file, open the first one (already placed) with no sharing.
            if p.file == 6 {
                let held = fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(incomplete.join("2003-01 Été à Nouméa 0001.jpg"))
                    .unwrap();
                *lock.borrow_mut() = Some(held);
            }
        },
        |_: &ExportRecord| {},
    );
    let Outcome::FolderNotRenamed { log, message, .. } = outcome else { panic!("{outcome:?}") };
    assert!(message.contains("because it's in use"), "{message}");
    let retries =
        read_log(&log).unwrap().iter().filter(|l| matches!(l, LogRecord::Retry { .. })).count();
    assert_eq!(retries, 5, "each retry is logged");
    drop(lock.borrow_mut().take());
    let record = ExportRecord {
        folder: DONE.into(),
        plan_fingerprint: job.plan.fingerprint.clone(),
        log: log.file_name().unwrap().to_string_lossy().into_owned(),
        started: "t".into(),
        finished: None,
        complete: false,
        files: 6,
        folder_pending: true,
    };
    let done = finish_folder(&finish_job(&lib, &log, &record, false), |_: &ExportRecord| {});
    assert!(matches!(done, Outcome::Finished { files: 6, .. }), "{done:?}");
    tool.close();
}

#[test]
fn progress_reads_well() {
    let p = |remaining: Option<u64>| Progress {
        file: 123,
        total: 512,
        name: "x.jpg".into(),
        remaining: remaining.map(Duration::from_secs),
    };
    assert_eq!(p(None).text(), "File 123 of 512");
    assert_eq!(p(Some(230)).text(), "File 123 of 512 · about 4 min left");
    assert_eq!(p(Some(59)).text(), "File 123 of 512 · less than a minute left");
    assert_eq!(p(Some(61)).text(), "File 123 of 512 · about 2 min left");
    assert_eq!(p(Some(4800)).text(), "File 123 of 512 · about 1 h 20 min left");
}

/// The timing for the maintainer (ROADMAP Phase 4c): the 1,000-photo sample event (1,100
/// files, 1800 × 1200 JPEGs). Run by hand:
/// `cargo test --release -p rgscan-app time_a_large_export -- --ignored --nocapture`.
#[test]
#[ignore = "slow: run by hand for the timing"]
fn time_a_large_export() {
    let dir = tempfile::tempdir().unwrap();
    let scans_root = dir.path().join("01 Scans");
    let archive = dir.path().join("02 Archive");
    fs::create_dir_all(&archive).unwrap();
    let count: u32 =
        std::env::var("RGSCAN_TIMING_PHOTOS").ok().and_then(|v| v.parse().ok()).unwrap_or(1000);
    let made = Instant::now();
    rgscan_samples::make_large_event(&scans_root, count, rgscan_samples::Size::Full).unwrap();
    let scan_folder = scans_root.join(rgscan_samples::LARGE_EVENT);
    let bytes: u64 =
        fs::read_dir(&scan_folder).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
    println!(
        "made {count} photos ({} MB) in {:.0} s",
        bytes / 1_000_000,
        made.elapsed().as_secs_f64()
    );
    let mut tool = start_tool();
    let job =
        job_for_folder(&scans_root, &scan_folder, &archive, &mut tool, "Large Event", &["test"]);
    let before = snapshot(&scans_root);
    let mut last = String::new();
    let outcome = run(
        &job,
        &mut tool,
        &AtomicBool::new(false),
        |p: &Progress| {
            if p.file.is_multiple_of(100) {
                println!("{} ({})", p.text(), p.name);
            }
            last = p.text();
        },
        |_: &ExportRecord| {},
    );
    let Outcome::Finished { files, timings, methods, .. } = outcome else { panic!("{outcome:?}") };
    println!("last progress line: {last}");
    println!(
        "exported {files} files in {:.1} s ({:.0} ms per file): hashing {:.1} s, ExifTool {:.1} s, other {:.1} s; {}",
        timings.total.as_secs_f64(),
        timings.total.as_secs_f64() * 1000.0 / files as f64,
        timings.hashing.as_secs_f64(),
        timings.exiftool.as_secs_f64(),
        (timings.total - timings.hashing - timings.exiftool).as_secs_f64(),
        methods.join("; ")
    );
    assert_eq!(snapshot(&scans_root), before);
    tool.close();
}

/// A timing with files the size of real scans: 3600 × 2400 JPEGs (a 6×4" print at 600 dpi)
/// of about 4 MB. Run by hand:
/// `cargo test --release -p rgscan-app time_realistic_scans -- --ignored --nocapture`
/// (`RGSCAN_TIMING_PHOTOS` sets how many; 100 by default).
#[test]
#[ignore = "slow: run by hand for the timing"]
fn time_realistic_scans() {
    let dir = tempfile::tempdir().unwrap();
    let scans_root = dir.path().join("01 Scans");
    let scan_folder = scans_root.join("2009-06 Real Size");
    let archive = dir.path().join("02 Archive");
    fs::create_dir_all(&scan_folder).unwrap();
    fs::create_dir_all(&archive).unwrap();
    let count: u32 =
        std::env::var("RGSCAN_TIMING_PHOTOS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
    let mut seed = 12345u32;
    let first = {
        // Photo-like detail (noise over gradients), so the JPEG is the size of a real scan.
        let img = image::RgbImage::from_fn(3600, 2400, |x, y| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let n = (seed >> 24) as u8 / 4;
            image::Rgb([
                (x / 15) as u8 / 2 + n,
                (y / 10) as u8 / 2 + n,
                ((x + y) / 25) as u8 / 2 + n,
            ])
        });
        let path = scan_folder.join("FastFoto_0001.jpg");
        let file = fs::File::create(&path).unwrap();
        image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 92)
            .encode_image(&img)
            .unwrap();
        path
    };
    for n in 2..=count {
        fs::copy(&first, scan_folder.join(format!("FastFoto_{n:04}.jpg"))).unwrap();
    }
    let size = fs::metadata(&first).unwrap().len();
    println!("{count} scans of {:.1} MB each", size as f64 / 1e6);
    let mut tool = start_tool();
    let job =
        job_for_folder(&scans_root, &scan_folder, &archive, &mut tool, "Real Size", &["test"]);
    let outcome =
        run(&job, &mut tool, &AtomicBool::new(false), |_: &Progress| {}, |_: &ExportRecord| {});
    let Outcome::Finished { files, timings, .. } = outcome else { panic!("{outcome:?}") };
    let per = |d: Duration| d.as_secs_f64() * 1000.0 / files as f64;
    println!(
        "exported {files} files in {:.1} s: {:.0} ms per file (hashing {:.0} ms, ExifTool {:.0} ms, flushing {:.0} ms, other {:.0} ms)",
        timings.total.as_secs_f64(),
        per(timings.total),
        per(timings.hashing),
        per(timings.exiftool),
        per(timings.flushing),
        per(timings.total - timings.hashing - timings.exiftool - timings.flushing),
    );
    tool.close();
}
