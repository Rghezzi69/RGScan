// SPDX-License-Identifier: GPL-3.0-or-later
//! The window's controller: the roots in the header, the first-run / Settings dialog, the
//! ExifTool status, notices, the events list, and the open event (Phase 2: the thumbnail grid,
//! ordering, exclusion, rotation, undo, the large preview, and saving the project file).
//!
//! The GUI does no file access on the UI thread: listing folders, opening events, checking
//! folders, making thumbnails and saving settings and projects run on background threads, and
//! their results come back through [`post`]. Each background job carries a generation number,
//! so a result that arrives after the user has moved on is dropped.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::thread;

use rgscan_core::arrangement::{Arrangement, Side};
use rgscan_core::dating::DatingFields;
use rgscan_core::event_info::{EventInfo, Vocabulary};
use rgscan_core::paths::CASE_INSENSITIVE;
use rgscan_core::project::ProjectFile;
use rgscan_core::selection::Move;
use rgscan_core::settings::Settings;
use rgscan_core::validate::ArchiveState;
use rgscan_files::archive::read_archive_folder;
use rgscan_files::project_store::ProjectStore;
use rgscan_files::roots::{Roots, validate_roots};
use rgscan_files::scan::{EventFolder, RootListing, list_scans_root};
use rgscan_files::settings_store::SettingsStore;
use rgscan_files::thumb_cache::{CACHE_LIMIT_BYTES, ThumbCache};
use rgscan_files::{AppDirs, OwnAreas, ScansGuard};
use slint::platform::Key;
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::event_loader::{Keep, LoadedEvent, load_sources, main_folder, sources_to_load};
use crate::event_view::{
    ArchiveQuery, Claims, EventView, Membership, Preview, ProjectLink, ROLE_BACK, ROLE_ENHANCED,
    ROLE_FRONT, Rules, claims_for, reconcile_loaded,
};
use crate::exiftool_service::{ExifToolService, Status};
use crate::moving::{
    LOOSE_NAME, Listed, Target, claimed_loose, folder_label, list_note, listed, loose_items,
    recover_moves, same_folder,
};

mod exporting;
mod forms;
mod moving_ui;
use crate::exit_reason;
use crate::renderer;
use crate::saving::{
    Outcome, PendingSaves, ProjectSaver, RETRY_INTERVAL, SaveJob, SaveResult, close_question,
    failed_notice, failed_notice_prefix, saved_notice,
};
use crate::thumbnails::{Done, Workers};
use crate::{DetailRow, EventRow, MainWindow};

/// The longest the right-click menu waits for the grid to draw the new selection.
const MENU_FALLBACK_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<App>>>> = const { RefCell::new(None) };
}

/// Runs `f` with the app, on the UI thread.
pub fn with_app(f: impl FnOnce(&mut App)) {
    let app = APP.with(|a| a.borrow().clone());
    if let Some(app) = app {
        f(&mut app.borrow_mut());
    }
}

/// Runs `f` with the app on the UI thread, from any thread.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with_app(f));
}

#[derive(Debug, Clone, Copy)]
enum Field {
    Scans,
    Archive,
    ExifTool,
}

/// The dialog's inputs, with the checked roots, once they have been found valid.
type Validated = (String, String, String, Roots);

/// One event in the events list (Phase 5c): a scan folder's own event, or an event made by
/// moving photos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    pub name: String,
    pub target: Target,
    /// Which event: the folder's path, or the project file of an event made by moving photos.
    pub key: PathBuf,
    pub status_key: String,
    /// 0 a scan folder, 1 an event made by moving photos, 2 a folder whose photos have all
    /// moved.
    pub kind: i32,
    pub note: String,
    pub note_warning: bool,
}

/// The events list: every scan folder, then every event made by moving photos that still has
/// photos, in name order.
fn list_entries(
    folders: &[EventFolder],
    listed: &[Listed],
    loose: Option<&(PathBuf, usize)>,
) -> Vec<ListEntry> {
    let mut entries: Vec<ListEntry> = folders
        .iter()
        .map(|f| {
            let p =
                listed.iter().find(|l| l.home.as_deref().is_some_and(|h| same_folder(h, &f.name)));
            let (note, note_warning) = list_note(p);
            let all_moved = p.is_some_and(|p| p.items == 0 && p.taken > 0);
            ListEntry {
                name: f.name.clone(),
                target: Target::Folder(f.clone()),
                key: f.path.clone(),
                status_key: folder_key(&f.name),
                kind: if all_moved { 2 } else { 0 },
                note,
                note_warning,
            }
        })
        .collect();
    for p in listed.iter().filter(|p| p.home.is_none() && p.items > 0) {
        let (note, note_warning) = list_note(Some(p));
        entries.push(ListEntry {
            name: p.name.clone(),
            target: Target::Project(p.id.clone()),
            key: p.path.clone(),
            status_key: format!("#{}", p.id),
            kind: 1,
            note,
            note_warning,
        });
    }
    entries.sort_by(|a, b| rgscan_core::grouping::natural_cmp(&a.name, &b.name));
    // The loose scans first, while any are in no event (Phase 5d).
    if let Some((root, n)) = loose.filter(|(_, n)| *n > 0) {
        entries.insert(
            0,
            ListEntry {
                name: format!("{LOOSE_NAME} ({n})"),
                target: Target::Loose,
                key: root.clone(),
                status_key: "#loose".into(),
                kind: 3,
                note: "In the scans root, in no event yet".into(),
                note_warning: true,
            },
        );
    }
    entries
}

/// The line above the photos about photos moved out of this folder's event that no event has
/// (the maintainer's request, 2026-12-06), shown with "Bring back to this event…".
fn lost_text(files: &[String]) -> String {
    match files {
        [] => String::new(),
        [one] => format!("1 photo moved out of this folder's event is in no event now: {one}."),
        many => format!(
            "{} photos moved out of this folder's event are in no event now: {}.",
            many.len(),
            some_names(many)
        ),
    }
}

/// What opening an event found, made on a background thread.
pub struct Opened {
    loaded: LoadedEvent,
    reconciled: rgscan_core::project::Reconciled,
    project: ProjectLink,
    /// Which event, and its name.
    key: PathBuf,
    /// The loose scans (Phase 5d): photos can only be moved out; nothing is saved.
    loose: bool,
    status_key: String,
    name: String,
    /// A project file was found for this event.
    existed: bool,
    /// The event's fields and date settings from its project file (`None` if there is no
    /// file, or it is a version 1 file).
    event: Option<EventInfo>,
    dating: Option<DatingFields>,
    /// The event's last export, from its project file.
    export: Option<rgscan_core::project::ExportRecord>,
    /// Photos moved in or out, from its project file.
    membership: Membership,
    /// Photos other events have too, and photos moved out that no event has.
    claims: Claims,
    /// The keywords and place names of the other events.
    vocabulary: Vocabulary,
    /// The project files could not be listed.
    index_problem: Option<String>,
}

pub struct App {
    window: slint::Weak<MainWindow>,
    dirs: AppDirs,
    settings: Settings,
    can_save: bool,
    guard: ScansGuard,
    saver: Sender<Settings>,
    project_saver: ProjectSaver,
    /// Project saves sent and not yet known to have succeeded.
    pending: PendingSaves,
    exiftool: Option<ExifToolService>,
    workers: Option<Workers>,
    notices: Vec<String>,
    exiftool_notice: Option<String>,
    validation: u64,
    validated: Option<Validated>,
    /// The scan folders and the project files, as listed last, and the events list made from
    /// them.
    folders: Vec<EventFolder>,
    listed: Vec<Listed>,
    /// The scans root and how many photo items in it are in no event (Phase 5d).
    loose: Option<(PathBuf, usize)>,
    entries: Vec<ListEntry>,
    /// A move is being saved: editing, moving and recovery wait.
    moving: bool,
    /// The Move dialog, while it is open.
    move_dialog: Option<moving_ui::MoveDialog>,
    /// Open this event once the list has been read again (after a move).
    reopen: Option<PathBuf>,
    /// Photos just brought back: not announced as new when the event is read again.
    quiet_added: Vec<String>,
    /// The events list status of the events that have a project file, by their status key
    /// ([`folder_key`] of a folder, `#` and the id of an event made by moving photos):
    /// 1 in progress, 2 exported, 3 changed since export, 4 export unfinished.
    statuses: HashMap<String, i32>,
    listing: u64,
    /// The event that is open (or opening), by its key ([`ListEntry::key`]).
    open: Option<PathBuf>,
    opening: u64,
    view: Option<EventView>,
    /// The grid's last reported width and height.
    grid_size: (f32, f32),
    /// Tries failed saves again every [`RETRY_INTERVAL`]; running only while any are unsaved.
    retry_timer: slint::Timer,
    /// The right-click menu waiting for the grid to redraw ([`App::grid_context`]), and the
    /// fallback timer that shows it if no frame is reported.
    menu_seq: u64,
    menu_pending: Option<u64>,
    menu_timer: slint::Timer,
    /// Saves typed text once typing stops ([`forms::TEXT_SAVE_DELAY`]).
    text_timer: slint::Timer,
    /// Dates and times typed and not applied yet.
    drafts: forms::Drafts,
    /// The preview table is shown instead of the grid.
    table_mode: bool,
    /// The preview table's last reported view height.
    table_view_height: f32,
    /// The export dialog, while it is open (editing is locked).
    export: Option<exporting::Session>,
    export_checks: u64,
    /// Validate was pressed for the open event: its result is shown above the photos.
    validate_note: bool,
}

