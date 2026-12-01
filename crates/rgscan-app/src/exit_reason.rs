// SPDX-License-Identifier: GPL-3.0-or-later
//! Why RGScan is exiting, so the log can say (the maintainer's request, 2026-12-02).
//!
//! Each way of ending the event loop records its reason here first; `main` logs it at exit. An
//! exit with no recorded reason is logged as such, which points at something outside RGScan's
//! own close paths (the system ending the session, or the window being destroyed). Panics are
//! logged by the panic hook in `main`, with the thread, the location and a backtrace.

use std::sync::Mutex;

static REASON: Mutex<Option<String>> = Mutex::new(None);

/// Records why RGScan is about to exit. A later reason replaces an earlier one.
pub fn set(reason: impl Into<String>) {
    let reason = reason.into();
    tracing::info!("exit requested: {reason}");
    if let Ok(mut r) = REASON.lock() {
        *r = Some(reason);
    }
}

/// The recorded reason, if any.
pub fn take() -> Option<String> {
    REASON.lock().ok().and_then(|mut r| r.take())
}
