// SPDX-License-Identifier: GPL-3.0-or-later
//! The open event as the window shows it (ROADMAP Phase 2): its arrangement (order,
//! exclusions, rotations) and selection, the thumbnails near the view, the selected photo's
//! details, and the large preview. Lives on the UI thread; the image work is done by
//! [`crate::thumbnails::Workers`].

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use image::RgbImage;
use jiff::civil::Time;
use rgscan_core::arrangement::Arrangement;
use rgscan_core::dates::{PartialDate, Precision};
use rgscan_core::dating::{DatingFields, ExistingDateDecision};
use rgscan_core::event_info::{EventInfo, Vocabulary};
use rgscan_core::grouping::natural_cmp;
use rgscan_core::membership::{Claimant, MembershipProblem, check, folder_key};
use rgscan_core::model::PhotoItem;
use rgscan_core::naming::{FrontVersions, NamingItem, Template, TemplateError};
use rgscan_core::paths::CASE_INSENSITIVE;
use rgscan_core::plan::{ExportOptions, ExportPlan, PlanPhoto, build_plan};
use rgscan_core::preview::{EventInput, EventPreview, PhotoInput, preview};
use rgscan_core::project::{
    CurrentItem, ExportRecord, FolderNow, ItemRecord, ItemRef, Moving, PROJECT_SCHEMA_VERSION,
    Presence, ProjectFile, Reconciled, Rotation, SourceFolder, reconcile_sources,
};
use rgscan_core::scan_metadata::ScanMetadata;
use rgscan_core::selection::Selection;
use rgscan_core::validate::{
    ArchiveState, Issue, PreviousExport, Severity, Standing, apply_previous_export,
};
use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

use crate::event_loader::LoadedEvent;
use crate::event_panel::decision_label;
use crate::preview_table::{RowData, Status, Table};
use crate::thumbnails::{PreviewJob, ThumbJob};
use crate::{DetailRow, Tile};

// Keep in step with GridMetrics in main.slint (logical pixels).
pub const GRID_PADDING: f32 = 8.0;
pub const PITCH_X: f32 = 144.0;
pub const PITCH_Y: f32 = 172.0;
const TILE_WIDTH: f32 = 136.0;

/// How many screens of thumbnails above and below the view are kept in memory.
const KEEP_SCREENS: usize = 2;
/// Large previews kept in memory (the shown one and its neighbours).
const PREVIEWS_KEPT: usize = 6;

/// Which file of an item the preview shows.
pub const ROLE_FRONT: u8 = 0;
pub const ROLE_ENHANCED: u8 = 1;
pub const ROLE_BACK: u8 = 2;

/// The project file this event is saved in.
#[derive(Debug, Clone, Default)]
pub struct ProjectLink {
    /// None until the first save.
    pub path: Option<PathBuf>,
    pub id: Option<String>,
    /// False if the file was made by a newer RGScan: shown, never changed.
    pub can_update: bool,
}

struct Thumb {
    rgb: RgbImage,
    sharp: bool,
    /// The slint image for each of RGScan's rotations, made when first needed.
    images: [Option<Image>; 4],
}

fn to_image(rgb: &RgbImage) -> Image {
    Image::from_rgb8(SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
    ))
}

impl Thumb {
    fn image(&mut self, rotation: Rotation) -> Image {
        let slot = &mut self.images[usize::from(rotation.quarter_turns())];
        slot.get_or_insert_with(|| to_image(&crate::thumbnails::rotate(self.rgb.clone(), rotation)))
            .clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PreviewKey {
    key: String,
    role: u8,
    rotation: Rotation,
}

pub struct Preview {
    pub pos: usize,
    pub role: u8,
}

/// The settings that date and name an event's photos.
#[derive(Debug, Clone)]
pub struct Rules {
    pub default_time: Time,
    pub template: Result<Template, TemplateError>,
    pub front_versions: FrontVersions,
    pub archive_root: String,
    /// The IPTC-IIM option: values too long for it are warned about.
    pub iptc_iim: bool,
    /// The settings the export plan uses (creator, copyright, file dates, …).
    pub export: ExportOptions,
}

impl Rules {
    pub fn from_settings(s: &rgscan_core::settings::Settings) -> Self {
        Self {
            default_time: s.default_time,
            template: Template::parse(&s.template),
            front_versions: s.front_versions,
            archive_root: s
                .archive_root
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            iptc_iim: s.write_iptc_iim,
            export: ExportOptions {
                default_time: s.default_time,
                creator: s.creator.clone(),
                copyright: s.copyright.clone(),
                set_file_dates: s.set_file_dates,
                write_iptc_iim: s.write_iptc_iim,
            },
        }
    }
}

pub struct EventView {
    pub loaded: LoadedEvent,
    pub arrangement: Arrangement,
    /// The event's name, description, keywords and place.
    pub info: EventInfo,
    /// The keywords and place names of the other events, to suggest.
    pub vocabulary: Vocabulary,
    /// The numbers, dates, names and issues worked out from the arrangement and the rules;
    /// updated by [`EventView::recalculate`] after every change.
    pub checked: EventPreview,
    rules: Rules,
    /// The preview table's rows and sort.
    pub table: Table,
    /// What the archive already holds, read in the background, and what it was read for;
    /// used only while that is still what the event needs.
    archive: ArchiveState,
    archive_for: Option<ArchiveQuery>,
    /// What was last sent to be read.
    pub archive_requested: Option<ArchiveQuery>,
    /// The event's last export, from its project file (kept and saved back).
    pub export: Option<ExportRecord>,
    /// Photos moved in or out, from its project file (kept and saved back).
    pub membership: Membership,
    /// Photos other events have too, and photos moved out that no event has.
    pub claims: Claims,
    /// Where the event stands if its last export is complete (SPECIFICATION §10.3).
    pub standing: Option<Standing>,
    pub selection: Selection,
    pub project: ProjectLink,
    /// Which event this is, for saves and the export: its folder's path for a folder's own event,
    /// its project file for an event made by moving photos.
    pub key: PathBuf,
    /// Its key in the events list's statuses.
    pub status_key: String,
    /// The loose scans in the scans root (Phase 5d): shown so photos can be moved out of
    /// them, never saved or exported.
    pub loose: bool,
    /// Its name in messages: the folder, or the event's name.
    pub name: String,
    /// Generation of the thumbnail and preview jobs for this event.
    pub generation: u64,
    thumbs: HashMap<String, Thumb>,
    failed: HashSet<String>,
    positions: HashMap<String, usize>,
    /// Scroll offset, width and height of the grid's view, in logical pixels.
    viewport: (f32, f32, f32),
    pub columns: usize,
    pub preview: Option<Preview>,
    previews: Vec<(PreviewKey, Option<Image>, String)>,
}

/// What a project file records about the event's scan folders and the photos moved into or
/// out of it (ROADMAP Phase 5), kept as it was loaded and saved back unchanged until moves
/// are made in the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    /// The event is its main folder's home event (always so until events made by moving
    /// photos can be opened).
    pub is_home: bool,
    pub taken: Vec<String>,
    pub moving: Option<Moving>,
    /// The source folders other than the home folder.
    pub other_sources: Vec<SourceFolder>,
}

impl Default for Membership {
    /// A scan folder's own event, before anything has been moved.
    fn default() -> Self {
        Self { is_home: true, taken: Vec::new(), moving: None, other_sources: Vec::new() }
    }
}

impl Membership {
    pub fn of(project: &ProjectFile) -> Self {
        Self {
            is_home: project.home.is_some(),
            taken: project.taken.clone(),
            moving: project.moving.clone(),
            other_sources: project
                .sources
                .iter()
                .filter(|s| project.home.as_deref() != Some(s.folder.as_str()))
                .cloned()
                .collect(),
        }
    }
}

/// Photos of the event that other events have too, and photos moved out of it that no event
/// has (ROADMAP Phase 5), found from all the project files when the event was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claims {
    /// By [`ItemRecord::key`]: the names of the other events that have the photo.
    pub also_in: HashMap<String, Vec<String>>,
    /// Main file names of photos moved out of this folder's event that no event has.
    pub in_no_event: Vec<String>,
}

/// What to read in the archive for an event: the archive root, the folder the event would be
/// exported to, and the folder of its last complete export, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveQuery {
    pub root: String,
    pub folder: String,
    pub previous: Option<String>,
}

/// The event's name for messages: its name, else its home folder, else its project id.
pub fn event_label(p: &ProjectFile) -> String {
    p.event
        .as_ref()
        .map(|e| e.name.trim().to_string())
        .filter(|n| !n.is_empty())
        .or_else(|| p.home.clone())
        .unwrap_or_else(|| p.id.clone())
}