/// What `main` hands to the app.
pub struct Startup {
    pub dirs: AppDirs,
    pub store: SettingsStore,
    pub settings: Settings,
    pub can_save: bool,
    pub guard: ScansGuard,
    pub renderer_name: String,
    pub notices: Vec<String>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Folder names compared as the file system does.
fn folder_key(name: &str) -> String {
    if CASE_INSENSITIVE { name.to_lowercase() } else { name.to_string() }
}

fn detail_rows(rows: Vec<DetailRow>) -> ModelRc<DetailRow> {
    ModelRc::new(VecModel::from(rows))
}

/// Is `text` (a key event's text) this key?
fn is_key(text: &str, key: Key) -> bool {
    SharedString::from(key).as_str() == text
}

impl App {
    pub fn install(window: &MainWindow, startup: Startup) {
        let Startup { dirs, store, settings, can_save, guard, renderer_name, notices } = startup;
        let (saver, rx) = mpsc::channel::<Settings>();
        thread::Builder::new()
            .name("settings-saver".into())
            .spawn(move || {
                while let Ok(settings) = rx.recv() {
                    match store.save(&settings) {
                        Ok(()) => tracing::info!("settings saved to {}", store.path().display()),
                        Err(e) => {
                            tracing::error!("could not save settings: {e}");
                            let message = format!("Your settings could not be saved: {e}");
                            post(move |app| app.add_notice(message));
                        }
                    }
                }
            })
            .expect("could not start the settings thread");

        let weak = window.as_weak();
        let exiftool = ExifToolService::spawn(settings.exiftool_path.clone(), move |status| {
            post(move |app| app.exiftool_status(status));
        });

        let cache = ThumbCache::new(
            dirs.cache.join("thumbs"),
            OwnAreas::new(guard.clone()).with_area(&dirs.cache),
        );
        let pruning = cache.clone();
        thread::spawn(move || match pruning.prune(CACHE_LIMIT_BYTES) {
            Ok(p) if p.files > 0 => tracing::info!(
                "thumbnail cache: removed {} old thumbnails ({} → {} bytes)",
                p.files,
                p.bytes_before,
                p.bytes_after
            ),
            Ok(p) => tracing::info!("thumbnail cache: {} bytes", p.bytes_before),
            Err(e) => tracing::warn!("thumbnail cache: {e}"),
        });
        let workers = Workers::start(Some(cache), Workers::default_threads(), |done| {
            post(move |app| app.image_done(done));
        });

        window.set_renderer_name(renderer_name.into());
        if let Some(dir) = &dirs.overridden_by {
            window.set_test_config_dir(dir.display().to_string().into());
        }
        let first_run = settings.needs_first_run();
        let app = App {
            window: weak,
            dirs,
            settings,
            can_save,
            guard,
            saver,
            project_saver: ProjectSaver::start(|event, seq, result| {
                post(move |app| app.project_saved(event, seq, result));
            }),
            pending: PendingSaves::default(),
            exiftool: Some(exiftool),
            workers: Some(workers),
            notices,
            exiftool_notice: None,
            validation: 0,
            validated: None,
            folders: Vec::new(),
            listed: Vec::new(),
            loose: None,
            entries: Vec::new(),
            moving: false,
            move_dialog: None,
            reopen: None,
            quiet_added: Vec::new(),
            statuses: HashMap::new(),
            listing: 0,
            open: None,
            opening: 0,
            view: None,
            grid_size: (0.0, 0.0),
            retry_timer: slint::Timer::default(),
            menu_seq: 0,
            menu_pending: None,
            menu_timer: slint::Timer::default(),
            text_timer: slint::Timer::default(),
            drafts: forms::Drafts::default(),
            table_mode: false,
            table_view_height: 0.0,
            export: None,
            export_checks: 0,
            validate_note: false,
        };
        APP.with(|a| *a.borrow_mut() = Some(Rc::new(RefCell::new(app))));

        window.on_open_settings(|| with_app(|app| app.open_dialog(false)));
        window.on_dismiss_notice(|| with_app(App::dismiss_notices));
        window.on_open_event(|i| with_app(|app| app.open_event(i)));
        window.on_refresh_events(|| with_app(App::refresh_events));
        window.on_browse_scans(|| with_app(|app| app.browse(Field::Scans)));
        window.on_browse_archive(|| with_app(|app| app.browse(Field::Archive)));
        window.on_browse_exiftool(|| with_app(|app| app.browse(Field::ExifTool)));
        window.on_dialog_edited(|| with_app(App::validate));
        window.on_dialog_ok(|| with_app(App::dialog_ok));
        window.on_dialog_cancel(|| with_app(App::dialog_cancel));
        window.on_grid_viewport(|o, w, h| with_app(move |app| app.grid_viewport(o, w, h)));
        window.on_grid_pressed(|i, c, s| with_app(move |app| app.grid_pressed(i, c, s)));
        window.on_grid_clicked(|i, c, s| with_app(move |app| app.grid_clicked(i, c, s)));
        window.on_grid_activated(|i| with_app(move |app| app.open_preview(i as usize)));
        window.on_grid_dropped(|slot| {
            with_app(move |app| app.edit(|a, sel| a.move_to(sel, slot.max(0) as usize)))
        });
        window.on_grid_background_pressed(|| with_app(App::clear_selection));
        window.on_grid_context(|i, x, y| with_app(move |app| app.grid_context(i, x, y)));
        window.on_close_anyway(|| {
            exit_reason::set("Close anyway (with unsaved changes)");
            let _ = slint::quit_event_loop();
        });
        window.on_close_cancelled(|| with_app(App::close_cancelled));
        window.window().on_close_requested(|| {
            let mut response = slint::CloseRequestResponse::HideWindow;
            with_app(|app| response = app.close_requested());
            if response == slint::CloseRequestResponse::HideWindow {
                exit_reason::set("the window was closed");
            }
            response
        });
        window.on_command(|name| with_app(move |app| app.command(&name)));
        window.on_key(|text, control, shift| {
            let mut used = false;
            with_app(|app| used = app.key(&text, control, shift));
            used
        });
        window.on_preview_close(|| with_app(App::close_preview));
        window.on_preview_step(|d| with_app(move |app| app.preview_step(d)));
        window.on_show_table(|on| with_app(move |app| app.show_table(on)));
        window.on_table_viewport(|o, h| with_app(move |app| app.table_viewport(o, h)));
        window.on_table_pressed(|p, c, s| with_app(move |app| app.table_pressed(p, c, s)));
        window.on_table_sort(|c| with_app(move |app| app.table_sort(c)));
        App::install_forms(window);
        App::install_export(window);
        App::install_moving(window);

        with_app(|app| {
            app.show_notices();
            app.refresh_header();
            app.refresh_events();
            if first_run {
                app.open_dialog(true);
            }
        });
    }

    /// Removes the app, waits for project saves already sent, and stops ExifTool and the
    /// thumbnail workers. Call after the event loop has ended.
    pub fn uninstall() {
        let app = APP.with(|a| a.borrow_mut().take());
        if let Some(app) = app {
            let mut app = app.borrow_mut();
            app.project_saver.finish();
            if let Some(exiftool) = app.exiftool.take() {
                exiftool.stop();
            }
            if let Some(workers) = app.workers.take() {
                workers.stop();
            }
        }
    }

    fn add_notice(&mut self, message: String) {
        if !self.notices.contains(&message) {
            self.notices.push(message);
        }
        self.show_notices();
    }

    fn dismiss_notices(&mut self) {
        self.notices.clear();
        self.exiftool_notice = None;
        self.show_notices();
    }

    fn show_notices(&self) {
        let Some(w) = self.window.upgrade() else { return };
        let all: Vec<&str> = self
            .notices
            .iter()
            .map(String::as_str)
            .chain(self.exiftool_notice.as_deref())
            .collect();
        w.set_notice(all.join("\n").into());
    }

    fn exiftool_status(&mut self, status: Status) {
        let Some(w) = self.window.upgrade() else { return };
        let (text, state) = match status {
            Status::Starting => ("ExifTool: starting…".to_string(), 0),
            Status::Running { version, program } => {
                tracing::info!("status bar: ExifTool {version} from {}", program.display());
                self.exiftool_notice = None;
                let from = if self.settings.exiftool_path.is_some() {
                    " (chosen in Settings)"
                } else {
                    ""
                };
                (format!("ExifTool {version} ✓{from}"), 1)
            }
            Status::Failed(message) => {
                self.exiftool_notice = Some(message);
                ("ExifTool not available".to_string(), 2)
            }
        };
        w.set_exiftool_text(text.into());
        w.set_exiftool_state(state);
        self.show_notices();
    }

