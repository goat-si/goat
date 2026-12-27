//! Prior pending L1 proposals that a dream run pruned.

use super::*;

impl MemoryDreamEngine {
    pub(super) async fn drop_pruned_prior_pending(
        &self,
        prior_pending_pruned_paths: &BTreeSet<String>,
        skipped_paths: &BTreeSet<String>,
        prior_pending_run_ids: &BTreeMap<String, String>,
    ) -> Result<(), MemoryError> {
        if prior_pending_pruned_paths.is_empty() {
            return Ok(());
        }
        // Pruned carried-over pending L1 candidates (stale/junk): remove only those exact
        // matching prior entries while preserving any unrelated valid pending L1 item.
        let _pending_guard = self.lock_pending_l1().await;
        let (existing_items, existing_cleanup_flag) = self.read_pending_l1_envelope()?;
        let mut changed = false;
        let remaining: Vec<PendingL1Approval> = existing_items
            .into_iter()
            .filter(|p| {
                let path = p.path.as_deref().unwrap_or("MEMORY.md");
                if prior_pending_pruned_paths.contains(path)
                    && !skipped_paths.contains(path)
                    && prior_pending_run_ids.get(path).map(String::as_str)
                        == Some(p.run_id.as_str())
                {
                    changed = true;
                    false
                } else {
                    true
                }
            })
            .collect();
        if changed {
            self.write_pending_l1_approvals(&remaining, existing_cleanup_flag)?;
        }
        Ok(())
    }
}
