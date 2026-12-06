// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving photos between events (ROADMAP Phase 5c): the operation behind Move to and Add
//! photos from…, Bring back, the recovery of a move that was interrupted, and what the events
//! list shows about each project. No UI here; it runs on a background thread.
//!
//! A move changes two project files and nothing else: the scans are never touched. The
//! receiving event is saved first with a `moving` record, then the giving event, then the
//! record is cleared ([`rgscan_core::membership`]). If RGScan stops in between, or the second
//! save fails, [`recover_moves`] finishes the move at the next Refresh.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use rgscan_core::dating::DatingFields;
use rgscan_core::event_info::EventInfo;
use rgscan_core::grouping::group;
use rgscan_core::membership::{
    MembershipProblem, check, finish_move, folder_key, move_items, move_refusal, recover,
};
use rgscan_core::paths::CASE_INSENSITIVE;
use rgscan_core::project::{ItemRecord, ItemRef, PROJECT_SCHEMA_VERSION, ProjectFile, project_id};
use rgscan_files::project_store::{ProjectIndex, ProjectStore, SaveRequest};
use rgscan_files::scan::{EventFolder, read_event_folder};
use rgscan_metadata::FolderMetadata;

use crate::event_loader::{folder_path, load_sources, main_folder, sources_to_load};
use crate::event_view::{event_label, reconcile_loaded};

/// An event in the events list: a scan folder's own event, or an event made by moving
/// photos (by its project id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Folder(EventFolder),
    /// The scans directly in the scans root that are in no event yet (ROADMAP Phase 5d). Photos
    /// can only be moved out of it.
    Loose,
    Project(String),
}

/// One side of a move.
#[derive(Debug, Clone)]
pub enum Party {
    /// The open event as it is now: its project, and its file if it has been saved.
    Open { project: Box<ProjectFile>, path: Option<PathBuf> },
    /// Another event, read from its project file (or a folder with no project yet).
    Other(Target),
    /// A new event with these fields and date settings (copied from the event the photos
    /// come from, with the new name).
    New { info: EventInfo, dating: Option<DatingFields> },
}

#[derive(Debug, Clone)]
pub struct MoveRequest {
    pub from: Party,
    pub to: Party,
    /// The photos to move; `None` for all of `from`'s (Add photos from…).
    pub items: Option<Vec<ItemRef>>,
    pub store: ProjectStore,
    pub scans_root: PathBuf,
    pub archive_root: PathBuf,
    pub grouping: bool,
    /// For tests: stop after this many project saves, as a crash would.
    pub stop_after: Option<usize>,
}

/// A move that has been saved.
#[derive(Debug, Clone)]
pub struct Moved {
    pub count: usize,
    pub from: (PathBuf, ProjectFile),
    pub to: (PathBuf, ProjectFile),
}

/// Why a move didn't happen, or didn't finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveFailed {
    pub message: String,
    /// A project file was changed: the open event must be read again.
    pub changed: bool,
}

fn refused(message: String) -> MoveFailed {
    MoveFailed { message, changed: false }
}

/// A random number for new project ids.
pub fn random_u32() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.finish() as u32
}

struct Resolved {
    project: ProjectFile,
    path: Option<PathBuf>,
}

/// The project of an event read from disk, with its items matched against its folders as
/// they are now (new scans included), as opening it would show them.
fn refreshed(mut p: ProjectFile, root: &Path, grouping: bool) -> Result<ProjectFile, String> {
    for s in &p.sources {
        if !folder_path(root, &s.folder).is_dir() {
            return Err(unavailable(&s.folder));
        }
    }
    let Some(main) = main_folder(&p, root) else { return Ok(p) };
    let sources = sources_to_load(&main, Some(&p), Some(root));
    let loaded = load_sources(&sources, grouping, |_| Ok(FolderMetadata::default()))?;
    if let Some(s) = loaded.sources.iter().find(|s| s.problem.is_some()) {
        return Err(unavailable(&s.folder.name));
    }
    p.items = reconcile_loaded(&loaded, p.home.is_some(), &p.items)
        .entries
        .into_iter()
        .map(|e| e.record)
        .collect();
    Ok(p)
}