    /// Shows the roots in the header, checking on a background thread that they still exist
    /// (an external drive may not be plugged in).
    fn refresh_header(&self) {
        let Some(w) = self.window.upgrade() else { return };
        let text = |p: &Option<PathBuf>| match p {
            Some(p) => p.display().to_string(),
            None => "Not chosen".to_string(),
        };
        w.set_scans_root_text(text(&self.settings.scans_root).into());
        w.set_archive_root_text(text(&self.settings.archive_root).into());
        w.set_scans_root_problem(self.settings.scans_root.is_none());
        w.set_archive_root_problem(self.settings.archive_root.is_none());
        let roots = (self.settings.scans_root.clone(), self.settings.archive_root.clone());
        thread::spawn(move || {
            let missing = |p: &Option<PathBuf>| p.as_ref().is_some_and(|p| !p.is_dir());
            let (scans_missing, archive_missing) = (missing(&roots.0), missing(&roots.1));
            post(move |app| {
                // Only if the roots have not changed meanwhile.
                if (app.settings.scans_root.clone(), app.settings.archive_root.clone()) != roots {
                    return;
                }
                let Some(w) = app.window.upgrade() else { return };
                if scans_missing {
                    tracing::warn!("scans root not found: {:?}", roots.0);
                    w.set_scans_root_text(format!("{} (not found)", text(&roots.0)).into());
                    w.set_scans_root_problem(true);
                }
                if archive_missing {
                    tracing::warn!("archive root not found: {:?}", roots.1);
                    w.set_archive_root_text(format!("{} (not found)", text(&roots.1)).into());
                    w.set_archive_root_problem(true);
                }
            });
        });
    }

    /// Lists the scan folders and project files again (Refresh, F5, after the roots changed,
    /// after a move). Moves that were interrupted are finished first (Phase 5c).
    fn refresh_events(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        self.retry_saves();
        // The archive may have changed outside RGScan: read the event's folder again.
        if let Some(view) = self.view.as_mut() {
            view.archive_requested = None;
        }
        self.check_archive();
        self.listing += 1;
        let generation = self.listing;
        let Some(root) = self.settings.scans_root.clone() else {
            self.show_events(RootListing::default(), "Choose the scans root in Settings.".into());
            return;
        };
        if self.entries.is_empty() {
            w.set_events_message("Looking for scan folders…".into());
        }
        let store =
            self.settings.archive_root.as_ref().map(|a| ProjectStore::new(a, self.guard.clone()));
        // Not while a move is being saved, nor while the open event has changes on their way.
        let may_recover = !self.moving && !self.pending.any_pending();
        let grouping = self.settings.group_suffixes;
        thread::spawn(move || {
            let result = list_scans_root(&root).map_err(|e| {
                tracing::warn!("listing {}: {e}", root.display());
                format!("The scans root could not be read: {e}. If it is on an external drive, check that the drive is connected, then press Refresh.")
            });
            let mut statuses = HashMap::new();
            let mut problems = Vec::new();
            let mut projects = Vec::new();
            let mut recovered = Vec::new();
            let mut loose = None;
            if let Some(store) = store {
                if may_recover {
                    match recover_moves(&store, &root) {
                        Ok(ids) => recovered = ids,
                        Err(e) => {
                            tracing::warn!("finishing an interrupted move: {e}");
                            problems.push(format!(
                                "A move of photos between events could not be finished yet ({e}). RGScan tries again at the next Refresh (F5)."
                            ));
                        }
                    }
                }
                match store.index() {
                    Ok(index) => {
                        statuses = index
                            .projects
                            .iter()
                            .map(|(_, p)| {
                                let key = match p.home.as_deref() {
                                    Some(home) => folder_key(home),
                                    None => format!("#{}", p.id),
                                };
                                (key, exporting::list_status(p))
                            })
                            .collect();
                        projects = listed(&index);
                        match loose_items(&index, &root, grouping) {
                            Ok(items) => loose = Some((root.clone(), items.len())),
                            Err(e) => tracing::warn!("{e}"),
                        }
                        for (path, e) in &index.unreadable {
                            tracing::warn!("unreadable project file {}: {e}", path.display());
                            problems.push(format!(
                                "A project file could not be read, so it is left as it is: {} ({e}).",
                                path.display()
                            ));
                        }
                    }
                    Err(e) => {
                        tracing::warn!("listing {}: {e}", store.dir().display());
                        problems.push(format!(
                            "The project files in {} could not be read: {e}.",
                            store.dir().display()
                        ));
                    }
                }
            }
            post(move |app| {
                if generation != app.listing {
                    return;
                }
                app.statuses = statuses;
                app.listed = projects;
                app.loose = loose;
                for p in problems {
                    app.add_notice(p);
                }
                // A finished move changed the open event's project: read it again.
                let open_id = app.view.as_ref().and_then(|v| v.project.id.clone());
                if open_id.is_some_and(|id| recovered.contains(&id)) {
                    app.reopen = app.open.clone();
                }
                match result {
                    Ok(listing) => {
                        tracing::info!(
                            "{} scan folders and {} loose scans in {}",
                            listing.events.len(),
                            listing.loose_scans,
                            root.display()
                        );
                        let message = if listing.events.is_empty() {
                            "There are no folders in the scans root yet.".to_string()
                        } else {
                            String::new()
                        };
                        app.show_events(listing, message);
                    }
                    Err(message) => app.show_events(RootListing::default(), message),
                }
            });
        });
    }

    fn show_events(&mut self, listing: RootListing, message: String) {
        let Some(w) = self.window.upgrade() else { return };
        let RootListing { events, .. } = listing;
        self.folders = events;
        self.show_event_rows();
        w.set_events_message(message.into());
        // Keep the open event if it is still there; open the one asked for after a move.
        let wanted = self.reopen.take();
        let key = wanted.as_ref().or(self.open.as_ref());
        let selected = key.and_then(|k| self.entries.iter().position(|e| &e.key == k));
        match (selected, wanted.is_some()) {
            (Some(i), true) => self.open_event(i as i32),
            (Some(i), false) => w.set_selected_event(i as i32),
            (None, _) => self.close_event(),
        }
    }

    fn show_event_rows(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        self.entries = list_entries(&self.folders, &self.listed, self.loose.as_ref());
        let model: Vec<EventRow> = self
            .entries
            .iter()
            .map(|e| EventRow {
                name: e.name.as_str().into(),
                status: self.statuses.get(&e.status_key).copied().unwrap_or(0),
                kind: e.kind,
                note: e.note.as_str().into(),
                note_warning: e.note_warning,
            })
            .collect();
        w.set_events(ModelRc::new(VecModel::from(model)));
        if let Some(i) =
            self.open.as_ref().and_then(|k| self.entries.iter().position(|e| &e.key == k))
        {
            w.set_selected_event(i as i32);
        }
    }

    fn close_event(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        self.flush_edits();
        self.open = None;
        self.opening += 1;
        self.view = None;
        self.validate_note = false;
        if let Some(workers) = &self.workers {
            workers.set_thumbs(self.opening, Vec::new());
        }
        w.set_selected_event(-1);
        w.set_event_open(false);
        w.set_event_loading(false);
        w.set_preview_open(false);
        w.set_grid_count(0);
        w.set_tiles(ModelRc::default());
        w.set_ignored_rows(detail_rows(Vec::new()));
        w.set_detail_rows(detail_rows(Vec::new()));
        w.set_detail_title("".into());
        w.set_photos_message("Open an event to see its photos.".into());
        w.set_event_problem("".into());
        w.set_lost_text("".into());
        w.set_summary("No event open".into());
        w.set_checks_text("".into());
        w.set_table_rows(ModelRc::default());
        w.set_table_height(0.0);
        w.set_save_state("".into());
    }

