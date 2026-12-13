//! `MemoryService` Pressure Dream: admission on L1 slot pressure and the coalescing trigger worker.

use super::*;
use crate::memory::dream::{DreamModelPolicy, PressureDreamOutcome};
use goat2_memory::l1_pressure::{
    L1_PRESSURE_THRESHOLD_PERMILLE, PRESSURE_DREAM_SPACING, max_pressure_permille,
    measure_shared_l1_pressure, pressure_spacing_ok,
};

/// How often a waiting Pressure Dream worker checks whether the running dream finished.
const PRESSURE_IDLE_POLL: Duration = Duration::from_secs(2);

/// Shared L1 files whose writes can create prompt-slot pressure.
pub(super) fn is_shared_l1_path(path: &str) -> bool {
    matches!(path, "USER.md" | "MEMORY.md")
}

impl MemoryService {
    /// Whether a Pressure Dream request is pending or a worker owns one (tests only).
    #[cfg(test)]
    pub(crate) fn pressure_trigger_armed(&self) -> bool {
        self.pressure_pending.load(Ordering::SeqCst) || self.pressure_worker.load(Ordering::SeqCst)
    }

    /// Runs a zero-LLM Pressure Dream when a shared L1 slot is at least 80% full, the 1-hour
    /// pressure spacing has passed and no other dream holds the slot. Skips report why.
    pub async fn run_pressure_dream_if_due(
        &self,
        now: DateTime<Utc>,
    ) -> Result<PressureDreamOutcome, MemoryError> {
        if !self.is_enabled() {
            return Ok(PressureDreamOutcome::Skipped("memory_disabled"));
        }
        if !self.is_dream_enabled() {
            return Ok(PressureDreamOutcome::Skipped("dream_disabled"));
        }
        let root = self.memory_root.clone();
        let cursor_store = self.dream.cursor_store();
        let (readings, cursor) = tokio::task::spawn_blocking(move || {
            Ok::<_, MemoryError>((measure_shared_l1_pressure(&root), cursor_store.load()?))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
        if max_pressure_permille(&readings) < L1_PRESSURE_THRESHOLD_PERMILLE {
            return Ok(PressureDreamOutcome::Skipped("below_threshold"));
        }
        // Cheap early check; the run re-checks and stamps under the cursor lock.
        let last = cursor
            .last_pressure_dream_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let since = self.dream.since_last_pressure_admit();
        if !pressure_spacing_ok(now, last, since, PRESSURE_DREAM_SPACING) {
            return Ok(PressureDreamOutcome::Skipped("spacing"));
        }
        let opts = TransactionalDreamOptions {
            pressure_only: true,
            require_l1_approval: self.dream_require_l1_approval(),
            episodic_retention: self.episodic_retention(),
            model_policy: Some(DreamModelPolicy::DeterministicOnly),
            ..TransactionalDreamOptions::default()
        };
        let res = self.run_transactional_dream_at(opts, now).await?;
        Ok(match res.note.as_deref() {
            Some("pressure_dream") => PressureDreamOutcome::Ran(Box::new(res)),
            Some("already_running") => PressureDreamOutcome::Skipped("already_running"),
            Some("pressure_spacing_not_met") => PressureDreamOutcome::Skipped("spacing"),
            Some("memory_disabled") => PressureDreamOutcome::Skipped("memory_disabled"),
            Some("cancelled") => PressureDreamOutcome::Skipped("cancelled"),
            Some("fenced_out_by_newer_epoch_or_lost_leadership") => {
                PressureDreamOutcome::Skipped("fenced_out")
            }
            _ => PressureDreamOutcome::Skipped("not_leader"),
        })
    }

    /// Asks for a Pressure Dream check (after turn settlement or a shared L1 write). Does nothing
    /// unless the automatic transactional dream scheduler runs. Triggers coalesce: a check that
    /// arrives while one runs, or while another dream holds the slot, is kept and re-evaluated
    /// once the slot is free.
    pub fn maybe_trigger_pressure_dream(&self) {
        if self
            .dream_scheduler
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_none()
        {
            return;
        }
        self.pressure_pending.store(true, Ordering::SeqCst);
        if self
            .pressure_worker
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => {
                rt.spawn(pressure_worker(self.self_weak.clone()));
            }
            Err(_) => self.pressure_worker.store(false, Ordering::SeqCst),
        }
    }
}

/// Drains pending Pressure Dream checks. Hand-off with [`MemoryService::maybe_trigger_pressure_dream`]:
/// the trigger stores `pending` before trying to claim the worker, and the worker releases the
/// worker flag before re-reading `pending`, so one of them always sees the other.
async fn pressure_worker(weak: std::sync::Weak<MemoryService>) {
    loop {
        loop {
            let Some(svc) = weak.upgrade() else {
                return;
            };
            if !svc.pressure_pending.swap(false, Ordering::SeqCst) {
                break;
            }
            match svc.run_pressure_dream_if_due(Utc::now()).await {
                Ok(PressureDreamOutcome::Skipped("already_running")) => {
                    // Keep the request and wake immediately when the running dream or recovery
                    // clears the slot (with a 2s fallback for tests that toggle `running` directly).
                    svc.pressure_pending.store(true, Ordering::SeqCst);
                    let mut running_rx = svc.dream.watch_running();
                    if !svc.dream.is_running() {
                        continue;
                    }
                    drop(svc);
                    loop {
                        tokio::select! {
                            res = running_rx.changed() => {
                                if res.is_err() {
                                    return;
                                }
                            }
                            _ = tokio::time::sleep(PRESSURE_IDLE_POLL) => {}
                        }
                        let Some(svc) = weak.upgrade() else {
                            return;
                        };
                        if !svc.dream.is_running() {
                            break;
                        }
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(target: "goat2_host_memory::memory::dream", %err, "pressure dream failed");
                }
            }
        }
        let Some(svc) = weak.upgrade() else {
            return;
        };
        svc.pressure_worker.store(false, Ordering::SeqCst);
        if !svc.pressure_pending.load(Ordering::SeqCst)
            || svc
                .pressure_worker
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
    }
}