fn resolve(
    party: &Party,
    index: &ProjectIndex,
    req: &MoveRequest,
    random: &mut impl FnMut() -> u32,
) -> Result<Resolved, String> {
    let root = &req.scans_root;
    Ok(match party {
        Party::Open { project, path } => {
            Resolved { project: project.as_ref().clone(), path: path.clone() }
        }
        Party::New { info, dating } => Resolved {
            project: ProjectFile {
                schema_version: PROJECT_SCHEMA_VERSION,
                id: project_id(&info.name, random()),
                event: Some(info.clone()),
                dating: dating.clone(),
                ..ProjectFile::default()
            },
            path: None,
        },
        Party::Other(Target::Folder(f)) => match index.find(&f.name) {
            Some((path, p)) => Resolved {
                project: refreshed(p.clone(), root, req.grouping)?,
                path: Some(path.clone()),
            },
            None => {
                let new = ProjectFile::for_folder(project_id(&f.name, random()), &f.name);
                Resolved { project: refreshed(new, root, req.grouping)?, path: None }
            }
        },
        Party::Other(Target::Project(id)) => match index.find_id(id) {
            Some((path, p)) => Resolved {
                project: refreshed(p.clone(), root, req.grouping)?,
                path: Some(path.clone()),
            },
            None => return Err("That event's project file was not found.".into()),
        },
        Party::Other(Target::Loose) => Resolved {
            project: ProjectFile {
                schema_version: PROJECT_SCHEMA_VERSION,
                id: LOOSE_ID.into(),
                sources: vec![rgscan_core::project::SourceFolder::default()],
                items: loose_items(index, root, req.grouping)?
                    .into_iter()
                    .map(|(file, _)| ItemRecord {
                        folder: Some(String::new()),
                        ..ItemRecord::new(file)
                    })
                    .collect(),
                event: Some(EventInfo { name: LOOSE_NAME.into(), ..EventInfo::default() }),
                ..ProjectFile::default()
            },
            path: None,
        },
    })
}

/// Saves a project: replaces its file, or makes it if it has none yet.
fn save(
    store: &ProjectStore,
    root: &Path,
    project: &ProjectFile,
    path: Option<&PathBuf>,
) -> Result<PathBuf, String> {
    let (path, create) = match path {
        Some(p) => (p.clone(), false),
        None => (store.path_for(&project.id), true),
    };
    let request = SaveRequest {
        project: project.clone(),
        path: path.clone(),
        create,
        source_dir: root.to_path_buf(),
        scans_root: root.to_path_buf(),
    };
    store.save(&request).map_err(|e| e.reason())?;
    Ok(path)
}

/// Whether the archive folder of a project's last export is there.
fn archive_folder_there(p: &ProjectFile, archive_root: &Path) -> bool {
    p.export.as_ref().is_some_and(|r| archive_root.join(&r.folder).is_dir())
}