    fn open_event(&mut self, index: i32) {
        let Some(w) = self.window.upgrade() else { return };
        let Some(entry) = usize::try_from(index).ok().and_then(|i| self.entries.get(i)).cloned()
        else {
            return;
        };
        let Some(reader) = self.exiftool.as_ref().map(ExifToolService::reader) else { return };
        // What was typed for the event being left is applied and saved first.
        self.flush_edits();
        w.set_selected_event(index);
        w.set_event_loading(true);
        w.set_preview_open(false);
        w.invoke_focus_main();
        self.open = Some(entry.key.clone());
        self.opening += 1;
        let generation = self.opening;
        let grouping = self.settings.group_suffixes;
        let store =
            self.settings.archive_root.as_ref().map(|a| ProjectStore::new(a, self.guard.clone()));
        // Changes not saved yet (the folder was away) are newer than the file: show them.
        let unsaved =
            self.pending.latest(&entry.key).map(|(project, path)| (project.clone(), path.cloned()));
        tracing::info!("opening {}", entry.key.display());
        let scans_root = self.settings.scans_root.clone();
        thread::spawn(move || {
            let result = (|| {
                let mut index_problem = None;
                let index = match store.map(|s| s.index()) {
                    Some(Ok(index)) => index,
                    Some(Err(e)) => {
                        index_problem = Some(e.to_string());
                        Default::default()
                    }
                    None => Default::default(),
                };
                // The event's project: changes not saved yet (the folder was away) are newer
                // than its file.
                let found = match &entry.target {
                    Target::Folder(f) => index.find(&f.name),
                    Target::Project(id) => index.find_id(id),
                    Target::Loose => None,
                };
                let mut project = match found {
                    Some((path, p)) => ProjectLink {
                        path: Some(path.clone()),
                        id: Some(p.id.clone()),
                        can_update: p.can_update(),
                    },
                    None => ProjectLink { can_update: true, ..Default::default() },
                };
                let mut current = found.map(|(_, p)| p.clone());
                if let Some((unsaved, path)) = unsaved {
                    if project.path.is_none() && path.is_some() {
                        project.id = Some(unsaved.id.clone());
                        project.path = path;
                    }
                    current = Some(unsaved);
                }
                let (folder, is_home) = match &entry.target {
                    Target::Folder(f) => (f.clone(), true),
                    // The scans directly in the scans root, as the home event of the folder "".
                    Target::Loose => {
                        let root =
                            scans_root.clone().ok_or("Choose the scans root in Settings.")?;
                        (EventFolder { name: String::new(), path: root }, true)
                    }
                    Target::Project(_) => {
                        let p =
                            current.as_ref().ok_or("This event's project file was not found.")?;
                        let root =
                            scans_root.as_deref().ok_or("Choose the scans root in Settings.")?;
                        let main = main_folder(p, root).ok_or("This event has no photos.")?;
                        (main, false)
                    }
                };
                let mut sources = sources_to_load(&folder, current.as_ref(), scans_root.as_deref());
                let loose = entry.target == Target::Loose;
                if loose {
                    // Only those in no event yet.
                    sources[0].keep = Keep::AllBut(claimed_loose(&index));
                }
                let loaded = load_sources(&sources, grouping, |paths| reader.read(paths))?;
                let saved = current.as_ref().map(|p| p.items.as_slice()).unwrap_or_default();
                let reconciled = reconcile_loaded(&loaded, is_home, saved);
                let all: Vec<&ProjectFile> = index.projects.iter().map(|(_, p)| p).collect();
                let claims = claims_for(&all, current.as_ref(), &folder.name);
                let this_id = current.as_ref().map(|p| p.id.clone());
                let this = folder_key(&folder.name);
                let vocabulary = Vocabulary::gather(
                    index
                        .projects
                        .iter()
                        .filter(|(_, p)| Some(&p.id) != this_id.as_ref())
                        .filter(|(_, p)| p.home.as_deref().map(folder_key) != Some(this.clone()))
                        .filter_map(|(_, p)| p.event.as_ref()),
                );
                Ok(Opened {
                    loaded,
                    reconciled,
                    project,
                    key: entry.key.clone(),
                    loose,
                    status_key: entry.status_key.clone(),
                    name: if loose { LOOSE_NAME.to_string() } else { entry.name.clone() },
                    existed: current.is_some(),
                    index_problem,
                    event: current.as_ref().and_then(|p| p.event.clone()),
                    dating: current.as_ref().and_then(|p| p.dating.clone()),
                    export: current.as_ref().and_then(|p| p.export.clone()),
                    membership: current.as_ref().map(Membership::of).unwrap_or_default(),
                    claims,
                    vocabulary,
                })
            })();
            post(move |app| app.event_loaded(generation, result));
        });
    }

    fn event_loaded(&mut self, generation: u64, result: Result<Opened, String>) {
        if generation != self.opening {
            return;
        }
        let Some(w) = self.window.upgrade() else { return };
        w.set_event_loading(false);
        let opened = match result {
            Ok(o) => o,
            Err(message) => {
                tracing::warn!("{message}");
                self.view = None;
                w.set_event_open(false);
                w.set_grid_count(0);
                w.set_tiles(ModelRc::default());
                w.set_ignored_rows(detail_rows(Vec::new()));
                w.set_photos_message(message.into());
                w.set_summary("The event could not be opened".into());
                w.set_checks_text("".into());
                return;
            }
        };
        let Opened {
            loaded,
            reconciled,
            project,
            key,
            loose,
            status_key,
            name,
            existed,
            index_problem,
            event,
            dating,
            export,
            membership,
            claims,
            vocabulary,
        } = opened;
        // Other files and folders are listed only for a folder's own event: not for the loose
        // scans (the scans root's folders are the events) nor for an event made by moving
        // photos (they belong to the folders its photos come from).
        let mut loaded = loaded;
        if loose || !membership.is_home {
            loaded.ignored.clear();
        }
        // A new event, or a version 1 project file: from the folder name and the settings. The
        // loose scans have only a name: nothing is saved or exported.
        let info = if loose {
            EventInfo { name: LOOSE_NAME.into(), ..EventInfo::default() }
        } else {
            event.unwrap_or_else(|| EventInfo::suggested(&loaded.suggestion))
        };
        let dating = dating.unwrap_or_else(|| {
            DatingFields::suggested(&loaded.suggestion, self.settings.default_interval)
        });
        if let Some(e) = index_problem {
            self.add_notice(format!(
                "The project files could not be read ({e}). Changes to {name} may not be saved."
            ));
        }
        for source in loaded.sources.iter().skip(1) {
            if let Some(problem) = &source.problem {
                self.add_notice(format!(
                    "The folder {} could not be read ({problem}), so the photos {name} has from it are shown as missing.",
                    source.folder.name
                ));
            }
        }
        let quiet = std::mem::take(&mut self.quiet_added);
        let added: Vec<String> =
            reconciled.added.iter().filter(|a| !quiet.contains(a)).cloned().collect();
        if existed {
            if let Some(n) = reconciled_notice(&name, &added, &reconciled.missing) {
                self.add_notice(n);
            }
            tracing::info!(
                "{name}: project found; {} added, {} missing",
                reconciled.added.len(),
                reconciled.missing.len()
            );
        }
        if !project.can_update {
            self.add_notice(format!(
                "The project file of {name} was made by a newer version of RGScan. The event is shown, but changes are not allowed, so the file is not changed."
            ));
        }

        w.set_ignored_rows(detail_rows(
            loaded
                .ignored
                .iter()
                .map(|e| DetailRow {
                    label: e.reason.to_string().into(),
                    value: e.name.as_str().into(),
                    warning: false,
                    error: false,
                })
                .collect(),
        ));
        w.set_event_open(true);
        let folders: Vec<&str> =
            loaded.sources.iter().map(|s| folder_label(&s.folder.name)).collect();
        w.set_event_folder(
            if loose {
                "The scans root (loose scans)".to_string()
            } else if membership.is_home {
                loaded.folder.name.clone()
            } else {
                format!("Photos from {}", folders.join(", "))
            }
            .into(),
        );
        w.set_event_problem(loaded.metadata_problem.clone().unwrap_or_default().into());
        // The loose scans can only be moved out of (Phase 5d).
        w.set_can_edit(project.can_update && !loose);
        let unsaved = self.pending.has_failed(&key);
        w.set_save_state(
            if unsaved {
                "Not saved"
            } else if loose {
                ""
            } else if existed {
                "Saved"
            } else {
                "Not saved yet: saved after the first change"
            }
            .into(),
        );

        let rules = Rules::from_settings(&self.settings);
        let lost = claims.in_no_event.clone();
        let all_moved = membership.is_home && !membership.taken.is_empty();
        let mut view = EventView::new(loaded, reconciled, project, info, dating, rules, generation);
        view.key = key;
        view.status_key = status_key;
        view.name = name;
        view.loose = loose;
        view.vocabulary = vocabulary;
        view.export = export;
        view.membership = membership;
        view.claims = claims;
        view.recalculate();
        // The grid reports its size only when it changes, so a newly opened event starts
        // from the size it has now (at the top, where it is scrolled to below).
        view.set_viewport(0.0, self.grid_size.0, self.grid_size.1);
        view.table.set_viewport(0.0, self.table_view_height);
        w.set_photos_message(
            if loose && view.len() > 0 {
                "Scans directly in the scans root, in no event yet. Select photos and choose Move to… to put them in an event."
            } else if loose {
                "All the loose scans are in events now."
            } else if view.len() > 0 {
                ""
            } else if all_moved {
                "All of this folder's photos have been moved to other events."
            } else {
                "This folder has no JPEG, TIFF or PNG scans."
            }
            .into(),
        );
        // Exported events: "changed since export" with today's settings.
        if view.export.is_some() {
            let status = exporting::list_status(&view.project_file());
            self.statuses.insert(view.status_key.clone(), status);
            self.show_event_rows();
        }
        self.view = Some(view);
        w.set_lost_text(lost_text(&lost).into());
        self.validate_note = false;
        self.drafts = forms::Drafts::default();
        self.show_event_form();
        w.invoke_grid_scroll_to(0.0);
        w.invoke_table_scroll_to(0.0);
        self.refresh_grid();
        self.request_thumbs();
        if let Some(v) = &self.view {
            tracing::info!("opened {}: {}", v.key.display(), w.get_summary());
        }
        if unsaved {
            self.retry_saves();
        }
    }

