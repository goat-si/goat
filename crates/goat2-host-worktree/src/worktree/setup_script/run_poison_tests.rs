//! The setup script's output reader after a holder of its redaction state panicked (a poisoned lock).

use super::*;
use crate::worktree::redact::LineState;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn poisoned_redaction_state_hides_the_rest_of_the_output() {
    let state = Arc::new(Mutex::new(LineState::default()));
    let held = state.clone();
    let _ = std::thread::spawn(move || {
        let _guard = held.lock();
        panic!("poison the redaction state");
    })
    .join();
    assert!(state.is_poisoned());
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = seen.clone();
    let on_line: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |line: &str| {
        sink.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(line.to_owned());
    });
    let output: &[u8] =
        b"export TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789\nnext line\nPassword: ";
    read_lines(output, on_line, state, Arc::new(AtomicBool::new(true))).await;
    // A torn redaction state cannot be trusted to hide a secret: nothing more is shown.
    assert!(
        seen.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    );
}
