// SPDX-License-Identifier: GPL-3.0-or-later
//! The window's controller: the roots in the header, the first-run / Settings dialog, the
//! ExifTool status, notices, and (Phase 1) the events list and the opened event.
//!
//! The GUI does no file access on the UI thread: listing folders, opening events, checking
//! folders and saving settings run on background threads, and their results come back through
//! [`post`]. Each background job carries a generation number, so a result that arrives after
//! the user has moved on is dropped.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::thread;

use rgscan_core::model::PhotoItem;
use rgscan_core::settings::Settings;
use rgscan_files::roots::{Roots, validate_roots};
use rgscan_files::scan::{EventFolder, RootListing, list_scans_root};
use rgscan_files::settings_store::SettingsStore;
use rgscan_files::{AppDirs, ScansGuard};
use slint::{ComponentHandle, ModelRc, SharedString, StandardListViewItem, VecModel};

use crate::event_loader::{LoadedEvent, load_event};
use crate::exiftool_service::{ExifToolService, Status};
use crate::{EventRow, MainWindow};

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

pub struct App {
    window: slint::Weak<MainWindow>,
    dirs: AppDirs,
    settings: Settings,
    can_save: bool,
    guard: ScansGuard,
    saver: Sender<Settings>,
    exiftool: Option<ExifToolService>,
    notices: Vec<String>,
    exiftool_notice: Option<String>,
    validation: u64,
    validated: Option<Validated>,
    /// The scan folders, as listed last.
    events: Vec<EventFolder>,
    listing: u64,
    /// The event that is open (or opening), by its folder.
    open: Option<PathBuf>,
    opening: u64,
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

fn rows(rows: Vec<Vec<String>>) -> ModelRc<ModelRc<StandardListViewItem>> {
    let rows: Vec<ModelRc<StandardListViewItem>> = rows
        .into_iter()
        .map(|cells| {
            let cells: Vec<StandardListViewItem> = cells
                .into_iter()
                .map(|c| StandardListViewItem::from(SharedString::from(c)))
                .collect();
            ModelRc::new(VecModel::from(cells))
        })
        .collect();
    ModelRc::new(VecModel::from(rows))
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
            exiftool: Some(exiftool),
            notices,
            exiftool_notice: None,
            validation: 0,
            validated: None,
            events: Vec::new(),
            listing: 0,
            open: None,
            opening: 0,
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

        with_app(|app| {
            app.show_notices();
            app.refresh_header();
            app.refresh_events();
            if first_run {
                app.open_dialog(true);
            }
        });
    }