    /// Updates everything the grid, toolbar, details panel and status bar show.
    fn refresh_grid(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_mut()) else { return };
        w.set_grid_count(view.len() as i32);
        w.set_grid_columns(view.columns as i32);
        w.set_tiles(ModelRc::new(VecModel::from(view.tiles())));
        w.set_has_selection(!view.selection.is_empty());
        w.set_selection_text(view.selection_text().into());
        w.set_exclude_label(view.exclude_label().into());
        w.set_can_undo(view.arrangement.can_undo());
        w.set_can_redo(view.arrangement.can_redo());
        let (title, rows) = view.details();
        w.set_detail_title(title.into());
        w.set_detail_rows(detail_rows(rows));

        let entries: Vec<_> = view.arrangement.iter().collect();
        // Excluded in the grid, or by the existing-date choice.
        let excluded = (0..view.len()).filter(|&p| !view.checked.included(p)).count();
        let missing = entries
            .iter()
            .filter(|e| e.presence == rgscan_core::project::Presence::Missing)
            .count();
        let items = &view.loaded.items;
        w.set_summary(
            summary_text(&Counts {
                // The grid's items are the files found plus the missing ones.
                photos: view.len() - missing,
                backs: items.iter().filter(|i| i.back.is_some()).count(),
                enhanced: items.iter().filter(|i| i.enhanced.is_some()).count(),
                excluded,
                missing,
                ignored: view.loaded.ignored.len(),
            })
            .into(),
        );
        let (errors, warnings) = view.issue_counts();
        let record = view.export.as_ref();
        let (checks, state) = exporting::checks_line(view.standing, record, errors, warnings);
        w.set_checks_text(checks.into());
        w.set_checks_state(state);
        if self.validate_note {
            w.set_photos_message(
                App::validate_note(view.standing, record, errors, warnings).into(),
            );
        }
        w.set_export_label(exporting::export_label(record, view.archive(), view.standing).into());
        w.set_can_export(
            view.project.can_update
                && !view.loose
                && view.len() > 0
                && view.standing != Some(rgscan_core::validate::Standing::Exported),
        );
        w.set_can_move(view.project.can_update && !self.moving && self.export.is_none());
        let selection_has_anchor = view.selection.selected().iter().any(|&p| view.has_anchor(p));
        w.set_selection_has_anchor(selection_has_anchor);
        self.show_checks();
        self.refresh_table();
        self.check_archive();
    }

    /// Thumbnails or the preview table.
    fn show_table(&mut self, on: bool) {
        let Some(w) = self.window.upgrade() else { return };
        self.table_mode = on;
        w.set_table_mode(on);
        self.refresh_table();
        self.scroll_to_current();
    }

    /// Updates the preview table's rows near the view, if it is shown.
    fn refresh_table(&self) {
        if !self.table_mode {
            return;
        }
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let rows = view.table.window_rows(|p| view.selection.contains(p), view.selection.current());
        w.set_table_rows(ModelRc::new(VecModel::from(rows)));
        w.set_table_height(view.table.content_height());
        let (column, descending) = view.table.sort();
        w.set_table_sort_column(column);
        w.set_table_sort_descending(descending);
    }

    fn table_viewport(&mut self, offset: f32, height: f32) {
        self.table_view_height = height;
        let Some(view) = self.view.as_mut() else { return };
        view.table.set_viewport(offset, height);
        self.refresh_table();
    }

    /// A click on a row: selects as in the grid, with Shift ranges in the table's order.
    fn table_pressed(&mut self, pos: i32, control: bool, shift: bool) {
        let Some(view) = self.view.as_mut() else { return };
        let Ok(pos) = usize::try_from(pos) else { return };
        if pos >= view.len() {
            return;
        }
        let order = view.table.order().to_vec();
        view.selection.click_in_order(&order, pos, control, shift);
        self.refresh_grid();
    }

    fn table_sort(&mut self, column: i32) {
        let Some(view) = self.view.as_mut() else { return };
        let Some(column) = crate::preview_table::Column::at(column) else { return };
        view.table.sort_by(column);
        self.refresh_table();
        self.scroll_to_current();
    }

    /// Reads in the background what the archive already holds under the event's folder name,
    /// when that name (or the archive root) is not the one last read. F5 reads it again.
    fn check_archive(&mut self) {
        let Some(view) = self.view.as_mut() else { return };
        let Some(wanted) = view.archive_wanted() else { return };
        if view.archive_requested.as_ref() == Some(&wanted) {
            return;
        }
        view.archive_requested = Some(wanted.clone());
        let generation = view.generation;
        thread::spawn(move || {
            let result = read_archive_folder(
                Path::new(&wanted.root),
                &wanted.folder,
                wanted.previous.as_deref(),
            );
            post(move |app| app.archive_checked(generation, wanted, result));
        });
    }

    fn archive_checked(&mut self, generation: u64, read_for: ArchiveQuery, state: ArchiveState) {
        let Some(view) = self.view.as_mut() else { return };
        if view.generation != generation {
            return;
        }
        if let Some(reason) = &state.unreadable {
            tracing::warn!("could not read the archive folder {}: {reason}", read_for.folder);
        }
        if view.archive_read(read_for, state) {
            self.refresh_grid();
        }
    }

    fn request_thumbs(&self) {
        if let (Some(view), Some(workers)) = (&self.view, &self.workers) {
            workers.set_thumbs(view.generation, view.thumb_jobs());
        }
    }

    fn grid_viewport(&mut self, offset: f32, width: f32, height: f32) {
        self.grid_size = (width, height);
        let Some(view) = self.view.as_mut() else { return };
        view.set_viewport(offset, width, height);
        self.refresh_tiles();
        self.request_thumbs();
    }

