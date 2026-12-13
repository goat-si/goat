//! Bounded concurrency, backpressure, per-peer backoff, and panic-safe worker recovery for
//! `GOAT2_POOL` replication (`pool_sync`).
//!
//! `GOAT2_POOL` is on by default (`GOAT2_POOL=0|false|off` disables). To keep default-on Pool
//! replication safe on multi-machine fleets and under slow or unreachable peers:
//! - Outbound replica pushes run concurrently up to [`MAX_CONCURRENT_REPLICA_PUSHES`] via a
//!   bounded semaphore, so one dead peer never stalls delivery to healthy peers while mesh
//!   fan-out remains strictly bounded.
//! - Inbound replica receives (`receive_with`) acquire a bounded permit via
//!   `try_acquire_owned()` ([`MAX_INFLIGHT_REPLICA_RECEIVES`]) before waiting on the replica
//!   file lock; saturated hosts fail fast with a retryable backpressure refusal.
//! - Unreachable or retryably-refusing peers enter bounded exponential backoff
//!   ([`PeerBackoffTracker`], `2 s ..= 60 s`, capped at [`MAX_TRACKED_PEERS`]) and reset
//!   immediately on delivery or a newer brain fence.
//! - The single replication worker started by [`super::pool_sync::kick`] runs under a RAII
//!   drop guard so a panic inside a step resets `pool_sync_running` and `pool_sync_worker`,
//!   allowing subsequent kicks to recover automatically.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::Serialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Maximum concurrent outbound replica pushes per host.
pub const MAX_CONCURRENT_REPLICA_PUSHES: usize = 4;

/// Maximum concurrent inbound replica receive requests before failing fast with backpressure.
pub const MAX_INFLIGHT_REPLICA_RECEIVES: usize = 8;

/// Initial per-peer backoff after a transient push failure (2 seconds).
pub const INITIAL_PEER_BACKOFF_MS: u64 = 2_000;

/// Maximum per-peer backoff after repeated transient push failures (60 seconds).
pub const MAX_PEER_BACKOFF_MS: u64 = 60_000;

/// Hard upper bound on tracked peers in [`PeerBackoffTracker`] to prevent unbounded memory growth.
pub const MAX_TRACKED_PEERS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PeerBackoffEntry {
    failures: u32,
    next_retry_at_ms: u64,
    last_fence: u64,
}

/// Bounded per-peer exponential backoff tracker for transient outbound replica push failures.
#[derive(Debug, Default)]
pub struct PeerBackoffTracker {
    entries: HashMap<String, PeerBackoffEntry>,
}

impl PeerBackoffTracker {
    /// Returns `true` when `peer` is still inside its backoff window for `fence` at `now_ms`.
    /// A strictly newer brain `fence` clears stale backoff immediately so failover pushes proceed.
    pub fn should_skip(&mut self, peer: &str, fence: u64, now_ms: u64) -> bool {
        let Some(entry) = self.entries.get(peer).copied() else {
            return false;
        };
        if fence > entry.last_fence {
            self.entries.remove(peer);
            return false;
        }
        now_ms < entry.next_retry_at_ms
    }

    /// Clears backoff for `peer` after a successful or permanently-settled push.
    pub fn record_success(&mut self, peer: &str) {
        self.entries.remove(peer);
    }

    /// Records a transient failure for `peer` and returns the backoff delay in milliseconds.
    pub fn record_failure(&mut self, peer: &str, fence: u64, now_ms: u64) -> u64 {
        if !self.entries.contains_key(peer) && self.entries.len() >= MAX_TRACKED_PEERS {
            self.evict_one();
        }
        let prev = self.entries.get(peer).copied();
        let failures = match prev {
            Some(e) if e.last_fence == fence => e.failures.saturating_add(1),
            _ => 1,
        };
        let shift = failures.saturating_sub(1).min(16);
        let delay = INITIAL_PEER_BACKOFF_MS
            .saturating_mul(1u64 << shift)
            .min(MAX_PEER_BACKOFF_MS);
        self.entries.insert(
            peer.to_owned(),
            PeerBackoffEntry {
                failures,
                next_retry_at_ms: now_ms.saturating_add(delay),
                last_fence: fence,
            },
        );
        delay
    }

    /// Number of peers currently tracked in backoff.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_one(&mut self) {
        if let Some(oldest_key) = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.next_retry_at_ms)
            .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
    }
}

/// Redaction-safe snapshot of Pool concurrency and backpressure metrics for diagnostics / Support Share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolBackpressureSnapshot {
    pub max_concurrent_pushes: usize,
    pub max_inflight_receives: usize,
    pub inflight_pushes: usize,
    pub inflight_receives: usize,
    pub backed_off_peers: usize,
    pub backpressure_rejects: u64,
    pub peer_backoff_skips: u64,
    pub worker_panics_recovered: u64,
}

