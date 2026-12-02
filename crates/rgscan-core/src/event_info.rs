// SPDX-License-Identifier: GPL-3.0-or-later
//! An event's descriptive fields (SPECIFICATION §7.1, §9): name, description, keywords, place
//! and the date-accuracy note, and the keywords and place names used in other events, to
//! suggest as the user types (the maintainer's request, 2026-12-02).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::folder_name::FolderSuggestion;

/// Where an event took place. Each part is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub location: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub city: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub country: String,
}

/// The event's text fields. These are not part of undo: the text boxes have their own
/// (the maintainer's decision, 2026-12-02).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventInfo {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    pub place: Place,
    /// Appends "Date accuracy: …" to the description (SPECIFICATION §9). Off by default.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub date_accuracy_note: bool,
}

impl EventInfo {
    /// What the folder name suggests: the event name.
    pub fn suggested(suggestion: &FolderSuggestion) -> Self {
        Self { name: suggestion.name.clone(), ..Self::default() }
    }
}

/// Reads typed keywords, separated by `;` or `,` (the maintainer's decision, 2026-12-02).
/// Spaces around each are trimmed, empty ones dropped, and a repeat (in any case) is dropped.
pub fn parse_keywords(text: &str) -> Vec<String> {
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for k in text.split([';', ',']) {
        let k = k.split_whitespace().collect::<Vec<_>>().join(" ");
        if !k.is_empty() && !seen.contains(&k.to_lowercase()) {
            seen.push(k.to_lowercase());
            out.push(k);
        }
    }
    out
}

/// Keywords as shown in their text box: `Beach; Family; Queensland`.
pub fn keywords_text(keywords: &[String]) -> String {
    keywords.join("; ")
}

/// The keyword being typed: the text after the last `;` or `,`, without leading spaces.
pub fn keyword_being_typed(text: &str) -> &str {
    text.rsplit([';', ',']).next().unwrap_or_default().trim_start()
}

/// Keywords and place names used in events, to suggest as the user types.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vocabulary {
    pub keywords: Vec<String>,
    pub locations: Vec<String>,
    pub cities: Vec<String>,
    pub states: Vec<String>,
    pub countries: Vec<String>,
}

/// The words of one kind, one spelling each (compared without regard to case): the spelling
/// used most often, or the first one met on a tie. Sorted without regard to case.
fn gather<'a>(words: impl Iterator<Item = &'a str>) -> Vec<String> {
    // lower case → (spelling → count), in the order first met.
    let mut found: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for w in words.map(str::trim).filter(|w| !w.is_empty()) {
        let spellings = found.entry(w.to_lowercase()).or_default();
        match spellings.iter_mut().find(|(s, _)| s == w) {
            Some((_, n)) => *n += 1,
            None => spellings.push((w.to_string(), 1)),
        }
    }
    found
        .into_values()
        .map(|spellings| {
            let best = spellings.iter().map(|(_, n)| *n).max().unwrap_or(0);
            spellings.into_iter().find(|(_, n)| *n == best).map(|(s, _)| s).unwrap_or_default()
        })
        .collect()
}

impl Vocabulary {
    /// Gathers the words of these events (the other project files).
    pub fn gather<'a>(events: impl IntoIterator<Item = &'a EventInfo> + Clone) -> Self {
        let all = || events.clone().into_iter();
        Self {
            keywords: gather(all().flat_map(|e| e.keywords.iter().map(String::as_str))),
            locations: gather(all().map(|e| e.place.location.as_str())),
            cities: gather(all().map(|e| e.place.city.as_str())),
            states: gather(all().map(|e| e.place.state.as_str())),
            countries: gather(all().map(|e| e.place.country.as_str())),
        }
    }
}

/// Up to `limit` words that start with what has been typed (without regard to case), other
/// than the word itself. Nothing is suggested before anything is typed.
pub fn suggest<'a>(words: &'a [String], typed: &str, limit: usize) -> Vec<&'a str> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        return Vec::new();
    }
    words
        .iter()
        .filter(|w| {
            let w = w.to_lowercase();
            w.starts_with(&typed) && w != typed
        })
        .take(limit)
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder_name::parse_folder_name;

    #[test]
    fn keywords_are_split_on_semicolons_and_commas() {
        assert_eq!(
            parse_keywords(" Beach; family ,Queensland;; ,  Gold   Coast "),
            ["Beach", "family", "Queensland", "Gold Coast"]
        );
        assert_eq!(parse_keywords("Beach; beach; BEACH"), ["Beach"]);
        assert!(parse_keywords(" ; , ").is_empty());
        assert_eq!(keywords_text(&parse_keywords("a,b")), "a; b");
        assert_eq!(keyword_being_typed("Beach; Fam"), "Fam");
        assert_eq!(keyword_being_typed("Beach,"), "");
        assert_eq!(keyword_being_typed("Qu"), "Qu");
    }

    #[test]
    fn saved_with_only_what_is_filled_in() {
        let info = EventInfo::suggested(&parse_folder_name("2009-06 Queensland Holiday"));
        assert_eq!(info.name, "Queensland Holiday");
        assert_eq!(
            serde_json::to_string(&info).unwrap(),
            r#"{"name":"Queensland Holiday","place":{}}"#
        );
        let full = EventInfo {
            name: "Trip".into(),
            description: "Up the coast".into(),
            keywords: vec!["Beach".into()],
            place: Place { city: "Noosa".into(), ..Place::default() },
            date_accuracy_note: true,
        };
        let text = serde_json::to_string(&full).unwrap();
        assert_eq!(serde_json::from_str::<EventInfo>(&text).unwrap(), full);
        assert_eq!(serde_json::from_str::<EventInfo>("{}").unwrap(), EventInfo::default());
    }

    #[test]
    fn suggestions_from_other_events() {
        let event = |keywords: &[&str], city: &str| EventInfo {
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            place: Place { city: city.into(), country: "Australia".into(), ..Place::default() },
            ..EventInfo::default()
        };
        let events = [
            event(&["Beach", "Family"], "Brisbane"),
            event(&["beach", "Queensland"], "Brisbane"),
            event(&["Beach"], "brisbane"),
            event(&[], "Bundaberg"),
        ];
        let v = Vocabulary::gather(&events);
        // One spelling each, the most used one.
        assert_eq!(v.keywords, ["Beach", "Family", "Queensland"]);
        assert_eq!(v.cities, ["Brisbane", "Bundaberg"]);
        assert_eq!(v.countries, ["Australia"]);
        assert!(v.locations.is_empty());

        assert_eq!(suggest(&v.cities, "b", 10), ["Brisbane", "Bundaberg"]);
        assert_eq!(suggest(&v.cities, "BRI", 10), ["Brisbane"]);
        assert_eq!(suggest(&v.cities, "b", 1), ["Brisbane"]);
        assert!(suggest(&v.cities, "", 10).is_empty());
        assert!(suggest(&v.cities, "brisbane", 10).is_empty(), "already typed in full");
        assert_eq!(suggest(&v.keywords, keyword_being_typed("Family; qu"), 5), ["Queensland"]);
    }
}
