//! The idle budget of live threads on this host. The state and the rules are in
//! [goat2_host_ports::core::live_threads].

use goat2_contracts::ThreadId;
use goat2_host_kit::armed_timer::over_budget_once_viewers_leave;
#[cfg(test)]
use goat2_host_ports::core::live_threads::residency;
#[cfg(test)]
pub(super) use goat2_host_ports::core::live_threads::ring_bytes;
pub use goat2_host_ports::core::live_threads::{
    LIVE_IDLE_BUDGET_BYTES, LIVE_SWEEP_INTERVAL, LiveResidency,
};
pub(super) use goat2_host_ports::core::live_threads::{enforce, entry_bytes, is_hot, next_use};

impl super::Host {
    /// Enforce the idle budget now (what the periodic sweep runs).
    pub(crate) fn sweep_live(&self) -> Vec<ThreadId> {
        let mut live = self.inner.live.lock().expect("live");
        enforce(&mut live, self.inner.opts.live_idle_budget_bytes)
    }

    /// Part 4 P4-D: whether `id` holds the one warm slot for idle engines: of the threads someone
    /// watches (a live receiver), the one watched or created last.
    pub(crate) fn holds_warm_slot(&self, id: &ThreadId) -> bool {
        let live = self.inner.live.lock().expect("live");
        let watched = live
            .iter()
            .filter(|(_, entry)| entry.tx.receiver_count() > 0)
            .map(|(thread, entry)| (thread, entry.last_use));
        goat2_host_kit::idle_reclaim::warm_slot(watched) == Some(id)
    }

    /// Every [LIVE_SWEEP_INTERVAL] while idle rings are over the budget or would be once viewers
    /// leave (Perf-R8; a watch wakes it): drop idle rings over it whose viewers left since.
    pub(crate) fn spawn_live_sweep(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            let armed = || {
                let live = host.inner.live.lock().unwrap_or_else(|e| e.into_inner());
                let entries = live
                    .values()
                    .map(|e| (entry_bytes(e), is_hot(e), e.tx.receiver_count() > 0));
                over_budget_once_viewers_leave(entries, host.inner.opts.live_idle_budget_bytes)
            };
            let sweep = || drop(host.sweep_live());
            let timer = &host.inner.pressure.live_sweep;
            timer.run(LIVE_SWEEP_INTERVAL, armed, sweep).await;
        });
        self.track(&task);
    }
}

#[cfg(test)]
impl super::Host {
    /// The live map by tier (tests and the devlog measurements).
    pub(crate) fn live_residency(&self) -> LiveResidency {
        residency(&self.inner.live.lock().expect("live"))
    }

    pub(crate) fn has_live_entry(&self, id: &ThreadId) -> bool {
        self.inner.live.lock().expect("live").contains_key(id)
    }
}
