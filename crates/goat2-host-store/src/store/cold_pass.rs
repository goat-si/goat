//! One cold-storage pass over a store's idle threads: the background maintenance of the host,
//! `compact_storage` (Settings > Storage > Compact storage) and `goat2 doctor --storage` all run
//! [run_cold_pass], so they count and skip threads the same way.
//!
//! A pass takes [ThreadStore::cold_candidates] and runs [ThreadStore::compact_cold_thread] on each
//! until its thread or time limit. A thread that fails or is skipped is held back for
//! [COLD_RETRY_AFTER] by the [ColdBackoff] the caller keeps, so a background pass never retries it
//! in a loop. Logs carry thread ids and totals only, never thread content.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{StorageCompaction, ThreadId};

use super::{ColdPolicy, ColdReport, StoreError, ThreadStore};

/// How long a thread that failed or was skipped waits before a pass with the same backoff tries
/// it again.
pub const COLD_RETRY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// How often the host's background pass runs, and its bounds (a low-priority trickle: at most
/// [COLD_TICK_MAX_THREADS] threads or [COLD_TICK_BUDGET] of work per tick).
pub const COLD_TICK_EVERY: Duration = Duration::from_secs(15 * 60);
pub const COLD_TICK_MAX_THREADS: usize = 25;
pub const COLD_TICK_BUDGET: Duration = Duration::from_secs(2);

/// Ticks in a row that load may hold before one bounded tick runs anyway (an hour at
/// [COLD_TICK_EVERY]): a machine that is always busy would otherwise never compact anything.
pub const COLD_MAX_HELD_TICKS: u32 = 4;

/// Threads left after a tick from which on load holds no tick at all until fewer are left.
pub const COLD_BACKLOG_HIGH: u64 = 200;

/// How long a thread must be idle while the disk is low ([ColdHold::Urgent]).
pub const COLD_URGENT_IDLE: Duration = Duration::from_secs(24 * 60 * 60);

/// The bounds of one pass. The deadline is checked between threads: a thread being compacted
/// when it passes is finished first. Only threads the pass changed, failed on or skipped count
/// against `max_threads`: a finished thread that is checked again must not use the limit up.
#[derive(Debug, Clone, Copy)]
pub struct ColdPassLimits {
    pub max_threads: usize,
    pub deadline: Option<Instant>,
}

impl ColdPassLimits {
    /// No thread or time limit (`goat2 doctor --storage` with the host stopped).
    pub fn unbounded() -> Self {
        Self {
            max_threads: usize::MAX,
            deadline: None,
        }
    }
}

/// The cold policy for "idle for `days` days" (`None`: [ColdPolicy::default], 7 days). An
/// archived thread counts as idle after the default day, or after `days` when that is shorter.
pub fn cold_policy_for_days(days: Option<u32>) -> ColdPolicy {
    let mut policy = ColdPolicy::default();
    if let Some(days) = days {
        let idle = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
        policy.min_idle = idle;
        policy.archived_min_idle = policy.archived_min_idle.min(idle);
    }
    policy
}

/// Threads a pass held back after a failure or a skip, and until when.
#[derive(Debug)]
pub struct ColdBackoff {
    until: HashMap<ThreadId, Instant>,
    retry_after: Duration,
}

impl Default for ColdBackoff {
    fn default() -> Self {
        Self::new(COLD_RETRY_AFTER)
    }
}

impl ColdBackoff {
    pub fn new(retry_after: Duration) -> Self {
        Self {
            until: HashMap::new(),
            retry_after,
        }
    }

    /// Threads held back now.
    pub fn held(&self) -> usize {
        let now = Instant::now();
        self.until.values().filter(|until| **until > now).count()
    }

    fn hold(&mut self, id: ThreadId) {
        self.until.insert(id, Instant::now() + self.retry_after);
    }
}

