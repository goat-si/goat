//! Retry an idle queue head indefinitely, with bounded backoff after three attempts.

use std::time::{Duration, Instant};

use goat2_contracts::{Fold, InputId};

#[derive(Debug, Default)]
pub struct StrandedQueue {
    head: Option<InputId>,
    attempts: u8,
    next_attempt: Option<Instant>,
}

impl StrandedQueue {
    pub fn due(&mut self, fold: Option<Fold>, now: Instant) -> bool {
        let head = fold
            .filter(|f| f.active_run_id.is_none())
            .and_then(|f| f.queued_inputs.into_iter().next())
            .map(|q| q.input_id);
        if head != self.head {
            self.head = head;
            self.attempts = 0;
            self.next_attempt = None;
        }
        self.head.is_some() && self.next_attempt.is_none_or(|at| now >= at)
    }

    pub fn retry_in(&self, now: Instant) -> Option<Duration> {
        self.head.as_ref()?;
        Some(
            self.next_attempt
                .map_or(Duration::ZERO, |at| at.saturating_duration_since(now)),
        )
    }

    pub fn attempted(&mut self, thread: &str, now: Instant) {
        self.attempts = self.attempts.saturating_add(1);
        if self.attempts >= 3 {
            let seconds = 60_u64
                .saturating_mul(1_u64 << (self.attempts - 3).min(3))
                .min(300);
            self.next_attempt = Some(now + Duration::from_secs(seconds));
        }
        tracing::warn!(
            thread,
            attempt = self.attempts,
            "idle queue recovery attempt"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fold(id: &str) -> Fold {
        let mut fold = Fold::default();
        fold.queued_inputs.push(goat2_contracts::QueuedInput {
            input_id: InputId::new(id),
            text: String::new(),
            mode: goat2_contracts::InputMode::Followup,
            source: goat2_contracts::InputSource::User,
            attachments: vec![],
            context_records: vec![],
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            model_override: None,
        });
        fold
    }

    #[test]
    fn retry_does_not_give_up_on_same_head() {
        let mut queue = StrandedQueue::default();
        let mut now = Instant::now();
        assert_eq!(queue.retry_in(now), None);
        for _ in 0..3 {
            assert!(queue.due(Some(fold("head")), now));
            queue.attempted("test", now);
        }
        for seconds in [60, 120, 240, 300, 300, 300] {
            assert_eq!(queue.retry_in(now), Some(Duration::from_secs(seconds)));
            assert!(!queue.due(Some(fold("head")), now));
            now += Duration::from_secs(seconds);
            assert!(
                queue.due(Some(fold("head")), now),
                "same head must eventually be retried"
            );
            queue.attempted("test", now);
        }
        assert!(queue.due(Some(fold("new")), now));
        assert_eq!(queue.retry_in(now), Some(Duration::ZERO));
        let mut active = fold("new");
        active.active_run_id = Some(goat2_contracts::RunId::new("run"));
        assert!(!queue.due(Some(active), now));
        assert_eq!(queue.retry_in(now), None);
    }
}