    /// Updates only the tiles (after scrolling or a thumbnail).
    fn refresh_tiles(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_mut()) else { return };
        w.set_grid_columns(view.columns as i32);
        w.set_tiles(ModelRc::new(VecModel::from(view.tiles())));
    }

    fn image_done(&mut self, done: Done) {
        let Some(view) = self.view.as_mut() else { return };
        match done {
            Done::Thumb { generation, key, image, sharp } => {
                if generation == view.generation && view.thumb_done(key, image, sharp) {
                    self.refresh_tiles();
                }
            }
            Done::Preview { generation, job, image } => {
                if generation == view.generation {
                    view.preview_done(&job, image);
                    self.show_preview();
                }
            }
        }
    }

    fn scroll_to_current(&self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let current = view.selection.current();
        if self.table_mode {
            if let Some(offset) = current.and_then(|p| view.table.scroll_for(p)) {
                w.invoke_table_scroll_to(offset);
            }
        } else if let Some(offset) = current.and_then(|p| view.scroll_for(p)) {
            w.invoke_grid_scroll_to(offset);
        }
    }

    fn grid_pressed(&mut self, index: i32, control: bool, shift: bool) {
        let Some(view) = self.view.as_mut() else { return };
        let Ok(pos) = usize::try_from(index) else { return };
        if control || shift {
            view.selection.click(pos, control, shift);
        } else if !view.selection.contains(pos) {
            view.selection.select_only(pos);
        }
        self.refresh_grid();
    }

    /// A click without a drag: a plain click leaves only that photo selected.
    fn grid_clicked(&mut self, index: i32, control: bool, shift: bool) {
        let Some(view) = self.view.as_mut() else { return };
        let Ok(pos) = usize::try_from(index) else { return };
        if !control && !shift {
            view.selection.select_only(pos);
            self.refresh_grid();
        }
    }

    /// A right-click: on a photo outside the selection, select only it; on a selected photo
    /// or the background, keep the selection. Then show the menu at (x, y), but only once the
    /// grid has drawn the new selection: the open menu stops the window redrawing, so the old
    /// highlight would stay on screen behind it.
    fn grid_context(&mut self, index: i32, x: f32, y: f32) {
        let Some(view) = self.view.as_mut() else { return };
        if let Ok(pos) = usize::try_from(index)
            && pos < view.len()
        {
            view.selection.context_click(pos);
            self.refresh_grid();
        }
        let Some(w) = self.window.upgrade() else { return };
        self.menu_seq += 1;
        let seq = self.menu_seq;
        self.menu_pending = Some(seq);
        w.window().request_redraw();
        let show = move || with_app(move |app| app.show_menu(seq, x, y));
        renderer::after_next_frame(show);
        // In case no frame is reported (the software renderer) or none comes.
        self.menu_timer.start(slint::TimerMode::SingleShot, MENU_FALLBACK_DELAY, show);
    }

    fn show_menu(&mut self, seq: u64, x: f32, y: f32) {
        if self.menu_pending != Some(seq) {
            return;
        }
        self.menu_pending = None;
        self.menu_timer.stop();
        if let Some(w) = self.window.upgrade() {
            w.invoke_show_photo_menu(x, y);
        }
    }

    fn clear_selection(&mut self) {
        if let Some(view) = self.view.as_mut() {
            view.selection.clear();
            self.refresh_grid();
        }
    }

    /// Applies an edit to the selection, keeps the same photos selected, and saves.
    fn edit(&mut self, f: impl FnOnce(&mut Arrangement, &BTreeSet<usize>) -> bool) {
        if self.exporting() {
            return;
        }
        let Some(view) = self.view.as_mut() else { return };
        if !view.project.can_update {
            return;
        }
        let old_keys: Vec<String> =
            view.arrangement.iter().map(|e| e.record.file.clone()).collect();
        let selected = view.selection.selected().clone();
        if !f(&mut view.arrangement, &selected) {
            return;
        }
        view.arrangement_changed();
        view.recalculate();
        let positions = view.arrangement.positions();
        view.selection.remap(|p| old_keys.get(p).and_then(|k| positions.get(k).copied()));
        self.refresh_grid();
        self.scroll_to_current();
        if self.view.as_ref().is_some_and(|v| v.preview.is_some()) {
            self.request_previews();
            self.show_preview();
        }
        self.save_project();
    }

    fn save_project(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        // The loose scans have no project file (Phase 5d).
        if view.loose {
            return;
        }
        let (Some(archive), Some(scans)) =
            (self.settings.archive_root.clone(), self.settings.scans_root.clone())
        else {
            w.set_save_state("Not saved: choose the archive root in Settings".into());
            return;
        };
        let project = view.project_file();
        // Exported, changed since, unfinished: shown in the events list as it changes.
        let status = exporting::list_status(&project);
        let key = view.status_key.clone();
        if status != 1 && self.statuses.get(&key) != Some(&status) {
            self.statuses.insert(key, status);
            self.show_event_rows();
        }
        let Some(view) = self.view.as_ref() else { return };
        let job = SaveJob {
            event: view.key.clone(),
            folder_name: view.name.clone(),
            path: view.project.path.clone(),
            project,
            store: ProjectStore::new(&archive, self.guard.clone()),
            source_dir: view.loaded.folder.path.clone(),
            scans_root: scans,
            seq: 0,
        };
        let job = self.pending.send(job);
        if self.project_saver.send(job) {
            w.set_save_state("Saving…".into());
        }
        // A change is also a moment to try other events' failed saves again.
        self.retry_saves();
    }

    /// Sends again every save that failed (every [`RETRY_INTERVAL`], on Refresh / F5, at a
    /// change and when the event is reopened), in case the folder is back.
    fn retry_saves(&mut self) {
        // The status stays "Not saved" until a retry succeeds, so it does not flicker every
        // few seconds.
        for job in self.pending.retry() {
            tracing::debug!("trying again to save the project of {}", job.event.display());
            self.project_saver.send(job);
        }
    }

    fn project_saved(&mut self, event: PathBuf, seq: u64, result: SaveResult) {
        let name = self.pending.name(&event).unwrap_or_default();
        let is_open = self.view.as_ref().is_some_and(|v| v.key == event);
        let status_key = self.view.as_ref().filter(|_| is_open).map(|v| v.status_key.clone());
        if let Ok((path, id)) = &result {
            if is_open && let Some(view) = self.view.as_mut() {
                view.project.path = Some(path.clone());
                view.project.id = Some(id.clone());
            }
            if let std::collections::hash_map::Entry::Vacant(e) =
                self.statuses.entry(status_key.unwrap_or_else(|| folder_key(&name)))
            {
                e.insert(1);
                self.show_event_rows();
            }
        }
        let before = self.pending.failure(&event).map(str::to_owned);
        let state = match self.pending.result(&event, seq, result) {
            Outcome::Superseded => return,
            Outcome::Saved { after_failure } => {
                if after_failure {
                    tracing::info!("the project of {} is saved now", event.display());
                    self.remove_notices(&failed_notice_prefix(&name));
                    self.add_notice(saved_notice(&name));
                }
                "Saved"
            }
            // A retry that fails for the same reason changes nothing, and is not logged or
            // shown again every few seconds (a dismissed notice stays dismissed).
            Outcome::Failed { reason } if before.as_deref() == Some(reason.as_str()) => {
                tracing::debug!("still cannot save the project of {}", event.display());
                "Not saved"
            }
            Outcome::Failed { reason } => {
                tracing::warn!("could not save the project of {}: {reason}", event.display());
                self.remove_notices(&failed_notice_prefix(&name));
                self.remove_notices(&saved_notice(&name));
                self.add_notice(failed_notice(&name, &reason));
                "Not saved"
            }
        };
        self.update_retry_timer();
        self.move_save_finished();
        let Some(w) = self.window.upgrade() else { return };
        if is_open {
            w.set_save_state(state.into());
        }
        // Asked to close, and the changes have been saved meanwhile: close as asked.
        if w.get_close_question_open() {
            let unsaved = self.pending.unsaved();
            if unsaved.is_empty() {
                exit_reason::set(
                    "the window was closed (the changes were saved while the close question was open)",
                );
                let _ = slint::quit_event_loop();
            } else {
                w.set_close_question(close_question(&unsaved).into());
            }
        }
    }

    /// Runs the retry timer while any changes are unsaved, and stops it once all are saved.
    fn update_retry_timer(&mut self) {
        let failed = self.pending.any_failed();
        if failed && !self.retry_timer.running() {
            self.retry_timer.start(slint::TimerMode::Repeated, RETRY_INTERVAL, || {
                with_app(App::retry_saves);
            });
        } else if !failed && self.retry_timer.running() {
            self.retry_timer.stop();
        }
    }

    fn remove_notices(&mut self, prefix: &str) {
        self.notices.retain(|n| !n.starts_with(prefix));
        self.show_notices();
    }

    /// The window's close button: asks first while changes are unsaved.
    fn close_requested(&mut self) -> slint::CloseRequestResponse {
        // Typed text is saved now; saves on their way finish before RGScan exits.
        if self.export_running() {
            self.close_while_exporting();
            return slint::CloseRequestResponse::KeepWindowShown;
        }
        self.flush_edits();
        let unsaved = self.pending.unsaved();
        if unsaved.is_empty() {
            return slint::CloseRequestResponse::HideWindow;
        }
        tracing::info!("close requested with unsaved changes: {unsaved:?}");
        if let Some(w) = self.window.upgrade() {
            w.set_close_question(close_question(&unsaved).into());
            w.set_close_question_open(true);
        }
        slint::CloseRequestResponse::KeepWindowShown
    }

    fn close_cancelled(&mut self) {
        if let Some(w) = self.window.upgrade() {
            w.set_close_question_open(false);
        }
        // Perhaps the folder is back by now.
        self.retry_saves();
    }

    fn command(&mut self, name: &str) {
        let (base, all) = match name.strip_suffix("-all") {
            Some(base) => (base, true),
            None => (name, false),
        };
        let side = self.preview_side();
        let rotate = move |turns: Option<i32>| {
            move |a: &mut Arrangement, sel: &BTreeSet<usize>| {
                let targets: BTreeSet<usize> =
                    if all { (0..a.len()).collect() } else { sel.clone() };
                match turns {
                    Some(t) => a.rotate(&targets, side, t),
                    None => a.reset_rotation(&targets, side),
                }
            }
        };
        match base {
            "exclude" => self.edit(|a, sel| a.toggle_excluded(sel)),
            "rotate-right" => self.edit(rotate(Some(1))),
            "rotate-left" => self.edit(rotate(Some(-1))),
            "rotate-180" => self.edit(rotate(Some(2))),
            "rotate-reset" => self.edit(rotate(None)),
            "undo" => {
                self.edit(|a, _| a.undo());
                self.show_dating_fields();
            }
            "redo" => {
                self.edit(|a, _| a.redo());
                self.show_dating_fields();
            }
            "preview" => {
                if let Some(pos) = self.view.as_ref().and_then(|v| v.selection.current()) {
                    self.open_preview(pos);
                }
            }
            "validate" => self.validate_event(),
            "export" => self.open_export(),
            "move-to" => self.open_move_to(),
            "add-from" => self.open_add_from(),
            "bring-back" => self.open_bring_back(),
            "delete-anchor" => {
                self.drafts.anchor = None;
                self.edit(|a, sel| a.remove_anchors(sel));
                // An anchor being typed is dropped too.
                self.refresh_grid();
            }
            other => tracing::warn!("unknown command {other}"),
        }
    }

    /// The side R rotates: the back while the preview shows it, otherwise the front.
    fn preview_side(&self) -> Side {
        match self.view.as_ref().and_then(|v| v.preview.as_ref()) {
            Some(p) if p.role == ROLE_BACK => Side::Back,
            _ => Side::Front,
        }
    }

    /// Keys for the grid and the preview (SPECIFICATION §12.2). Returns true if used.
    fn key(&mut self, text: &str, control: bool, shift: bool) -> bool {
        let Some(view) = self.view.as_mut() else { return false };
        let letter = text.to_lowercase();
        // Both the grid and the preview.
        match (letter.as_str(), control) {
            ("z", true) if shift => {
                self.command("redo");
                return true;
            }
            ("z", true) => {
                self.command("undo");
                return true;
            }
            ("y", true) => {
                self.command("redo");
                return true;
            }
            ("r", true) => {
                self.command("rotate-180");
                return true;
            }
            ("r", false) => {
                self.command(if shift { "rotate-left" } else { "rotate-right" });
                return true;
            }
            _ => {}
        }
        if is_key(text, Key::Delete) {
            self.command("exclude");
            return true;
        }
        if view.preview.is_some() {
            return self.preview_key(text, &letter);
        }
        let len = view.len();
        let columns = view.columns;
        let moved = |k: Key| is_key(text, k);
        let mv = if moved(Key::LeftArrow) {
            Some(Move::Left)
        } else if moved(Key::RightArrow) {
            Some(Move::Right)
        } else if moved(Key::UpArrow) {
            Some(Move::Up)
        } else if moved(Key::DownArrow) {
            Some(Move::Down)
        } else if moved(Key::Home) {
            Some(Move::First)
        } else if moved(Key::End) {
            Some(Move::Last)
        } else {
            None
        };
        if let Some(mv) = mv
            && self.table_mode
        {
            // The table is for viewing: the order is changed only in the grid.
            if control {
                return false;
            }
            let order = view.table.order().to_vec();
            if view.selection.move_in_order(&order, mv, shift).is_none() {
                return false;
            }
            self.refresh_grid();
            self.scroll_to_current();
            return true;
        }
        if let Some(mv) = mv {
            if control {
                match mv {
                    Move::Left => self.edit(|a, sel| a.nudge(sel, -1)),
                    Move::Right => self.edit(|a, sel| a.nudge(sel, 1)),
                    Move::First => self.edit(|a, sel| a.move_to(sel, 0)),
                    Move::Last => self.edit(|a, sel| a.move_to(sel, len)),
                    Move::Up | Move::Down => return false,
                }
            } else {
                view.selection.move_current(mv, columns, len, shift);
                self.refresh_grid();
                self.scroll_to_current();
            }
            return true;
        }
        if !control && !shift && letter == "a" {
            self.anchor_here();
            return true;
        }
        if control && letter == "a" {
            view.selection.select_all(len);
            self.refresh_grid();
            return true;
        }
        if is_key(text, Key::Return) {
            self.command("preview");
            return true;
        }
        false
    }

    fn preview_key(&mut self, text: &str, letter: &str) -> bool {
        if is_key(text, Key::Escape) || is_key(text, Key::Return) {
            self.close_preview();
        } else if is_key(text, Key::LeftArrow) || is_key(text, Key::UpArrow) {
            self.preview_step(-1);
        } else if is_key(text, Key::RightArrow) || is_key(text, Key::DownArrow) {
            self.preview_step(1);
        } else if letter == "b" {
            self.preview_toggle(ROLE_BACK);
        } else if letter == "e" {
            self.preview_toggle(ROLE_ENHANCED);
        } else {
            return false;
        }
        true
    }

    /// The preview's size limit in physical pixels: the window's size.
    fn preview_max(&self) -> (u32, u32) {
        self.window.upgrade().map_or((1920, 1080), |w| {
            let s = w.window().size();
            (s.width.max(400), s.height.max(300))
        })
    }

    fn open_preview(&mut self, pos: usize) {
        let Some(view) = self.view.as_mut() else { return };
        if pos >= view.len() {
            return;
        }
        let role = view.roles(pos).first().copied().unwrap_or(ROLE_FRONT);
        view.preview = Some(Preview { pos, role });
        view.selection.select_only(pos);
        if let Some(w) = self.window.upgrade() {
            w.set_preview_open(true);
        }
        self.refresh_grid();
        self.request_previews();
        self.show_preview();
    }

    fn close_preview(&mut self) {
        if let Some(view) = self.view.as_mut() {
            view.preview = None;
        }
        if let Some(w) = self.window.upgrade() {
            w.set_preview_open(false);
            w.set_preview_image(Image::default());
        }
        self.scroll_to_current();
    }

    fn preview_step(&mut self, delta: i32) {
        let Some(view) = self.view.as_mut() else { return };
        let Some(p) = view.preview.as_ref() else { return };
        let pos = (p.pos as i64 + i64::from(delta)).clamp(0, view.len() as i64 - 1) as usize;
        if pos != p.pos {
            self.open_preview(pos);
        }
    }

    /// B or E: show the back (or enhanced copy), or the front again.
    fn preview_toggle(&mut self, role: u8) {
        let Some(view) = self.view.as_mut() else { return };
        let Some(p) = view.preview.as_ref() else { return };
        let roles = view.roles(p.pos);
        if !roles.contains(&role) {
            return;
        }
        let next = if p.role == role {
            roles.first().copied().filter(|r| *r != role).unwrap_or(ROLE_FRONT)
        } else {
            role
        };
        view.preview = Some(Preview { pos: p.pos, role: next });
        self.request_previews();
        self.show_preview();
    }

    fn request_previews(&self) {
        let max = self.preview_max();
        if let (Some(view), Some(workers)) = (&self.view, &self.workers) {
            workers.set_previews(view.generation, view.preview_jobs(max));
        }
    }

    fn show_preview(&self) {
        let max = self.preview_max();
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        if view.preview.is_none() {
            return;
        }
        let (image, caption, message) = view.preview_view(max);
        w.set_preview_has_image(image.is_some());
        w.set_preview_image(image.unwrap_or_default());
        w.set_preview_caption(caption.into());
        w.set_preview_message(message.into());
    }

    fn open_dialog(&mut self, first_run: bool) {
        let Some(w) = self.window.upgrade() else { return };
        let text =
            |p: &Option<PathBuf>| p.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        w.set_dialog_first_run(first_run);
        w.set_dialog_scans(text(&self.settings.scans_root).into());
        w.set_dialog_archive(text(&self.settings.archive_root).into());
        w.set_dialog_exiftool(text(&self.settings.exiftool_path).into());
        w.set_dialog_grouping(self.settings.group_suffixes);
        self.show_settings_form();
        w.set_dialog_problem("".into());
        w.set_dialog_valid(false);
        w.set_dialog_open(true);
        self.validate();
    }

    fn inputs(&self) -> Option<(String, String, String)> {
        let w = self.window.upgrade()?;
        let get = |s: slint::SharedString| s.trim().to_string();
        Some((get(w.get_dialog_scans()), get(w.get_dialog_archive()), get(w.get_dialog_exiftool())))
    }

    /// Checks the dialog's inputs on a background thread. OK stays disabled until they pass.
    fn validate(&mut self) {
        let (Some(w), Some((scans, archive, exiftool))) = (self.window.upgrade(), self.inputs())
        else {
            return;
        };
        w.set_dialog_valid(false);
        self.validated = None;
        self.validation += 1;
        let generation = self.validation;
        let (config, logs, cache) =
            (self.dirs.config.clone(), self.dirs.logs.clone(), self.dirs.cache.clone());
        thread::spawn(move || {
            let result =
                validate_roots(Path::new(&scans), Path::new(&archive), &[&config, &logs, &cache])
                    .map_err(|e| e.to_string())
                    .and_then(|roots| {
                        if !exiftool.is_empty() && !Path::new(&exiftool).is_file() {
                            Err(format!("The ExifTool file was not found: {exiftool}"))
                        } else {
                            Ok(roots)
                        }
                    });
            post(move |app| app.validation_done(generation, (scans, archive, exiftool), result));
        });
    }

    fn validation_done(
        &mut self,
        generation: u64,
        inputs: (String, String, String),
        result: Result<Roots, String>,
    ) {
        if generation != self.validation {
            return;
        }
        let Some(w) = self.window.upgrade() else { return };
        match result {
            Ok(roots) => {
                w.set_dialog_problem("".into());
                w.set_dialog_valid(true);
                self.validated = Some((inputs.0, inputs.1, inputs.2, roots));
            }
            Err(problem) => {
                w.set_dialog_problem(problem.into());
                w.set_dialog_valid(false);
            }
        }
    }

    fn dialog_ok(&mut self) {
        let (Some(w), Some(inputs)) = (self.window.upgrade(), self.inputs()) else { return };
        let Some((scans, archive, exiftool, roots)) = self.validated.clone() else { return };
        if !w.get_dialog_first_run() && !w.global::<crate::SettingsForm>().get_valid() {
            return;
        }
        if inputs != (scans, archive, exiftool.clone()) {
            self.validate();
            return;
        }
        let exiftool_path = (!exiftool.is_empty()).then(|| PathBuf::from(&exiftool));
        let exiftool_changed = exiftool_path != self.settings.exiftool_path;
        let scans_changed = self.settings.scans_root.as_ref() != Some(&roots.scans);
        let grouping = w.get_dialog_grouping();
        let grouping_changed = grouping != self.settings.group_suffixes;
        self.settings.scans_root = Some(roots.scans);
        self.settings.archive_root = Some(roots.archive);
        self.settings.exiftool_path = exiftool_path;
        self.settings.group_suffixes = grouping;
        tracing::info!(
            "settings: scans {:?}, archive {:?}, ExifTool {:?}, grouping {}",
            self.settings.scans_root,
            self.settings.archive_root,
            self.settings.exiftool_path,
            self.settings.group_suffixes
        );
        if self.take_settings_form() {
            tracing::info!(
                "settings: default time {}, template {:?}, front versions {:?}",
                self.settings.default_time,
                self.settings.template,
                self.settings.front_versions
            );
        }
        self.guard.set_root(self.settings.scans_root.clone());
        if self.can_save {
            let _ = self.saver.send(self.settings.clone());
        } else {
            self.add_notice(
                "These settings are used until RGScan closes, but not saved, because the settings file could not be read."
                    .into(),
            );
        }
        w.set_dialog_open(false);
        w.invoke_focus_main();
        self.refresh_header();
        if exiftool_changed && let Some(service) = &self.exiftool {
            service.restart(self.settings.exiftool_path.clone());
        }
        if scans_changed {
            self.close_event();
            self.folders.clear();
            self.listed.clear();
            self.entries.clear();
        }
        self.refresh_events();
        if grouping_changed
            && !scans_changed
            && let Some(i) =
                self.open.as_ref().and_then(|p| self.entries.iter().position(|e| &e.key == p))
        {
            self.open_event(i as i32);
        }
    }

    fn dialog_cancel(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        if w.get_dialog_first_run() {
            tracing::info!("first-run dialog: Quit");
            exit_reason::set("Quit in the first-run dialog");
            let _ = slint::quit_event_loop();
        } else {
            w.set_dialog_open(false);
            w.invoke_focus_main();
        }
    }

    fn browse(&mut self, field: Field) {
        let Some(w) = self.window.upgrade() else { return };
        let current = match field {
            Field::Scans => w.get_dialog_scans(),
            Field::Archive => w.get_dialog_archive(),
            Field::ExifTool => w.get_dialog_exiftool(),
        };
        let title = match field {
            Field::Scans => "Choose the scans root",
            Field::Archive => "Choose the archive root",
            Field::ExifTool => "Choose ExifTool",
        };
        let mut dialog =
            rfd::AsyncFileDialog::new().set_title(title).set_parent(&w.window().window_handle());
        let current = current.trim();
        if !current.is_empty() {
            let dir = match field {
                Field::ExifTool => Path::new(current).parent().map(Path::to_path_buf),
                _ => Some(PathBuf::from(current)),
            };
            if let Some(dir) = dir {
                dialog = dialog.set_directory(dir);
            }
        }
        if matches!(field, Field::ExifTool) && cfg!(windows) {
            dialog = dialog.add_filter("ExifTool", &["exe"]);
        }
        let spawned = slint::spawn_local(async move {
            let picked = match field {
                Field::ExifTool => dialog.pick_file().await,
                _ => dialog.pick_folder().await,
            };
            let picked = picked.map(|f| f.path().to_path_buf());
            with_app(move |app| app.picked(field, picked));
        });
        if let Err(e) = spawned {
            tracing::error!("could not show the folder picker: {e}");
        }
    }

    fn picked(&mut self, field: Field, picked: Option<PathBuf>) {
        let (Some(w), Some(path)) = (self.window.upgrade(), picked) else { return };
        let text = path.display().to_string().into();
        match field {
            Field::Scans => w.set_dialog_scans(text),
            Field::Archive => w.set_dialog_archive(text),
            Field::ExifTool => w.set_dialog_exiftool(text),
        }
        self.validate();
    }
}

