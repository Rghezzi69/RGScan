// SPDX-License-Identifier: GPL-3.0-or-later
//! The event panel, the selected photo's anchor and existing-date choice, and the Settings
//! dialog's Phase 3 options (ROADMAP Phase 3c).
//!
//! - Text fields (name, description, keywords, place) change the event as they are typed and
//!   are saved shortly after typing stops ([`TEXT_SAVE_DELAY`]); they are not undo steps (the
//!   text box has its own undo).
//! - Dates, times and the custom interval are checked as they are typed and applied when Enter
//!   is pressed or the field is left, each change being one undo step. What was typed is kept
//!   as a draft for the event or photo it was typed for, so moving to another photo or event
//!   first applies it there, never to the next one.

use std::collections::BTreeSet;
use std::time::Duration;

use rgscan_core::dates::Interval;
use rgscan_core::event_info::{keyword_being_typed, keywords_text, parse_keywords, suggest};
use rgscan_core::naming::Template;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use super::{App, detail_rows, with_app};
use crate::event_panel::{
    CUSTOM_INTERVAL, anchor_at, anchor_from, anchor_problem, change_precision, decision_at,
    decision_index, decision_label, front_versions_at, front_versions_index, interval_choice,
    interval_from, interval_labels, interval_note, precision_at, precision_index, start_from,
    start_problem, start_text, template_check, time_from, time_problem, time_text,
};
use crate::event_view::Rules;
use crate::{DetailRow, EventForm, MainWindow, PhotoForm, SettingsForm};

/// How long after the last key press typed text is saved.
pub const TEXT_SAVE_DELAY: Duration = Duration::from_millis(800);
/// The most suggestions shown under a field.
const SUGGESTIONS: usize = 5;

/// Typed and not applied yet: a date, time or interval of the open event, or a photo's anchor.
#[derive(Debug, Clone, Default)]
pub struct Drafts {
    pub start: Option<String>,
    pub start_time: Option<String>,
    pub interval: Option<String>,
    /// The photo (by its main file) and the typed date and time.
    pub anchor: Option<(String, String, String)>,
}

