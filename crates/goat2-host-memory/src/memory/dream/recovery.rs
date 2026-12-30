//! Incomplete-dream recovery and pending L1 approvals.

mod l1_apply;
mod l1_store;
mod staging;

use super::*;

/// Maximum age (in days) for an unapproved `.dream/pending_l1_approval.json` proposal before it
/// is automatically expired so stuck proposals can never wedge future dream runs indefinitely.
pub const PENDING_L1_MAX_AGE_DAYS: i64 = 7;

impl MemoryDreamEngine {
    /// On boot discard staged runs and clean up committed ones. Roll committing runs forward
    /// only on matching base hashes, topics before L1.
    pub async fn recover_incomplete_dreams(
        &self,
        service: &MemoryService,
    ) -> Result<DreamRecoverySummary, MemoryError> {
        // Atomically acquire `self.running` so recovery cannot race with a live dream run
        // materializing a `Staged` directory (or with another concurrent recovery pass).
        if !self.claim_slot(None) {
            return Ok(DreamRecoverySummary::default());
        }
        let _guard = RunningGuard(self);
        let summary = self.recover_incomplete_dreams_inner(service).await?;
        let now = Utc::now();
        self.expire_stale_pending_l1_approvals_at(service, now)
            .await?;
        if service.is_enabled()
            && !service.dream_require_l1_approval()
            && let Err(err) = self
                .drain_pending_l1_for_auto_apply(service, now, true)
                .await
        {
            tracing::warn!(%err, "failed to auto-apply clean pending L1 approvals on boot");
        }
        Ok(summary)
    }
}
