// SPDX-License-Identifier: GPL-3.0-or-later
//! Renderer fallback, as in RGView but without the GPU (wgpu) renderer: OpenGL first, then
//! software, on every platform (the maintainer's decision, 2026-11-30).
//!
//! Before the window opens, the renderer being tried is recorded as `pending`. It is cleared
//! when the first frame is drawn, and when the app closes normally. If a launch crashes or is
//! killed before its first frame, the next launch finds the leftover `pending`, moves one step
//! down the chain and tells the user. In `Auto` mode the step down is remembered, so a PC whose
//! OpenGL crashes is not made to crash again on the next launch.
//!
//! This module only decides; `rgscan-files` stores the state.

use serde::{Deserialize, Serialize};

use crate::settings::RendererChoice;

/// A concrete renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Renderer {
    #[serde(rename = "OpenGL")]
    OpenGl,
    Software,
}

impl Renderer {
    /// Name shown to the user.
    pub fn display_name(self) -> &'static str {
        match self {
            Renderer::OpenGl => "OpenGL",
            Renderer::Software => "Software",
        }
    }

    /// Slint renderer name for the winit backend.
    pub fn slint_name(self) -> &'static str {
        match self {
            Renderer::OpenGl => "femtovg",
            Renderer::Software => "software",
        }
    }
}

/// The fallback chain. It always ends with Software.
pub const CHAIN: &[Renderer] = &[Renderer::OpenGl, Renderer::Software];

/// Contents of `launch-state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchState {
    /// Renderer a launch was trying, cleared after its first frame or a clean exit.
    pub pending: Option<Renderer>,
    /// Where `Auto` starts. Moves down the chain after a failed launch.
    pub auto_start: Option<Renderer>,
}

/// The renderer to use for this launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendererPlan {
    pub renderer: Renderer,
    /// Set when the previous attempt failed with this renderer, so the user is told.
    pub fell_back_from: Option<Renderer>,
}

fn order(choice: RendererChoice, state: &LaunchState) -> Vec<Renderer> {
    match choice {
        RendererChoice::Auto => {
            let start =
                state.auto_start.and_then(|r| CHAIN.iter().position(|&c| c == r)).unwrap_or(0);
            CHAIN[start..].to_vec()
        }
        RendererChoice::OpenGl => CHAIN.to_vec(),
        RendererChoice::Software => vec![Renderer::Software],
    }
}

/// Picks this launch's renderer and returns the launch state to write before the window
/// opens. Each fallback moves strictly down the order, so automatic restarts cannot loop.
pub fn plan(choice: RendererChoice, state: &LaunchState) -> (RendererPlan, LaunchState) {
    let order = order(choice, state);
    let after_failure = state.pending.and_then(|failed| {
        let i = order.iter().position(|&r| r == failed)?;
        order.get(i + 1).map(|&next| (failed, next))
    });
    let mut new_state = state.clone();
    let plan = match after_failure {
        Some((failed, next)) => {
            if choice == RendererChoice::Auto {
                new_state.auto_start = Some(next);
            }
            RendererPlan { renderer: next, fell_back_from: Some(failed) }
        }
        None => RendererPlan { renderer: order[0], fell_back_from: None },
    };
    new_state.pending = Some(plan.renderer);
    (plan, new_state)
}

/// Called when `failed` could not even be started in this process. Returns the next plan, or
/// `None` if there is nothing left to try.
pub fn step_down(
    choice: RendererChoice,
    state: &LaunchState,
    failed: Renderer,
) -> Option<(RendererPlan, LaunchState)> {
    if failed == Renderer::Software {
        return None;
    }
    let failed_state = LaunchState { pending: Some(failed), ..state.clone() };
    Some(plan(choice, &failed_state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Renderer::{OpenGl, Software};

    fn state(pending: Option<Renderer>, auto_start: Option<Renderer>) -> LaunchState {
        LaunchState { pending, auto_start }
    }

    #[test]
    fn first_launch_uses_opengl() {
        let (plan, new) = plan(RendererChoice::Auto, &LaunchState::default());
        assert_eq!(plan, RendererPlan { renderer: OpenGl, fell_back_from: None });
        assert_eq!(new, state(Some(OpenGl), None));
    }

    #[test]
    fn crash_before_first_frame_falls_back_and_is_remembered() {
        let (plan1, new) = plan(RendererChoice::Auto, &state(Some(OpenGl), None));
        assert_eq!(plan1, RendererPlan { renderer: Software, fell_back_from: Some(OpenGl) });
        assert_eq!(new, state(Some(Software), Some(Software)));
        // After a good launch (pending cleared) Auto stays on Software.
        let (plan2, _) = plan(RendererChoice::Auto, &state(None, Some(Software)));
        assert_eq!(plan2, RendererPlan { renderer: Software, fell_back_from: None });
    }

    #[test]
    fn software_failure_has_nowhere_to_go() {
        let (plan1, _) = plan(RendererChoice::Auto, &state(Some(Software), Some(Software)));
        assert_eq!(plan1, RendererPlan { renderer: Software, fell_back_from: None });
        assert_eq!(step_down(RendererChoice::Auto, &LaunchState::default(), Software), None);
    }

    #[test]
    fn explicit_opengl_is_not_remembered_as_failed() {
        let (plan1, new) = plan(RendererChoice::OpenGl, &state(Some(OpenGl), None));
        assert_eq!(plan1.renderer, Software);
        assert_eq!(new.auto_start, None);
        // Next launch with the pending cleared tries OpenGL again.
        let (plan2, _) = plan(RendererChoice::OpenGl, &state(None, None));
        assert_eq!(plan2.renderer, OpenGl);
    }

    #[test]
    fn explicit_software() {
        let (plan1, _) = plan(RendererChoice::Software, &LaunchState::default());
        assert_eq!(plan1.renderer, Software);
    }

    #[test]
    fn step_down_in_process() {
        let (next, new) =
            step_down(RendererChoice::Auto, &state(Some(OpenGl), None), OpenGl).unwrap();
        assert_eq!(next, RendererPlan { renderer: Software, fell_back_from: Some(OpenGl) });
        assert_eq!(new.pending, Some(Software));
    }

    #[test]
    fn state_file_format() {
        let text = serde_json::to_string(&state(Some(OpenGl), Some(Software))).unwrap();
        assert_eq!(text, r#"{"pending":"OpenGL","auto_start":"Software"}"#);
    }
}
