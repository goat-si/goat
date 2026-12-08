//! Bounded discovery rechecks and linked fingerprint scheduling.
//! Adapted from T3 Code @ 333cad380384dd42cf30c33c5cb95c57c404ca8b.
//! Copyright (c) 2026 T3 Tools Inc.; MIT License.
use super::*;

/// GOAT 1 `noPullRequestRechecks.ts:1-56`: cap idle no-PR lookups and stamp before I/O.
#[derive(Default)]
pub(super) struct NoPrRechecks {
    pub(super) reads: HashMap<String, Instant>,
    pub(super) revisions: HashMap<String, Option<(String, Option<String>)>>,
}

impl NoPrRechecks {
    pub(super) fn delay(idle: Duration) -> Duration {
        (idle / 12).clamp(
            Duration::from_secs(30 * 60),
            Duration::from_secs(24 * 60 * 60),
        )
    }

    pub(super) fn select(
        &mut self,
        now: Instant,
        branches: &[(String, Duration)],
    ) -> HashSet<String> {
        let mut due: Vec<_> = branches
            .iter()
            .filter_map(|(key, idle)| {
                let last = self.reads.get(key).copied();
                if last.is_some_and(|at| now.saturating_duration_since(at) < Self::delay(*idle)) {
                    return None;
                }
                Some((key, *idle, last))
            })
            .collect();
        due.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(b.0))
        });
        let mut selected = HashSet::new();
        for (key, _, _) in due.into_iter().take(4) {
            if self.reads.len() >= 10_000
                && !self.reads.contains_key(key)
                && let Some(oldest) = self
                    .reads
                    .iter()
                    .min_by_key(|(_, at)| *at)
                    .map(|(key, _)| key.clone())
            {
                self.reads.remove(&oldest);
            }
            self.reads.insert(key.clone(), now);
            selected.insert(key.clone());
        }
        selected
    }

    pub(super) fn reset(&mut self, key: &str) {
        self.reads.remove(key);
    }

    pub(super) fn observe_revision(
        &mut self,
        key: &str,
        revision: Option<(String, Option<String>)>,
    ) -> bool {
        if self.revisions.len() >= 10_000
            && !self.revisions.contains_key(key)
            && let Some(oldest) = self.revisions.keys().next().cloned()
        {
            self.revisions.remove(&oldest);
        }
        let previous = self.revisions.insert(key.to_owned(), revision.clone());
        if revision.is_some()
            && (previous.as_ref().is_some_and(|old| old != &revision)
                || previous.is_none() && self.reads.contains_key(key))
        {
            self.reset(key);
            return true;
        }
        false
    }
}

/// GOAT 1 `PullRequestSyncReactor.ts:60-65,386-399`: open links slow when idle.
#[derive(Default)]
pub(super) struct FingerprintCadence {
    pub(super) reads: HashMap<ThreadId, Instant>,
}

#[derive(Default)]
pub(crate) struct SweepPolicy {
    pub(super) no_pr: NoPrRechecks,
    pub(super) fingerprints: FingerprintCadence,
    pub(super) probes: ProbeCursor,
}

#[derive(Default)]
pub(super) struct ProbeCursor {
    next: usize,
}
impl ProbeCursor {
    pub(super) fn select(&mut self, keys: &[String]) -> Vec<String> {
        if keys.is_empty() {
            self.next = 0;
            return Vec::new();
        }
        let count = keys.len().min(4);
        let selected = (0..count)
            .map(|n| keys[(self.next + n) % keys.len()].clone())
            .collect();
        self.next = (self.next + count) % keys.len();
        selected
    }
}

#[derive(Default)]
pub(super) struct BackfillQueue {
    groups: std::collections::BTreeMap<String, Vec<ThreadId>>,
}
impl BackfillQueue {
    pub(super) fn insert(&mut self, key: String, id: ThreadId) {
        self.groups.entry(key).or_default().push(id);
    }
    pub(super) fn take(&mut self, count: usize) -> Vec<(String, Vec<ThreadId>)> {
        let keys: Vec<_> = self.groups.keys().take(count).cloned().collect();
        keys.into_iter()
            .filter_map(|key| self.groups.remove(&key).map(|ids| (key, ids)))
            .collect()
    }
}

impl FingerprintCadence {
    pub(super) fn take_if_due(&mut self, thread: &ThreadId, now: Instant, active: bool) -> bool {
        let interval = Duration::from_secs(if active { 5 * 60 } else { 15 * 60 });
        if self
            .reads
            .get(thread)
            .is_some_and(|last| now.saturating_duration_since(*last) < interval)
        {
            return false;
        }
        self.reads.insert(thread.clone(), now);
        true
    }

    pub(super) fn reset(&mut self, thread: &ThreadId) {
        self.reads.remove(thread);
    }
}
