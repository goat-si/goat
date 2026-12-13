//! Pure snooze-wake and usage-limit auto-resume timer queues (moved from `goat2-host-core/src/thread_actions/timers.rs`, P16-1 C2.2b).

use std::sync::Arc;

use goat2_contracts::{ThreadCard, ThreadId};

use crate::thread_rules as rules;

/// unsnooze, pin, message or archive landing first wins and the newer card decides again.
pub fn wake_change(card: &ThreadCard, until: &str) -> goat2_contracts::ThreadChanged {
    let was_settled = card.settled_at.is_some()
        || card.settled_override == Some(goat2_contracts::SettledOverride::Settled);
    goat2_contracts::ThreadChanged {
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        last_snooze_wake_at: Some(Some(until.to_owned())),
        settled_at: was_settled.then_some(None),
        settled_override: was_settled.then_some(Some(goat2_contracts::SettledOverride::Active)),
        unsettled_at: was_settled.then_some(Some(until.to_owned())),
        ..Default::default()
    }
}

/// The newest card seen per snoozed thread, and when a failed write may be tried again.
#[derive(Default)]
pub struct Wakes {
    cards: std::collections::HashMap<goat2_contracts::ThreadId, Arc<ThreadCard>>,
    /// Last `cardSeq` seen per thread (a removal included), so an older card never replaces it.
    seen: std::collections::HashMap<goat2_contracts::ThreadId, (u64, u64)>,
    /// When a failed write may be tried again, and how many have failed in a row.
    retry_at: std::collections::HashMap<goat2_contracts::ThreadId, (i64, u32)>,
}

impl Wakes {
    /// Take a card if it is newer than the last one seen for its thread: a higher `cardSeq`, or
    /// the same `cardSeq` with a higher `appliedSeq` (a write that changed no card field).
    pub fn update(&mut self, card: Arc<ThreadCard>) {
        let key = (card.card_seq, card.applied_seq);
        if self.seen.get(&card.id).is_some_and(|seen| *seen >= key) {
            return;
        }
        self.seen.insert(card.id.clone(), key);
        self.retry_at.remove(&card.id);
        if card.snoozed_until.is_some() {
            self.cards.insert(card.id.clone(), card);
        } else {
            self.cards.remove(&card.id);
        }
    }

    pub fn remove(&mut self, id: &goat2_contracts::ThreadId, card_seq: u64) {
        if self.seen.get(id).is_some_and(|(seen, _)| *seen > card_seq) {
            return;
        }
        self.seen.insert(id.clone(), (card_seq, u64::MAX));
        self.cards.remove(id);
        self.retry_at.remove(id);
    }

    /// When the next wake is due (epoch ms): the earliest snooze end or retry.
    pub fn next_due(&self) -> Option<i64> {
        self.cards
            .values()
            .filter(|c| c.archived_at.is_none())
            .filter_map(|c| {
                let until = rules::parse_ms(c.snoozed_until.as_deref()?)?;
                Some(
                    self.retry_at
                        .get(&c.id)
                        .map_or(until, |(at, _)| *at)
                        .max(until),
                )
            })
            .min()
    }

    /// The cards whose snooze has run out at `now` (archived threads keep theirs, as v1 does).
    pub fn due(&self, now: i64) -> Vec<Arc<ThreadCard>> {
        self.cards
            .values()
            .filter(|c| c.archived_at.is_none())
            .filter(|c| {
                c.snoozed_until
                    .as_deref()
                    .and_then(rules::parse_ms)
                    .is_some_and(|until| until <= now)
                    && self.retry_at.get(&c.id).is_none_or(|(at, _)| *at <= now)
            })
            .cloned()
            .collect()
    }

    /// After a failed write: 1 s, doubling to at most a minute, so a store error that does not
    /// clear (a damaged thread) costs one try a minute until a new card or a restart.
    pub fn retry_later(&mut self, id: &goat2_contracts::ThreadId, now: i64) -> u32 {
        let failures = self.retry_at.get(id).map_or(0, |(_, n)| *n) + 1;
        let delay = (1_000_i64 << (failures - 1).min(6)).min(60_000);
        self.retry_at.insert(id.clone(), (now + delay, failures));
        failures
    }

    /// After a write: forget the card until the next broadcast of that thread (our own wake)
    /// says what it is now.
    pub fn settled(&mut self, id: &goat2_contracts::ThreadId) {
        self.cards.remove(id);
    }

    /// After a lost race: decide again on the card the store holds now (`None`: the thread is
    /// gone). The write that came first may never be broadcast: one that changes no card field
    /// moves only `appliedSeq`, and the store's card channel ([crate::core] relays it) announces
    /// card changes only, so waiting for its broadcast could leave a snooze that is still due
    /// asleep until the thread's next change. A card that is not newer than the last one seen
    /// is forgotten, as after a write, so the timer never retries on the card it lost with.
    pub fn redecide(&mut self, id: &goat2_contracts::ThreadId, current: Option<ThreadCard>) {
        match current {
            Some(card)
                if self
                    .seen
                    .get(id)
                    .is_none_or(|seen| *seen < (card.card_seq, card.applied_seq)) =>
            {
                self.update(Arc::new(card));
            }
            Some(_) => self.settled(id),
            None => {
                self.cards.remove(id);
                self.retry_at.remove(id);
            }
        }
    }

