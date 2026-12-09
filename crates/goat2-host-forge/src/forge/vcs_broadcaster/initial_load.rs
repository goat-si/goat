//! First status and branch snapshots for a new subscription, read after the watchers are armed.

use super::*;

impl VcsStatusBroadcaster {
    pub(super) async fn load_initial_status(
        &self,
        entry: &StatusEntry,
        include_branch_changes: bool,
    ) -> Result<VcsStatusUpdate, GitActionError> {
        for _ in 0..3 {
            let start_rev = {
                let snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(status) = &snap.last_status
                    && (!include_branch_changes || snap.included_branch_changes)
                {
                    return Ok(VcsStatusUpdate {
                        revision: snap.revision,
                        kind: VcsStatusUpdateKind::Snapshot,
                        status: status.clone(),
                    });
                }
                snap.revision
            };
            let want_branch =
                include_branch_changes || entry.branch_changes_demand.load(Ordering::Acquire) > 0;
            let status = read_status_with_lock_retry(
                &self.git,
                &entry.canonical_cwd,
                want_branch,
                &mut entry.shutdown_tx.subscribe(),
            )
            .await?;
            let root = entry
                .repo_paths
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .map(|r| r.worktree_root.clone());
            let (next_bucket, initialized, prev_paths_digest) = entry
                .snapshot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .dirty_cache
                .snapshot_for_batch();
            let dirty_batch = compute_dirty_fingerprint_batch(
                &self.git,
                root,
                &status,
                next_bucket,
                initialized,
                prev_paths_digest,
                entry.config.max_stat_baseline_buckets,
            )
            .await;

            let mut snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
            if snap.revision > start_rev {
                if let Some(newer) = &snap.last_status
                    && (!include_branch_changes || snap.included_branch_changes)
                {
                    return Ok(VcsStatusUpdate {
                        revision: snap.revision,
                        kind: VcsStatusUpdateKind::Snapshot,
                        status: newer.clone(),
                    });
                }
                // A newer snapshot without branchChanges arrived concurrently; retry rather than
                // overwriting newer state with our older read.
                continue;
            }
            if snap.revision == 0 {
                snap.revision = 1;
            }
            let revision = snap.revision;
            snap.last_status = Some(status.clone());
            let _ = snap.dirty_cache.apply_batch(dirty_batch);
            snap.included_branch_changes = want_branch;
            return Ok(VcsStatusUpdate {
                revision,
                kind: VcsStatusUpdateKind::Snapshot,
                status,
            });
        }

        // After retries under heavy churn, read once and return without clobbering a newer cache.
        let status = read_status_with_lock_retry(
            &self.git,
            &entry.canonical_cwd,
            include_branch_changes,
            &mut entry.shutdown_tx.subscribe(),
        )
        .await?;
        let revision = entry
            .snapshot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .revision
            .max(1);
        Ok(VcsStatusUpdate {
            revision,
            kind: VcsStatusUpdateKind::Snapshot,
            status,
        })
    }

    pub(super) async fn load_initial_branch(
        &self,
        entry: &BranchEntry,
    ) -> Result<VcsBranchUpdate, GitActionError> {
        let start_gen = {
            let snap = entry.snapshot.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(branch) = &snap.last_branch {
                return Ok(branch.clone());
            }
            snap.generation
        };
        let branch = read_current_branch(&self.git, &entry.canonical_cwd).await?;
        Ok(commit_initial_branch(&entry.snapshot, start_gen, branch))
    }
}
