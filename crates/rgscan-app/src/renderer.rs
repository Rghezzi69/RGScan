// SPDX-License-Identifier: GPL-3.0-or-later
//! Starting a renderer, as in RGView but OpenGL → Software only (no wgpu). The decisions are
//! in `rgscan_core::launch`; this module applies them to Slint and restarts the app if the
//! renderer fails before the first frame.

use std::cell::{Cell, RefCell};
use std::env;
use std::process::ExitCode;
use std::rc::Rc;

use rgscan_core::launch::{self, Renderer, RendererPlan};
use rgscan_core::settings::RendererChoice;
use rgscan_files::launch_store::LaunchStateStore;
use slint::ComponentHandle;

use crate::MainWindow;

/// Set on a restarted process, so a renderer failure restarts the app at most once.
const RESTART_COUNT_VAR: &str = "RGSCAN_RENDERER_RESTARTS";

/// Picks a renderer from the setting and the last launch, writes the launch state, and
/// activates it in Slint. If Slint refuses a renderer, the next one down is tried.
pub fn select(store: &LaunchStateStore, choice: RendererChoice) -> Option<RendererPlan> {
    let (mut plan, mut state) = launch::plan(choice, &store.load());
    loop {
        if let Err(e) = store.save(&state) {
            tracing::warn!("could not save the launch state: {e}");
        }
        let result = slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name(plan.renderer.slint_name().into())
            .select();
        match result {
            Ok(()) => return Some(plan),
            Err(e) => {
                tracing::error!("renderer {:?} could not start: {e}", plan.renderer);
                let first_failure = plan.fell_back_from.unwrap_or(plan.renderer);
                let (next, next_state) = launch::step_down(choice, &state, plan.renderer)?;
                plan =
                    RendererPlan { renderer: next.renderer, fell_back_from: Some(first_failure) };
                state = next_state;
            }
        }
    }
}

/// Clears the launch state's `pending` once the first frame is drawn. Returns a flag that
/// turns true at that moment. The software renderer cannot report frames; it is the last
/// resort, so for it the flag is set straight away.
pub fn watch_first_frame(window: &MainWindow, store: LaunchStateStore) -> Rc<Cell<bool>> {
    let done = Rc::new(Cell::new(false));
    let mark = {
        let done = done.clone();
        move || {
            if done.replace(true) {
                return;
            }
            tracing::info!("first frame drawn");
            let store = store.clone();
            std::thread::spawn(move || {
                if let Err(e) = store.clear_pending() {
                    tracing::warn!("could not update the launch state: {e}");
                }
            });
        }
    };
    let notifier_mark = mark.clone();
    let notifier = window.window().set_rendering_notifier(move |state, _| {
        if let slint::RenderingState::AfterRendering = state {
            notifier_mark();
            run_after_frame();
        }
    });
    FRAMES_REPORTED.set(notifier.is_ok());
    if notifier.is_err() {
        mark();
    }
    done
}

/// The renderer failed with an error (not a crash) before drawing anything. Restart the app
/// so the next renderer down is used; the launch state still says this renderer is pending.
pub fn failed_before_first_frame(renderer: Renderer, error: &str) -> ExitCode {
    tracing::error!("{renderer:?} failed before the first frame: {error}");
    let restarts: u32 = env::var(RESTART_COUNT_VAR).ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    if renderer != Renderer::Software
        && restarts < 1
        && let Ok(exe) = env::current_exe()
    {
        tracing::info!("restarting with the next renderer");
        let spawned = std::process::Command::new(exe)
            .args(env::args_os().skip(1))
            .env(RESTART_COUNT_VAR, (restarts + 1).to_string())
            .spawn();
        match spawned {
            Ok(_) => return ExitCode::SUCCESS,
            Err(e) => tracing::error!("could not restart: {e}"),
        }
    }
    show_fatal(&format!("RGScan could not open its window.\n\n{error}"));
    ExitCode::FAILURE
}

/// A native message box, for errors before the Slint window can be shown.
pub fn show_fatal(message: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("RGScan")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

thread_local! {
    /// True if the renderer reports its frames (not the software renderer).
    static FRAMES_REPORTED: Cell<bool> = const { Cell::new(false) };
    /// What to run once the next frame has been drawn.
    static AFTER_FRAME: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` on the event loop once the next frame has been drawn, so whatever changed has
/// reached the screen first (for the right-click menu, which stops the window redrawing while
/// it is open). Returns false, without keeping `f`, if the renderer does not report frames;
/// the caller then needs its own fallback.
pub fn after_next_frame(f: impl FnOnce() + 'static) -> bool {
    if !FRAMES_REPORTED.get() {
        return false;
    }
    AFTER_FRAME.with(|a| a.borrow_mut().push(Box::new(f)));
    true
}

fn run_after_frame() {
    let jobs = AFTER_FRAME.with(|a| std::mem::take(&mut *a.borrow_mut()));
    for job in jobs {
        // Outside the rendering, on the next turn of the event loop.
        slint::Timer::single_shot(std::time::Duration::ZERO, job);
    }
}
