//! The preparation log after a writer panicked while holding it (a poisoned lock).

use super::*;
use std::sync::{Arc, Mutex};

/// A log that kept one line, then had a writer panic while holding its lock.
fn poisoned_log() -> Log {
    let shared = Arc::new(Mutex::new(PreparationLog::new()));
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .append("Creating worktree");
    let held = shared.clone();
    let _ = std::thread::spawn(move || {
        let _guard = held.lock();
        panic!("poison the preparation log");
    })
    .join();
    assert!(shared.is_poisoned());
    Log(shared)
}

#[test]
fn poisoned_log_drops_new_lines_and_still_renders_what_it_kept() {
    let log = poisoned_log();
    // The redaction state may be torn: a new line is dropped, never stored half redacted.
    log.note("password=hunter2");
    // Every kept line was redacted whole before it was stored, so the log still explains a failure.
    assert_eq!(log.render().as_deref(), Some("Creating worktree"));
}
