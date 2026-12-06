// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving project files: the saver thread, and the record of saves that have not succeeded.
//!
//! A save can fail because the event's scan folder or the scans root is unavailable (a drive
//! unplugged, a folder renamed), and then nothing is written (SPECIFICATION §13). The changes
//! are kept in [`PendingSaves`] and saved as soon as they can be: RGScan tries again every
//! [`RETRY_INTERVAL`] while any are unsaved, on Refresh (F5), at the next change and when the
//! event is reopened, and asks before closing while any are unsaved (the maintainer's
//! decisions, 2026-12-01 and 2026-12-02).
//!
//! Every save sent carries a sequence number. Only the result of the latest save of an event
//! counts, so an older save finishing late can never hide a newer one's failure, and a retry
//! never sends older changes after newer ones.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rgscan_core::project::{ProjectFile, project_id};
use rgscan_files::own_file::OwnFileError;
use rgscan_files::project_store::{ProjectStore, SaveError, SaveRequest};

/// How often failed saves are tried again while any are unsaved (the maintainer's decision,
/// 2026-12-02).
pub const RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// One project save, for the saver thread.
#[derive(Debug, Clone)]
pub struct SaveJob {
    /// Which event (its folder path), to match the result to the event.
    pub event: PathBuf,
    pub folder_name: String,
    /// The project file, or None for the first save (the saver picks the name).
    pub path: Option<PathBuf>,
    pub project: ProjectFile,
    pub store: ProjectStore,
    pub source_dir: PathBuf,
    pub scans_root: PathBuf,
    /// Set by [`PendingSaves::send`].
    pub seq: u64,
}

/// A saved project's file and id.
pub type Saved = (PathBuf, String);

/// Why a save failed: `reason` follows "because" in a sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFailure {
    pub reason: String,
}

pub type SaveResult = Result<Saved, SaveFailure>;

/// A random number for project file names.
fn random_u32() -> u32 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish() as u32
}

/// Saves one project. `created` remembers the files made by first saves, by event, so a
/// later first save of the same event (sent before the first one's result arrived) replaces
/// that file rather than making another.
pub fn save_project(created: &mut HashMap<PathBuf, Saved>, mut job: SaveJob) -> SaveResult {
    let fail = |e: SaveError| SaveFailure { reason: e.reason() };
    let request = |project: ProjectFile, path: PathBuf, create: bool, job: &SaveJob| SaveRequest {
        project,
        path,
        create,
        source_dir: job.source_dir.clone(),
        scans_root: job.scans_root.clone(),
    };
    if job.path.is_none()
        && let Some((path, id)) = created.get(&job.event)
    {
        job.path = Some(path.clone());
        job.project.id = id.clone();
    }
    if let Some(path) = job.path.clone() {
        let id = job.project.id.clone();
        let r = request(job.project.clone(), path.clone(), false, &job);
        return match job.store.save(&r) {
            Ok(()) => {
                tracing::info!("project saved: {}", path.display());
                Ok((path, id))
            }
            Err(e) => Err(fail(e)),
        };
    }
    for _ in 0..5 {
        let id = project_id(&job.folder_name, random_u32());
        job.project.id = id.clone();
        let path = job.store.path_for(&id);
        match job.store.save(&request(job.project.clone(), path.clone(), true, &job)) {
            Ok(()) => {
                tracing::info!("project created: {}", path.display());
                created.insert(job.event.clone(), (path.clone(), id.clone()));
                return Ok((path, id));
            }
            Err(SaveError::Own(OwnFileError::Exists(_))) => continue,
            Err(e) => return Err(fail(e)),
        }
    }
    Err(SaveFailure { reason: "no free project file name was found".into() })
}

/// The saver thread. Several saves of one event waiting together become the last one.
pub struct ProjectSaver {
    tx: Option<Sender<SaveJob>>,
    thread: Option<JoinHandle<()>>,
}

