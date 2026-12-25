//! Bounded held-event queue for anti-double-buzz desktop-to-mobile escalation.
//!
//! When an active desktop surface is focused, mobile push notifications can be held for a short
//! window (`held_escalation_secs`, default 30s, max 5m). If the person resolves the ask or reads
//! the thread before the deadline, the held item is cancelled and the phone never buzzes. If the
//! deadline expires or the desktop goes away/locks, due items flush immediately.

use std::time::{Duration, Instant};

use super::sign::PushKind;

/// Maximum number of events held concurrently before priority-aware eviction applies.
pub const HELD_EVENT_MAX: usize = 32;
/// Hard ceiling on hold duration (5 minutes).
pub const HELD_EVENT_MAX_DURATION: Duration = Duration::from_secs(300);

/// Deduplication key for a held notification.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HeldKey {
    pub thread_id: String,
    pub request_id: Option<String>,
    pub kind: PushKind,
}

#[derive(Debug, Clone)]
struct HeldEntry<T> {
    key: HeldKey,
    payload: T,
    flush_at: Instant,
}

/// Outcome of inserting an event into [`HeldQueue`].
#[derive(Debug, PartialEq, Eq)]
pub enum HoldPushOutcome<T> {
    /// Event was stored or deduplicated in place.
    Held,
    /// The queue was full: this one (the least urgent, then the oldest; it may be the incoming one) is sent
    /// immediately. Nothing is dropped.
    FlushNow(T),
}

fn kind_priority(kind: PushKind) -> u8 {
    match kind {
        PushKind::NeedsYou => 3,
        PushKind::TurnFailed => 2,
        PushKind::BotReply => 1,
        PushKind::TurnCompleted | PushKind::Dismiss => 0,
    }
}

/// Priority-aware bounded queue of held push events waiting for desktop response or timeout.
#[derive(Debug)]
pub struct HeldQueue<T> {
    entries: Vec<HeldEntry<T>>,
}

impl<T> Default for HeldQueue<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T> HeldQueue<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inserts `payload` under `key` to flush at `now + min(delay, HELD_EVENT_MAX_DURATION)`.
    pub fn push(
        &mut self,
        key: HeldKey,
        payload: T,
        now: Instant,
        delay: Duration,
    ) -> HoldPushOutcome<T> {
        let flush_at = now + delay.min(HELD_EVENT_MAX_DURATION);
        if let Some(existing) = self.entries.iter_mut().find(|e| e.key == key) {
            existing.payload = payload;
            existing.flush_at = existing.flush_at.min(flush_at);
            return HoldPushOutcome::Held;
        }
        self.entries.push(HeldEntry {
            key,
            payload,
            flush_at,
        });
        if self.entries.len() > HELD_EVENT_MAX
            && let Some(first) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| (kind_priority(e.key.kind), e.flush_at))
                .map(|(i, _)| i)
        {
            return HoldPushOutcome::FlushNow(self.entries.remove(first).payload);
        }
        HoldPushOutcome::Held
    }

    /// Cancels any held `NeedsYou` (or request-scoped) entry matching `(thread_id, request_id)`.
    pub fn cancel_request(&mut self, thread_id: &str, request_id: &str) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| {
            !(e.key.thread_id == thread_id && e.key.request_id.as_deref() == Some(request_id))
        });
        before - self.entries.len()
    }

    /// Earliest deadline across held items, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.entries.iter().map(|e| e.flush_at).min()
    }

    /// Cancels the entries a predicate names.
    pub fn cancel_if(&mut self, cancel: impl Fn(&T) -> bool) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| !cancel(&e.payload));
        before - self.entries.len()
    }

    /// Drains all entries whose `flush_at <= now` (highest priority first, then earliest deadline).
    pub fn drain_due(&mut self, now: Instant) -> Vec<T> {
        let mut due = Vec::new();
        let mut keep = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            if entry.flush_at <= now {
                due.push(entry);
            } else {
                keep.push(entry);
            }
        }
        self.entries = keep;
        due.sort_by(|a, b| {
            kind_priority(b.key.kind)
                .cmp(&kind_priority(a.key.kind))
                .then_with(|| a.flush_at.cmp(&b.flush_at))
        });
        due.into_iter().map(|e| e.payload).collect()
    }

    /// Immediately drains all held entries (used when desktop disconnects or goes locked/away).
    pub fn drain_all(&mut self) -> Vec<T> {
        let mut all = std::mem::take(&mut self.entries);
        all.sort_by(|a, b| {
            kind_priority(b.key.kind)
                .cmp(&kind_priority(a.key.kind))
                .then_with(|| a.flush_at.cmp(&b.flush_at))
        });
        all.into_iter().map(|e| e.payload).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(thread: &str, req: Option<&str>, kind: PushKind) -> HeldKey {
        HeldKey {
            thread_id: thread.into(),
            request_id: req.map(str::to_owned),
            kind,
        }
    }

    #[test]
    fn hold_cancel_on_resolve_and_flush_after_deadline() {
        let mut q = HeldQueue::new();
        let t0 = Instant::now();
        assert_eq!(
            q.push(
                key("t1", Some("r1"), PushKind::NeedsYou),
                "ev1",
                t0,
                Duration::from_secs(30)
            ),
            HoldPushOutcome::Held
        );
        assert_eq!(
            q.push(
                key("t2", Some("r2"), PushKind::NeedsYou),
                "ev2",
                t0,
                Duration::from_secs(30)
            ),
            HoldPushOutcome::Held
        );
        // Resolve r1 before deadline -> cancelled, zero sends for r1.
        assert_eq!(q.cancel_request("t1", "r1"), 1);
        assert!(q.drain_due(t0 + Duration::from_secs(29)).is_empty());
        assert_eq!(q.drain_due(t0 + Duration::from_secs(30)), vec!["ev2"]);
        assert!(q.is_empty());
    }

    #[test]
    fn overflow_sends_the_least_urgent_at_once_and_drops_nothing() {
        let mut q = HeldQueue::new();
        let t0 = Instant::now();
        for i in 0..HELD_EVENT_MAX {
            assert_eq!(
                q.push(
                    key(&format!("t{i}"), Some(&format!("r{i}")), PushKind::NeedsYou),
                    format!("ask-{i}"),
                    t0 + Duration::from_millis(i as u64),
                    Duration::from_secs(30),
                ),
                HoldPushOutcome::Held
            );
        }
        // A less urgent event goes out at once; every ask stays.
        assert_eq!(
            q.push(
                key("low", None, PushKind::TurnCompleted),
                "done".into(),
                t0 + Duration::from_secs(1),
                Duration::from_secs(30),
            ),
            HoldPushOutcome::FlushNow("done".into())
        );
        assert_eq!(q.len(), HELD_EVENT_MAX);

        // Another ask sends the oldest one.
        assert_eq!(
            q.push(
                key("t-new", Some("r-new"), PushKind::NeedsYou),
                "ask-new".into(),
                t0 + Duration::from_secs(2),
                Duration::from_secs(30),
            ),
            HoldPushOutcome::FlushNow("ask-0".into())
        );
        assert_eq!(q.len(), HELD_EVENT_MAX);
    }

    #[test]
    fn delay_is_clamped_to_five_minutes() {
        let mut q = HeldQueue::new();
        let t0 = Instant::now();
        q.push(
            key("t1", None, PushKind::BotReply),
            "ev",
            t0,
            Duration::from_secs(999),
        );
        assert_eq!(q.next_deadline(), Some(t0 + HELD_EVENT_MAX_DURATION));
    }
}
