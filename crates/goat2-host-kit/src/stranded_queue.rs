//! Retry an idle queue head indefinitely, with bounded backoff after three attempts (#6113).
//! A person's hold (Stop, paused queue), an open request or an active run spends no attempts.

use std::time::{Duration, Instant};

use goat2_contracts::{Fold, InputId, QueuedInput, RequestKind};

/// Queued inputs no run carries yet.
pub fn pending_in(fold: &Fold) -> Vec<QueuedInput> {
    fold.queued_inputs
        .iter()
        .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
        .cloned()
        .collect()
}

/// Ambiguous deliveries wait for a person (a resend request or held inputs).
pub fn resend_blocked_in(fold: &Fold) -> bool {
    !fold.held_inputs.is_empty()
        || fold
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
}

/// The idle timer never re-arms faster than this for a stranded head, so a hold that
/// `maybe_start` honours without spending an attempt (a usage-limit retry, a disk retry)
/// cannot turn the timer into a busy loop.
pub const RETRY_FLOOR: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct StrandedQueue {
    head: Option<InputId>,
    attempts: u8,
    next_attempt: Option<Instant>,
}

impl StrandedQueue {
    /// Is the stranded head due for another start attempt? `held`: the person holds the queue
    /// or a runless request waits for them; then nothing is stranded and the budget resets.
    pub fn due(&mut self, fold: Option<Fold>, held: bool, now: Instant) -> bool {
        let head = fold
            .filter(|f| !held && f.active_run_id.is_none() && f.open_requests.is_empty())
            .and_then(|f| f.queued_inputs.into_iter().next())
            .map(|q| q.input_id);
        if head != self.head {
            self.head = head;
            self.attempts = 0;
            self.next_attempt = None;
        }
        self.head.is_some() && self.next_attempt.is_none_or(|at| now >= at)
    }

    /// How long the idle timer waits before looking at the stranded head again (at least
    /// [RETRY_FLOOR]); None when the last [Self::due] found nothing stranded.
    pub fn retry_in(&self, now: Instant) -> Option<Duration> {
        self.head.as_ref()?;
        Some(
            self.next_attempt
                .map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
                .max(RETRY_FLOOR),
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
            quoted_message: None,
        });
        fold
    }

    #[test]
    fn retry_does_not_give_up_on_same_head() {
        let mut queue = StrandedQueue::default();
        let mut now = Instant::now();
        assert_eq!(queue.retry_in(now), None);
        for _ in 0..3 {
            assert!(queue.due(Some(fold("head")), false, now));
            assert_eq!(queue.retry_in(now), Some(RETRY_FLOOR));
            queue.attempted("test", now);
        }
        for seconds in [60, 120, 240, 300, 300, 300] {
            assert_eq!(queue.retry_in(now), Some(Duration::from_secs(seconds)));
            assert!(!queue.due(Some(fold("head")), false, now));
            now += Duration::from_secs(seconds);
            assert!(
                queue.due(Some(fold("head")), false, now),
                "same head must eventually be retried"
            );
            queue.attempted("test", now);
        }
        assert!(queue.due(Some(fold("new")), false, now));
        assert_eq!(queue.retry_in(now), Some(RETRY_FLOOR));
        let mut active = fold("new");
        active.active_run_id = Some(goat2_contracts::RunId::new("run"));
        assert!(!queue.due(Some(active), false, now));
        assert_eq!(queue.retry_in(now), None);
    }

    #[test]
    fn holds_and_open_requests_are_never_stranded() {
        let mut queue = StrandedQueue::default();
        let now = Instant::now();
        assert!(!queue.due(Some(fold("head")), true, now));
        assert_eq!(
            queue.retry_in(now),
            None,
            "a held queue arms no retry timer"
        );
        let mut asking = fold("head");
        asking.open_requests.push(
            serde_json::from_value(serde_json::json!({
                "requestId": "ask", "kind": "question", "summary": "which?"
            }))
            .unwrap(),
        );
        assert!(!queue.due(Some(asking), false, now));
        assert_eq!(queue.retry_in(now), None);
        assert!(queue.due(Some(fold("head")), false, now));
    }
}
