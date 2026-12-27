//! Single-flight admission for "Dream now" runs started in the background, and the settled-run
//! outcomes the memory status publishes (`dreamRecentOutcomes`).
//!
//! `memory_dream_now` used to await the whole run (30-180 s with an LLM) before it answered, past the
//! client's 15 s command timeout. It now claims the engine's run slot here, answers with the run id,
//! and the run settles in the background; every admitted id gets an outcome, including skips,
//! cancellation, errors and a panicking run task.

use std::collections::VecDeque;

use goat2_contracts::{MEMORY_DREAM_RECENT_OUTCOMES_MAX, MemoryDreamRunOutcome};

use super::*;

/// Holds the engine's single dreaming slot for one admitted run. Dropping it frees the slot the
/// same way [`RunningGuard`] does, so a panicking run never leaves Dreaming stuck.
pub struct DreamAdmission {
    engine: Arc<MemoryDreamEngine>,
    run_id: String,
}

impl DreamAdmission {
    /// The id the run's report and outcome carry.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub(super) fn is_for(&self, engine: &MemoryDreamEngine) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.engine), engine)
    }
}

impl Drop for DreamAdmission {
    fn drop(&mut self) {
        self.engine.release_slot();
    }
}

/// Recently settled runs, newest first.
#[derive(Default)]
pub(super) struct RecentOutcomes(VecDeque<MemoryDreamRunOutcome>);

impl MemoryDreamEngine {
    /// Claims the single run slot (shared by transactional runs, the legacy cycle and recovery).
    /// Claim, release and [`Self::cancel_current_dream`] hold the `active_run_id` lock, so a Cancel
    /// lands either on the run that holds the slot or on none, never on the next run.
    pub(super) fn claim_slot(&self, run_id: Option<String>) -> bool {
        let mut active = self.active_run_id.lock().unwrap_or_else(|p| p.into_inner());
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        *active = run_id;
        self.running_tx.send_replace(true);
        true
    }

    /// Waits until no run or recovery holds the slot, then claims it without a run id.
    pub(super) async fn claim_slot_when_free(&self) {
        let mut running = self.running_tx.subscribe();
        while !self.claim_slot(None) {
            // Never an error: `self` owns the sender.
            let _ = running.wait_for(|busy| !*busy).await;
        }
    }

    /// Frees the slot: the stage and run id first, then `running`, so a run admitted right after
    /// never has its state cleared by the previous one. Watchers hear `false` after `is_running()`
    /// already says so.
    pub(super) fn release_slot(&self) {
        let mut active = self.active_run_id.lock().unwrap_or_else(|p| p.into_inner());
        *active = None;
        self.stage_tx.send_replace(None);
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
        self.running_tx.send_replace(false);
    }

    /// Claims the run slot for a new run id, or `None` while any run or recovery holds it. A Cancel
    /// that arrives after this returns cancels the admitted run before or during its first stage.
    pub fn try_admit(self: &Arc<Self>) -> Option<DreamAdmission> {
        let run_id = format!("dream-{}", Uuid::new_v4().simple());
        if !self.claim_slot(Some(run_id.clone())) {
            return None;
        }
        Some(DreamAdmission {
            engine: Arc::clone(self),
            run_id,
        })
    }

    /// Id of the transactional run holding the slot (`None` when idle, recovering or running the
    /// legacy cycle).
    pub fn active_run_id(&self) -> Option<String> {
        self.active_run_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Recently settled runs, newest first, at most `MEMORY_DREAM_RECENT_OUTCOMES_MAX`.
    pub fn recent_outcomes(&self) -> Vec<MemoryDreamRunOutcome> {
        let recent = self
            .recent_outcomes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        recent.0.iter().cloned().collect()
    }

    /// Publishes how a run ended; a later outcome for the same id replaces the earlier one.
    pub(crate) fn record_outcome(&self, outcome: MemoryDreamRunOutcome) {
        let mut recent = self
            .recent_outcomes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        recent.0.retain(|o| o.run_id != outcome.run_id);
        recent.0.push_front(outcome);
        recent.0.truncate(MEMORY_DREAM_RECENT_OUTCOMES_MAX);
    }

    /// Records a run that ended with a host error (or a panicking task): a failed outcome carrying
    /// the error and, for a real run, a failed report for the last-run fields.
    pub(crate) fn record_failed_run(&self, run_id: String, error: String, dry_run: bool) {
        let ts = format_rfc3339(Utc::now());
        if !dry_run {
            self.store_last_report(failed_report(run_id.clone(), &ts));
        }
        self.record_outcome(MemoryDreamRunOutcome {
            run_id,
            status: MemoryDreamStatus::Failed,
            finished_at: ts,
            facts_written: 0,
            fallback_reason: None,
            note: None,
            error: Some(error),
        });
    }
}

/// The outcome a settled transactional run publishes.
pub(crate) fn outcome_of(result: &TransactionalDreamResult) -> MemoryDreamRunOutcome {
    MemoryDreamRunOutcome {
        run_id: result.report.run_id.clone(),
        status: result.report.status,
        finished_at: result.report.finished_at.clone(),
        facts_written: result.report.facts_written,
        fallback_reason: result.report.fallback_reason.clone(),
        note: result.note.clone(),
        error: None,
    }
}

/// The immediate answer to `memory_dream_now` for a run that is still going.
pub(crate) fn running_report(run_id: String) -> MemoryDreamReport {
    MemoryDreamReport {
        status: MemoryDreamStatus::Running,
        finished_at: String::new(),
        ..skipped_report(run_id, &format_rfc3339(Utc::now()))
    }
}

/// The answer to `memory_dream_now` when recovery or the legacy cycle holds the slot.
pub(crate) fn busy_report() -> MemoryDreamReport {
    skipped_report(
        format!("dream-{}", Uuid::new_v4().simple()),
        &format_rfc3339(Utc::now()),
    )
}