/// What the membership check finds about one event (ROADMAP Phase 5): `others` are all the
/// readable project files, `this` the event's own project (as it will be saved) if it has one,
/// and `folder` its home folder.
pub fn claims_for(others: &[&ProjectFile], this: Option<&ProjectFile>, folder: &str) -> Claims {
    let fold = |f: &str| folder_key(f, CASE_INSENSITIVE);
    let mut all: Vec<&ProjectFile> =
        others.iter().copied().filter(|p| this.is_none_or(|t| t.id != p.id)).collect();
    all.extend(this);
    let home = this.map_or(Some(folder), |t| t.home.as_deref());
    let is_me = |c: &Claimant| match (c, this) {
        (Claimant::Project(id), Some(t)) => *id == t.id,
        (Claimant::FolderEvent(f), None) => fold(f) == fold(folder),
        _ => false,
    };
    let name_of = |c: &Claimant| match c {
        Claimant::Project(id) => {
            all.iter().find(|p| p.id == *id).map_or_else(|| id.clone(), |p| event_label(p))
        }
        Claimant::FolderEvent(f) => f.clone(),
    };
    let key_of = |item: &ItemRef| {
        if home.is_some_and(|h| fold(h) == fold(&item.folder)) {
            return item.file.clone();
        }
        this.and_then(|t| {
            t.items.iter().find(|r| {
                let r = t.item_ref(r);
                r.file == item.file && fold(&r.folder) == fold(&item.folder)
            })
        })
        .map_or_else(|| format!("{}/{}", item.folder, item.file), ItemRecord::key)
    };
    let mut claims = Claims::default();
    for problem in check(&all) {
        match problem {
            MembershipProblem::InSeveralEvents { item, events } if events.iter().any(is_me) => {
                let names = events.iter().filter(|c| !is_me(c)).map(name_of).collect();
                claims.also_in.insert(key_of(&item), names);
            }
            MembershipProblem::InNoEvent { item, home } if this.is_some_and(|t| t.id == home) => {
                claims.in_no_event.push(item.file);
            }
            _ => {}
        }
    }
    claims.in_no_event.sort_by(|a, b| natural_cmp(a, b));
    claims
}

/// The folders of a loaded event as they are now, for [`reconcile_sources`]. `home`: the
/// event's home folder, if it has one; new scans there are added to the event.
pub fn folders_now(loaded: &LoadedEvent, home: Option<&str>) -> Vec<FolderNow> {
    loaded
        .sources
        .iter()
        .map(|s| FolderNow {
            folder: s.folder.name.clone(),
            current: loaded.items[s.items.clone()]
                .iter()
                .map(|i| CurrentItem {
                    key: i.main_file().name.clone(),
                    files: i.files().map(|(_, f)| f.name.clone()).collect(),
                })
                .collect(),
            present: s.present.clone(),
            adds_new: home == Some(s.folder.name.as_str()),
        })
        .collect()
}

/// Matches an event's saved items against its folders as loaded. `home`: whether the main
/// folder is the event's home folder.
pub fn reconcile_loaded(loaded: &LoadedEvent, is_home: bool, saved: &[ItemRecord]) -> Reconciled {
    let home = is_home.then_some(loaded.folder.name.as_str());
    reconcile_sources(home, saved, &folders_now(loaded, home))
}

/// Columns that fit in a grid this wide.
pub fn columns_for(width: f32) -> usize {
    (((width - 2.0 * GRID_PADDING + (PITCH_X - TILE_WIDTH)) / PITCH_X).floor() as usize).max(1)
}

impl EventView {
    pub fn new(
        loaded: LoadedEvent,
        reconciled: Reconciled,
        project: ProjectLink,
        info: EventInfo,
        dating: DatingFields,
        rules: Rules,
        generation: u64,
    ) -> Self {
        let arrangement = Arrangement::new(reconciled.entries, dating);
        let key = loaded.folder.path.clone();
        let status_key = folder_key(&loaded.folder.name, CASE_INSENSITIVE);
        let name = loaded.folder.name.clone();
        let mut view = Self {
            loaded,
            arrangement,
            info,
            vocabulary: Vocabulary::default(),
            checked: EventPreview::default(),
            rules,
            table: Table::default(),
            archive: ArchiveState::default(),
            archive_for: None,
            archive_requested: None,
            export: None,
            standing: None,
            membership: Membership::default(),
            claims: Claims::default(),
            selection: Selection::default(),
            project,
            key,
            status_key,
            name,
            loose: false,
            generation,
            thumbs: HashMap::new(),
            failed: HashSet::new(),
            positions: HashMap::new(),
            viewport: (0.0, 0.0, 0.0),
            columns: 1,
            preview: None,
            previews: Vec::new(),
        };
        view.positions = view.arrangement.positions();
        if !view.arrangement.is_empty() {
            view.selection.select_only(0);
        }
        view.recalculate();
        view
    }

    /// New settings from the Settings dialog.
    pub fn set_rules(&mut self, rules: Rules) {
        self.rules = rules;
        self.recalculate();
    }

    /// The date part of the capture date already in the photo at `pos`, if any.
    pub fn existing_date(&self, pos: usize) -> Option<PartialDate> {
        let item = self.item(pos)?;
        Some(self.metadata(pos, &item.main_file().name)?.existing_date()?.value.date)
    }

    /// Works out the numbers, dates, names and issues again. Call after any change.
    pub fn recalculate(&mut self) {
        let photos: Vec<PhotoInput> = (0..self.len())
            .map(|pos| {
                let record = &self.arrangement.get(pos).expect("in range").record;
                let files = self.item(pos).map_or_else(NamingItem::default, |i| NamingItem {
                    front: i.front.as_ref().map(|f| f.name.clone()),
                    enhanced: i.enhanced.as_ref().map(|f| f.name.clone()),
                    back: i.back.as_ref().map(|f| f.name.clone()),
                });
                PhotoInput {
                    excluded: record.excluded,
                    anchor: record.anchor,
                    decision: record.existing_date,
                    existing: self.existing_date(pos),
                    files,
                }
            })
            .collect();
        let run = |archive: &ArchiveState| {
            preview(
                &EventInput {
                    name: &self.info.name,
                    dating: self.arrangement.dating(),
                    default_time: self.rules.default_time,
                    template: self.rules.template.as_ref(),
                    front_versions: self.rules.front_versions,
                    archive_root: &self.rules.archive_root,
                    archive,
                    iptc_iim: self.rules.iptc_iim.then_some(&self.info),
                },
                &photos,
            )
        };
        let mut checked = run(&self.archive);
        // What was read for another folder name (the name or date changed) does not apply.
        let read_for = self.query_for(&checked.names.folder);
        let known = self.archive_for.as_ref() == Some(&read_for);
        if self.archive != ArchiveState::default() && !known {
            checked = run(&ArchiveState::default());
        }
        for pos in 0..self.len() {
            let key = self.key(pos).unwrap_or_default();
            if let Some(events) = self.claims.also_in.get(&key) {
                checked.issues.push(Issue::AlsoInEvents { item: pos, events: events.clone() });
            }
        }
        if !self.claims.in_no_event.is_empty() {
            checked.issues.push(Issue::InNoEvent { files: self.claims.in_no_event.clone() });
        }
        self.checked = checked;
        self.standing = None;
        if let Some(record) = self.export.as_ref().filter(|r| r.complete) {
            let previous = PreviousExport {
                folder: record.folder.clone(),
                changed: record.plan_fingerprint != self.current_plan().fingerprint,
            };
            // Until the archive is read, the exported folder is taken to be there: Export
            // reads it again before doing anything.
            let assumed = ArchiveState { previous_exists: true, ..ArchiveState::default() };
            let archive = if known { &self.archive } else { &assumed };
            let folder = self.checked.names.folder.clone();
            self.standing =
                apply_previous_export(&mut self.checked.issues, &previous, &folder, archive);
        }
        self.table.set_rows(self.table_rows());
    }

    /// What the checks need read in the archive for the event to go to `folder`.
    fn query_for(&self, folder: &str) -> ArchiveQuery {
        ArchiveQuery {
            root: self.rules.archive_root.clone(),
            folder: folder.to_string(),
            previous: self.export.as_ref().filter(|r| r.complete).map(|r| r.folder.clone()),
        }
    }

    /// What the checks need read in the archive, if there is an archive root.
    pub fn archive_wanted(&self) -> Option<ArchiveQuery> {
        let query = self.query_for(&self.checked.names.folder);
        (!query.root.is_empty() && !query.folder.is_empty()).then_some(query)
    }