/// Moves photos from one event to another and saves both (SPECIFICATION §13).
pub fn run_move(req: &MoveRequest, mut random: impl FnMut() -> u32) -> Result<Moved, MoveFailed> {
    let root = &req.scans_root;
    if !root.is_dir() {
        return Err(refused(format!(
            "The scans root {} isn't available, so nothing was moved.",
            root.display()
        )));
    }
    let index = req.store.index().map_err(|e| {
        refused(format!("The project files could not be read ({e}), so nothing was moved."))
    })?;
    let mut from = resolve(&req.from, &index, req, &mut random).map_err(refused)?;
    let mut to = resolve(&req.to, &index, req, &mut random).map_err(refused)?;
    let (from_name, to_name) = (event_label(&from.project), event_label(&to.project));
    if to.project.id == LOOSE_ID {
        return Err(refused("Photos can't be moved into the loose scans.".into()));
    }
    if let Some(r) =
        move_refusal(&from.project, archive_folder_there(&from.project, &req.archive_root))
    {
        return Err(refused(format!("Photos can't be moved out of \"{from_name}\". {r}")));
    }
    if let Some(r) = move_refusal(&to.project, archive_folder_there(&to.project, &req.archive_root))
    {
        return Err(refused(format!("Photos can't be moved into \"{to_name}\". {r}")));
    }
    for s in from.project.sources.iter().chain(&to.project.sources) {
        if !folder_path(root, &s.folder).is_dir() {
            return Err(refused(unavailable(&s.folder)));
        }
    }
    let items = match &req.items {
        Some(items) => items.clone(),
        None => from.project.items.iter().map(|r| from.project.item_ref(r)).collect(),
    };
    if items.is_empty() {
        return Err(refused("There are no photos to move.".into()));
    }
    move_items(&mut from.project, &mut to.project, &items).map_err(|e| refused(e.to_string()))?;

    let mut saves = 0;
    let stop = |saves: &mut usize| {
        *saves += 1;
        req.stop_after.is_some_and(|n| *saves >= n)
    };
    let stopped = || MoveFailed { message: "stopped (test)".into(), changed: true };
    // 1. The receiving event, with its record of the move.
    let to_path = save(&req.store, root, &to.project, to.path.as_ref()).map_err(|reason| {
        refused(format!("Nothing was moved: \"{to_name}\" could not be saved because {reason}."))
    })?;
    if stop(&mut saves) {
        return Err(stopped());
    }
    // 2. The giving event, without them. The loose scans have no project file: the photos are
    // simply in an event now.
    let saved_from = if from.project.id == LOOSE_ID {
        Ok(root.clone())
    } else {
        save(&req.store, root, &from.project, from.path.as_ref())
    };
    let from_path = saved_from.map_err(|reason| MoveFailed {
        message: format!(
            "The photos are in \"{to_name}\" now, but \"{from_name}\" could not be saved because {reason}. The move is finished at the next Refresh (F5) once it can be saved."
        ),
        changed: true,
    })?;
    if stop(&mut saves) {
        return Err(stopped());
    }
    // 3. The record is cleared. If this fails, recovery clears it later; the move is done.
    finish_move(&mut to.project);
    if let Err(reason) = save(&req.store, root, &to.project, Some(&to_path)) {
        tracing::warn!(
            "the move into {to_name} is saved, but its record could not be cleared: {reason}"
        );
    }
    tracing::info!(
        "moved {} photos from {} ({}) to {} ({})",
        items.len(),
        from_name,
        from_path.display(),
        to_name,
        to_path.display()
    );
    Ok(Moved { count: items.len(), from: (from_path, from.project), to: (to_path, to.project) })
}

/// Finishes every move that was interrupted: a project with a `moving` record has its photos
/// removed from the event they came from (if it still has them), then the record is cleared.
/// Returns the ids of the projects changed.
pub fn recover_moves(store: &ProjectStore, scans_root: &Path) -> Result<Vec<String>, String> {
    if !scans_root.is_dir() {
        return Ok(Vec::new());
    }
    let index = store.index().map_err(|e| e.to_string())?;
    let mut changed = Vec::new();
    for (path, to) in &index.projects {
        let Some(moving) = to.moving.clone() else { continue };
        if !to.can_update() {
            continue;
        }
        let mut to = to.clone();
        match index.find_id(&moving.from) {
            Some((from_path, from)) if from.can_update() => {
                let mut from = from.clone();
                if recover(&mut to, &mut from) {
                    save(store, scans_root, &from, Some(from_path))?;
                    changed.push(from.id.clone());
                }
            }
            Some(_) => to.moving = None,
            None => {
                // The photos came from a folder's own event that had no project file yet: it
                // is made now, without them.
                let folders: BTreeSet<&str> =
                    moving.items.iter().map(|i| i.folder.as_str()).collect();
                if let [folder] = folders.into_iter().collect::<Vec<_>>()[..]
                    && !folder.is_empty()
                    && index.find(folder).is_none()
                {
                    let mut from = ProjectFile::for_folder(moving.from.clone(), folder);
                    from.taken = moving.items.iter().map(|i| i.file.clone()).collect();
                    save(store, scans_root, &from, None)?;
                    changed.push(from.id.clone());
                }
                to.moving = None;
            }
        }
        save(store, scans_root, &to, Some(path))?;
        tracing::info!("finished an interrupted move into {}", event_label(&to));
        changed.push(to.id.clone());
    }
    Ok(changed)
}

/// What the events list shows about one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub path: PathBuf,
    pub home: Option<String>,
    pub name: String,
    pub items: usize,
    pub taken: usize,
    pub sources: Vec<String>,
    /// Photos moved out of its home folder's event that no event has.
    pub in_no_event: usize,
}

