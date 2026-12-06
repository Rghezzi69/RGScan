// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving photos in the window (ROADMAP Phase 5c): Move to… (a new event or an existing one),
//! Add photos from…, and Bring back to this event. One dialog asks what to do and says what
//! will happen; the move itself runs on a background thread ([`crate::moving`]). Afterwards the
//! events list is read again and the event is opened afresh, so the undo history of both
//! events is cleared (the maintainer's decision, 2026-12-05).

use std::path::PathBuf;
use std::thread;

use rgscan_core::membership::{MoveRefusal, move_refusal};
use rgscan_core::project::{ItemRef, project_id};
use rgscan_core::validate::Standing;
use rgscan_files::project_store::ProjectStore;
use slint::{ModelRc, SharedString, VecModel};

use super::{App, ListEntry, post, some_names, with_app};
use crate::moving::{
    MoveFailed, MoveRequest, Moved, Party, Target, bring_back, random_u32, run_move,
};

/// What the Move dialog is for.
#[derive(Debug, Clone)]
enum Kind {
    /// The selected photos to another event; the first choice is a new event.
    MoveTo { items: Vec<ItemRef> },
    /// All the photos of another event into this one.
    AddFrom,
    /// Photos moved out of this folder's event that no event has, back to it.
    BringBack { files: Vec<String> },
}

/// The Move dialog's state.
#[derive(Debug, Clone)]
pub struct MoveDialog {
    kind: Kind,
    /// The events offered, in the list's order (after "New event…" for Move to).
    events: Vec<ListEntry>,
    /// Waiting for the open event's changes to be saved before moving.
    waiting: bool,
}

fn photos(n: usize) -> String {
    if n == 1 { "1 photo".into() } else { format!("{n} photos") }
}

impl App {
    pub(super) fn install_moving(window: &crate::MainWindow) {
        window.on_move_chosen(|i| with_app(move |app| app.move_chosen(i)));
        window.on_move_name_edited(|| with_app(App::move_update));
        window.on_move_ok(|| with_app(App::move_ok));
        window.on_move_cancel(|| with_app(App::move_cancel));
    }

    /// The open event's name for messages.
    fn open_event_name(&self) -> String {
        let Some(view) = &self.view else { return String::new() };
        let name = view.info.name.trim();
        if name.is_empty() { view.name.clone() } else { name.to_string() }
    }

    /// Why photos can't be moved into or out of the open event now, if so.
    fn open_refusal(&self) -> Option<String> {
        let view = self.view.as_ref()?;
        if self.moving {
            return Some("Photos are being moved. Wait a moment.".into());
        }
        if self.settings.scans_root.is_none() || self.settings.archive_root.is_none() {
            return Some("Choose the scans root and the archive root in Settings first.".into());
        }
        if self.pending.failure(&view.key).is_some() {
            return Some(
                "This event's changes haven't been saved yet, so photos can't be moved now.".into(),
            );
        }
        let project = view.project_file();
        let there = view.standing != Some(Standing::FolderNotFound);
        let refusal = if view.project.can_update {
            move_refusal(&project, there)
        } else {
            Some(MoveRefusal::NewerVersion)
        };
        refusal.map(|r| r.to_string())
    }

    fn show_move_dialog(&mut self, title: &str, ok: &str, choices: Vec<String>, kind: Kind) {
        let Some(w) = self.window.upgrade() else { return };
        self.flush_edits();
        let current = self.view.as_ref().map(|v| v.key.clone());
        let events: Vec<ListEntry> = self
            .entries
            .iter()
            .filter(|e| Some(&e.key) != current.as_ref())
            .filter(|e| match kind {
                // The loose scans can only be moved out of (Phase 5d).
                Kind::MoveTo { .. } => e.kind != 3,
                Kind::AddFrom => e.kind != 2,
                Kind::BringBack { .. } => true,
            })
            .cloned()
            .collect();
        let mut labels = choices;
        if !matches!(kind, Kind::BringBack { .. }) {
            labels.extend(events.iter().map(|e| {
                if e.kind == 1 { format!("{} ({})", e.name, e.note) } else { e.name.clone() }
            }));
        }
        let loose = self.view.as_ref().is_some_and(|v| v.loose);
        let name = if loose { String::new() } else { format!("{} (2)", self.open_event_name()) };
        self.move_dialog = Some(MoveDialog { kind, events, waiting: false });
        w.set_move_title(title.into());
        w.set_move_ok_label(ok.into());
        w.set_move_choices(ModelRc::new(VecModel::from(
            labels.into_iter().map(SharedString::from).collect::<Vec<_>>(),
        )));
        w.set_move_choice(0);
        w.set_move_name(name.into());
        w.set_move_open(true);
        self.move_update();
    }

