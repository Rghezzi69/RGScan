// SPDX-License-Identifier: GPL-3.0-or-later
//! Stores the renderer launch state (`launch-state.json`) in the config folder. The decisions
//! are made in `rgscan_core::launch`.

use std::fs;
use std::path::PathBuf;

use rgscan_core::launch::LaunchState;

use crate::own_file::{OwnAreas, OwnFileError, replace_own_file};

pub const LAUNCH_STATE_FILE: &str = "launch-state.json";

#[derive(Debug, Clone)]
pub struct LaunchStateStore {
    path: PathBuf,
    areas: OwnAreas,
}

impl LaunchStateStore {
    pub fn new(dir: impl Into<PathBuf>, areas: OwnAreas) -> Self {
        Self { path: dir.into().join(LAUNCH_STATE_FILE), areas }
    }

    /// Reads the state. A missing or damaged file counts as empty.
    pub fn load(&self) -> LaunchState {
        fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, state: &LaunchState) -> Result<(), OwnFileError> {
        let text = serde_json::to_string_pretty(state).expect("launch state always serialises");
        replace_own_file(&self.areas, &self.path, text.as_bytes())
    }

    /// Clears `pending`: after the first frame is drawn, or on a clean exit.
    pub fn clear_pending(&self) -> Result<(), OwnFileError> {
        let mut state = self.load();
        if state.pending.is_none() {
            return Ok(());
        }
        state.pending = None;
        self.save(&state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::ScansGuard;
    use rgscan_core::launch::Renderer;

    #[test]
    fn save_load_clear() {
        let dir = tempfile::tempdir().unwrap();
        let areas = OwnAreas::new(ScansGuard::default()).with_area(dir.path());
        let store = LaunchStateStore::new(dir.path(), areas);
        assert_eq!(store.load(), LaunchState::default());
        let state =
            LaunchState { pending: Some(Renderer::OpenGl), auto_start: Some(Renderer::OpenGl) };
        store.save(&state).unwrap();
        assert_eq!(store.load(), state);
        store.clear_pending().unwrap();
        assert_eq!(store.load(), LaunchState { pending: None, ..state });
    }

    #[test]
    fn damaged_file_counts_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(LAUNCH_STATE_FILE), b"garbage").unwrap();
        let areas = OwnAreas::new(ScansGuard::default()).with_area(dir.path());
        assert_eq!(LaunchStateStore::new(dir.path(), areas).load(), LaunchState::default());
    }
}