    /// The archive folder was read. Returns true if that changed the checks.
    pub fn archive_read(&mut self, read_for: ArchiveQuery, state: ArchiveState) -> bool {
        if self.archive_wanted().as_ref() != Some(&read_for)
            || (self.archive_for.as_ref() == Some(&read_for) && self.archive == state)
        {
            return false;
        }
        self.archive = state;
        self.archive_for = Some(read_for);
        self.recalculate();
        true
    }

    /// The number of errors and of warnings, for the status bar: the checks', and the
    /// warnings found when the photos were grouped (a back with no front, …).
    pub fn issue_counts(&self) -> (usize, usize) {
        let (errors, warnings) = self.checked.counts();
        let grouping: usize =
            (0..self.len()).filter_map(|p| self.item(p)).map(|i| i.warnings.len()).sum();
        (errors, warnings + grouping)
    }

    /// What the archive holds for the event, as last read.
    pub fn archive(&self) -> &ArchiveState {
        &self.archive
    }

    /// The errors and the warnings, one line each, for the export dialog: the event's own,
    /// then each photo's (with its number, or its file if it has none), then the warnings
    /// found when the photos were grouped.
    pub fn issue_lines(&self) -> (Vec<String>, Vec<String>) {
        let (mut errors, mut warnings) = (Vec::new(), Vec::new());
        let mut push = |error: bool, line: String| {
            if error { errors.push(line) } else { warnings.push(line) }
        };
        for issue in self.checked.event_issues() {
            push(issue.severity() == Severity::Error, issue.to_string());
        }
        for pos in 0..self.len() {
            let label = match self.checked.dating.items.get(pos).and_then(|i| i.seq) {
                Some(seq) => format!("No. {seq:04}"),
                None => self.key(pos).unwrap_or_default(),
            };
            for issue in self.checked.issues_of(pos) {
                push(issue.severity() == Severity::Error, format!("{label}: {issue}"));
            }
            for w in self.item(pos).into_iter().flat_map(|i| i.warnings.iter()) {
                push(false, format!("{label}: {w}"));
            }
        }
        (errors, warnings)
    }

    /// True if the photo at `pos` has an anchor.
    pub fn has_anchor(&self, pos: usize) -> bool {
        self.arrangement.get(pos).is_some_and(|e| e.record.anchor.is_some())
    }

    /// The preview table's rows, by position.
    pub fn table_rows(&self) -> Vec<RowData> {
        (0..self.len())
            .map(|pos| {
                let entry = self.arrangement.get(pos).expect("in range");
                let item = self.item(pos);
                // Files of another folder than the main one are shown with their folder.
                let folder = entry.record.folder.as_ref().map(|f| {
                    if f.is_empty() { "Scans root/".to_string() } else { format!("{f}/") }
                });
                let folder = folder.unwrap_or_default();
                let sources: Vec<String> = match item {
                    Some(i) => i.files().map(|(_, f)| format!("{folder}{}", f.name)).collect(),
                    None => vec![format!("{} (missing)", entry.record.key())],
                };
                let decision = self.checked.decisions.get(pos).copied().flatten();
                let existing_date = self.existing_date(pos);
                let (existing, existing_key) = match existing_date {
                    Some(d) => (format!("{d} · {}", decision_label(decision)), d.to_string()),
                    None => (String::new(), String::new()),
                };
                let dated = self.checked.dating.items.get(pos);
                let date = dated.and_then(|i| i.date);
                let included = self.checked.included(pos);
                let kept = existing_date.is_some() && decision == Some(ExistingDateDecision::Keep);
                let new_date = match date {
                    Some(d) => {
                        let full = d.when.strftime("%Y-%m-%d %H:%M:%S").to_string();
                        let value = match d.precision {
                            Precision::Exact | Precision::Day => full,
                            _ => format!("{} ({full})", d.date_text()),
                        };
                        if kept { format!("{value}, name only") } else { value }
                    }
                    None if included
                        && self.arrangement.dating().precision == Precision::Unknown =>
                    {
                        "Undated".into()
                    }
                    None => String::new(),
                };
                let mut warnings: Vec<String> =
                    self.checked.issues_of(pos).map(ToString::to_string).collect();
                warnings.extend(
                    item.into_iter().flat_map(|i| i.warnings.iter().map(ToString::to_string)),
                );
                let error = self.checked.issues_of(pos).any(|i| i.severity() == Severity::Error);
                let status = if entry.record.excluded {
                    Status::Excluded
                } else if !included {
                    Status::LeftOut
                } else if error {
                    Status::Error
                } else if entry.presence == Presence::Missing {
                    Status::Missing
                } else if !warnings.is_empty() {
                    Status::Warning
                } else {
                    Status::Ready
                };
                RowData {
                    pos,
                    seq: dated.and_then(|i| i.seq),
                    sources,
                    existing,
                    existing_key,
                    new_date,
                    new_key: date.map(|d| d.when),
                    destinations: self
                        .checked
                        .names
                        .items
                        .get(pos)
                        .into_iter()
                        .flatten()
                        .map(|d| d.name.clone())
                        .collect(),
                    status,
                    warnings,
                }
            })
            .collect()
    }

    /// The export plan for the event as it is now, with the current settings.
    pub fn current_plan(&self) -> ExportPlan {
        self.export_plan(&self.rules.export)
    }

    /// The export plan for the event as it is now (SPECIFICATION §10.1 step 2).
    pub fn export_plan(&self, options: &ExportOptions) -> ExportPlan {
        let photos: Vec<PlanPhoto> = (0..self.len())
            .map(|pos| {
                let record = &self.arrangement.get(pos).expect("in range").record;
                let item = self.item(pos);
                let orientation = |file: &Option<rgscan_core::model::ScanFile>| {
                    file.as_ref()
                        .and_then(|f| self.metadata(pos, &f.name))
                        .and_then(|m| m.orientation)
                };
                PlanPhoto {
                    source_folder: self.folder_of(pos),
                    rotation: record.rotate,
                    back_rotation: record.rotate_back,
                    front_orientation: item.and_then(|i| orientation(&i.front)),
                    enhanced_orientation: item.and_then(|i| orientation(&i.enhanced)),
                    back_orientation: item.and_then(|i| orientation(&i.back)),
                    existing: item
                        .and_then(|i| self.metadata(pos, &i.main_file().name))
                        .and_then(|m| m.existing_date())
                        .map(|e| e.value),
                }
            })
            .collect();
        build_plan(&self.checked, &self.info, self.arrangement.dating().precision, &photos, options)
    }

    /// The number of photos that have an existing capture date.
    pub fn existing_date_count(&self) -> usize {
        (0..self.len()).filter(|&p| self.existing_date(p).is_some()).count()
    }

    pub fn len(&self) -> usize {
        self.arrangement.len()
    }

    /// The photo item shown at `pos`, if its files are there.
    pub fn item(&self, pos: usize) -> Option<&PhotoItem> {
        self.loaded.items.get(self.item_index(pos)?)
    }

    /// The index in [`LoadedEvent::items`] of the photo item at `pos`, if its files are there.
    fn item_index(&self, pos: usize) -> Option<usize> {
        match self.arrangement.get(pos)?.presence {
            Presence::Present(i) => Some(i),
            _ => None,
        }
    }

    /// The metadata of the file `name` of the photo item at `pos`.
    fn metadata(&self, pos: usize, name: &str) -> Option<&ScanMetadata> {
        self.loaded.metadata_of(self.item_index(pos)?, name)
    }

    /// The full path of the file `name` of the photo item at `pos`.
    fn path_of(&self, pos: usize, name: &str) -> Option<PathBuf> {
        Some(self.loaded.path_of(self.item_index(pos)?, name))
    }

    /// The scan folder of the photo at `pos`, relative to the scans root.
    pub fn folder_of(&self, pos: usize) -> String {
        match self.item_index(pos) {
            Some(i) => self.loaded.source_of(i).folder.name.clone(),
            None => self
                .arrangement
                .get(pos)
                .and_then(|e| e.record.folder.clone())
                .unwrap_or_else(|| self.loaded.folder.name.clone()),
        }
    }

    /// The photo's key: its main file name, after its folder if that is not the main folder.
    pub fn key(&self, pos: usize) -> Option<String> {
        self.arrangement.get(pos).map(|e| e.record.key())
    }

    /// Call after the arrangement changed order: positions are looked up by key.
    pub fn arrangement_changed(&mut self) {
        self.positions = self.arrangement.positions();
    }

    pub fn position_of(&self, key: &str) -> Option<usize> {
        self.positions.get(key).copied()
    }

