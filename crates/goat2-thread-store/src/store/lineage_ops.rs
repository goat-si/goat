//! Store facade methods for backup-restore-safe event-log lineage, bounded thread lineage LRU
//! lookups, and recursively-protected step retention.

use super::*;

impl Store {
    /// Changed cards after `(after, event_log_id)`, forcing a full reset when `holds_cursor`
    /// rejects the client's `event_log_id` / sequence pair (e.g. after backup restore).
    pub fn cards_after_with_event_log(
        &self,
        after: Option<&CardCursor>,
        event_log_id: Option<&str>,
    ) -> CardsRead {
        let shared = lock(&self.shared);
        if let Some(cursor) = after
            && !shared.event_log.holds_cursor(cursor.card_seq, event_log_id)
        {
            let mut cards: Vec<ThreadCard> = shared.cards.values().cloned().collect();
            cards.sort_by_key(|c| c.card_seq);
            return CardsRead {
                reset: Some(ResetReason::EpochChanged),
                cards,
                cursor: CardCursor {
                    remotes: Vec::new(),
                    epoch: shared.epoch.clone(),
                    card_seq: shared.max_card_seq(),
                },
            };
        }
        Self::cards_after_locked(&shared, after)
    }

    /// Current boot's cryptographically random 64-bit hex event-log lineage ID.
    pub fn event_log_id(&self) -> String {
        lock(&self.shared)
            .event_log
            .current_event_log_id()
            .to_owned()
    }

    /// Upper sequence bounds per retained boot ID (`run_ends`), active boot mapped to `u64::MAX`.
    pub fn event_log_run_ends(&self) -> HashMap<String, u64> {
        lock(&self.shared).event_log.run_ends().clone()
    }

    /// Returns `true` when this store still holds `(sequence, event_log_id)` without rollback.
    pub fn holds_cursor(&self, sequence: u64, event_log_id: Option<&str>) -> bool {
        let shared = lock(&self.shared);
        if !shared.event_log.holds_cursor(sequence, event_log_id) {
            return false;
        }
        match event_log_id {
            None => sequence <= shared.max_card_seq(),
            Some(id) if id == shared.event_log.current_event_log_id() => {
                sequence <= shared.max_card_seq()
            }
            // Past runs are bounded by `run_ends[id]` (= next boot's `started_after`).
            Some(_) => true,
        }
    }

    /// Returns `true` when `(sequence, event_log_id)` is valid for thread `id` without rollback.
    pub fn holds_thread_cursor(
        &self,
        id: &ThreadId,
        sequence: u64,
        event_log_id: Option<&str>,
    ) -> bool {
        let Some(slot) = self.slot(id) else {
            return false;
        };
        let (applied_seq, boot_applied_seq) = {
            let slot = lock(&slot);
            if slot.is_deleted() {
                return false;
            }
            (slot.card.applied_seq, slot.boot_applied_seq)
        };
        lock(&self.shared).event_log.holds_thread_cursor(
            id.as_str(),
            sequence,
            applied_seq,
            boot_applied_seq,
            event_log_id,
        )
    }

    /// Resolve a thread's immutable lineage using the bounded 4,096-entry LRU cache.
    pub fn thread_lineage(&self, id: &ThreadId) -> Option<ThreadLineage> {
        let mut shared = lock(&self.shared);
        if let Some(cached) = shared.lineage_cache.get(id) {
            return Some(cached);
        }
        let resolved = lineage_cache::resolve_lineage(id, |tid| shared.cards.get(tid))?;
        shared.lineage_cache.insert(resolved.clone());
        Some(resolved)
    }

    /// Prune old completed tool outputs and reasoning steps on idle threads while recursively
    /// protecting active runs, side chats, pending transfers, fork ancestors, dirty cards,
    /// failed steps, and recording references inside atomic `DELETE ... RETURNING` transactions.
    /// Releases `self.shared` between batches and unlinks pruned loose tool-output blobs on disk.
    pub fn prune_old_steps(
        &self,
        policy: &index::step_retention::StepRetentionPolicy,
        now_ms: i64,
        max_batches: u32,
        stop: &dyn Fn() -> bool,
    ) -> Result<index::step_retention::StepRetentionReport> {
        if self.read_only.is_some() {
            return Ok(index::step_retention::StepRetentionReport::default());
        }
        lock(&self.shared).index.backfill_lineage_state_if_needed()?;
        let mut report = index::step_retention::StepRetentionReport::default();
        for _ in 0..max_batches {
            if stop() {
                break;
            }
            let (batch, damaged) = lock(&self.shared).index.prune_steps_batch(policy, now_ms)?;
            report.damaged_rows_skipped = report.damaged_rows_skipped.saturating_add(damaged);
            if batch.is_empty() {
                break;
            }
            report.batches_run = report.batches_run.saturating_add(1);
            let count = batch.len();
            for step in batch {
                let reclaimed = self.remove_pruned_loose_blob(&step);
                report.steps_pruned = report.steps_pruned.saturating_add(1);
                report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(reclaimed);
                report.pruned.push(step);
            }
            if count < policy.batch_limit.max(1) {
                break;
            }
        }
        Ok(report)
    }

    fn remove_pruned_loose_blob(&self, step: &index::step_retention::PrunedStep) -> u64 {
        let Some(rel) = step.blob_path.as_deref() else {
            return 0;
        };
        let name = rel.strip_prefix("blobs/").unwrap_or(rel);
        if !blob::is_blob_name(name) {
            return 0;
        }
        let path = self
            .threads_dir()
            .join(&step.thread_id)
            .join(blob::BLOB_DIR)
            .join(name);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            return 0;
        };
        if !meta.file_type().is_file() {
            return 0;
        }
        if fs::remove_file(&path).is_ok() {
            meta.len()
        } else {
            0
        }
    }
}
