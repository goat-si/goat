//! The host's background cold storage of idle threads: every [COLD_TICK_EVERY] one
//! [ColdMaintenance::tick] (at most 25 threads or 2 s) under [ColdPolicy::default] (idle 7 days).
//!
//! The host hands in a gate, asked before each tick: `None` ends the loop (the host is gone or
//! shutting down), `Some((store, busy))` runs a tick unless the machine is busy. The store is taken
//! per tick and never held between ticks, so a host dropped without a shutdown still closes its
//! store. An aborted task (shutdown) stops the blocking pass at the next thread ([StopOnDrop]).
//! Logs carry totals only.
//!
//! The host starts it with its real-engine services (`Host::start_real_server_services`), never in
//! fake-engine test hosts: under a paused tokio clock (`start_paused` tests) every tick would come at
//! once, back to back, and the loop would spin for the whole test.

use std::sync::Arc;
use std::time::Duration;

use super::{COLD_TICK_EVERY, ColdMaintenance, ColdPolicy, StopOnDrop, ThreadStore};

/// What the gate answers before a tick: the store to work on and whether the machine is busy.
pub type ColdGateAnswer = Option<(Arc<dyn ThreadStore>, bool)>;

/// Start the background loop (see the module docs). The caller tracks the task.
pub fn spawn_cold_maintenance(
    gate: impl FnMut() -> ColdGateAnswer + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    spawn_cold_maintenance_with(COLD_TICK_EVERY, ColdPolicy::default(), gate)
}

pub(super) fn spawn_cold_maintenance_with(
    every: Duration,
    policy: ColdPolicy,
    mut gate: impl FnMut() -> ColdGateAnswer + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut maintenance = ColdMaintenance::default();
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some((store, busy)) = gate() else { return };
            if busy {
                continue;
            }
            let (_stop_on_abort, stop) = StopOnDrop::new();
            let policy = policy.clone();
            let ran = tokio::task::spawn_blocking(move || {
                let stopped = || stop.load(std::sync::atomic::Ordering::SeqCst);
                let totals = maintenance.tick(&*store, &policy, &stopped);
                (maintenance, totals)
            })
            .await;
            let Ok((kept, totals)) = ran else { return };
            maintenance = kept;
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