    /// The project file to save now.
    pub fn project_file(&self) -> ProjectFile {
        // Each folder read with its files now; one that could not be read, or was not read,
        // as it was saved.
        let fold = |f: &str| folder_key(f, CASE_INSENSITIVE);
        let old =
            |f: &str| self.membership.other_sources.iter().find(|s| fold(&s.folder) == fold(f));
        let mut sources: Vec<SourceFolder> = self
            .loaded
            .sources
            .iter()
            .map(|s| SourceFolder {
                folder: s.folder.name.clone(),
                fingerprint: match (&s.problem, old(&s.folder.name)) {
                    (Some(_), Some(saved)) => saved.fingerprint.clone(),
                    _ => s.fingerprint.clone(),
                },
            })
            .collect();
        for s in &self.membership.other_sources {
            if !sources.iter().any(|l| fold(&l.folder) == fold(&s.folder)) {
                sources.push(s.clone());
            }
        }
        ProjectFile {
            schema_version: PROJECT_SCHEMA_VERSION,
            id: self.project.id.clone().unwrap_or_default(),
            // The folder's name now, in case only its letter case changed.
            home: self.membership.is_home.then(|| self.loaded.folder.name.clone()),
            sources,
            items: self.arrangement.records(),
            taken: self.membership.taken.clone(),
            moving: self.membership.moving.clone(),
            event: Some(self.info.clone()),
            dating: Some(self.arrangement.dating().clone()),
            export: self.export.clone(),
            // Only needed once exported: for "changed since export" in the events list.
            plan_fingerprint: self.export.as_ref().map(|_| self.current_plan().fingerprint),
        }
    }

    /// Records where the grid's view is. Returns true if the number of columns changed.
    pub fn set_viewport(&mut self, offset: f32, width: f32, height: f32) -> bool {
        self.viewport = (offset.max(0.0), width, height);
        let columns = columns_for(width);
        let changed = columns != self.columns;
        self.columns = columns;
        // Let thumbnails far from the view go (they stay in the disk cache).
        let keep = self.keep_range();
        let positions = &self.positions;
        self.thumbs.retain(|k, _| positions.get(k).is_some_and(|p| keep.contains(p)));
        changed
    }

    /// The positions of the tiles on screen, plus one row above and below.
    pub fn visible_range(&self) -> Range<usize> {
        let (offset, _, height) = self.viewport;
        let cols = self.columns.max(1);
        let first_row = ((offset - GRID_PADDING) / PITCH_Y).floor().max(0.0) as usize;
        let last_row = ((offset + height) / PITCH_Y).ceil().max(0.0) as usize;
        let start = first_row.saturating_sub(1) * cols;
        let end = ((last_row + 2) * cols).min(self.len());
        start.min(end)..end
    }

    fn keep_range(&self) -> Range<usize> {
        let r = self.visible_range();
        let screen = (r.end - r.start).max(self.columns);
        r.start.saturating_sub(KEEP_SCREENS * screen)
            ..(r.end + KEEP_SCREENS * screen).min(self.len())
    }

    /// The grid offset that brings `pos` into view, if it is not in view.
    pub fn scroll_for(&self, pos: usize) -> Option<f32> {
        let (offset, _, height) = self.viewport;
        let row = (pos / self.columns.max(1)) as f32;
        let top = GRID_PADDING + row * PITCH_Y;
        let bottom = top + PITCH_Y;
        if top < offset {
            Some((top - GRID_PADDING).max(0.0))
        } else if bottom > offset + height && height > 0.0 {
            Some(bottom - height + GRID_PADDING)
        } else {
            None
        }
    }

    /// Thumbnails to make: the visible ones first, then the rest of the event in order, so
    /// the cache is filled while the user looks.
    pub fn thumb_jobs(&self) -> Vec<ThumbJob> {
        let visible = self.visible_range();
        let order = visible.clone().chain((0..self.len()).filter(|p| !visible.contains(p)));
        order
            .filter_map(|pos| {
                let item = self.item(pos)?;
                let key = self.key(pos)?;
                if self.failed.contains(&key) || self.thumbs.get(&key).is_some_and(|t| t.sharp) {
                    return None;
                }
                let name = &item.main_file().name;
                Some(ThumbJob {
                    key,
                    path: self.path_of(pos, name)?,
                    orientation: self.metadata(pos, name).and_then(|m| m.orientation),
                })
            })
            .collect()
    }

    /// A thumbnail arrived. Returns true if it is near the view (the tiles should be updated).
    pub fn thumb_done(
        &mut self,
        key: String,
        image: Result<RgbImage, String>,
        sharp: bool,
    ) -> bool {
        let Some(pos) = self.position_of(&key) else { return false };
        match image {
            Err(_) => {
                self.failed.insert(key);
            }
            Ok(rgb) => {
                if !self.keep_range().contains(&pos) {
                    return false;
                }
                if !sharp && self.thumbs.get(&key).is_some_and(|t| t.sharp) {
                    return false;
                }
                self.thumbs.insert(key, Thumb { rgb, sharp, images: Default::default() });
            }
        }
        self.visible_range().contains(&pos)
    }

    pub fn tiles(&mut self) -> Vec<Tile> {
        let numbers = self.checked.sequence_numbers();
        let range = self.visible_range();
        let mut tiles = Vec::with_capacity(range.len());
        for pos in range {
            let Some(entry) = self.arrangement.get(pos) else { continue };
            let record = entry.record.clone();
            let missing = entry.presence == Presence::Missing;
            let item = self.item(pos);
            let back = item.is_some_and(|i| i.back.is_some() && i.front.is_some());
            let warning = item.is_some_and(|i| !i.warnings.is_empty())
                || self.checked.issues_of(pos).next().is_some();
            let key = record.key();
            let failed = self.failed.contains(&key);
            let thumb = self.thumbs.get_mut(&key);
            let (thumb, has_thumb, blurry) = match thumb {
                Some(t) => (t.image(record.rotate), true, !t.sharp),
                None => (Image::default(), false, false),
            };
            tiles.push(Tile {
                index: pos as i32,
                thumb,
                has_thumb,
                blurry,
                label: numbers
                    .get(pos)
                    .copied()
                    .flatten()
                    .map(|n| format!("{n:04}"))
                    .unwrap_or_default()
                    .into(),
                excluded: !self.checked.included(pos),
                missing,
                failed,
                selected: self.selection.contains(pos),
                current: self.selection.current() == Some(pos),
                back,
                rotation: rotation_badge(record.rotate).into(),
                warning,
            });
        }
        tiles
    }

    /// The selection line above the grid.
    pub fn selection_text(&self) -> String {
        match self.selection.len() {
            0 => String::new(),
            1 => "1 selected".into(),
            n => format!("{n} selected"),
        }
    }

