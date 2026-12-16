//! Bounded idle retries for stranded queues (#6113).

/// Maximum consecutive idle checks that can attempt to start the same stranded queue.
pub const MAX_STRANDED_STARTS: u8 = 3;

/// A queue is rearmed when an idle check observes that it is no longer stranded.
#[derive(Debug, Default)]
pub struct StrandedQueue {
    attempts: u8,
}

impl StrandedQueue {
    /// Decide whether this idle check may try a start, resetting after the queue clears.
    pub fn due(&mut self, thread: &str, stranded: bool) -> bool {
        if !stranded {
            self.attempts = 0;
            return false;
        }
        if self.attempts >= MAX_STRANDED_STARTS {
            return false;
        }
        self.attempts += 1;
        let attempt = self.attempts;
        tracing::warn!(thread, attempt, "idle check: starting a stranded queue");
        if attempt == MAX_STRANDED_STARTS {
            tracing::error!(thread, attempt, "idle check: giving up after this attempt");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stranded_attempts_are_capped_and_rearmed_after_reset() {
        let mut queue = StrandedQueue::default();
        assert!(!queue.due("thread", false));
        for _ in 0..MAX_STRANDED_STARTS {
            assert!(queue.due("thread", true));
        }
        assert!(!queue.due("thread", true));
        assert!(!queue.due("thread", true));
        assert!(!queue.due("thread", false));
        assert!(queue.due("thread", true));
    }
}