impl ProjectSaver {
    /// Starts the thread; `done(event, seq, result)` is called on it after each save.
    pub fn start(done: impl Fn(PathBuf, u64, SaveResult) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<SaveJob>();
        let thread = thread::Builder::new()
            .name("project-saver".into())
            .spawn(move || {
                let mut created: HashMap<PathBuf, Saved> = HashMap::new();
                while let Ok(first) = rx.recv() {
                    let mut last: Vec<SaveJob> = Vec::new();
                    for job in std::iter::once(first).chain(rx.try_iter()) {
                        last.retain(|j| j.event != job.event);
                        last.push(job);
                    }
                    for job in last {
                        let (event, seq) = (job.event.clone(), job.seq);
                        let result = save_project(&mut created, job);
                        done(event, seq, result);
                    }
                }
            })
            .expect("could not start the project saver");
        Self { tx: Some(tx), thread: Some(thread) }
    }

    pub fn send(&self, job: SaveJob) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(job).is_ok())
    }

    /// Waits for the saves already sent to finish (when RGScan closes).
    pub fn finish(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug)]
struct Tracked {
    /// The latest save sent for this event.
    job: SaveJob,
    /// Its result has not arrived yet.
    saving: bool,
    /// Why the last attempt failed. Kept until a save succeeds, so the changes count as
    /// unsaved even while a retry is on its way (closing RGScan activates its window, which
    /// starts a retry).
    failure: Option<String>,
}

/// What a save's result means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// A newer save of the event has been sent since; its result is the one that counts.
    Superseded,
    /// Saved. `after_failure` is true if an earlier attempt had failed.
    Saved { after_failure: bool },
    /// Not saved; the changes are kept for the next attempt.
    Failed { reason: String },
}

/// The saves sent and not yet known to have succeeded, by event.
#[derive(Debug, Default)]
pub struct PendingSaves {
    next_seq: u64,
    events: BTreeMap<PathBuf, Tracked>,
}

impl PendingSaves {
    /// Records a save about to be sent, and numbers it.
    pub fn send(&mut self, mut job: SaveJob) -> SaveJob {
        self.next_seq += 1;
        job.seq = self.next_seq;
        let failure = self.events.remove(&job.event).and_then(|t| t.failure);
        self.events.insert(job.event.clone(), Tracked { job: job.clone(), saving: true, failure });
        job
    }

    /// Records a save's result.
    pub fn result(&mut self, event: &PathBuf, seq: u64, result: SaveResult) -> Outcome {
        let Some(tracked) = self.events.get_mut(event) else { return Outcome::Superseded };
        if let Ok((path, id)) = &result {
            // Later saves of this event replace this file.
            tracked.job.path = Some(path.clone());
            tracked.job.project.id = id.clone();
        }
        if tracked.job.seq != seq {
            return Outcome::Superseded;
        }
        match result {
            Ok(_) => {
                let after_failure = tracked.failure.is_some();
                self.events.remove(event);
                Outcome::Saved { after_failure }
            }
            Err(f) => {
                tracked.saving = false;
                tracked.failure = Some(f.reason.clone());
                Outcome::Failed { reason: f.reason }
            }
        }
    }

    /// The saves to try again: every failed one not already being retried, renumbered.
    pub fn retry(&mut self) -> Vec<SaveJob> {
        let mut jobs = Vec::new();
        for tracked in self.events.values_mut() {
            if tracked.failure.is_some() && !tracked.saving {
                self.next_seq += 1;
                tracked.job.seq = self.next_seq;
                tracked.saving = true;
                jobs.push(tracked.job.clone());
            }
        }
        jobs
    }

    /// True if a save of the event failed and none has succeeded since.
    pub fn has_failed(&self, event: &PathBuf) -> bool {
        self.events.get(event).is_some_and(|t| t.failure.is_some())
    }

    /// Why the event's last save failed, if it did and none has succeeded since.
    pub fn failure(&self, event: &PathBuf) -> Option<&str> {
        self.events.get(event).and_then(|t| t.failure.as_deref())
    }

    /// True if a save of the event is on its way or has failed.
    pub fn is_pending(&self, event: &PathBuf) -> bool {
        self.events.contains_key(event)
    }

    /// True if any save is on its way or has failed.
    pub fn any_pending(&self) -> bool {
        !self.events.is_empty()
    }

    /// The name of the event, as its saves give it.
    pub fn name(&self, event: &PathBuf) -> Option<String> {
        self.events.get(event).map(|t| t.job.folder_name.clone())
    }

    /// True if any event's changes are unsaved because a save failed.
    pub fn any_failed(&self) -> bool {
        self.events.values().any(|t| t.failure.is_some())
    }

