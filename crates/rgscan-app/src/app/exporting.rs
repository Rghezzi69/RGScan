// SPDX-License-Identifier: GPL-3.0-or-later
//! Validate and Export in the window (ROADMAP Phase 4d): the export dialog, the run on a
//! background thread with progress and Cancel, the result, Resume, and Finish for an export
//! whose folder could not be renamed.
//!
//! - Export first reads the archive again, then shows what will be written, the errors
//!   (which block it) and the warnings (one tick for all of them).
//! - The dialog covers the window, and editing is locked, while it is open.
//! - The project file records the export as it starts and as it ends, so an interrupted
//!   export is offered again (Resume, or Finish) when the event is next opened.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rgscan_core::naming::INCOMPLETE_SUFFIX;
use rgscan_core::plan::check_ready;
use rgscan_core::project::{ExportRecord, ExportStatus, ProjectFile, export_status};
use rgscan_core::validate::{ArchiveState, Standing};
use rgscan_files::archive::read_archive_folder;
use rgscan_files::project_store::RGSCAN_DIR;
use rgscan_metadata::{ExifTool, bundled_dirs, locate};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{App, post, with_app};
use crate::ExportForm;
use crate::event_view::ArchiveQuery;
use crate::export_run::{ExportJob, FinishJob, Outcome, Progress, finish_folder, run};
use crate::preview_table::Column;

/// The most warnings listed in the dialog; the rest are in the preview table.
const WARNINGS_LISTED: usize = 200;

/// What the dialog's main button does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Next {
    None,
    Export,
    /// Continue the export with this log.
    Resume(PathBuf),
    /// Rename the folder of the export with this log.
    Finish(PathBuf),
    /// Check again and show the choice (after a stop: "Resume…").
    Recheck,
}

/// The open export dialog.
pub(super) struct Session {
    /// The scan folder of the event it is for.
    event: PathBuf,
    generation: u64,
    next: Next,
    /// Set while the export runs; Cancel sets it.
    cancel: Option<Arc<AtomicBool>>,
    open_folder: Option<PathBuf>,
    /// The incomplete folder's name and the number of files, for the messages.
    incomplete: String,
    total: usize,
}