    /// Removes the app and stops ExifTool. Call after the event loop has ended.
    pub fn uninstall() {
        let app = APP.with(|a| a.borrow_mut().take());
        if let Some(app) = app
            && let Some(exiftool) = app.borrow_mut().exiftool.take()
        {
            exiftool.stop();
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

    /// Lists the scan folders again (Refresh, F5, or after the scans root changed).
    fn refresh_events(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        self.listing += 1;
        let generation = self.listing;
        let Some(root) = self.settings.scans_root.clone() else {
            self.show_events(RootListing::default(), "Choose the scans root in Settings.".into());
            return;
        };
        if self.events.is_empty() {
            w.set_events_message("Looking for scan folders…".into());
        }
        thread::spawn(move || {
            let result = list_scans_root(&root).map_err(|e| {
                tracing::warn!("listing {}: {e}", root.display());
                format!("The scans root could not be read: {e}. If it is on an external drive, check that the drive is connected, then press Refresh.")
            });
            post(move |app| {
                if generation != app.listing {
                    return;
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
        let RootListing { events, loose_scans } = listing;
        w.set_loose_scans(loose_scans_warning(loose_scans).into());
        let model: Vec<EventRow> =
            events.iter().map(|e| EventRow { name: e.name.as_str().into(), status: 0 }).collect();
        w.set_events(ModelRc::new(VecModel::from(model)));
        w.set_events_message(message.into());
        self.events = events;
        // Keep the open event if its folder is still there.
        let selected =
            self.open.as_ref().and_then(|p| self.events.iter().position(|e| &e.path == p));
        match selected {
            Some(i) => w.set_selected_event(i as i32),
            None => self.close_event(),
        }
    }

    fn close_event(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        self.open = None;
        self.opening += 1;
        w.set_selected_event(-1);
        w.set_event_open(false);
        w.set_event_loading(false);
        w.set_item_rows(rows(Vec::new()));
        w.set_ignored_rows(rows(Vec::new()));
        w.set_photos_message("Open an event to see its photos.".into());
        w.set_event_problem("".into());
        w.set_summary("No event open".into());
    }

    fn open_event(&mut self, index: i32) {
        let Some(w) = self.window.upgrade() else { return };
        let Some(folder) = usize::try_from(index).ok().and_then(|i| self.events.get(i)).cloned()
        else {
            return;
        };
        let Some(reader) = self.exiftool.as_ref().map(ExifToolService::reader) else { return };
        w.set_selected_event(index);
        w.set_event_loading(true);
        w.invoke_focus_main();
        self.open = Some(folder.path.clone());
        self.opening += 1;
        let generation = self.opening;
        let grouping = self.settings.group_suffixes;
        tracing::info!("opening {}", folder.path.display());
        thread::spawn(move || {
            let result = load_event(&folder, grouping, |paths| reader.read(paths));
            post(move |app| app.event_loaded(generation, result));
        });
    }

    fn event_loaded(&mut self, generation: u64, result: Result<LoadedEvent, String>) {
        if generation != self.opening {
            return;
        }
        let Some(w) = self.window.upgrade() else { return };
        w.set_event_loading(false);
        let event = match result {
            Ok(e) => e,
            Err(message) => {
                tracing::warn!("{message}");
                w.set_event_open(false);
                w.set_item_rows(rows(Vec::new()));
                w.set_ignored_rows(rows(Vec::new()));
                w.set_photos_message(message.into());
                w.set_summary("The event could not be opened".into());
                return;
            }
        };
        let item_rows = event
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| self.item_row(&event, i, item))
            .collect();
        w.set_item_rows(rows(item_rows));
        w.set_ignored_rows(rows(
            event.ignored.iter().map(|e| vec![e.name.clone(), e.reason.to_string()]).collect(),
        ));
        w.set_photos_message(
            if event.items.is_empty() { "This folder has no JPEG, TIFF or PNG scans." } else { "" }
                .into(),
        );

        let s = &event.suggestion;
        w.set_event_open(true);
        w.set_event_folder(event.folder.name.as_str().into());
        w.set_event_name(s.name.as_str().into());
        w.set_event_date(s.date.map(|d| d.to_string()).unwrap_or_default().into());
        w.set_event_precision(s.precision().label().into());
        w.set_event_problem(event.metadata_problem.clone().unwrap_or_default().into());

        let backs = event.items.iter().filter(|i| i.back.is_some()).count();
        let enhanced = event.items.iter().filter(|i| i.enhanced.is_some()).count();
        let warnings = event.items.iter().filter(|i| !i.warnings.is_empty()).count();
        let summary = [
            plural(event.items.len(), "photo", "photos"),
            plural(backs, "back", "backs"),
            format!("{enhanced} enhanced"),
            format!("{} ignored", event.ignored.len()),
            plural(warnings, "warning", "warnings"),
        ]
        .join(" · ");
        tracing::info!("opened {}: {summary}", event.folder.path.display());
        w.set_summary(summary.into());
    }

    /// #, file, `_a` ✓, `_b` ✓, warnings, existing date, its tag, orientation. The file is the
    /// front, or the enhanced copy or back when there is no front.
    fn item_row(&self, event: &LoadedEvent, index: usize, item: &PhotoItem) -> Vec<String> {
        let tick = |f: &Option<rgscan_core::model::ScanFile>| {
            if f.is_some() { "✓" } else { "" }.to_string()
        };
        let main = event.metadata_of(&item.main_file().name);
        let date = main.and_then(|m| m.existing_date());
        let orientation = main.and_then(|m| m.orientation_label()).unwrap_or_default().to_string();
        let warnings: Vec<String> = item.warnings.iter().map(ToString::to_string).collect();
        vec![
            format!("{:04}", index + 1),
            item.main_file().name.clone(),
            tick(&item.enhanced),
            tick(&item.back),
            warnings.join(" "),
            date.as_ref().map(|d| d.value.to_string()).unwrap_or_default(),
            date.map(|d| d.source.tag().to_string()).unwrap_or_default(),
            orientation,
        ]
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
        let (config, logs) = (self.dirs.config.clone(), self.dirs.logs.clone());
        thread::spawn(move || {
            let result = validate_roots(Path::new(&scans), Path::new(&archive), &[&config, &logs])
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
            self.events.clear();
        }
        self.refresh_events();
        if grouping_changed
            && !scans_changed
            && let Some(i) =
                self.open.as_ref().and_then(|p| self.events.iter().position(|e| &e.path == p))
        {
            self.open_event(i as i32);
        }
    }

    fn dialog_cancel(&mut self) {
        let Some(w) = self.window.upgrade() else { return };
        if w.get_dialog_first_run() {
            tracing::info!("first-run dialog: Quit");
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

/// The warning shown at the top of the events list when scans are loose in the scans root, so
/// they are never silently missed. Empty when there are none.
fn loose_scans_warning(loose_scans: usize) -> String {
    match loose_scans {
        0 => String::new(),
        1 => "1 scan is in the scans root, not in an event folder.".into(),
        n => format!("{n} scans are in the scans root, not in an event folder."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loose_scans_warning_reads_well() {
        assert_eq!(loose_scans_warning(0), "");
        assert_eq!(loose_scans_warning(1), "1 scan is in the scans root, not in an event folder.");
        assert_eq!(
            loose_scans_warning(36),
            "36 scans are in the scans root, not in an event folder."
        );
    }
}