    /// The events whose changes are not saved because a save failed, even if a retry is on
    /// its way: (folder name, reason).
    pub fn unsaved(&self) -> Vec<(String, String)> {
        self.events
            .values()
            .filter_map(|t| t.failure.as_ref().map(|r| (t.job.folder_name.clone(), r.clone())))
            .collect()
    }

    /// The latest project sent for an event and not yet saved, with its file if it has one,
    /// so reopening the event shows those changes rather than the older file.
    pub fn latest(&self, event: &PathBuf) -> Option<(&ProjectFile, Option<&PathBuf>)> {
        self.events.get(event).map(|t| (&t.job.project, t.job.path.as_ref()))
    }
}

/// The question asked when RGScan is closed with unsaved changes.
pub fn close_question(unsaved: &[(String, String)]) -> String {
    let mut lines: Vec<String> = unsaved
        .iter()
        .map(|(event, reason)| format!("Changes to {event} haven't been saved because {reason}."))
        .collect();
    lines.push("Close anyway?".into());
    lines.join("\n")
}

/// The notice for a failed save.
pub fn failed_notice(event: &str, reason: &str) -> String {
    format!(
        "Changes to {event} haven't been saved because {reason}. They are kept, and saved as soon as they can be: RGScan tries again every few seconds, on Refresh (F5) and at your next change."
    )
}

/// The notice once changes that could not be saved have been saved.
pub fn saved_notice(event: &str) -> String {
    format!("Changes to {event} have now been saved.")
}