    /// Move to…: the selected photos.
    pub(super) fn open_move_to(&mut self) {
        let Some(view) = &self.view else { return };
        let home = view.membership.is_home.then(|| view.loaded.folder.name.clone());
        let items: Vec<ItemRef> = view
            .selection
            .selected()
            .iter()
            .filter_map(|&pos| view.arrangement.get(pos))
            .map(|e| ItemRef {
                folder: e.record.folder.clone().or_else(|| home.clone()).unwrap_or_default(),
                file: e.record.file.clone(),
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let title = format!("Move {} to", photos(items.len()));
        self.show_move_dialog(&title, "Move", vec!["New event…".into()], Kind::MoveTo { items });
    }

    /// Add photos from…: all the photos of another event.
    pub(super) fn open_add_from(&mut self) {
        if self.view.is_none() {
            return;
        }
        let title = format!("Add photos to \"{}\" from", self.open_event_name());
        self.show_move_dialog(&title, "Add photos", Vec::new(), Kind::AddFrom);
    }

    /// Bring back to this event…
    pub(super) fn open_bring_back(&mut self) {
        let Some(view) = &self.view else { return };
        let files = view.claims.in_no_event.clone();
        if files.is_empty() {
            return;
        }
        let title = format!("Bring back to \"{}\"", self.open_event_name());
        self.show_move_dialog(&title, "Bring back", Vec::new(), Kind::BringBack { files });
    }

    fn move_chosen(&mut self, i: i32) {
        let Some(w) = self.window.upgrade() else { return };
        w.set_move_choice(i);
        self.move_update();
    }

    /// The chosen event, or `None` for a new event.
    fn move_target(&self, choice: usize) -> Option<&ListEntry> {
        let dialog = self.move_dialog.as_ref()?;
        match dialog.kind {
            Kind::MoveTo { .. } => choice.checked_sub(1).and_then(|i| dialog.events.get(i)),
            _ => dialog.events.get(choice),
        }
    }

    /// Says what will happen with the choice made, and whether it can be done.
    fn move_update(&mut self) {
        let (Some(w), Some(dialog)) = (self.window.upgrade(), self.move_dialog.clone()) else {
            return;
        };
        let choice = w.get_move_choice().max(0) as usize;
        let this = self.open_event_name();
        let loose = self.view.as_ref().is_some_and(|v| v.loose);
        // The loose scans have no project file or undo history (Phase 5d).
        let after = if loose {
            " The event is saved."
        } else {
            " Both events are saved, and the undo history of both is cleared."
        };
        let target = self.move_target(choice).cloned();
        let (text, mut ok, asks_name) = match &dialog.kind {
            Kind::MoveTo { items } if target.is_none() => {
                let name = w.get_move_name().trim().to_string();
                let copied = if loose { "" } else { ", with the same dates and details" };
                let text = if name.is_empty() {
                    "Type a name for the new event.".to_string()
                } else {
                    format!(
                        "Moves {} from \"{this}\" to a new event called \"{name}\"{copied}.{after}",
                        photos(items.len())
                    )
                };
                (text, !name.is_empty(), true)
            }
            Kind::MoveTo { items } => (
                format!(
                    "Moves {} from \"{this}\" to the end of \"{}\".{after}",
                    photos(items.len()),
                    target.as_ref().map(|t| t.name.as_str()).unwrap_or_default()
                ),
                true,
                false,
            ),
            Kind::AddFrom => match &target {
                Some(t) => (
                    format!(
                        "Moves all the photos of \"{}\" to the end of \"{this}\". Each keeps its rotation, exclusion and dates.{}",
                        t.name,
                        if t.kind == 3 {
                            " The event is saved, and its undo history is cleared."
                        } else {
                            after
                        }
                    ),
                    true,
                    false,
                ),
                None => ("There is no other event to add photos from.".into(), false, false),
            },
            Kind::BringBack { files } => (
                format!(
                    "Brings {} back to the end of \"{this}\": {}. {} The event is saved, and its undo history is cleared.",
                    photos(files.len()),
                    some_names(files),
                    if files.len() == 1 {
                        "Its earlier rotation and other choices were in the project file that is gone, so it comes back without them."
                    } else {
                        "Their earlier rotation and other choices were in the project file that is gone, so they come back without them."
                    }
                ),
                true,
                false,
            ),
        };
        let problem = if dialog.waiting {
            "Saving this event's changes first…".to_string()
        } else if target.as_ref().is_some_and(|t| self.pending.is_pending(&t.key)) {
            "That event's changes haven't been saved yet, so photos can't be moved there now."
                .to_string()
        } else {
            self.open_refusal().unwrap_or_default()
        };
        ok = ok && problem.is_empty();
        w.set_move_text(text.into());
        w.set_move_asks_name(asks_name);
        w.set_move_problem(problem.into());
        w.set_move_can_ok(ok);
    }

    fn move_cancel(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        self.move_dialog = None;
        w.set_move_open(false);
    }

    /// A save finished: a move waiting for it can go ahead.
    pub(super) fn move_save_finished(&mut self) {
        let waiting = self.move_dialog.as_ref().is_some_and(|d| d.waiting);
        let key = self.view.as_ref().map(|v| v.key.clone());
        if waiting && key.is_some_and(|k| !self.pending.is_pending(&k)) {
            if let Some(d) = self.move_dialog.as_mut() {
                d.waiting = false;
            }
            self.move_ok();
        } else if waiting {
            self.move_update();
        }
    }

    fn move_ok(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        let Some(dialog) = self.move_dialog.clone() else { return };
        if self.open_refusal().is_some() {
            self.move_update();
            return;
        }
        let (Some(view), Some(scans_root), Some(archive_root)) = (
            self.view.as_ref(),
            self.settings.scans_root.clone(),
            self.settings.archive_root.clone(),
        ) else {
            return;
        };
        // The open event's latest changes must be in its file first.
        if self.pending.is_pending(&view.key) {
            if let Some(d) = self.move_dialog.as_mut() {
                d.waiting = true;
            }
            self.move_update();
            return;
        }
        let choice = w.get_move_choice().max(0) as usize;
        let target = self.move_target(choice).cloned();
        let mut project = view.project_file();
        if project.id.is_empty() {
            project.id = project_id(&view.name, random_u32());
        }
        // The loose scans have no project: they are resolved from the scans root (Phase 5d).
        let open = if view.loose {
            Party::Other(Target::Loose)
        } else {
            Party::Open { project: Box::new(project.clone()), path: view.project.path.clone() }
        };
        let store = ProjectStore::new(&archive_root, self.guard.clone());
        let current = view.key.clone();
        let name = self.open_event_name();
        let request = |from: Party, to: Party, items: Option<Vec<ItemRef>>| MoveRequest {
            from,
            to,
            items,
            store: store.clone(),
            scans_root: scans_root.clone(),
            archive_root: archive_root.clone(),
            grouping: self.settings.group_suffixes,
            stop_after: None,
        };
        self.move_dialog = None;
        w.set_move_open(false);
        self.moving = true;
        w.set_can_edit(false);
        w.set_can_move(false);
        w.set_save_state("Moving photos…".into());
        match dialog.kind {
            Kind::BringBack { files } => {
                let Some(path) = view.project.path.clone() else { return };
                thread::spawn(move || {
                    let result = bring_back(&store, &scans_root, &project, &path);
                    post(move |app| app.brought_back(current, files, result));
                });
            }
            Kind::MoveTo { items } => {
                let to = match &target {
                    None => {
                        let mut info = view.info.clone();
                        info.name = w.get_move_name().trim().to_string();
                        let dating = Some(view.arrangement.dating().clone());
                        Party::New { info, dating }
                    }
                    Some(t) => Party::Other(t.target.clone()),
                };
                let new = target.is_none();
                let req = request(open, to, Some(items));
                tracing::info!("moving photos out of {name}");
                thread::spawn(move || {
                    let result = run_move(&req, random_u32);
                    post(move |app| app.moved(current, new, result));
                });
            }
            Kind::AddFrom => {
                let Some(t) = target else { return };
                let req = request(Party::Other(t.target.clone()), open, None);
                tracing::info!("adding the photos of {} to {name}", t.name);
                thread::spawn(move || {
                    let result = run_move(&req, random_u32);
                    post(move |app| app.moved(current, false, result));
                });
            }
        }
    }

    /// A move finished (or didn't). The list is read again and the event that should be shown
    /// is opened afresh: the new event after Move to → New event, otherwise this one.
    fn moved(&mut self, current: PathBuf, new: bool, result: Result<Moved, MoveFailed>) {
        self.moving = false;
        let Some(w) = self.window.upgrade() else { return };
        match result {
            Ok(m) => {
                let to = crate::event_view::event_label(&m.to.1);
                tracing::info!("moved into {} from {}", m.to.0.display(), m.from.0.display());
                w.set_save_state(format!("Moved {} to \"{to}\"", photos(m.count)).into());
                self.reopen = Some(if new { m.to.0.clone() } else { current });
            }
            Err(f) => {
                tracing::warn!("move: {}", f.message);
                self.add_notice(f.message);
                self.reopen = Some(current);
            }
        }
        self.refresh_events();
    }

    fn brought_back(
        &mut self,
        current: PathBuf,
        files: Vec<String>,
        result: Result<usize, String>,
    ) {
        // They come back as "new" photos: no notice about that (the maintainer's request,
        // 2026-12-06).
        self.quiet_added = files;
        self.moving = false;
        let Some(w) = self.window.upgrade() else { return };
        match result {
            Ok(n) => w.set_save_state(format!("Brought back {}", photos(n)).into()),
            Err(e) => {
                tracing::warn!("bring back: {e}");
                self.add_notice(format!("The photos could not be brought back because {e}."));
            }
        }
        self.reopen = Some(current);
        self.refresh_events();
    }
}