/// Per-host Pool concurrency and backpressure controller stored on [`super::BotState`].
#[derive(Debug)]
pub struct PoolBackpressure {
    max_concurrent_pushes: usize,
    max_inflight_receives: usize,
    push_semaphore: Arc<Semaphore>,
    receive_semaphore: Arc<Semaphore>,
    peer_backoff: Mutex<PeerBackoffTracker>,
    backpressure_rejects: AtomicU64,
    peer_backoff_skips: AtomicU64,
    worker_panics_recovered: AtomicU64,
}

impl Default for PoolBackpressure {
    fn default() -> Self {
        Self::new(MAX_CONCURRENT_REPLICA_PUSHES, MAX_INFLIGHT_REPLICA_RECEIVES)
    }
}

impl PoolBackpressure {
    pub fn new(max_concurrent_pushes: usize, max_inflight_receives: usize) -> Self {
        let pushes = max_concurrent_pushes.max(1);
        let receives = max_inflight_receives.max(1);
        Self {
            max_concurrent_pushes: pushes,
            max_inflight_receives: receives,
            push_semaphore: Arc::new(Semaphore::new(pushes)),
            receive_semaphore: Arc::new(Semaphore::new(receives)),
            peer_backoff: Mutex::new(PeerBackoffTracker::default()),
            backpressure_rejects: AtomicU64::new(0),
            peer_backoff_skips: AtomicU64::new(0),
            worker_panics_recovered: AtomicU64::new(0),
        }
    }

    /// Tries to acquire an inbound replica receive slot without waiting.
    /// Returns `None` when saturated so the receiver fails fast with retryable backpressure.
    pub fn try_acquire_receive(&self) -> Option<OwnedSemaphorePermit> {
        match self.receive_semaphore.clone().try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => {
                self.backpressure_rejects.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Semaphore limiting concurrent outbound replica pushes.
    pub fn push_semaphore(&self) -> Arc<Semaphore> {
        Arc::clone(&self.push_semaphore)
    }

    pub fn should_skip_peer(&self, peer: &str, fence: u64, now_ms: u64) -> bool {
        let skipped = self
            .peer_backoff
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .should_skip(peer, fence, now_ms);
        if skipped {
            self.peer_backoff_skips.fetch_add(1, Ordering::Relaxed);
        }
        skipped
    }

    pub fn record_peer_success(&self, peer: &str) {
        self.peer_backoff
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_success(peer);
    }

    pub fn record_peer_failure(&self, peer: &str, fence: u64, now_ms: u64) -> u64 {
        self.peer_backoff
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .record_failure(peer, fence, now_ms)
    }

    pub fn record_worker_panic(&self) {
        self.worker_panics_recovered.fetch_add(1, Ordering::Relaxed);
    }

    /// Snapshot of bounded concurrency limits and runtime counters.
    pub fn snapshot(&self) -> PoolBackpressureSnapshot {
        let backed_off_peers = self
            .peer_backoff
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        PoolBackpressureSnapshot {
            max_concurrent_pushes: self.max_concurrent_pushes,
            max_inflight_receives: self.max_inflight_receives,
            inflight_pushes: self
                .max_concurrent_pushes
                .saturating_sub(self.push_semaphore.available_permits()),
            inflight_receives: self
                .max_inflight_receives
                .saturating_sub(self.receive_semaphore.available_permits()),
            backed_off_peers,
            backpressure_rejects: self.backpressure_rejects.load(Ordering::Relaxed),
            peer_backoff_skips: self.peer_backoff_skips.load(Ordering::Relaxed),
            worker_panics_recovered: self.worker_panics_recovered.load(Ordering::Relaxed),
        }
    }
}

/// Runs `op` across `targets` concurrently while enforcing the bounded permit ceiling of `sem`.
pub async fn run_bounded<T, R, Fut>(
    sem: Arc<Semaphore>,
    targets: Vec<T>,
    mut op: impl FnMut(T) -> Fut,
) -> Vec<(T, R)>
where
    T: Clone,
    Fut: Future<Output = R>,
{
    let mut in_flight = FuturesUnordered::new();
    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        // Drive the pushes already in flight while waiting for a slot: awaiting a permit without
        // polling them would wait forever once every permit is held by an unpolled future.
        let permit = loop {
            if let Ok(permit) = Arc::clone(&sem).try_acquire_owned() {
                break Some(permit);
            }
            match in_flight.next().await {
                Some(item) => results.push(item),
                None => break Arc::clone(&sem).acquire_owned().await.ok(),
            }
        };
        let Some(permit) = permit else {
            break;
        };
        let fut = op(target.clone());
        in_flight.push(async move {
            let _permit = permit;
            let outcome = fut.await;
            (target, outcome)
        });
    }
    while let Some(item) = in_flight.next().await {
        results.push(item);
    }
    results
}

/// RAII guard for the single Pool replication worker task: always resets `pool_sync_running`
/// and `pool_sync_worker` on normal exit or panic so replication never wedges until restart.
pub(crate) struct SyncWorkerGuard<'a> {
    running: &'a AtomicBool,
    worker: &'a AtomicBool,
    backpressure: &'a PoolBackpressure,
}

