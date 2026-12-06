// SPDX-License-Identifier: GPL-3.0-or-later
//! RGScan: prepares scanned photographs for archiving.
//!
//! Startup order: find RGScan's folders, start the log, read the settings, choose a renderer,
//! open the window (with the first-run dialog if the roots are not chosen yet), start ExifTool
//! in the background, then run the event loop.

// As in RGView: Slint's generated UI code needs a local `allow(unsafe_code)`, which `forbid`
// does not permit, so `deny` is used here. CI checks that our own source never allows unsafe
// code.
#![deny(unsafe_code)]
// No console window in release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod event_loader;
mod event_panel;
mod event_view;
mod exiftool_service;
mod exit_reason;
mod export_run;
mod logging;
mod moving;
mod preview_table;
mod renderer;
mod saving;
mod thumbnails;

use std::env;
use std::process::ExitCode;

use rgscan_files::launch_store::LaunchStateStore;
use rgscan_files::settings_store::{LoadOutcome, SettingsStore};
use rgscan_files::{AppDirs, OwnAreas, ScansGuard};
use slint::ComponentHandle;

slint::include_modules!();

fn main() -> ExitCode {
    let dirs =
        AppDirs::for_this_run().unwrap_or_else(|| AppDirs::under(env::temp_dir().join("RGScan")));
    let guard = ScansGuard::default();
    let areas = OwnAreas::new(guard.clone()).with_area(&dirs.config).with_area(&dirs.logs);

    let log_guard = match logging::init(&dirs.logs, areas.clone()) {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!("could not start the log: {e}");
            None
        }
    };
    let default_hook = std::panic::take_hook();
    let panic_log = dirs.logs.join("panic.log");
    let panic_areas = areas.clone();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let backtrace = std::backtrace::Backtrace::force_capture();
        let text = format!(
            "panic on thread {}: {info}\nbacktrace:\n{backtrace}",
            thread.name().unwrap_or("unnamed")
        );
        tracing::error!("{text}");
        // The log is written on a background thread, which may not get to write this if the
        // panic aborts RGScan, so it also goes straight to panic.log.
        if let Ok(mut f) = rgscan_files::own_file::append_own_file(&panic_areas, &panic_log) {
            use std::io::Write;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default();
            let _ = writeln!(f, "[unix time {now}] RGScan {}: {text}", env!("CARGO_PKG_VERSION"));
        }
        default_hook(info);
    }));
    tracing::info!(
        "RGScan {} starting on {} {}",
        env!("CARGO_PKG_VERSION"),
        env::consts::OS,
        env::consts::ARCH
    );
    if let Some(dir) = &dirs.overridden_by {
        tracing::info!("{} is set: using {}", rgscan_files::dirs::CONFIG_DIR_VAR, dir.display());
    }
    tracing::info!("settings folder: {}", dirs.config.display());
    tracing::info!("log folder: {}", dirs.logs.display());
    tracing::info!("cache folder: {}", dirs.cache.display());

    // A panic on the event loop's thread ends RGScan; it is logged here as the exit reason
    // (the panic hook has already logged the details).
    let code = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(dirs, guard, areas)))
        .unwrap_or_else(|_| {
            exit_reason::set("a panic (see the error above)");
            ExitCode::FAILURE
        });
    let reason = exit_reason::take().unwrap_or_else(|| {
        "the event loop ended without a recorded reason (not one of RGScan's own close paths)"
            .into()
    });
    tracing::info!("RGScan exiting ({code:?}): {reason}");
    drop(log_guard);
    code
}

fn run(dirs: AppDirs, guard: ScansGuard, areas: OwnAreas) -> ExitCode {
    let store = SettingsStore::new(&dirs.config, areas.clone());
    let outcome = store.load();
    tracing::info!("settings: {outcome:?}");
    let settings = outcome.settings();
    guard.set_root(settings.scans_root.clone());

    let mut notices = Vec::new();
    match &outcome {
        LoadOutcome::Broken { problem, kept_as } => notices.push(format!(
            "The settings file could not be read ({problem}). A copy was kept as {}, and RGScan has started as if for the first time.",
            kept_as.display()
        )),
        LoadOutcome::Unreadable { problem } => notices.push(format!(
            "The settings file could not be read ({problem}). RGScan is using its defaults and will not save settings until this is fixed."
        )),
        LoadOutcome::Missing | LoadOutcome::Loaded(_) => {}
    }

    let launch_store = LaunchStateStore::new(&dirs.config, areas);
    let Some(plan) = renderer::select(&launch_store, settings.renderer) else {
        tracing::error!("no renderer could be started");
        exit_reason::set("no renderer could be started");
        renderer::show_fatal("RGScan could not start any renderer (OpenGL or software).");
        return ExitCode::FAILURE;
    };
    tracing::info!("renderer: {:?} (fell back from {:?})", plan.renderer, plan.fell_back_from);
    if let Some(from) = plan.fell_back_from {
        notices.push(format!(
            "The {} renderer did not work last time, so RGScan is using the {} renderer.",
            from.display_name(),
            plan.renderer.display_name()
        ));
    }

    let window = match MainWindow::new() {
        Ok(w) => w,
        Err(e) => {
            exit_reason::set(format!("the window could not be created: {e}"));
            return renderer::failed_before_first_frame(plan.renderer, &e.to_string());
        }
    };
    let first_frame = renderer::watch_first_frame(&window, launch_store.clone());
    app::App::install(
        &window,
        app::Startup {
            dirs,
            store,
            can_save: outcome.can_save(),
            settings,
            guard,
            renderer_name: plan.renderer.display_name().to_string(),
            notices,
        },
    );

    let result = window.show().and_then(|()| slint::run_event_loop());
    let _ = window.hide();
    app::App::uninstall();

    match result {
        Ok(()) => {
            // A normal close, even before the first frame, is not a renderer failure.
            if let Err(e) = launch_store.clear_pending() {
                tracing::warn!("could not update the launch state: {e}");
            }
            ExitCode::SUCCESS
        }
        Err(e) if !first_frame.get() => {
            exit_reason::set(format!("the renderer failed before its first frame: {e}"));
            renderer::failed_before_first_frame(plan.renderer, &e.to_string())
        }
        Err(e) => {
            exit_reason::set(format!("the event loop ended with an error: {e}"));
            ExitCode::FAILURE
        }
    }
}
