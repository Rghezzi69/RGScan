// SPDX-License-Identifier: GPL-3.0-or-later
//! Retries for brief locks (SPECIFICATION §10.2, the maintainer's decision, 2026-12-03).
//! Antivirus, the search indexer and cloud sync open new files for a moment, so a rename or
//! delete can fail with a sharing violation or "access denied" just after a file is written.
//! Only those errors are retried, up to 5 times over about 2 seconds; any other error fails
//! at once.

use std::io;
use std::time::Duration;

/// The waits before each retry: 5 retries, 2 seconds in all.
pub const RETRY_DELAYS: [Duration; 5] = [
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(300),
    Duration::from_millis(600),
    Duration::from_millis(800),
];

/// Windows' "the file is in use" errors: ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
const SHARING_VIOLATIONS: [i32; 2] = [32, 33];

/// True for an error that a brief lock causes, worth trying again.
pub fn is_transient(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied
        || (cfg!(windows) && e.raw_os_error().is_some_and(|c| SHARING_VIOLATIONS.contains(&c)))
}

/// One retry, for the log: which try failed (1 is the first), why, and how long until the
/// next.
#[derive(Debug)]
pub struct Retry<'a> {
    pub attempt: usize,
    pub error: &'a io::Error,
    pub wait: Duration,
}

/// Runs `op`, trying again after a brief lock. `on_retry` is told about each retry (to log
/// it); `sleep` waits (the real sleep, or none in tests).
pub fn with_retries<T>(
    mut op: impl FnMut() -> io::Result<T>,
    mut on_retry: impl FnMut(&Retry),
    sleep: impl Fn(Duration),
) -> io::Result<T> {
    let mut attempt = 1;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if is_transient(&e) && attempt <= RETRY_DELAYS.len() => {
                let wait = RETRY_DELAYS[attempt - 1];
                on_retry(&Retry { attempt, error: &e, wait });
                sleep(wait);
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// [`with_retries`] with real waits.
pub fn retrying<T>(
    op: impl FnMut() -> io::Result<T>,
    on_retry: impl FnMut(&Retry),
) -> io::Result<T> {
    with_retries(op, on_retry, std::thread::sleep)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn denied() -> io::Error {
        io::Error::from(io::ErrorKind::PermissionDenied)
    }

    #[test]
    fn the_delays_add_up_to_about_two_seconds() {
        assert_eq!(RETRY_DELAYS.len(), 5);
        assert_eq!(RETRY_DELAYS.iter().sum::<Duration>(), Duration::from_secs(2));
    }

    #[test]
    fn brief_locks_are_retried_and_each_retry_is_reported() {
        let calls = Cell::new(0);
        let mut retries = Vec::new();
        let result = with_retries(
            || {
                calls.set(calls.get() + 1);
                if calls.get() < 3 { Err(denied()) } else { Ok("done") }
            },
            |r| retries.push((r.attempt, r.wait)),
            |_| {},
        );
        assert_eq!(result.unwrap(), "done");
        assert_eq!(calls.get(), 3);
        assert_eq!(retries, [(1, RETRY_DELAYS[0]), (2, RETRY_DELAYS[1])]);
    }

    #[test]
    fn at_most_five_retries() {
        let calls = Cell::new(0);
        let waited = Cell::new(Duration::ZERO);
        let result: io::Result<()> = with_retries(
            || {
                calls.set(calls.get() + 1);
                Err(denied())
            },
            |_| {},
            |d| waited.set(waited.get() + d),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(calls.get(), 6, "the first try and five retries");
        assert_eq!(waited.get(), Duration::from_secs(2));
    }

    #[test]
    fn other_errors_fail_at_once() {
        let calls = Cell::new(0);
        let result: io::Result<()> = with_retries(
            || {
                calls.set(calls.get() + 1);
                Err(io::Error::from(io::ErrorKind::AlreadyExists))
            },
            |_| panic!("no retry"),
            |_| {},
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(calls.get(), 1);
        assert!(!is_transient(&io::Error::from(io::ErrorKind::NotFound)));
        if cfg!(windows) {
            assert!(is_transient(&io::Error::from_raw_os_error(32)), "sharing violation");
            assert!(is_transient(&io::Error::from_raw_os_error(5)), "access denied");
        }
    }
}