    /// "Restore" if every selected item is excluded, else "Exclude".
    pub fn exclude_label(&self) -> &'static str {
        let sel = self.selection.selected();
        if !sel.is_empty()
            && sel.iter().all(|&p| self.arrangement.get(p).is_some_and(|e| e.record.excluded))
        {
            "Restore"
        } else {
            "Exclude"
        }
    }

    /// The details panel: a title and lines for the current item.
    pub fn details(&self) -> (String, Vec<DetailRow>) {
        let row = |label: &str, value: String, warning: bool| DetailRow {
            label: label.into(),
            value: value.into(),
            warning,
            error: false,
        };
        let Some(pos) = self.selection.current() else {
            return ("Nothing selected".into(), Vec::new());
        };
        let Some(entry) = self.arrangement.get(pos) else { return (String::new(), Vec::new()) };
        let numbers = self.checked.sequence_numbers();
        let seq = numbers.get(pos).copied().flatten();
        let title = match (self.selection.len(), seq) {
            (n, _) if n > 1 => format!("{n} photos selected; this one is at position {}", pos + 1),
            (_, Some(n)) => format!("Photo {n:04}"),
            (_, None) => "Excluded photo".into(),
        };
        let mut rows = Vec::new();
        // Its problems first, so they are seen.
        for issue in self.checked.issues_of(pos) {
            let error = issue.severity() == Severity::Error;
            rows.push(DetailRow {
                label: if error { "Error" } else { "Warning" }.into(),
                value: issue.to_string().into(),
                warning: !error,
                error,
            });
        }
        let decision = self.checked.decisions.get(pos).copied().flatten();
        let has_existing = self.existing_date(pos).is_some();
        if let Some(date) = self.checked.dating.items.get(pos).and_then(|i| i.date) {
            let full = date.when.strftime("%Y-%m-%d %H:%M:%S").to_string();
            let value = if date.precision == Precision::Exact {
                full
            } else {
                format!("{} (written as {full})", date.date_text())
            };
            let kept = has_existing && decision == Some(ExistingDateDecision::Keep);
            rows.push(row(
                "New date",
                if kept {
                    format!("{value}, for the file name only: the existing date is kept")
                } else {
                    value
                },
                false,
            ));
        }
        for d in self.checked.names.items.get(pos).into_iter().flatten() {
            rows.push(row("Archived as", d.name.clone(), false));
        }
        if entry.presence == Presence::Missing {
            rows.push(row(
                "",
                format!(
                    "{} is missing from the folder. The photo keeps its place and settings, and comes back when the file reappears.",
                    entry.record.key()
                ),
                true,
            ));
        }
        if let Some(item) = self.item(pos) {
            for (label, file) in
                [("Front", &item.front), ("Enhanced copy", &item.enhanced), ("Back", &item.back)]
            {
                if let Some(f) = file {
                    rows.push(row(label, f.name.clone(), false));
                }
            }
            if self.loaded.sources.len() > 1 {
                let folder = self.folder_of(pos);
                rows.push(row(
                    "Scan folder",
                    crate::moving::folder_label(&folder).to_string(),
                    false,
                ));
            }
            let main = self.metadata(pos, &item.main_file().name);
            let date = main.and_then(|m| m.existing_date());
            rows.push(row(
                "Existing date",
                match date {
                    None => "none".into(),
                    Some(d) => {
                        let whose = if entry.record.existing_date.is_some() {
                            "this photo's choice"
                        } else {
                            "the event's choice"
                        };
                        format!("{d}: {} ({whose})", decision_label(decision))
                    }
                },
                false,
            ));
            if let Some(o) = main.and_then(|m| m.orientation_label()) {
                rows.push(row("Orientation in the file", o.to_string(), false));
            }
            for w in &item.warnings {
                rows.push(row("Warning", w.to_string(), true));
            }
            if item.main_file().name.to_ascii_lowercase().ends_with(".png")
                && !entry.record.rotate.is_none()
            {
                rows.push(row(
                    "Warning",
                    "Some viewers ignore the rotation of PNG files.".into(),
                    true,
                ));
            }
        }
        if !entry.record.rotate.is_none() {
            rows.push(row("Rotation", entry.record.rotate.to_string(), false));
        }
        if !entry.record.rotate_back.is_none() {
            rows.push(row("Back rotation", entry.record.rotate_back.to_string(), false));
        }
        if entry.record.excluded {
            rows.push(row(
                "",
                "Excluded: it gets no number and will not be archived.".into(),
                false,
            ));
        } else if !self.checked.included(pos) {
            rows.push(row(
                "",
                "Left out because its existing date is set to Exclude: it gets no number and will not be archived.".into(),
                false,
            ));
        }
        (title, rows)
    }

    /// The roles the item at `pos` has, front first.
    pub fn roles(&self, pos: usize) -> Vec<u8> {
        let Some(item) = self.item(pos) else { return Vec::new() };
        [(ROLE_FRONT, &item.front), (ROLE_ENHANCED, &item.enhanced), (ROLE_BACK, &item.back)]
            .into_iter()
            .filter_map(|(r, f)| f.as_ref().map(|_| r))
            .collect()
    }

    fn preview_job(&self, pos: usize, role: u8, max: (u32, u32)) -> Option<PreviewJob> {
        let item = self.item(pos)?;
        let entry = self.arrangement.get(pos)?;
        let file = match role {
            ROLE_FRONT => item.front.as_ref(),
            ROLE_ENHANCED => item.enhanced.as_ref(),
            _ => item.back.as_ref(),
        }?;
        Some(PreviewJob {
            key: entry.record.key(),
            role,
            path: self.path_of(pos, &file.name)?,
            orientation: self.metadata(pos, &file.name).and_then(|m| m.orientation),
            rotation: if role == ROLE_BACK {
                entry.record.rotate_back
            } else {
                entry.record.rotate
            },
            max_width: max.0,
            max_height: max.1,
        })
    }

    fn preview_key(job: &PreviewJob) -> PreviewKey {
        PreviewKey { key: job.key.clone(), role: job.role, rotation: job.rotation }
    }

    /// Jobs for the shown preview and its neighbours that are not in memory yet.
    pub fn preview_jobs(&self, max: (u32, u32)) -> Vec<PreviewJob> {
        let Some(p) = &self.preview else { return Vec::new() };
        let mut jobs: Vec<PreviewJob> = self.preview_job(p.pos, p.role, max).into_iter().collect();
        for pos in [p.pos + 1, p.pos.wrapping_sub(1)] {
            if let Some(first) = self.roles(pos).first()
                && let Some(job) = self.preview_job(pos, *first, max)
            {
                jobs.push(job);
            }
        }
        jobs.retain(|j| !self.previews.iter().any(|(k, ..)| *k == Self::preview_key(j)));
        jobs
    }

    pub fn preview_done(&mut self, job: &PreviewJob, image: Result<RgbImage, String>) {
        let (image, message) = match image {
            Ok(rgb) => (Some(to_image(&rgb)), String::new()),
            Err(e) => (None, format!("This file cannot be shown: {e}")),
        };
        let key = Self::preview_key(job);
        self.previews.retain(|(k, ..)| *k != key);
        self.previews.push((key, image, message));
        if self.previews.len() > PREVIEWS_KEPT {
            self.previews.remove(0);
        }
    }

    /// What the preview shows now: the image (if ready), a caption and a message.
    pub fn preview_view(&self, max: (u32, u32)) -> (Option<Image>, String, String) {
        let Some(p) = &self.preview else { return (None, String::new(), String::new()) };
        let numbers = self.checked.sequence_numbers();
        let label = numbers
            .get(p.pos)
            .copied()
            .flatten()
            .map_or_else(|| "Excluded".to_string(), |n| format!("{n:04}"));
        let Some(job) = self.preview_job(p.pos, p.role, max) else {
            let file = self.key(p.pos).unwrap_or_default();
            return (
                None,
                format!("{label} · {file}"),
                format!("{file} is missing from the folder."),
            );
        };
        let role = match p.role {
            ROLE_FRONT => "front",
            ROLE_ENHANCED => "enhanced copy",
            _ => "back",
        };
        let roles = self.roles(p.pos);
        let mut keys = Vec::new();
        if roles.contains(&ROLE_BACK) {
            keys.push(if p.role == ROLE_BACK { "B front" } else { "B back" });
        }
        if roles.contains(&ROLE_ENHANCED) {
            keys.push(if p.role == ROLE_ENHANCED { "E original" } else { "E enhanced" });
        }
        keys.push("← → photos · R rotate · Esc close");
        let name =
            job.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let caption = format!("{label} · {role} · {name}    {}", keys.join(" · "));
        match self.previews.iter().find(|(k, ..)| *k == Self::preview_key(&job)) {
            Some((_, image, message)) => (image.clone(), caption, message.clone()),
            None => (None, caption, "Loading…".into()),
        }
    }
}

