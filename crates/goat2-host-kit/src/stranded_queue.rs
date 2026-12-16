//! Limit idle retries for the same queue head. A held queue spends no attempts.

use goat2_contracts::{Fold, InputId};

#[derive(Debug, Default)]
pub struct StrandedQueue {
    head: Option<InputId>,
    attempts: u8,
}

impl StrandedQueue {
    pub fn due(&mut self, fold: Option<Fold>) -> bool {
        let head = fold
            .filter(|f| f.active_run_id.is_none())
            .and_then(|f| f.queued_inputs.into_iter().next())
            .map(|q| q.input_id);
        if head != self.head {
            self.head = head;
            self.attempts = 0;
        }
        self.head.is_some() && self.attempts < 3
    }

    pub fn attempted(&mut self, thread: &str) {
        self.attempts += 1;
        tracing::warn!(
            thread,
            attempt = self.attempts,
            "idle check requested a queued start"
        );
    }
}