/// One pass over the idle threads of `store` under `policy`. `Err` (nothing done) when the
/// store takes no writes now (read-only data folder) and this is not a dry run. `stop` is asked
/// between threads (host shutdown).
pub fn run_cold_pass(
    store: &dyn ThreadStore,
    policy: &ColdPolicy,
    limits: ColdPassLimits,
    dry_run: bool,
    backoff: &mut ColdBackoff,
    stop: &dyn Fn() -> bool,
) -> Result<StorageCompaction, String> {
    if !dry_run && let Some(why) = store.write_refusal() {
        return Err(why);
    }
    let now = Instant::now();
    backoff.until.retain(|_, until| *until > now);
    let candidates: Vec<ThreadId> = store
        .cold_candidates(policy)
        .into_iter()
        .filter(|id| !backoff.until.contains_key(id))
        .collect();
    let mut totals = StorageCompaction {
        dry_run,
        candidates: candidates.len() as u64,
        ..StorageCompaction::default()
    };
    if dry_run {
        totals.remaining = totals.candidates;
        return Ok(totals);
    }
    let mut started = 0usize;
    for id in candidates {
        let out_of_time = limits.deadline.is_some_and(|d| Instant::now() >= d);
        if started >= limits.max_threads || out_of_time || stop() {
            totals.remaining += 1;
            continue;
        }
        started += 1;
        match store.compact_cold_thread(&id, policy) {
            Ok(report) => {
                add_report(&mut totals, &report);
                if let Some(reason) = &report.skipped {
                    totals.threads_skipped += 1;
                    tracing::info!(thread = %id, %reason, "cold storage left a thread as it was");
                    backoff.hold(id);
                } else {
                    totals.threads_compacted += 1;
                    if !changed(&report) {
                        started -= 1;
                    }
                }
            }
            // Deleted since the candidates were read: nothing to do.
            Err(StoreError::ThreadMissing(_)) => {}
            Err(err) => {
                totals.threads_failed += 1;
                tracing::warn!(thread = %id, %err, "cold storage failed for a thread; held back");
                backoff.hold(id);
            }
        }
    }
    if !stop() && limits.deadline.is_none_or(|d| Instant::now() < d) {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        if let Ok(retention) =
            store.prune_old_steps(&super::StepRetentionPolicy::default(), now_ms, 8, stop)
            && retention.steps_pruned > 0
        {
            let unlinked_blobs = retention
                .pruned
                .iter()
                .filter(|s| s.blob_path.is_some())
                .count() as u64;
            totals.loose_files_removed = totals.loose_files_removed.saturating_add(unlinked_blobs);
            totals.loose_bytes_removed = totals
                .loose_bytes_removed
                .saturating_add(retention.bytes_reclaimed);
            tracing::info!(
                steps_pruned = retention.steps_pruned,
                bytes_reclaimed = retention.bytes_reclaimed,
                "step retention pruned completed idle steps"
            );
        }
    }
    Ok(totals)
}

/// Whether the pass did any work on the thread, or found it finished already.
fn changed(report: &ColdReport) -> bool {
    report.log_sealed || report.blobs_packed > 0 || report.loose_files_removed > 0
}

fn add_report(totals: &mut StorageCompaction, report: &ColdReport) {
    totals.log_bytes_before += report.log_bytes_before;
    totals.log_bytes_after += report.log_bytes_after;
    totals.blobs_packed += report.blobs_packed;
    totals.blob_bytes_packed += report.blob_bytes_packed;
    totals.loose_files_removed += report.loose_files_removed;
    totals.loose_bytes_removed += report.loose_bytes_removed;
    totals.pack_bytes += report.pack_bytes;
}

/// The host's background cold-storage pass: one bounded tick every [COLD_TICK_EVERY], with the
/// backoff kept across ticks.
#[derive(Debug, Default)]
pub struct ColdMaintenance {
    backoff: ColdBackoff,
}

impl ColdMaintenance {
    /// One tick: at most [COLD_TICK_MAX_THREADS] threads or [COLD_TICK_BUDGET] of work. `None`
    /// when the store takes no writes now. Blocking: call it from `spawn_blocking`.
    pub fn tick(
        &mut self,
        store: &dyn ThreadStore,
        policy: &ColdPolicy,
        stop: &dyn Fn() -> bool,
    ) -> Option<StorageCompaction> {
        let limits = ColdPassLimits {
            max_threads: COLD_TICK_MAX_THREADS,
            deadline: Some(Instant::now() + COLD_TICK_BUDGET),
        };
        run_cold_pass(store, policy, limits, false, &mut self.backoff, stop).ok()
    }

    /// Threads held back after a failure or a skip.
    pub fn held_back(&self) -> usize {
        self.backoff.held()
    }
}

/// Raises its flag when dropped. The async side of a background tick holds it while the blocking
/// pass runs, so an aborted task (host shutdown) stops the pass at the next thread.
#[derive(Debug)]
pub struct StopOnDrop(Arc<AtomicBool>);

impl StopOnDrop {
    /// The guard and the flag the pass reads.
    pub fn new() -> (Self, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (Self(flag.clone()), flag)
    }
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Whether a background tick waits for a quieter moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColdHold {
    Clear,
    /// The disk is low: the tick runs whatever the load, for threads idle for [COLD_URGENT_IDLE].
    Urgent,
    /// Load or CPU pressure, which one bounded tick cannot make noticeably worse: it waits, at
    /// most [COLD_MAX_HELD_TICKS] in a row.
    Bounded,
    /// The machine is short of memory (a pack can hold 256 MiB), hot or stalling: it waits as
    /// long as that lasts.
    Always,
}

/// Any CPU, memory, load, event loop or thermal pressure holds a tick. Disk pressure is a reason
/// to run (cold storage frees disk): it outweighs load and CPU.
pub fn cold_tick_held_by(reasons: &[goat2_host_kit::pressure::Reason]) -> ColdHold {
    use goat2_host_kit::pressure::{Level, Signal};
    let mut hold = ColdHold::Clear;
    let mut disk_low = false;
    for r in reasons {
        match (r.signal, r.level) {
            (_, Level::Ok) => {}
            (Signal::Disk, _) => disk_low = true,
            (Signal::Load | Signal::Cpu, _) => hold = ColdHold::Bounded,
            (Signal::Memory | Signal::Thermal | Signal::EventLoop, _) => return ColdHold::Always,
        }
    }
    if disk_low { ColdHold::Urgent } else { hold }
}
