//! The host's background cold storage of idle threads: every [COLD_TICK_EVERY] one
//! [ColdMaintenance::tick] (at most 25 threads or 2 s) under [ColdPolicy::default] (idle 7 days).
//!
//! The host hands in a gate, asked before each tick: `None` ends the loop (the host is gone or
//! shutting down), `Some((store, hold))` runs a tick unless the machine is busy ([ColdHold]). Load
//! holds at most [COLD_MAX_HELD_TICKS] ticks in a row; memory, thermal or event loop pressure
//! holds every tick. Held ticks are logged once an hour. The store is taken
//! per tick and never held between ticks, so a host dropped without a shutdown still closes its
//! store. An aborted task (shutdown) stops the blocking pass at the next thread ([StopOnDrop]).
//! Logs carry totals only.
//!
//! The host starts it with its real-engine services (`Host::start_real_server_services`), never in
//! fake-engine test hosts: under a paused tokio clock (`start_paused` tests) every tick would come at
//! once, back to back, and the loop would spin for the whole test.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::StorageCompaction;

use super::{
    COLD_BACKLOG_HIGH, COLD_MAX_HELD_TICKS, COLD_TICK_EVERY, COLD_URGENT_IDLE, ColdHold,
    ColdMaintenance, ColdPolicy, StopOnDrop, ThreadStore,
};

/// What the gate answers before a tick: the store to work on and whether the tick should wait.
pub type ColdGateAnswer = Option<(Arc<dyn ThreadStore>, ColdHold)>;

/// What a tick did, for whoever shows it (the host diagnostics).
#[derive(Debug, Clone)]
pub enum ColdTick {
    /// Host pressure held it back.
    Held,
    Ran(StorageCompaction),
}

/// Start the background loop (see the module docs). The caller tracks the task. `observe` hears of
/// every tick, on the async runtime: it must be quick.
pub fn spawn_cold_maintenance(
    gate: impl FnMut() -> ColdGateAnswer + Send + 'static,
    observe: impl Fn(ColdTick) + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    spawn_cold_maintenance_with(COLD_TICK_EVERY, ColdPolicy::default(), gate, observe)
}

pub(super) fn spawn_cold_maintenance_with(
    every: Duration,
    policy: ColdPolicy,
    mut gate: impl FnMut() -> ColdGateAnswer + Send + 'static,
    observe: impl Fn(ColdTick) + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut maintenance = ColdMaintenance::default();
        let mut held_ticks = 0u32;
        let mut backlog = 0u64;
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some((store, hold)) = gate() else { return };
            let holds = match hold {
                ColdHold::Clear | ColdHold::Urgent => false,
                ColdHold::Bounded => backlog < COLD_BACKLOG_HIGH,
                ColdHold::Always => true,
            };
            if holds {
                let log_now = held_ticks > 0 && held_ticks.is_multiple_of(COLD_MAX_HELD_TICKS);
                if hold == ColdHold::Always || held_ticks < COLD_MAX_HELD_TICKS {
                    held_ticks = held_ticks.saturating_add(1);
                    if log_now {
                        tracing::warn!(held_ticks, "cold storage is still held by host pressure");
                    }
                    observe(ColdTick::Held);
                    continue;
                }
                tracing::warn!(
                    held_ticks,
                    "cold storage runs one bounded tick on a busy machine"
                );
            }
            held_ticks = 0;
            let (_stop_on_abort, stop) = StopOnDrop::new();
            let mut policy = policy.clone();
            if hold == ColdHold::Urgent {
                policy.min_idle = policy.min_idle.min(COLD_URGENT_IDLE);
            }
            let ran = tokio::task::spawn_blocking(move || {
                let stopped = || stop.load(std::sync::atomic::Ordering::SeqCst);
                let totals = maintenance.tick(&*store, &policy, &stopped);
                (maintenance, totals)
            })
            .await;
            let Ok((kept, totals)) = ran else { return };
            maintenance = kept;
            if let Some(t) = &totals {
                backlog = t.remaining;
                observe(ColdTick::Ran(t.clone()));
            }
            if let Some(t) = totals.filter(|t| t.threads_compacted + t.threads_failed > 0) {
                tracing::info!(
                    compacted = t.threads_compacted,
                    failed = t.threads_failed,
                    skipped = t.threads_skipped,
                    remaining = t.remaining,
                    held_back = maintenance.held_back(),
                    log_bytes_before = t.log_bytes_before,
                    log_bytes_after = t.log_bytes_after,
                    loose_files_removed = t.loose_files_removed,
                    loose_bytes_removed = t.loose_bytes_removed,
                    "cold storage tick"
                );
            }
        }
    })
}