/// Every readable project, for the events list.
pub fn listed(index: &ProjectIndex) -> Vec<Listed> {
    let all: Vec<&ProjectFile> = index.projects.iter().map(|(_, p)| p).collect();
    let mut lost: BTreeMap<String, usize> = BTreeMap::new();
    for problem in check(&all) {
        if let MembershipProblem::InNoEvent { home, .. } = problem {
            *lost.entry(home).or_default() += 1;
        }
    }
    index
        .projects
        .iter()
        .map(|(path, p)| Listed {
            id: p.id.clone(),
            path: path.clone(),
            home: p.home.clone(),
            name: event_label(p),
            items: p.items.len(),
            taken: p.taken.len(),
            sources: p.sources.iter().map(|s| s.folder.clone()).collect(),
            in_no_event: lost.get(&p.id).copied().unwrap_or(0),
        })
        .collect()
}

/// The note under a folder or event in the events list, and whether it is a warning.
pub fn list_note(p: Option<&Listed>) -> (String, bool) {
    let Some(p) = p else { return (String::new(), false) };
    if p.in_no_event > 0 {
        let n = p.in_no_event;
        return (format!("{n} {} in no event", if n == 1 { "photo" } else { "photos" }), true);
    }
    if p.home.is_none() {
        let note = match &p.sources[..] {
            [one] => format!("Photos from {}", folder_label(one)),
            many => format!("Photos from {} folders", many.len()),
        };
        return (note, false);
    }
    if p.items == 0 && p.taken > 0 {
        return ("All photos moved".into(), false);
    }
    (String::new(), false)
}

/// Folder names compared as the file system compares them.
pub fn same_folder(a: &str, b: &str) -> bool {
    folder_key(a, CASE_INSENSITIVE) == folder_key(b, CASE_INSENSITIVE)
}

/// Brings photos moved out of a folder's event, that no event has now, back to it: they come
/// back at the end of the event when it is read again. Only the photos still in no event are
/// brought back (checked again against all project files). Returns how many.
pub fn bring_back(
    store: &ProjectStore,
    scans_root: &Path,
    project: &ProjectFile,
    path: &PathBuf,
) -> Result<usize, String> {
    let index = store.index().map_err(|e| e.to_string())?;
    let mut all: Vec<&ProjectFile> =
        index.projects.iter().map(|(_, p)| p).filter(|p| p.id != project.id).collect();
    all.push(project);
    let lost: BTreeSet<String> = check(&all)
        .into_iter()
        .filter_map(|problem| match problem {
            MembershipProblem::InNoEvent { item, home } if home == project.id => Some(item.file),
            _ => None,
        })
        .collect();
    if lost.is_empty() {
        return Ok(0);
    }
    let mut back = project.clone();
    back.taken.retain(|f| !lost.contains(f));
    save(store, scans_root, &back, Some(path))?;
    tracing::info!("brought {} photos back to {}", lost.len(), event_label(&back));
    Ok(lost.len())
}

#[cfg(test)]
#[path = "moving_tests.rs"]
mod tests;

/// Why nothing was moved: a scan folder of one of the events isn't there.
fn unavailable(folder: &str) -> String {
    format!("The scan folder {folder} isn't available, so nothing was moved.")
}

/// The id the loose scans stand under while photos are moved out of them. Never saved.
pub const LOOSE_ID: &str = "loose-scans";

/// The loose scans' name in the events list and in messages.
pub const LOOSE_NAME: &str = "Loose scans";

/// The scan files directly in the scans root that some event has (the folder `""`).
pub fn claimed_loose(index: &ProjectIndex) -> HashSet<String> {
    index
        .projects
        .iter()
        .flat_map(|(_, p)| {
            p.items.iter().filter(|r| p.folder_of(r).is_empty()).map(|r| r.file.clone())
        })
        .collect()
}

/// The photo items directly in the scans root that are in no event yet: each one's main file
/// and all its files, in the folder's order.
pub fn loose_items(
    index: &ProjectIndex,
    root: &Path,
    grouping: bool,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let listing = read_event_folder(root)
        .map_err(|e| format!("The scans root {} could not be read: {e}", root.display()))?;
    let claimed = claimed_loose(index);
    Ok(group(listing.files, grouping)
        .items
        .into_iter()
        .map(|i| (i.main_file().name.clone(), i.files().map(|(_, f)| f.name.clone()).collect()))
        .filter(|(_, files): &(String, Vec<String>)| !files.iter().any(|f| claimed.contains(f)))
        .collect())
}

/// A scan folder's name for the window: the scans root itself is "the scans root".
pub fn folder_label(folder: &str) -> &str {
    if folder.is_empty() { "the scans root" } else { folder }
}