fn strings(v: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "3 min 12 s", "45 s".
pub fn duration_text(d: Duration) -> String {
    let s = d.as_secs_f64().round() as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// The events list's status of an event from its project file: 1 in progress, 2 exported,
/// 3 changed since export, 4 export unfinished.
pub fn list_status(project: &ProjectFile) -> i32 {
    let Some(record) = &project.export else { return 1 };
    let now = project.plan_fingerprint.as_deref().unwrap_or(&record.plan_fingerprint);
    match export_status(Some(record), now) {
        ExportStatus::NotExported => 1,
        ExportStatus::Exported => 2,
        ExportStatus::ChangedSinceExport => 3,
        ExportStatus::Incomplete | ExportStatus::FolderPending => 4,
    }
}

/// What RGScan says about an exported event whose archive folder is no longer there.
pub const FOLDER_NOT_FOUND: &str = "Exported earlier, archive folder not found";

/// "Exported 2026-12-04, 11 files": when the event was last exported, and how many files.
pub fn exported_text(record: &ExportRecord) -> String {
    let when = record.finished.as_deref().unwrap_or(&record.started);
    let date = when.get(..10).unwrap_or(when);
    format!("Exported {date}, {}", plural(record.files, "file", "files"))
}

/// The status bar's checks for the open event, and their colour (0 plain, 1 warnings,
/// 2 errors, 3 exported). An exported, unchanged event shows when it was exported instead
/// (the maintainer's decision, 2026-12-05).
pub fn checks_line(
    standing: Option<Standing>,
    record: Option<&ExportRecord>,
    errors: usize,
    warnings: usize,
) -> (String, i32) {
    let counts = super::checks_text(errors, warnings);
    let state = if errors > 0 { 2 } else { i32::from(warnings > 0) };
    match (standing, record) {
        (Some(Standing::Exported), Some(r)) if errors == 0 => (exported_text(r), 3),
        (Some(Standing::FolderNotFound), _) => (format!("{FOLDER_NOT_FOUND} · {counts}"), state),
        _ => (counts, state),
    }
}

/// The text of the Export button for an event's last export and what the archive holds.
pub fn export_label(
    record: Option<&ExportRecord>,
    archive: &ArchiveState,
    standing: Option<Standing>,
) -> &'static str {
    if standing == Some(Standing::Exported) {
        return "Already exported";
    }
    match record {
        Some(r) if !r.complete && r.folder_pending => "Finish export…",
        Some(r) if !r.complete && archive.incomplete_exists => "Resume export…",
        _ => "Export…",
    }
}

/// Opens a folder in Explorer (Finder, the file manager).
fn open_in_file_manager(path: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(program).arg(path).spawn() {
        tracing::warn!("could not open {}: {e}", path.display());
    }
}

impl App {
    pub(super) fn install_export(window: &crate::MainWindow) {
        let form = window.global::<ExportForm>();
        form.on_act(|| with_app(App::export_act));
        form.on_cancel(|| with_app(App::export_cancel));
        form.on_close(|| with_app(App::export_close));
        form.on_open_folder(|| with_app(App::export_open_folder));
    }

    /// True while the export dialog is open: editing is locked.
    pub(super) fn exporting(&self) -> bool {
        self.export.is_some()
    }

    /// True while an export or Finish is running.
    pub(super) fn export_running(&self) -> bool {
        self.export.as_ref().is_some_and(|s| s.cancel.is_some())
    }

    /// Validate: reads the archive again and shows the preview table with what needs
    /// attention first; the result is shown above it.
    pub(super) fn validate_event(&mut self) {
        self.flush_edits();
        let Some(view) = self.view.as_mut() else { return };
        view.archive_requested = None;
        if view.table.sort() != (Column::Status.index(), false) {
            view.table.sort_by(Column::Status);
            if view.table.sort() != (Column::Status.index(), false) {
                view.table.sort_by(Column::Status);
            }
        }
        self.validate_note = true;
        self.show_table(true);
        self.refresh_grid();
        if let Some(w) = self.window.upgrade() {
            w.invoke_table_scroll_to(0.0);
        }
    }

    /// The line Validate leaves above the photos, for an event that may have been exported.
    pub(super) fn validate_note(
        standing: Option<Standing>,
        record: Option<&ExportRecord>,
        errors: usize,
        warnings: usize,
    ) -> String {
        match (standing, record) {
            (Some(Standing::Exported), Some(r)) if errors == 0 => format!(
                "{}. It hasn't changed since, so there is nothing to export.",
                exported_text(r)
            ),
            (Some(Standing::FolderNotFound), _) => {
                format!("{FOLDER_NOT_FOUND}. {}", App::validate_text(errors, warnings))
            }
            _ => App::validate_text(errors, warnings),
        }
    }

    /// The line Validate leaves above the photos.
    pub(super) fn validate_text(errors: usize, warnings: usize) -> String {
        match (errors, warnings) {
            (0, 0) => "Checked: no errors or warnings. Ready to export.".into(),
            (0, w) => format!(
                "Checked: no errors, {} to look at (listed first below). Export asks you to confirm you have checked them.",
                plural(w, "warning", "warnings")
            ),
            (e, w) => format!(
                "Checked: {} to fix before export{} (listed first below).",
                plural(e, "error", "errors"),
                if w > 0 {
                    format!(", and {}", plural(w, "warning", "warnings"))
                } else {
                    String::new()
                }
            ),
        }
    }

    /// Export (or Resume, or Finish): reads the archive again, then shows the choice.
    pub(super) fn open_export(&mut self) {
        if self.exporting() {
            return;
        }
        self.flush_edits();
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_mut()) else { return };
        if !view.project.can_update {
            return;
        }
        let f = w.global::<ExportForm>();
        let folder = view.checked.names.folder.clone();
        let title =
            if folder.is_empty() { "Export".to_string() } else { format!("Export {folder}") };
        self.export_checks += 1;
        let generation = self.export_checks;
        self.export = Some(Session {
            event: view.loaded.folder.path.clone(),
            generation,
            next: Next::None,
            cancel: None,
            open_folder: None,
            incomplete: format!("{folder}{INCOMPLETE_SUFFIX}"),
            total: 0,
        });
        f.set_title(title.into());
        f.set_text("Checking the archive…".into());
        f.set_errors(strings(Vec::new()));
        f.set_warnings(strings(Vec::new()));
        f.set_more_warnings("".into());
        f.set_warnings_checked(false);
        f.set_action("".into());
        f.set_can_open_folder(false);
        f.set_cancelling(false);
        f.set_close_label("Cancel".into());
        f.set_note("".into());
        f.set_stage(1);
        w.set_can_edit(false);

        let Some(archive_root) = self.settings.archive_root.clone() else {
            self.show_export_choice(None);
            return;
        };
        let wanted = view.archive_wanted();
        // The unfinished folder of the last export, which may have another name.
        let last = view.export.as_ref().filter(|r| !r.complete).map(|r| r.folder.clone());
        thread::spawn(move || {
            let state = wanted
                .as_ref()
                .map(|q| read_archive_folder(Path::new(&q.root), &q.folder, q.previous.as_deref()));
            let last_there = last.is_some_and(|name| {
                archive_root.join(format!("{name}{INCOMPLETE_SUFFIX}")).is_dir()
            });
            post(move |app| app.export_checked(generation, wanted, state, last_there));
        });
    }

    fn export_checked(
        &mut self,
        generation: u64,
        wanted: Option<ArchiveQuery>,
        state: Option<ArchiveState>,
        last_there: bool,
    ) {
        if self.export.as_ref().is_none_or(|s| s.generation != generation) {
            return;
        }
        if let (Some(view), Some(wanted), Some(state)) = (self.view.as_mut(), wanted, state) {
            view.archive_requested = Some(wanted.clone());
            view.archive_read(wanted, state);
        }
        self.refresh_grid();
        self.show_export_choice(Some(last_there));
    }

    /// Fills the dialog with what Export would do now. `last_there`: the last export's
    /// unfinished folder is in the archive (`None`: there is no archive root).
    fn show_export_choice(&mut self, last_there: Option<bool>) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let Some(session) = self.export.as_mut() else { return };
        let f = w.global::<ExportForm>();
        f.set_stage(2);
        let Some(archive_root) = self.settings.archive_root.clone() else {
            f.set_text("Choose the archive root in Settings first.".into());
            return;
        };
        let logs = archive_root.join(RGSCAN_DIR).join("logs");
        let plan = view.current_plan();
        let folder = plan.folder.clone();
        let dest = archive_root.join(&folder);
        let (errors, mut warnings) = view.issue_lines();
        let files = plan.files.len();
        session.total = files;
        session.incomplete = plan.incomplete_folder.clone();
        let more = warnings.len().saturating_sub(WARNINGS_LISTED);
        warnings.truncate(WARNINGS_LISTED);
        let mut show_issues = true;
        let (text, next) = match (&view.export, last_there.unwrap_or(false)) {
            (Some(r), true) if !r.complete && r.folder_pending => {
                show_issues = false;
                session.incomplete = format!("{}{INCOMPLETE_SUFFIX}", r.folder);
                (
                    format!(
                        "All {} of the last export were written and verified, but the folder \"{}{INCOMPLETE_SUFFIX}\" couldn't be given its final name. Close any windows showing it, then press Finish.",
                        plural(r.files, "file", "files"),
                        r.folder
                    ),
                    Next::Finish(logs.join(&r.log)),
                )
            }
            (Some(r), true) if !r.complete && r.plan_fingerprint == plan.fingerprint => (
                format!(
                    "An earlier export of this event stopped after {} of {files}. Resume checks the files already written and continues from there, into:\n{}",
                    plural(r.files, "file", "files"),
                    dest.display()
                ),
                Next::Resume(logs.join(&r.log)),
            ),
            (Some(r), true) if !r.complete => {
                show_issues = false;
                session.open_folder = Some(archive_root.clone());
                (
                    format!(
                        "The event has changed since its last export started, so that export can't be resumed. Move the folder \"{}{INCOMPLETE_SUFFIX}\" out of the archive root (or delete it), then export again.",
                        r.folder
                    ),
                    Next::None,
                )
            }
            _ if view.archive().incomplete_exists => {
                show_issues = false;
                session.open_folder = Some(archive_root.clone());
                (
                    format!(
                        "An unfinished export, \"{}\", is in the archive, but it isn't this event's last export, so it can't be resumed. Move it out of the archive root (or delete it), then export again.",
                        plan.incomplete_folder
                    ),
                    Next::None,
                )
            }
            // Exported, unchanged, and its folder is there (the maintainer's decision,
            // 2026-12-05).
            (Some(r), _) if view.standing == Some(Standing::Exported) && errors.is_empty() => {
                show_issues = false;
                let exported = archive_root.join(&r.folder);
                let text = format!(
                    "{}, to:\n{}\nIt hasn't changed since, so there is nothing to export.",
                    exported_text(r),
                    exported.display()
                );
                session.open_folder = Some(exported);
                (text, Next::None)
            }
            (Some(_), _) if view.standing == Some(Standing::ChangedSinceExport) => {
                // Its folder is in the archive root, to be moved or renamed.
                session.open_folder = Some(archive_root.clone());
                (
                    "The event has changed since it was exported. RGScan never removes or replaces an exported folder.".into(),
                    Next::Export,
                )
            }
            _ => (
                format!(
                    "{}{} will be written and checked in:\n{}\nThe scans are not changed.",
                    if view.standing == Some(Standing::FolderNotFound) {
                        format!("{FOLDER_NOT_FOUND}, so it can be exported again.\n")
                    } else {
                        String::new()
                    },
                    plural(files, "file", "files"),
                    dest.display()
                ),
                Next::Export,
            ),
        };
        let title = match next {
            Next::Resume(_) => format!("Resume the export of {folder}"),
            Next::Finish(_) => format!("Finish the export of {folder}"),
            _ => format!("Export {folder}"),
        };
        f.set_title(title.into());
        f.set_close_label(if matches!(next, Next::None) { "Close" } else { "Cancel" }.into());
        f.set_text(text.into());
        if show_issues {
            f.set_errors(strings(errors));
            f.set_warnings(strings(warnings));
            if more > 0 {
                f.set_more_warnings(format!("… and {more} more: see the preview table.").into());
            }
        }
        f.set_action(
            match next {
                Next::Export => "Export",
                Next::Resume(_) => "Resume",
                Next::Finish(_) => "Finish",
                Next::Recheck => "Resume…",
                Next::None => "",
            }
            .into(),
        );
        f.set_can_open_folder(session.open_folder.is_some());
        session.next = next;
    }

    fn export_act(&mut self) {
        let Some(next) = self.export.as_ref().map(|s| s.next.clone()) else { return };
        match next {
            Next::None => {}
            Next::Export => self.start_export(None),
            Next::Resume(log) => self.start_export(Some(log)),
            Next::Finish(log) => self.start_finish(log),
            Next::Recheck => {
                self.export = None;
                self.open_export();
            }
        }
    }

    fn set_running(&mut self, cancel: Arc<AtomicBool>, first: &str) {
        let Some(w) = self.window.upgrade() else { return };
        if let Some(s) = self.export.as_mut() {
            s.cancel = Some(cancel);
            s.next = Next::None;
            s.open_folder = None;
        }
        let f = w.global::<ExportForm>();
        f.set_errors(strings(Vec::new()));
        f.set_warnings(strings(Vec::new()));
        f.set_more_warnings("".into());
        f.set_text("".into());
        f.set_progress(first.into());
        f.set_file_name("".into());
        f.set_fraction(0.0);
        f.set_cancelling(false);
        f.set_stage(3);
    }

    fn start_export(&mut self, resume: Option<PathBuf>) {
        let Some(view) = self.view.as_ref() else { return };
        let Some(archive_root) = self.settings.archive_root.clone() else { return };
        if check_ready(&view.checked).is_err() {
            return;
        }
        let d = view.arrangement.dating();
        let mut job = ExportJob {
            plan: view.current_plan(),
            scan_folder: view.loaded.folder.path.clone(),
            archive_root: archive_root.clone(),
            logs_dir: archive_root.join(RGSCAN_DIR).join("logs"),
            guard: self.guard.clone(),
            interval: format!("{} s", d.interval.seconds()),
            rgscan_version: env!("CARGO_PKG_VERSION").into(),
            exiftool_version: String::new(),
            resume,
            fault: None,
        };
        tracing::info!(
            "export of {} ({} files) {}",
            job.plan.folder,
            job.plan.files.len(),
            if job.resume.is_some() { "resumed" } else { "started" }
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let event = view.loaded.folder.path.clone();
        self.set_running(cancel.clone(), "Starting ExifTool…");
        let exiftool = self.settings.exiftool_path.clone();
        let spawned = thread::Builder::new().name("export".into()).spawn(move || {
            let started =
                locate(exiftool.as_deref(), &bundled_dirs()).and_then(|c| ExifTool::start(&c));
            let mut tool = match started {
                Ok(t) => t,
                Err(e) => {
                    let outcome = Outcome::Failed {
                        reason: format!("ExifTool could not be started: {e}"),
                        files_done: 0,
                        log: None,
                    };
                    post(move |app| app.export_done(event, outcome));
                    return;
                }
            };
            job.exiftool_version = tool.version().to_string();
            let for_records = event.clone();
            let outcome = run(
                &job,
                &mut tool,
                &cancel,
                |p: &Progress| {
                    let p = p.clone();
                    post(move |app| app.export_progress(p));
                },
                |r: &ExportRecord| {
                    let (r, event) = (r.clone(), for_records.clone());
                    post(move |app| app.export_recorded(event, r));
                },
            );
            tool.close();
            post(move |app| app.export_done(event, outcome));
        });
        if let Err(e) = spawned {
            tracing::error!("could not start the export thread: {e}");
        }
    }

    fn start_finish(&mut self, log: PathBuf) {
        let Some(view) = self.view.as_ref() else { return };
        let (Some(archive_root), Some(record)) =
            (self.settings.archive_root.clone(), view.export.clone())
        else {
            return;
        };
        let job = FinishJob {
            archive_root,
            folder: record.folder.clone(),
            log,
            guard: self.guard.clone(),
            record,
            fault: false,
        };
        let event = view.loaded.folder.path.clone();
        self.set_running(Arc::new(AtomicBool::new(false)), "Renaming the folder…");
        thread::spawn(move || {
            let for_records = event.clone();
            let outcome = finish_folder(&job, |r: &ExportRecord| {
                let (r, event) = (r.clone(), for_records.clone());
                post(move |app| app.export_recorded(event, r));
            });
            post(move |app| app.export_done(event, outcome));
        });
    }

    fn export_progress(&mut self, p: Progress) {
        let Some(w) = self.window.upgrade() else { return };
        if !self.export_running() {
            return;
        }
        let f = w.global::<ExportForm>();
        f.set_progress(p.text().into());
        f.set_file_name(p.name.as_str().into());
        f.set_fraction((p.file.saturating_sub(1)) as f32 / p.total.max(1) as f32);
    }

    /// The export record changed (started, ended): saved in the event's project file.
    fn export_recorded(&mut self, event: PathBuf, record: ExportRecord) {
        let Some(view) = self.view.as_mut() else { return };
        if view.loaded.folder.path != event {
            tracing::warn!(
                "export record for {} not saved: the event is not open",
                event.display()
            );
            return;
        }
        view.export = Some(record);
        view.recalculate();
        self.save_project();
    }

    fn export_done(&mut self, event: PathBuf, outcome: Outcome) {
        let Some(w) = self.window.upgrade() else { return };
        let Some(session) = self.export.as_mut() else { return };
        if session.event != event {
            return;
        }
        session.cancel = None;
        let f = w.global::<ExportForm>();
        f.set_cancelling(false);
        f.set_note("".into());
        let incomplete = session.incomplete.clone();
        let (title, text, next) = match outcome {
            Outcome::Finished { folder, files, warnings, timings, .. } => {
                session.open_folder = Some(folder.clone());
                let mut text = format!(
                    "{} exported and verified in:\n{}\nThe scans were not changed.",
                    plural(files, "file was", "files were"),
                    folder.display()
                );
                if warnings > 0 {
                    text.push_str(&format!(
                        " {} noted in the processing log.",
                        plural(warnings, "warning is", "warnings are")
                    ));
                }
                if !timings.total.is_zero() {
                    text.push_str(&format!(" Time taken: {}.", duration_text(timings.total)));
                }
                ("Export finished".to_string(), text, Next::None)
            }
            Outcome::FolderNotRenamed { log, message, .. } => {
                ("Export almost finished".to_string(), message, Next::Finish(log))
            }
            Outcome::Cancelled { files_done, .. } => (
                "Export cancelled".to_string(),
                format!(
                    "Stopped after {} of {}. The finished files are kept in \"{incomplete}\", and nothing has the event's final name yet. Resume continues from there.",
                    plural(files_done, "file", "files"),
                    session.total
                ),
                Next::Recheck,
            ),
            Outcome::Failed { reason, files_done, log } => {
                let mut text = reason;
                let next = if log.is_some() {
                    text.push_str(&format!(
                        "\n\n{} finished and kept in \"{incomplete}\". Resume checks them and continues from where it stopped.",
                        plural(files_done, "file was", "files were")
                    ));
                    Next::Recheck
                } else {
                    Next::None
                };
                ("Export stopped".to_string(), text, next)
            }
            Outcome::Crashed => (
                "Export stopped".to_string(),
                "The export stopped unexpectedly.".into(),
                Next::Recheck,
            ),
        };
        tracing::info!("{title}: {text}");
        f.set_title(title.into());
        f.set_text(text.into());
        f.set_action(
            match next {
                Next::Finish(_) => "Finish",
                Next::Recheck => "Resume…",
                _ => "",
            }
            .into(),
        );
        f.set_close_label("Close".into());
        f.set_can_open_folder(session.open_folder.is_some());
        session.next = next;
        f.set_stage(2);
        // What the archive holds now.
        if let Some(view) = self.view.as_mut() {
            view.archive_requested = None;
        }
        self.refresh_grid();
    }

    fn export_cancel(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        if let Some(cancel) = self.export.as_ref().and_then(|s| s.cancel.as_ref()) {
            tracing::info!("export: Cancel pressed; stopping after the current file");
            cancel.store(true, Ordering::Relaxed);
            w.global::<ExportForm>().set_cancelling(true);
        }
    }

    fn export_close(&mut self) {
        if self.export_running() {
            return;
        }
        let Some(w) = self.window.upgrade() else { return };
        self.export = None;
        w.global::<ExportForm>().set_stage(0);
        w.set_can_edit(self.view.as_ref().is_some_and(|v| v.project.can_update));
        w.invoke_focus_main();
        self.refresh_grid();
    }

    fn export_open_folder(&mut self) {
        if let Some(folder) = self.export.as_ref().and_then(|s| s.open_folder.clone()) {
            open_in_file_manager(&folder);
        }
    }

    /// Asked to close while an export runs: it must be cancelled first.
    pub(super) fn close_while_exporting(&self) {
        if let Some(w) = self.window.upgrade() {
            w.global::<ExportForm>().set_note(
                "An export is running. Press Cancel and wait for the current file to finish before closing RGScan.".into(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_well() {
        assert_eq!(duration_text(Duration::from_secs(45)), "45 s");
        assert_eq!(duration_text(Duration::from_secs(192)), "3 min 12 s");
        assert_eq!(duration_text(Duration::from_secs(5400)), "1 h 30 min");
    }

    #[test]
    fn the_events_list_shows_where_the_export_stands() {
        let record = |complete: bool, pending: bool| ExportRecord {
            folder: "f".into(),
            plan_fingerprint: "aaa".into(),
            log: "l.jsonl".into(),
            started: "t".into(),
            finished: None,
            complete,
            files: 3,
            folder_pending: pending,
        };
        let project = |export: Option<ExportRecord>, now: Option<&str>| ProjectFile {
            schema_version: rgscan_core::project::PROJECT_SCHEMA_VERSION,
            id: "x".into(),
            source: rgscan_core::project::Source { folder: "f".into() },
            fingerprint: Vec::new(),
            items: Vec::new(),
            event: None,
            dating: None,
            export,
            plan_fingerprint: now.map(str::to_string),
        };
        assert_eq!(list_status(&project(None, None)), 1);
        assert_eq!(list_status(&project(Some(record(true, false)), Some("aaa"))), 2);
        assert_eq!(list_status(&project(Some(record(true, false)), None)), 2);
        assert_eq!(list_status(&project(Some(record(true, false)), Some("bbb"))), 3);
        assert_eq!(list_status(&project(Some(record(false, false)), Some("aaa"))), 4);
        assert_eq!(list_status(&project(Some(record(false, true)), Some("bbb"))), 4);

        let none = ArchiveState::default();
        let there = ArchiveState { incomplete_exists: true, ..ArchiveState::default() };
        assert_eq!(export_label(None, &there, None), "Export…");
        assert_eq!(export_label(Some(&record(false, false)), &there, None), "Resume export…");
        assert_eq!(export_label(Some(&record(false, false)), &none, None), "Export…");
        assert_eq!(export_label(Some(&record(false, true)), &none, None), "Finish export…");
        assert_eq!(export_label(Some(&record(true, false)), &there, None), "Export…");
        let done = Some(&record(true, false));
        assert_eq!(export_label(done, &none, Some(Standing::Exported)), "Already exported");
        assert_eq!(export_label(done, &none, Some(Standing::ChangedSinceExport)), "Export…");
        assert_eq!(export_label(done, &none, Some(Standing::FolderNotFound)), "Export…");
    }

    /// The maintainer's decision (2026-12-05): what an exported event shows.
    #[test]
    fn an_exported_event_says_so() {
        let record = ExportRecord {
            folder: "2003-01 Été à Nouméa".into(),
            plan_fingerprint: "aaa".into(),
            log: "l.jsonl".into(),
            started: "2026-12-04T23:59:30+10:00".into(),
            finished: Some("2026-12-05T00:00:10+10:00".into()),
            complete: true,
            files: 11,
            folder_pending: false,
        };
        let r = Some(&record);
        assert_eq!(exported_text(&record), "Exported 2026-12-05, 11 files");
        assert_eq!(
            checks_line(Some(Standing::Exported), r, 0, 0),
            ("Exported 2026-12-05, 11 files".into(), 3)
        );
        assert_eq!(
            checks_line(Some(Standing::FolderNotFound), r, 0, 1),
            ("Exported earlier, archive folder not found · 0 errors · 1 warning".into(), 1)
        );
        assert_eq!(
            checks_line(Some(Standing::ChangedSinceExport), r, 1, 0),
            ("1 error · 0 warnings".into(), 2)
        );
        assert_eq!(checks_line(None, None, 0, 0), ("0 errors · 0 warnings".into(), 0));
        assert_eq!(
            App::validate_note(Some(Standing::Exported), r, 0, 0),
            "Exported 2026-12-05, 11 files. It hasn't changed since, so there is nothing to export."
        );
        assert_eq!(
            App::validate_note(Some(Standing::FolderNotFound), r, 0, 0),
            "Exported earlier, archive folder not found. Checked: no errors or warnings. Ready to export."
        );
        assert_eq!(
            App::validate_note(None, None, 0, 0),
            "Checked: no errors or warnings. Ready to export."
        );
    }

    #[test]
    fn validate_says_what_it_found() {
        assert_eq!(App::validate_text(0, 0), "Checked: no errors or warnings. Ready to export.");
        assert!(App::validate_text(0, 2).starts_with("Checked: no errors, 2 warnings to look at"));
        assert_eq!(
            App::validate_text(1, 3),
            "Checked: 1 error to fix before export, and 3 warnings (listed first below)."
        );
    }
}