fn strings(v: Vec<String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

impl App {
    pub(super) fn install_forms(window: &MainWindow) {
        let event = window.global::<EventForm>();
        event.set_interval_labels(strings(interval_labels()));
        event.on_text_edited(|field, text| with_app(move |app| app.event_text(&field, &text)));
        event.on_committed(|field| with_app(move |app| app.event_committed(&field)));
        event.on_chosen(|field, index| with_app(move |app| app.event_chosen(&field, index)));
        event.on_accuracy_toggled(|| with_app(App::accuracy_toggled));
        event.on_suggestion_picked(|field, word| {
            with_app(move |app| app.suggestion_picked(&field, &word))
        });
        let photo = window.global::<PhotoForm>();
        photo.on_anchor_edited(|| with_app(App::anchor_edited));
        photo.on_anchor_committed(|| with_app(App::commit_anchor));
        photo.on_anchor_here(|| with_app(App::anchor_here));
        photo.on_anchor_removed(|| with_app(App::remove_anchor));
        photo.on_existing_chosen(|i| with_app(move |app| app.photo_existing(i)));
        let settings = window.global::<SettingsForm>();
        settings.set_interval_labels(strings(interval_labels()));
        settings.on_edited(|| with_app(|app| app.check_settings_form()));
    }

    /// Fills the event panel from the open event (when it opens).
    pub(super) fn show_event_form(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let f = w.global::<EventForm>();
        let info = &view.info;
        f.set_editable(view.project.can_update && !view.loose);
        f.set_name(info.name.as_str().into());
        f.set_description(info.description.as_str().into());
        f.set_keywords(keywords_text(&info.keywords).into());
        f.set_location(info.place.location.as_str().into());
        f.set_city(info.place.city.as_str().into());
        f.set_state(info.place.state.as_str().into());
        f.set_country(info.place.country.as_str().into());
        f.set_accuracy_note(info.date_accuracy_note);
        f.set_suggest_field("".into());
        f.set_existing_count(view.existing_date_count() as i32);
        self.show_dating_fields();
    }

    /// Shows the event's date settings (after opening, an applied change, undo or redo).
    pub(super) fn show_dating_fields(&self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let f = w.global::<EventForm>();
        let d = view.arrangement.dating();
        f.set_precision(precision_index(d.precision));
        f.set_start_hint(format!("Like {}", d.precision.example()).into());
        f.set_start(start_text(d).into());
        f.set_start_problem(start_problem(&start_text(d), d.precision).into());
        f.set_start_time(time_text(d.start_time).into());
        f.set_start_time_problem("".into());
        let (index, custom) = interval_choice(d.interval);
        f.set_interval(index);
        f.set_interval_custom(custom.as_str().into());
        let (note, problem) = interval_note(index, &custom);
        f.set_interval_note(note.into());
        f.set_interval_problem(problem);
        f.set_existing(decision_index(d.existing_dates));
    }

    /// The event's own problems, and the selected photo's fields. Called by `refresh_grid`.
    pub(super) fn show_checks(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let rows: Vec<DetailRow> = view
            .checked
            .event_issues()
            .map(|i| {
                let error = i.severity() == rgscan_core::validate::Severity::Error;
                DetailRow { label: "".into(), value: i.to_string().into(), warning: !error, error }
            })
            .collect();
        w.global::<EventForm>().set_issues(detail_rows(rows));
        self.show_photo_form();
    }

    fn show_photo_form(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let f = w.global::<PhotoForm>();
        let current = view.selection.current().filter(|&p| p < view.len());
        let Some(pos) = current else {
            f.set_shown(false);
            return;
        };
        let key = view.key(pos).unwrap_or_default().to_string();
        // Moving to another photo applies what was typed for the one before.
        if self.drafts.anchor.as_ref().is_some_and(|(k, ..)| *k != key) {
            self.apply_anchor_draft();
            return;
        }
        let Some(view) = self.view.as_ref() else { return };
        let record = &view.arrangement.get(pos).expect("in range").record;
        let dating = view.arrangement.dating();
        f.set_shown(true);
        f.set_editable(view.project.can_update && !view.loose);
        f.set_anchors_used(dating.precision.uses_anchors());
        f.set_has_anchor(record.anchor.is_some());
        if self.drafts.anchor.is_none() {
            f.set_anchor_date(record.anchor.map(|a| a.date.to_string()).unwrap_or_default().into());
            f.set_anchor_time(time_text(record.anchor.and_then(|a| a.time)).into());
            f.set_anchor_problem("".into());
        }
        f.set_has_existing(view.existing_date(pos).is_some());
        f.set_existing(decision_index(record.existing_date));
        f.set_event_choice(
            format!("The event's choice ({})", decision_label(dating.existing_dates)).into(),
        );
        f.set_selected_count(view.selection.len() as i32);
    }

    /// Something was typed in one of the event's fields.
    fn event_text(&mut self, field: &str, text: &str) {
        if self.exporting() {
            return;
        }
        let Some(w) = self.window.upgrade() else { return };
        let f = w.global::<EventForm>();
        let Some(view) = self.view.as_mut() else { return };
        if !view.project.can_update {
            return;
        }
        let precision = view.arrangement.dating().precision;
        let info = &mut view.info;
        match field {
            "start" => {
                f.set_start_problem(start_problem(text, precision).into());
                self.drafts.start = Some(text.to_string());
                return;
            }
            "start-time" => {
                f.set_start_time_problem(time_problem(text).into());
                self.drafts.start_time = Some(text.to_string());
                return;
            }
            "interval-custom" => {
                let (note, problem) = interval_note(CUSTOM_INTERVAL, text);
                f.set_interval_note(note.into());
                f.set_interval_problem(problem);
                self.drafts.interval = Some(text.to_string());
                return;
            }
            "name" => info.name = text.to_string(),
            "description" => info.description = text.to_string(),
            "keywords" => info.keywords = parse_keywords(text),
            "location" => info.place.location = text.to_string(),
            "city" => info.place.city = text.to_string(),
            "state" => info.place.state = text.to_string(),
            "country" => info.place.country = text.to_string(),
            other => {
                tracing::warn!("unknown event field {other}");
                return;
            }
        }
        // Suggestions: words used in other events, not already among the keywords.
        let v = &view.vocabulary;
        let (list, typed): (&[String], &str) = match field {
            "keywords" => (&v.keywords, keyword_being_typed(text)),
            "location" => (&v.locations, text),
            "city" => (&v.cities, text),
            "state" => (&v.states, text),
            "country" => (&v.countries, text),
            _ => (&[], ""),
        };
        let typed_lower = typed.trim().to_lowercase();
        let suggestions: Vec<String> = suggest(list, typed, SUGGESTIONS + 8)
            .into_iter()
            .filter(|s| {
                field != "keywords"
                    || !view.info.keywords.iter().any(|k| {
                        let k = k.to_lowercase();
                        k == s.to_lowercase() && k != typed_lower
                    })
            })
            .take(SUGGESTIONS)
            .map(str::to_string)
            .collect();
        f.set_suggest_field(if suggestions.is_empty() { "" } else { field }.into());
        f.set_suggestions(strings(suggestions));
        if field == "name" {
            // The name is in every file name.
            view.recalculate();
            self.refresh_grid();
        }
        self.schedule_text_save();
    }

    fn suggestion_picked(&mut self, field: &str, word: &str) {
        let Some(w) = self.window.upgrade() else { return };
        let f = w.global::<EventForm>();
        let current = match field {
            "keywords" => f.get_keywords(),
            "location" => f.get_location(),
            "city" => f.get_city(),
            "state" => f.get_state(),
            "country" => f.get_country(),
            _ => return,
        };
        let text = crate::event_panel::complete(&current, word, field == "keywords");
        match field {
            "keywords" => f.set_keywords(text.as_str().into()),
            "location" => f.set_location(text.as_str().into()),
            "city" => f.set_city(text.as_str().into()),
            "state" => f.set_state(text.as_str().into()),
            _ => f.set_country(text.as_str().into()),
        }
        self.event_text(field, &text);
        f.set_suggest_field("".into());
    }

    fn accuracy_toggled(&mut self) {
        if self.exporting() {
            return;
        }
        let Some(w) = self.window.upgrade() else { return };
        let checked = w.global::<EventForm>().get_accuracy_note();
        let Some(view) = self.view.as_mut() else { return };
        if !view.project.can_update || view.info.date_accuracy_note == checked {
            return;
        }
        view.info.date_accuracy_note = checked;
        self.save_project();
    }

    /// Saves the typed text once typing stops.
    fn schedule_text_save(&mut self) {
        if let Some(w) = self.window.upgrade() {
            w.set_save_state("Not saved yet".into());
        }
        self.text_timer.start(slint::TimerMode::SingleShot, TEXT_SAVE_DELAY, || {
            with_app(App::save_project);
        });
    }

    /// Saves typed text now, and applies typed dates, before the event is closed or another
    /// is opened, or RGScan closes.
    pub(super) fn flush_edits(&mut self) {
        self.apply_anchor_draft();
        for field in ["start", "start-time", "interval-custom"] {
            self.event_committed(field);
        }
        if self.text_timer.running() {
            self.text_timer.stop();
            self.save_project();
        }
        self.drafts = Drafts::default();
    }

    /// Enter was pressed in a date, time or interval field, or the field was left.
    fn event_committed(&mut self, field: &str) {
        let draft = match field {
            "start" => self.drafts.start.take(),
            "start-time" => self.drafts.start_time.take(),
            "interval-custom" => self.drafts.interval.take(),
            _ => None,
        };
        let Some(text) = draft else { return };
        let Some(view) = self.view.as_ref() else { return };
        let precision = view.arrangement.dating().precision;
        match field {
            "start" => {
                if let Some(start) = start_from(&text, precision) {
                    self.edit_dating(|d| d.start = start);
                }
            }
            "start-time" => {
                if let Ok(time) = time_from(&text) {
                    self.edit_dating(|d| d.start_time = time);
                }
            }
            _ => {
                if let Ok(interval) = Interval::parse(&text) {
                    self.edit_dating(|d| d.interval = interval);
                }
            }
        }
    }

    /// A choice in the event panel: the precision, the interval or the existing-date choice.
    fn event_chosen(&mut self, field: &str, index: i32) {
        match field {
            "precision" => {
                if let Some(p) = precision_at(index) {
                    // A start date being typed is applied first, at the old precision.
                    self.event_committed("start");
                    self.edit_dating(|d| change_precision(d, p));
                }
            }
            "interval" if index == CUSTOM_INTERVAL => {
                // Wait for the seconds; start from the interval in use.
                let Some(w) = self.window.upgrade() else { return };
                let Some(view) = self.view.as_ref() else { return };
                let seconds = view.arrangement.dating().interval.seconds().to_string();
                let f = w.global::<EventForm>();
                f.set_interval_custom(seconds.as_str().into());
                let (note, problem) = interval_note(CUSTOM_INTERVAL, &seconds);
                f.set_interval_note(note.into());
                f.set_interval_problem(problem);
            }
            "interval" => {
                if let Ok(i) = interval_from(index, "") {
                    self.drafts.interval = None;
                    self.edit_dating(|d| d.interval = i);
                }
            }
            "existing" => self.edit_dating(|d| d.existing_dates = decision_at(index)),
            other => tracing::warn!("unknown event choice {other}"),
        }
    }

    /// Changes the date settings as one undo step, and shows them as applied.
    fn edit_dating(&mut self, f: impl FnOnce(&mut rgscan_core::dating::DatingFields)) {
        self.edit(|a, _| a.set_dating(f));
        self.show_dating_fields();
    }

    fn anchor_edited(&mut self) {
        let (Some(w), Some(view)) = (self.window.upgrade(), self.view.as_ref()) else { return };
        let f = w.global::<PhotoForm>();
        let Some(key) = view.selection.current().and_then(|p| view.key(p)) else { return };
        let (date, time) = (f.get_anchor_date().to_string(), f.get_anchor_time().to_string());
        f.set_anchor_problem(anchor_problem(&date, &time).into());
        self.drafts.anchor = Some((key.to_string(), date, time));
    }

    fn commit_anchor(&mut self) {
        self.apply_anchor_draft();
    }

    /// Applies a typed anchor to the photo it was typed for, if it can be read.
    fn apply_anchor_draft(&mut self) {
        let Some((key, date, time)) = self.drafts.anchor.take() else { return };
        let Some(pos) = self.view.as_ref().and_then(|v| v.position_of(&key)) else { return };
        match anchor_from(&date, &time) {
            Ok(anchor) => self.edit(|a, _| a.set_anchor(pos, anchor)),
            Err(e) => {
                tracing::debug!("anchor for {key} not applied: {e}");
                self.refresh_grid();
            }
        }
    }

    /// A or "Here": the photo keeps its current calculated date as its own.
    pub(super) fn anchor_here(&mut self) {
        let Some(view) = self.view.as_ref() else { return };
        let Some(pos) = view.selection.current() else { return };
        if !view.arrangement.dating().precision.uses_anchors() {
            return;
        }
        let Some(date) = view.checked.dating.items.get(pos).and_then(|i| i.date) else { return };
        self.drafts.anchor = None;
        let anchor = anchor_at(&date);
        self.edit(|a, _| a.set_anchor(pos, Some(anchor)));
    }

    /// "Remove anchor": the current photo's anchor goes, at any precision (the maintainer's
    /// request, 2026-12-03), and anything typed for it is dropped.
    fn remove_anchor(&mut self) {
        let Some(pos) = self.view.as_ref().and_then(|v| v.selection.current()) else { return };
        self.drafts.anchor = None;
        self.edit(|a, _| a.remove_anchors(&BTreeSet::from([pos])));
        self.refresh_grid();
    }

    /// The existing-date choice for the selected photos that have an existing date.
    fn photo_existing(&mut self, index: i32) {
        let Some(view) = self.view.as_ref() else { return };
        let targets: BTreeSet<usize> = view
            .selection
            .selected()
            .iter()
            .copied()
            .filter(|&p| view.existing_date(p).is_some())
            .collect();
        let decision = decision_at(index);
        self.edit(|a, _| a.set_existing_date(&targets, decision));
    }

    /// Fills the Settings dialog's Phase 3 options.
    pub(super) fn show_settings_form(&self) {
        let Some(w) = self.window.upgrade() else { return };
        let f = w.global::<SettingsForm>();
        let s = &self.settings;
        f.set_default_time(time_text(Some(s.default_time)).into());
        let (index, custom) = interval_choice(s.default_interval);
        f.set_interval(index);
        f.set_interval_custom(custom.into());
        f.set_template(s.template.as_str().into());
        f.set_front_versions(front_versions_index(s.front_versions));
        f.set_creator(s.creator.as_str().into());
        f.set_copyright(s.copyright.as_str().into());
        f.set_file_dates(s.set_file_dates);
        f.set_iptc_iim(s.write_iptc_iim);
        self.check_settings_form();
    }

    /// Checks the options as they are typed.
    pub(super) fn check_settings_form(&self) {
        let Some(w) = self.window.upgrade() else { return };
        let f = w.global::<SettingsForm>();
        let time = f.get_default_time();
        let time_ok = matches!(time_from(&time), Ok(Some(_)));
        f.set_default_time_problem(
            if time_ok {
                String::new()
            } else if time.trim().is_empty() {
                "Enter a time like 12:00.".to_string()
            } else {
                time_problem(&time)
            }
            .into(),
        );
        let (note, interval_bad) = interval_note(f.get_interval(), &f.get_interval_custom());
        f.set_interval_note(note.into());
        f.set_interval_problem(interval_bad);
        let template = template_check(&f.get_template());
        match &template {
            Ok(example) => {
                f.set_template_problem("".into());
                f.set_template_example(example.as_str().into());
            }
            Err(e) => f.set_template_problem(e.as_str().into()),
        }
        f.set_valid(time_ok && !interval_bad && template.is_ok());
    }

    /// Takes the options from the dialog into the settings. Returns true if the dating and
    /// naming rules changed.
    pub(super) fn take_settings_form(&mut self) -> bool {
        let Some(w) = self.window.upgrade() else { return false };
        let f = w.global::<SettingsForm>();
        let s = &mut self.settings;
        let export_before = (s.creator.clone(), s.copyright.clone(), s.set_file_dates);
        let before = (s.default_time, s.template.clone(), s.front_versions, s.write_iptc_iim);
        if let Ok(Some(t)) = time_from(&f.get_default_time()) {
            s.default_time = t;
        }
        if let Ok(i) = interval_from(f.get_interval(), &f.get_interval_custom()) {
            s.default_interval = i;
        }
        let template = f.get_template().trim().to_string();
        if Template::parse(&template).is_ok() {
            s.template = template;
        }
        s.front_versions = front_versions_at(f.get_front_versions());
        s.creator = f.get_creator().trim().to_string();
        s.copyright = f.get_copyright().trim().to_string();
        s.set_file_dates = f.get_file_dates();
        s.write_iptc_iim = f.get_iptc_iim();
        let changed =
            before != (s.default_time, s.template.clone(), s.front_versions, s.write_iptc_iim);
        // The export options change the export plan (and so "changed since export").
        let export_changed =
            export_before != (s.creator.clone(), s.copyright.clone(), s.set_file_dates);
        if (changed || export_changed)
            && let Some(view) = self.view.as_mut()
        {
            view.set_rules(Rules::from_settings(&self.settings));
            self.refresh_grid();
        }
        changed
    }
}