fn rotation_badge(r: Rotation) -> &'static str {
    match r.quarter_turns() {
        1 => "90° R",
        2 => "180°",
        3 => "90° L",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_the_width() {
        assert_eq!(columns_for(0.0), 1);
        assert_eq!(columns_for(2.0 * GRID_PADDING + TILE_WIDTH), 1);
        assert_eq!(columns_for(2.0 * GRID_PADDING + PITCH_X + TILE_WIDTH), 2);
        assert_eq!(columns_for(2.0 * GRID_PADDING + PITCH_X + TILE_WIDTH - 1.0), 1);
    }

    #[test]
    fn the_event_fields_and_date_settings_are_saved_back() {
        use rgscan_core::dates::{Precision, parse_date};
        use rgscan_files::scan::EventFolder;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.jpg"), b"x").unwrap();
        let folder = EventFolder { name: "2009-06 Trip".into(), path: dir.path().to_path_buf() };
        let loaded =
            crate::event_loader::load_event(&folder, true, |_| Err("no ExifTool".into())).unwrap();
        let reconciled = reconcile_loaded(&loaded, true, &[]);
        let info = EventInfo { name: "Trip up north".into(), ..EventInfo::default() };
        let mut dating = DatingFields::suggested(&loaded.suggestion, Default::default());
        assert_eq!(dating.precision, Precision::Month);
        dating.start = Some(parse_date("2009-07").unwrap());
        let link = ProjectLink { can_update: true, ..ProjectLink::default() };
        let rules = Rules::from_settings(&rgscan_core::settings::Settings::default());
        let mut view =
            EventView::new(loaded, reconciled, link, info.clone(), dating.clone(), rules, 1);
        assert_eq!(view.checked.names.folder, "2009-07 Trip up north");
        assert_eq!(view.checked.names.items[0][0].name, "2009-07 Trip up north 0001.jpg");
        let p = view.project_file();
        assert_eq!(p.schema_version, PROJECT_SCHEMA_VERSION);
        assert_eq!((p.event, p.dating.as_ref()), (Some(info), Some(&dating)));
        // An undone date change is saved as undone.
        view.arrangement.set_dating(|d| d.precision = Precision::Year);
        assert_eq!(view.project_file().dating.unwrap().precision, Precision::Year);
        view.arrangement.undo();
        assert_eq!(view.project_file().dating, Some(dating));

        // Version 4: the home folder and its fingerprint, and what the project records about
        // photos moved in or out, are saved back as they were loaded.
        let p = view.project_file();
        assert_eq!(p.home.as_deref(), Some("2009-06 Trip"));
        assert_eq!(p.sources.len(), 1);
        assert_eq!(p.sources[0].folder, "2009-06 Trip");
        assert_eq!(p.sources[0].fingerprint[0].name, "a.jpg");
        let mut loaded = p.clone();
        loaded.taken = vec!["b.jpg".into()];
        loaded.moving = Some(Moving { from: "other-1".into(), items: Vec::new() });
        loaded
            .sources
            .push(SourceFolder { folder: "2009-07 Other".into(), fingerprint: Vec::new() });
        view.membership = Membership::of(&loaded);
        let saved = view.project_file();
        assert_eq!((&saved.taken, &saved.moving), (&loaded.taken, &loaded.moving));
        assert_eq!(saved.sources, loaded.sources);
    }

    /// ROADMAP Phase 3: the preview matches the spec for every precision.
    #[test]
    fn the_preview_table_shows_every_precision() {
        use crate::preview_table::Status;
        use rgscan_core::dates::{parse_date, parse_time};
        use rgscan_files::scan::EventFolder;
        let dir = tempfile::tempdir().unwrap();
        for name in ["FastFoto_0001.jpg", "FastFoto_0001_b.jpg", "FastFoto_0002.jpg"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let folder = EventFolder { name: "2009-06 Trip".into(), path: dir.path().to_path_buf() };
        let loaded =
            crate::event_loader::load_event(&folder, true, |_| Err("no ExifTool".into())).unwrap();
        let reconciled = reconcile_loaded(&loaded, true, &[]);
        let info = EventInfo { name: "Trip".into(), ..EventInfo::default() };
        let link = ProjectLink { can_update: true, ..ProjectLink::default() };
        let rules = Rules::from_settings(&rgscan_core::settings::Settings::default());
        let mut view =
            EventView::new(loaded, reconciled, link, info, DatingFields::default(), rules, 1);
        let cases = [
            (
                Precision::Exact,
                Some("2009-06-14"),
                "2009-06-14 14:30:00",
                "2009-06-14 14:31:00",
                "2009-06-14",
            ),
            (
                Precision::Day,
                Some("2009-06-14"),
                "2009-06-14 12:00:00",
                "2009-06-14 12:01:00",
                "2009-06-14",
            ),
            (
                Precision::Month,
                Some("2009-06"),
                "2009-06 (2009-06-01 12:00:00)",
                "2009-06 (2009-06-01 12:01:00)",
                "2009-06",
            ),
            (
                Precision::Year,
                Some("2009"),
                "2009 (2009-01-01 12:00:00)",
                "2009 (2009-01-01 12:01:00)",
                "2009",
            ),
            (Precision::Unknown, None, "Undated", "Undated", "Undated"),
        ];
        for (precision, start, first, second, date) in cases {
            view.arrangement.set_dating(|d| {
                d.precision = precision;
                d.start = start.map(|s| parse_date(s).unwrap());
                d.start_time = Some(parse_time("14:30").unwrap());
            });
            view.recalculate();
            let rows = view.table_rows();
            assert_eq!(rows.len(), 2, "{precision:?}");
            assert_eq!((rows[0].new_date.as_str(), rows[1].new_date.as_str()), (first, second));
            assert_eq!(rows[0].sources, ["FastFoto_0001.jpg", "FastFoto_0001_b.jpg"]);
            assert_eq!(
                rows[0].destinations,
                [format!("{date} Trip 0001.jpg"), format!("{date} Trip 0001_back.jpg")],
                "{precision:?}"
            );
            assert_eq!(rows[1].destinations, [format!("{date} Trip 0002.jpg")]);
            assert_eq!((rows[0].status, rows[0].seq), (Status::Ready, Some(1)), "{precision:?}");
            assert_eq!(view.issue_counts(), (0, 0), "{precision:?}: {:?}", view.checked.issues);
        }
        // An archive that cannot be read is an error for the event (the maintainer's decision,
        // 2026-12-03), counted in the status bar; reading it again once it is back clears it.
        view.rules.archive_root = "X:/Archive".into();
        view.recalculate();
        let wanted = view.archive_wanted().unwrap();
        let unreadable = ArchiveState {
            unreadable: Some("the archive root X:/Archive was not found".into()),
            ..ArchiveState::default()
        };
        assert!(view.archive_read(wanted.clone(), unreadable));
        assert_eq!(view.issue_counts(), (1, 0));
        assert_eq!(
            view.checked.event_issues().next().unwrap().to_string(),
            "Archive folder can't be read: the archive root X:/Archive was not found."
        );
        assert!(view.archive_read(wanted, ArchiveState::default()));
        assert_eq!(view.issue_counts(), (0, 0));
        // An excluded photo has no number, date or names, and the next one closes up.
        view.arrangement.toggle_excluded(&std::collections::BTreeSet::from([0]));
        view.recalculate();
        let rows = view.table_rows();
        assert_eq!(
            (rows[0].status, rows[0].seq, rows[0].new_date.as_str()),
            (Status::Excluded, None, "")
        );
        assert!(rows[0].destinations.is_empty());
        assert_eq!(rows[1].seq, Some(1));
    }
}

#[cfg(test)]
mod exported_tests {
    use super::*;
    use rgscan_core::dates::parse_date;
    use rgscan_core::validate::Issue;
    use rgscan_files::archive::read_archive_folder;
    use rgscan_files::scan::EventFolder;

    /// Reads the archive as the window does, for what the view wants now.
    fn read(view: &mut EventView) {
        let q = view.archive_wanted().unwrap();
        let root = std::path::Path::new(&q.root);
        let state = read_archive_folder(root, &q.folder, q.previous.as_deref());
        view.archive_read(q, state);
    }

    /// The maintainer's decision (2026-12-05, SPECIFICATION §10.3): an exported event's own
    /// archive folder is not a conflict.
    #[test]
    fn an_exported_event_is_shown_as_exported() {
        let scans = tempfile::tempdir().unwrap();
        for name in ["FastFoto_0001.jpg", "FastFoto_0002.jpg"] {
            std::fs::write(scans.path().join(name), b"x").unwrap();
        }
        let archive = tempfile::tempdir().unwrap();
        let folder = EventFolder { name: "2009-06 Trip".into(), path: scans.path().into() };
        let loaded =
            crate::event_loader::load_event(&folder, true, |_| Err("no ExifTool".into())).unwrap();
        let reconciled = reconcile_loaded(&loaded, true, &[]);
        let info = EventInfo { name: "Trip".into(), ..EventInfo::default() };
        let dating = DatingFields {
            precision: rgscan_core::dates::Precision::Month,
            start: Some(parse_date("2009-06").unwrap()),
            ..DatingFields::default()
        };
        let link = ProjectLink { can_update: true, ..ProjectLink::default() };
        let mut rules = Rules::from_settings(&rgscan_core::settings::Settings::default());
        rules.archive_root = archive.path().to_string_lossy().into_owned();
        let mut view = EventView::new(loaded, reconciled, link, info, dating, rules, 1);

        // The export, as it leaves the archive.
        let plan = view.current_plan();
        let exported = archive.path().join(&plan.folder);
        std::fs::create_dir(&exported).unwrap();
        for f in &plan.files {
            std::fs::write(exported.join(&f.final_name), b"exported").unwrap();
        }
        read(&mut view);
        assert_eq!(view.standing, None, "not exported by RGScan");
        assert_eq!(view.issue_counts(), (3, 0), "the folder and both files are conflicts");

        view.export = Some(ExportRecord {
            folder: plan.folder.clone(),
            plan_fingerprint: plan.fingerprint.clone(),
            log: "log.jsonl".into(),
            started: "2026-12-04T10:00:00+10:00".into(),
            finished: Some("2026-12-04T10:01:00+10:00".into()),
            complete: true,
            files: 2,
            folder_pending: false,
        });
        view.recalculate();
        assert_eq!(view.standing, Some(Standing::Exported), "taken to be there until read");
        read(&mut view);
        // 1. Exported, unchanged, folder there: no conflicts.
        assert_eq!(view.standing, Some(Standing::Exported));
        assert_eq!(view.issue_counts(), (0, 0));

        // Another program writing to the exported files changes nothing: they aren't checked.
        std::fs::write(exported.join(&plan.files[0].final_name), b"tags added later").unwrap();
        view.archive_requested = None;
        read(&mut view);
        assert_eq!(view.standing, Some(Standing::Exported));

        // 2. Changed since export, same folder name: one error in place of the conflicts.
        view.arrangement.toggle_excluded(&std::collections::BTreeSet::from([1]));
        view.recalculate();
        assert_eq!(view.standing, Some(Standing::ChangedSinceExport));
        assert_eq!(view.checked.issues, [Issue::ChangedSinceExport]);

        // Changed to another folder name: the old folder still blocks export.
        view.arrangement.undo();
        view.info.name = "Trip north".into();
        view.recalculate();
        read(&mut view);
        assert_ne!(view.checked.names.folder, plan.folder);
        assert_eq!(view.standing, Some(Standing::ChangedSinceExport));
        assert_eq!(view.checked.issues, [Issue::ChangedSinceExport]);

        // 3. The archive folder is gone: it can be exported again, with the usual checks.
        std::fs::remove_dir_all(&exported).unwrap();
        view.archive_requested = None;
        read(&mut view);
        assert_eq!(view.standing, Some(Standing::FolderNotFound));
        assert_eq!(view.issue_counts(), (0, 0));
        view.info.name = "Trip".into();
        view.recalculate();
        read(&mut view);
        assert_eq!(view.standing, Some(Standing::FolderNotFound), "unchanged, but gone");
        assert_eq!(view.issue_counts(), (0, 0));
    }
}

/// ROADMAP Phase 5b: events with photos from several scan folders.
#[cfg(test)]
mod several_folders_tests {
    use super::*;
    use crate::event_loader::{load_sources, sources_to_load};
    use rgscan_core::dates::parse_date;
    use rgscan_core::membership::{finish_move, move_items};
    use rgscan_core::validate::blocks_export;
    use rgscan_files::scan::EventFolder;
    use std::path::Path;

    const TRIP: &str = "2009-06 Trip";
    const BEACH: &str = "2009-07 Beach";

    fn at(folder: &str, file: &str) -> ItemRef {
        ItemRef { folder: folder.into(), file: file.into() }
    }

    /// The home event of `folder` with these items, as saved.
    fn home(id: &str, folder: &str, files: &[&str]) -> ProjectFile {
        let mut p = ProjectFile::for_folder(id, folder);
        p.items = files.iter().map(|f| ItemRecord::new(*f)).collect();
        p
    }

    /// Opens the home event of `folder` as the window does, with `all` as the project files
    /// on disk and `this` as its own project (if it has one yet).
    fn open(
        root: &Path,
        folder: &str,
        this: Option<&ProjectFile>,
        all: &[&ProjectFile],
    ) -> EventView {
        let event = EventFolder { name: folder.into(), path: root.join(folder) };
        let sources = sources_to_load(&event, this, Some(root));
        let loaded = load_sources(&sources, true, |_| Err("no ExifTool".into())).unwrap();
        let saved = this.map_or(&[][..], |p| &p.items);
        let reconciled = reconcile_loaded(&loaded, true, saved);
        let info = EventInfo { name: folder[8..].into(), ..EventInfo::default() };
        let dating = DatingFields {
            precision: rgscan_core::dates::Precision::Month,
            start: Some(parse_date(&folder[..7]).unwrap()),
            ..DatingFields::default()
        };
        let link = ProjectLink {
            id: this.map(|p| p.id.clone()),
            can_update: true,
            ..ProjectLink::default()
        };
        let rules = Rules::from_settings(&rgscan_core::settings::Settings::default());
        let mut view = EventView::new(loaded, reconciled, link, info, dating, rules, 1);
        if let Some(p) = this {
            view.membership = Membership::of(p);
        }
        view.claims = claims_for(all, this, folder);
        view.recalculate();
        view
    }

    fn keys(view: &EventView) -> Vec<String> {
        (0..view.len()).map(|p| view.key(p).unwrap()).collect()
    }

    /// Two scan folders whose files have the same names and different contents.
    fn library() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (folder, files) in [(TRIP, 3), (BEACH, 2)] {
            let path = dir.path().join(folder);
            std::fs::create_dir(&path).unwrap();
            for n in 1..=files {
                let name = format!("FastFoto_{n:04}.jpg");
                std::fs::write(path.join(&name), format!("{folder} {name}")).unwrap();
            }
        }
        dir
    }

    #[test]
    fn an_event_shows_photos_from_two_folders() {
        let dir = library();
        let root = dir.path();
        let mut trip =
            home("trip", TRIP, &["FastFoto_0001.jpg", "FastFoto_0002.jpg", "FastFoto_0003.jpg"]);
        let mut beach = home("beach", BEACH, &["FastFoto_0001.jpg", "FastFoto_0002.jpg"]);
        beach.items[0].rotate = Rotation::from_quarter_turns(1);
        move_items(&mut beach, &mut trip, &[at(BEACH, "FastFoto_0001.jpg")]).unwrap();
        finish_move(&mut trip);

        // The trip has its own three photos and the beach's first, with its rotation; the
        // same file name from both folders is told apart by its folder.
        let mut view = open(root, TRIP, Some(&trip), &[&trip, &beach]);
        assert_eq!(
            keys(&view),
            [
                "FastFoto_0001.jpg",
                "FastFoto_0002.jpg",
                "FastFoto_0003.jpg",
                "2009-07 Beach/FastFoto_0001.jpg"
            ]
        );
        assert_eq!(view.issue_counts(), (0, 0), "{:?}", view.checked.issues);
        assert_eq!(view.arrangement.get(3).unwrap().record.rotate.degrees(), 90);
        assert_eq!(view.folder_of(3), BEACH);
        let rows = view.table_rows();
        assert_eq!(rows[3].sources, ["2009-07 Beach/FastFoto_0001.jpg"]);
        assert_eq!(rows[0].sources, ["FastFoto_0001.jpg"]);
        view.selection.select_only(3);
        let (_, details) = view.details();
        assert!(details.iter().any(|r| r.label == "Scan folder" && r.value == BEACH));
        // Each photo's file is read from its own folder.
        let jobs = view.thumb_jobs();
        assert_eq!(jobs.len(), 4);
        assert_eq!(jobs[3].path, root.join(BEACH).join("FastFoto_0001.jpg"));
        assert_eq!(jobs[0].path, root.join(TRIP).join("FastFoto_0001.jpg"));
        assert_ne!(jobs[3].key, jobs[0].key);
        // The export plan says where each file comes from.
        let plan = view.current_plan();
        let sources: Vec<(&str, &str)> =
            plan.files.iter().map(|f| (f.source_folder.as_str(), f.source.as_str())).collect();
        assert_eq!(
            sources,
            [
                (TRIP, "FastFoto_0001.jpg"),
                (TRIP, "FastFoto_0002.jpg"),
                (TRIP, "FastFoto_0003.jpg"),
                (BEACH, "FastFoto_0001.jpg")
            ]
        );
        assert_eq!(plan.files[3].final_name, "2009-06 Trip 0004.jpg");
        let dc_source = |i: usize| {
            plan.files[i].tags.iter().find(|t| t.tag == "XMP-dc:Source").unwrap().value.clone()
        };
        assert_eq!(dc_source(3), "2009-07 Beach/FastFoto_0001.jpg");
        assert_eq!(dc_source(0), "2009-06 Trip/FastFoto_0001.jpg");
        // Saved back as it was, with each folder's files now.
        let saved = view.project_file();
        assert_eq!(saved.items, trip.items);
        assert_eq!(saved.home.as_deref(), Some(TRIP));
        let folders: Vec<_> = saved.sources.iter().map(|s| s.folder.as_str()).collect();
        assert_eq!(folders, [TRIP, BEACH]);
        assert_eq!(saved.sources[0].fingerprint.len(), 3);
        assert_eq!(saved.sources[1].fingerprint.len(), 2, "the whole folder");

        // The beach no longer shows the photo it gave away, and doesn't take it back as new.
        let view = open(root, BEACH, Some(&beach), &[&trip, &beach]);
        assert_eq!(keys(&view), ["FastFoto_0002.jpg"]);
        assert_eq!(view.loaded.sources.len(), 1);
        assert_eq!(view.project_file().taken, ["FastFoto_0001.jpg"]);

        // A new scan in the beach folder goes to the beach (its home event), not the trip.
        std::fs::write(root.join(BEACH).join("FastFoto_0003.jpg"), b"new").unwrap();
        let view = open(root, BEACH, Some(&beach), &[&trip, &beach]);
        assert_eq!(keys(&view), ["FastFoto_0002.jpg", "FastFoto_0003.jpg"]);
        let view = open(root, TRIP, Some(&trip), &[&trip, &beach]);
        assert_eq!(view.len(), 4);

        // A moved-in photo whose file has gone is kept as missing, in its place.
        std::fs::remove_file(root.join(BEACH).join("FastFoto_0001.jpg")).unwrap();
        let view = open(root, TRIP, Some(&trip), &[&trip, &beach]);
        assert_eq!(view.len(), 4);
        assert_eq!(view.arrangement.get(3).unwrap().presence, Presence::Missing);
        assert_eq!(view.table_rows()[3].sources, ["2009-07 Beach/FastFoto_0001.jpg (missing)"]);
        assert!(blocks_export(&view.checked.issues), "a missing included photo is an error");

        // So is the moved-in photo's whole folder: the event still opens.
        std::fs::remove_dir_all(root.join(BEACH)).unwrap();
        let view = open(root, TRIP, Some(&trip), &[&trip, &beach]);
        assert_eq!(view.len(), 4);
        assert!(view.loaded.sources[1].problem.is_some());
        let saved = view.project_file();
        assert_eq!(saved.sources[1].fingerprint.len(), 0, "never read: kept as saved");
    }

    /// A photo in two events (a project file copied by hand, say) is an error in each and
    /// blocks their export; photos moved out of a folder's event that no event has are a
    /// warning there.
    #[test]
    fn a_photo_claimed_twice_blocks_export() {
        let dir = library();
        let root = dir.path();
        let mut trip =
            home("trip", TRIP, &["FastFoto_0001.jpg", "FastFoto_0002.jpg", "FastFoto_0003.jpg"]);
        trip.event = Some(EventInfo { name: "Trip up north".into(), ..EventInfo::default() });
        let mut copy = home("copy", TRIP, &[]);
        copy.home = None;
        copy.items =
            vec![ItemRecord { folder: Some(TRIP.into()), ..ItemRecord::new("FastFoto_0002.jpg") }];
        copy.event = Some(EventInfo { name: "Copied".into(), ..EventInfo::default() });
        let all = [&trip, &copy];

        let view = open(root, TRIP, Some(&trip), &all);
        let issue = Issue::AlsoInEvents { item: 1, events: vec!["Copied".into()] };
        assert_eq!(view.checked.issues_of(1).collect::<Vec<_>>(), [&issue]);
        assert_eq!(
            issue.to_string(),
            "This photo is also in \"Copied\". A photo can be in only one event: move it out of one of them before exporting."
        );
        assert_eq!(view.issue_counts(), (1, 0));
        assert!(blocks_export(&view.checked.issues));
        // The same from the other side, and for a folder with no project yet.
        let claims = claims_for(&all, Some(&copy), BEACH);
        assert_eq!(claims.also_in["2009-06 Trip/FastFoto_0002.jpg"], ["Trip up north"]);
        let view = open(root, TRIP, None, &[&copy]);
        assert_eq!(view.issue_counts(), (1, 0));
        assert_eq!(view.checked.issues_of(1).collect::<Vec<_>>(), [&issue]);

        // Moved out, then the event that had them was deleted: they are in no event.
        let mut trip_after = trip.clone();
        let mut gone = home("gone", BEACH, &[]);
        gone.home = None;
        let moved = [at(TRIP, "FastFoto_0003.jpg"), at(TRIP, "FastFoto_0001.jpg")];
        move_items(&mut trip_after, &mut gone, &moved).unwrap();
        let view = open(root, TRIP, Some(&trip_after), &[&trip_after]);
        assert_eq!(keys(&view), ["FastFoto_0002.jpg"]);
        let files = vec!["FastFoto_0001.jpg".to_string(), "FastFoto_0003.jpg".to_string()];
        let issue = Issue::InNoEvent { files };
        assert_eq!(view.checked.event_issues().collect::<Vec<_>>(), [&issue]);
        assert_eq!(view.issue_counts(), (0, 1), "a warning: this event can still be exported");
        assert_eq!(
            issue.to_string(),
            "2 photos moved out of this folder's event are in no event now, so they would never be archived: FastFoto_0001.jpg, FastFoto_0003.jpg."
        );
    }

    /// A folder renamed only by changing its letter case (Windows and macOS ignore case):
    /// the project is still its project, and is saved with the new name.
    #[test]
    fn a_folder_renamed_only_by_case_keeps_its_project() {
        if !CASE_INSENSITIVE {
            return;
        }
        let dir = library();
        let root = dir.path();
        let mut trip =
            home("trip", TRIP, &["FastFoto_0001.jpg", "FastFoto_0002.jpg", "FastFoto_0003.jpg"]);
        let mut beach = home("beach", BEACH, &["FastFoto_0001.jpg", "FastFoto_0002.jpg"]);
        move_items(&mut beach, &mut trip, &[at(BEACH, "FastFoto_0002.jpg")]).unwrap();
        finish_move(&mut trip);
        // Renamed by case (made afresh: RGScan's source checks allow no `fs::rename`).
        std::fs::remove_dir_all(root.join(BEACH)).unwrap();
        std::fs::create_dir(root.join("2009-07 BEACH")).unwrap();
        for name in ["FastFoto_0001.jpg", "FastFoto_0002.jpg"] {
            std::fs::write(root.join("2009-07 BEACH").join(name), name).unwrap();
        }
        let view = open(root, "2009-07 BEACH", Some(&beach), &[&trip, &beach]);
        assert_eq!(keys(&view), ["FastFoto_0001.jpg"]);
        assert_eq!(view.issue_counts(), (0, 0), "{:?}", view.checked.issues);
        assert_eq!(view.project_file().home.as_deref(), Some("2009-07 BEACH"));
        let view = open(root, TRIP, Some(&trip), &[&trip, &beach]);
        assert_eq!(view.len(), 4);
        assert_eq!(view.issue_counts(), (0, 0), "{:?}", view.checked.issues);
    }
}