/// What the status bar counts in an open event.
struct Counts {
    /// Photos whose files are there (missing ones are counted only as missing).
    photos: usize,
    backs: usize,
    enhanced: usize,
    excluded: usize,
    missing: usize,
    ignored: usize,
}

fn summary_text(c: &Counts) -> String {
    let mut parts = vec![
        plural(c.photos, "photo", "photos"),
        plural(c.backs, "back", "backs"),
        format!("{} enhanced", c.enhanced),
        format!("{} excluded", c.excluded),
    ];
    if c.missing > 0 {
        parts.push(format!("{} missing", c.missing));
    }
    parts.push(format!("{} ignored", c.ignored));
    parts.join(" · ")
}

/// The errors and warnings, shown after the summary (SPECIFICATION §12.1).
fn checks_text(errors: usize, warnings: usize) -> String {
    format!("{} · {}", plural(errors, "error", "errors"), plural(warnings, "warning", "warnings"))
}

/// Up to five names, then how many more.
fn some_names(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(5).map(String::as_str).collect();
    match names.len() {
        n if n > 5 => format!("{} and {} more", shown.join(", "), n - 5),
        _ => shown.join(", "),
    }
}

/// What changed in an event's folder since its project was saved, if anything.
fn reconciled_notice(event: &str, added: &[String], missing: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    if !added.is_empty() {
        parts.push(format!(
            "{} added at the end ({})",
            plural(added.len(), "new photo was", "new photos were"),
            some_names(added)
        ));
    }
    if !missing.is_empty() {
        parts.push(format!(
            "{} missing ({}). Missing photos keep their place and settings, and come back when their files reappear",
            plural(missing.len(), "photo is", "photos are"),
            some_names(missing)
        ));
    }
    (!parts.is_empty()).then(|| format!("Since {event} was last saved: {}.", parts.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Phase 5c: the events list has every scan folder and every event made by moving photos
    /// that still has photos, in name order, with a note where there is something to say.
    #[test]
    fn the_events_list_shows_moved_events_and_photos_in_no_event() {
        let folder = |name: &str| EventFolder { name: name.into(), path: PathBuf::from(name) };
        let project = |id: &str, home: Option<&str>, name: &str| Listed {
            id: id.into(),
            path: PathBuf::from(format!("{id}.rgscan.json")),
            home: home.map(str::to_string),
            name: name.into(),
            items: 2,
            taken: 0,
            sources: vec!["2009-06 Trip".into()],
            in_no_event: 0,
        };
        let folders = [folder("2009-06 Trip"), folder("2010 Party"), folder("1987 Christmas")];
        let mut trip = project("trip", Some("2009-06 Trip"), "Trip");
        trip.in_no_event = 3;
        let mut party = project("party", Some("2010 Party"), "Party");
        party.items = 0;
        party.taken = 4;
        let beach = project("beach", None, "2009-06 Beach day");
        let mut empty = project("empty", None, "Emptied");
        empty.items = 0;
        let entries = list_entries(&folders, &[trip, party, beach, empty], None);
        let rows: Vec<(&str, i32, &str, bool)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.kind, e.note.as_str(), e.note_warning))
            .collect();
        assert_eq!(
            rows,
            [
                ("1987 Christmas", 0, "", false),
                ("2009-06 Beach day", 1, "Photos from 2009-06 Trip", false),
                ("2009-06 Trip", 0, "3 photos in no event", true),
                ("2010 Party", 2, "All photos moved", false),
            ]
        );
        assert_eq!(entries[1].target, Target::Project("beach".into()));
        assert_eq!(entries[1].key, PathBuf::from("beach.rgscan.json"));
        assert_eq!(entries[1].status_key, "#beach");
        assert_eq!(entries[2].key, PathBuf::from("2009-06 Trip"));

        // Phase 5d: the loose scans first, while any are in no event.
        let root = (PathBuf::from("Scans"), 2);
        let with_loose = list_entries(&folders, &[], Some(&root));
        assert_eq!(with_loose[0].name, "Loose scans (2)");
        assert_eq!((with_loose[0].target.clone(), with_loose[0].kind), (Target::Loose, 3));
        assert_eq!(with_loose[0].note, "In the scans root, in no event yet");
        assert_eq!(with_loose[1].name, "1987 Christmas");
        let none_left = (PathBuf::from("Scans"), 0);
        assert_eq!(list_entries(&folders, &[], Some(&none_left)).len(), 3);

        assert_eq!(lost_text(&[]), "");
        assert_eq!(
            lost_text(&["a.jpg".into()]),
            "1 photo moved out of this folder's event is in no event now: a.jpg."
        );
        assert_eq!(
            lost_text(&["a.jpg".into(), "b.jpg".into()]),
            "2 photos moved out of this folder's event are in no event now: a.jpg, b.jpg."
        );
    }

    /// The maintainer's request (2026-12-01): missing photos are not in the photo count, only
    /// in "N missing".
    #[test]
    fn missing_photos_are_counted_only_as_missing() {
        let c = Counts { photos: 10, backs: 1, enhanced: 0, excluded: 2, missing: 3, ignored: 0 };
        // The status bar shows the summary, then the errors and warnings.
        let bar = |c: &Counts| format!("{} · {}", summary_text(c), checks_text(0, 1));
        assert_eq!(
            bar(&c),
            "10 photos · 1 back · 0 enhanced · 2 excluded · 3 missing · 0 ignored · 0 errors · 1 warning"
        );
        let none_missing = Counts { photos: 1, missing: 0, ..c };
        assert_eq!(
            bar(&none_missing),
            "1 photo · 1 back · 0 enhanced · 2 excluded · 0 ignored · 0 errors · 1 warning"
        );
    }

    #[test]
    fn the_changed_folder_notice_lists_what_changed() {
        let names = |n: usize| (1..=n).map(|i| format!("{i}.jpg")).collect::<Vec<_>>();
        assert_eq!(reconciled_notice("E", &[], &[]), None);
        assert_eq!(
            reconciled_notice("E", &names(1), &[]).unwrap(),
            "Since E was last saved: 1 new photo was added at the end (1.jpg)."
        );
        let both = reconciled_notice("E", &names(2), &names(7)).unwrap();
        assert!(both.contains("2 new photos were added at the end (1.jpg, 2.jpg)"), "{both}");
        assert!(
            both.contains("7 photos are missing (1.jpg, 2.jpg, 3.jpg, 4.jpg, 5.jpg and 2 more)"),
            "{both}"
        );
        assert!(both.contains("come back when their files reappear"), "{both}");
    }
}