impl<'a> SyncWorkerGuard<'a> {
    pub(crate) fn new(
        running: &'a AtomicBool,
        worker: &'a AtomicBool,
        backpressure: &'a PoolBackpressure,
    ) -> Self {
        Self {
            running,
            worker,
            backpressure,
        }
    }
}

impl Drop for SyncWorkerGuard<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.backpressure.record_worker_panic();
        }
        self.running.store(false, Ordering::Release);
        self.worker.store(false, Ordering::Release);
    }
}

/// RAII guard for a single replication step so `pool_sync_running` stays accurate across awaits.
pub(crate) struct SyncStepGuard<'a> {
    running: &'a AtomicBool,
}

impl<'a> SyncStepGuard<'a> {
    pub(crate) fn enter(running: &'a AtomicBool) -> Self {
        running.store(true, Ordering::Release);
        Self { running }
    }
}

impl Drop for SyncStepGuard<'_> {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    #[tokio::test]
    async fn bounded_fanout_respects_concurrency_cap_and_runs_in_parallel() {
        let sem = Arc::new(Semaphore::new(4));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let targets: Vec<String> = (0..10).map(|i| format!("peer-{i}")).collect();

        let results = run_bounded(sem, targets, |peer| {
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            async move {
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(25)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                peer.len()
            }
        })
        .await;

        assert_eq!(results.len(), 10);
        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            observed_peak <= 4,
            "concurrency exceeded cap 4: observed peak {observed_peak}"
        );
        assert!(
            observed_peak >= 2,
            "expected concurrent fan-out, observed peak {observed_peak}"
        );
    }

    #[test]
    fn inbound_receive_backpressure_fails_fast_when_saturated() {
        let bp = PoolBackpressure::new(4, 2);
        let p1 = bp.try_acquire_receive().expect("slot 1");
        let p2 = bp.try_acquire_receive().expect("slot 2");
        assert!(bp.try_acquire_receive().is_none(), "slot 3 must fail fast");
        assert_eq!(bp.snapshot().backpressure_rejects, 1);
        assert_eq!(bp.snapshot().inflight_receives, 2);
        drop(p1);
        assert!(bp.try_acquire_receive().is_some(), "slot freed after drop");
        drop(p2);
    }

    #[test]
    fn peer_backoff_grows_exponentially_resets_on_new_fence_and_caps_map_size() {
        let mut tracker = PeerBackoffTracker::default();
        assert_eq!(tracker.record_failure("m-1", 10, 1_000), 2_000);
        assert!(tracker.should_skip("m-1", 10, 2_999));
        assert!(!tracker.should_skip("m-1", 10, 3_000));

        assert_eq!(tracker.record_failure("m-1", 10, 3_000), 4_000);
        assert_eq!(tracker.record_failure("m-1", 10, 7_000), 8_000);
        // Newer fence clears stale backoff immediately.
        assert!(!tracker.should_skip("m-1", 11, 7_500));
        assert!(tracker.is_empty());

        // Cap enforcement at MAX_TRACKED_PEERS.
        for i in 0..(MAX_TRACKED_PEERS + 32) {
            tracker.record_failure(&format!("peer-{i}"), 1, 10_000 + i as u64);
        }
        assert_eq!(tracker.len(), MAX_TRACKED_PEERS);
    }

    #[test]
    fn sync_worker_guard_resets_flags_and_counts_panic() {
        let running = AtomicBool::new(true);
        let worker = AtomicBool::new(true);
        let bp = PoolBackpressure::default();

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _worker_guard = SyncWorkerGuard::new(&running, &worker, &bp);
            let _step_guard = SyncStepGuard::enter(&running);
            panic!("simulated sync step failure");
        }));

        assert!(res.is_err());
        assert!(!running.load(Ordering::Acquire));
        assert!(!worker.load(Ordering::Acquire));
        assert_eq!(bp.snapshot().worker_panics_recovered, 1);
    }
}