/// The start of [`failed_notice`], to remove it once the changes are saved.
pub fn failed_notice_prefix(event: &str) -> String {
    format!("Changes to {event} haven't been saved because ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgscan_core::project::ItemRecord;
    use rgscan_files::ScansGuard;
    use std::fs;

    struct Setup {
        _dir: tempfile::TempDir,
        scans: PathBuf,
        source: PathBuf,
        store: ProjectStore,
    }

    /// A scans root without the event's folder yet: as if its drive or folder were away.
    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("01 Scans");
        let archive = dir.path().join("02 Archive");
        fs::create_dir_all(&scans).unwrap();
        fs::create_dir_all(&archive).unwrap();
        let source = scans.join("2009-06 Queensland Holiday");
        let store = ProjectStore::new(&archive, ScansGuard::new(Some(scans.clone())));
        Setup { _dir: dir, scans, source, store }
    }

    fn job(s: &Setup, items: &[&str]) -> SaveJob {
        SaveJob {
            event: s.source.clone(),
            folder_name: "2009-06 Queensland Holiday".into(),
            path: None,
            project: ProjectFile {
                items: items.iter().map(|f| ItemRecord::new(*f)).collect(),
                ..ProjectFile::for_folder(String::new(), "2009-06 Queensland Holiday")
            },
            store: s.store.clone(),
            source_dir: s.source.clone(),
            scans_root: s.scans.clone(),
            seq: 0,
        }
    }

    fn project_files(s: &Setup) -> Vec<PathBuf> {
        match fs::read_dir(s.store.dir()) {
            Ok(entries) => entries.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The maintainer's rule: changes that could not be saved because the folder was away
    /// are saved once it is back, and closing asks first while they are unsaved.
    #[test]
    fn failed_saves_are_saved_once_the_folder_is_back() {
        let s = setup();
        let mut created = HashMap::new();
        let mut pending = PendingSaves::default();

        let sent = pending.send(job(&s, &["1.jpg", "2.jpg"]));
        let r = save_project(&mut created, sent.clone());
        let reason = r.clone().unwrap_err().reason;
        assert!(reason.starts_with("its scan folder ") && reason.ends_with("is not available"));
        assert_eq!(pending.result(&s.source, sent.seq, r), Outcome::Failed { reason });
        assert!(project_files(&s).is_empty(), "nothing written while the folder is away");
        assert!(pending.has_failed(&s.source) && pending.any_failed());
        let unsaved = pending.unsaved();
        assert_eq!(unsaved.len(), 1);
        assert_eq!(
            close_question(&unsaved),
            format!(
                "Changes to 2009-06 Queensland Holiday haven't been saved because {}.\nClose anyway?",
                unsaved[0].1
            )
        );

        // Still away: the retry fails too, and the changes are still kept.
        let jobs = pending.retry();
        assert_eq!(jobs.len(), 1);
        assert_eq!(pending.unsaved().len(), 1, "still unsaved while the retry is on its way");
        assert!(pending.retry().is_empty(), "not sent twice");
        let r = save_project(&mut created, jobs[0].clone());
        assert!(matches!(pending.result(&s.source, jobs[0].seq, r), Outcome::Failed { .. }));
        assert_eq!(pending.unsaved().len(), 1);

        // The folder is back (a reconnected drive): the retry saves.
        fs::create_dir_all(&s.source).unwrap();
        let jobs = pending.retry();
        let r = save_project(&mut created, jobs[0].clone());
        assert_eq!(
            pending.result(&s.source, jobs[0].seq, r),
            Outcome::Saved { after_failure: true }
        );
        assert!(
            !pending.any_failed()
                && pending.unsaved().is_empty()
                && pending.latest(&s.source).is_none()
        );
        let files = project_files(&s);
        assert_eq!(files.len(), 1);
        let saved = ProjectFile::from_json(&fs::read(&files[0]).unwrap()).unwrap();
        assert_eq!(saved.items, job(&s, &["1.jpg", "2.jpg"]).project.items);
    }

    /// Only the latest save of an event counts, and a retry never sends older changes.
    #[test]
    fn only_the_latest_save_counts() {
        let s = setup();
        let mut pending = PendingSaves::default();
        let failure = || Err(SaveFailure { reason: "the scans root X is not available".into() });

        let a = pending.send(job(&s, &["1.jpg"]));
        let b = pending.send(job(&s, &["1.jpg", "2.jpg"]));
        // A fails late, after B was sent: B's result decides.
        assert_eq!(pending.result(&s.source, a.seq, failure()), Outcome::Superseded);
        assert!(pending.unsaved().is_empty());
        assert_eq!(
            pending.result(&s.source, b.seq, failure()),
            Outcome::Failed { reason: "the scans root X is not available".into() }
        );
        // The changes kept are B's, the newer ones.
        assert_eq!(pending.latest(&s.source).unwrap().0.items.len(), 2);

        // A new change while failed: it is the one sent, and a retry has nothing older to send.
        // Until it succeeds, the changes still count as unsaved.
        let c = pending.send(job(&s, &["2.jpg"]));
        assert!(pending.retry().is_empty());
        assert_eq!(pending.unsaved().len(), 1);
        let path = s.store.path_for("x");
        assert_eq!(
            pending.result(&s.source, c.seq, Ok((path.clone(), "x".into()))),
            Outcome::Saved { after_failure: true }
        );
        assert!(pending.unsaved().is_empty());
        assert_eq!(pending.result(&s.source, c.seq, failure()), Outcome::Superseded);
    }

    #[test]
    fn a_first_save_that_succeeded_is_replaced_not_made_again() {
        let s = setup();
        fs::create_dir_all(&s.source).unwrap();
        let mut created = HashMap::new();
        let mut pending = PendingSaves::default();
        let first = pending.send(job(&s, &["1.jpg"]));
        // Sent before the first result arrived, so it has no file either.
        let second = pending.send(job(&s, &["1.jpg", "2.jpg"]));
        let r1 = save_project(&mut created, first.clone());
        assert_eq!(pending.result(&s.source, first.seq, r1.clone()), Outcome::Superseded);
        let r2 = save_project(&mut created, second.clone());
        assert_eq!(r1.unwrap(), r2.clone().unwrap());
        assert_eq!(
            pending.result(&s.source, second.seq, r2),
            Outcome::Saved { after_failure: false }
        );
        assert_eq!(project_files(&s).len(), 1);
    }

    #[test]
    fn the_close_question_lists_every_event() {
        let q = close_question(&[
            ("A".into(), "its scan folder C:\\x is not available".into()),
            ("B".into(), "the scans root D:\\ is not available".into()),
        ]);
        assert_eq!(
            q,
            "Changes to A haven't been saved because its scan folder C:\\x is not available.\n\
             Changes to B haven't been saved because the scans root D:\\ is not available.\n\
             Close anyway?"
        );
        assert!(failed_notice("A", "r").starts_with(&failed_notice_prefix("A")));
    }
}