    /// Start over from every card the store holds after cards were missed (this receiver lagged,
    /// or the host's card relay fell behind): a thread missing from `cards` was deleted in the
    /// gap and its snooze goes too.
    pub fn reseed(&mut self, cards: Vec<ThreadCard>) {
        let live: std::collections::HashSet<goat2_contracts::ThreadId> =
            cards.iter().map(|card| card.id.clone()).collect();
        self.cards.retain(|id, _| live.contains(id));
        self.retry_at.retain(|id, _| live.contains(id));
        for card in cards {
            self.update(Arc::new(card));
        }
    }
}

/// One idle thread with an open `RequestKind::UsageLimit` request and when auto-resume may look
/// at it ([crate::core::actor::usage_limit::usage_limit_due_ms]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueUsageLimit {
    pub thread_id: ThreadId,
    pub request_id: goat2_contracts::RequestId,
    /// The request's stored `expires_at` (None: an older build wrote it without one), handed
    /// back to the actor as the fence of [crate::core::actor::Msg::AutoResumeUsageLimited].
    pub reset_at: Option<String>,
    pub due_ms: i64,
}

/// What [UsageLimitResumes::update] needs of a thread's open usage limit: request id, stored
/// expiry and due time.
pub type UsageLimitDue = (goat2_contracts::RequestId, Option<String>, i64);

/// Tracks idle threads waiting on a `RequestKind::UsageLimit` reset time for
/// `HostSettings.auto_resume_limited_threads`. Entries are retained while the setting is off (never
/// dropped or spun on) so enabling the setting later immediately evaluates any due threads.
#[derive(Default)]
pub struct UsageLimitResumes {
    entries: std::collections::HashMap<ThreadId, DueUsageLimit>,
    seen: std::collections::HashMap<ThreadId, (u64, u64)>,
    retry_at: std::collections::HashMap<ThreadId, (i64, u32)>,
}

impl UsageLimitResumes {
    pub fn update(&mut self, card: &ThreadCard, limit: Option<UsageLimitDue>) {
        let key = (card.card_seq, card.applied_seq);
        if self.seen.get(&card.id).is_some_and(|seen| *seen >= key) {
            return;
        }
        self.seen.insert(card.id.clone(), key);
        self.retry_at.remove(&card.id);
        if card.archived_at.is_none()
            && card.active_run_id.is_none()
            && let Some((request_id, reset_at, due_ms)) = limit
        {
            self.entries.insert(
                card.id.clone(),
                DueUsageLimit {
                    thread_id: card.id.clone(),
                    request_id,
                    reset_at,
                    due_ms,
                },
            );
        } else {
            self.entries.remove(&card.id);
        }
    }

    pub fn remove(&mut self, id: &ThreadId, card_seq: u64) {
        if self.seen.get(id).is_some_and(|(seen, _)| *seen > card_seq) {
            return;
        }
        self.seen.insert(id.clone(), (card_seq, u64::MAX));
        self.entries.remove(id);
        self.retry_at.remove(id);
    }

    pub fn reseed<F>(&mut self, cards: Vec<ThreadCard>, mut lookup: F)
    where
        F: FnMut(&ThreadCard) -> Option<UsageLimitDue>,
    {
        let live: std::collections::HashSet<ThreadId> =
            cards.iter().map(|card| card.id.clone()).collect();
        self.entries.retain(|id, _| live.contains(id));
        self.retry_at.retain(|id, _| live.contains(id));
        for card in &cards {
            let limit = lookup(card);
            self.update(card, limit);
        }
    }

    pub fn clear_retries(&mut self) {
        self.retry_at.clear();
    }

    pub fn next_due(&self) -> Option<i64> {
        self.entries
            .values()
            .map(|e| {
                self.retry_at
                    .get(&e.thread_id)
                    .map_or(e.due_ms, |(at, _)| *at)
                    .max(e.due_ms)
            })
            .min()
    }

    pub fn due(&self, now: i64) -> Vec<DueUsageLimit> {
        self.entries
            .values()
            .filter(|e| {
                e.due_ms <= now
                    && self
                        .retry_at
                        .get(&e.thread_id)
                        .is_none_or(|(at, _)| *at <= now)
            })
            .cloned()
            .collect()
    }

    pub fn retry_later(&mut self, id: &ThreadId, now: i64) -> u32 {
        let failures = self.retry_at.get(id).map_or(0, |(_, n)| *n) + 1;
        let delay = (1_000_i64 << (failures - 1).min(6)).min(60_000);
        self.retry_at.insert(id.clone(), (now + delay, failures));
        failures
    }

    pub fn settled(&mut self, id: &ThreadId) {
        self.entries.remove(id);
        self.retry_at.remove(id);
    }
}