/// ROADMAP Phase 5d: an event with a photo moved out of the loose scans in the scans root.
#[cfg(test)]
mod loose_tests {
    use super::*;
    use crate::event_loader::{load_sources, sources_to_load};
    use rgscan_files::scan::EventFolder;

    #[test]
    fn an_event_shows_and_exports_a_loose_scan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("2009-06 Trip")).unwrap();
        std::fs::write(root.join("2009-06 Trip").join("FastFoto_0001.jpg"), b"trip").unwrap();
        std::fs::write(root.join("FastFoto_0101.jpg"), b"loose").unwrap();
        std::fs::write(root.join("FastFoto_0102.jpg"), b"loose, not moved").unwrap();
        let mut trip = ProjectFile::for_folder("trip", "2009-06 Trip");
        trip.items = vec![
            ItemRecord::new("FastFoto_0001.jpg"),
            ItemRecord { folder: Some(String::new()), ..ItemRecord::new("FastFoto_0101.jpg") },
        ];
        trip.sources.push(SourceFolder::default());
        let event = EventFolder { name: "2009-06 Trip".into(), path: root.join("2009-06 Trip") };
        let sources = sources_to_load(&event, Some(&trip), Some(root));
        assert_eq!(sources[1].folder.path, root, "the scans root itself");
        let loaded = load_sources(&sources, true, |_| Err("no ExifTool".into())).unwrap();
        let reconciled = reconcile_loaded(&loaded, true, &trip.items);
        let info = EventInfo { name: "Trip".into(), ..EventInfo::default() };
        let rules = Rules::from_settings(&rgscan_core::settings::Settings::default());
        let link = ProjectLink { can_update: true, ..ProjectLink::default() };
        let mut view =
            EventView::new(loaded, reconciled, link, info, DatingFields::default(), rules, 1);
        view.membership = Membership::of(&trip);
        view.recalculate();
        assert_eq!(view.len(), 2, "only the loose scan the event has");
        assert_eq!(view.table_rows()[1].sources, ["Scans root/FastFoto_0101.jpg"]);
        assert_eq!(view.thumb_jobs()[1].path, root.join("FastFoto_0101.jpg"));
        let plan = view.current_plan();
        assert_eq!(plan.files[1].source_folder, "");
        let source = plan.files[1].tags.iter().find(|t| t.tag == "XMP-dc:Source").unwrap();
        assert_eq!(source.value, "FastFoto_0101.jpg");
        assert_eq!(view.project_file().sources[1].folder, "");
    }
}
