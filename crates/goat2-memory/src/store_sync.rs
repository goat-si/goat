//! `MemoryStore` sync: version vectors, ops since a vector, peer state and applying remote ops.

use super::*;

impl MemoryStore {
    // -------------------------------------------------------------------------
    // Pen 2 Multi-Device Sync Engine API
    // -------------------------------------------------------------------------

    pub fn version_vector(&self) -> Result<MemoryVersionVector, MemoryError> {
        self.sync_db.version_vector()
    }

    pub fn floor_vector(&self) -> Result<MemoryVersionVector, MemoryError> {
        self.sync_db.floor_vector()
    }

    pub fn snapshot_needed(&self) -> Result<bool, MemoryError> {
        self.sync_db.snapshot_needed()
    }

    pub fn ops_since(
        &self,
        peer_vector: &MemoryVersionVector,
        max_ops: usize,
        max_bytes: usize,
    ) -> Result<(Vec<MemorySyncOp>, bool), MemoryError> {
        self.sync_db.ops_since(peer_vector, max_ops, max_bytes)
    }

    pub fn record_peer_ack(
        &mut self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        vector: &MemoryVersionVector,
        now_ms: u64,
    ) -> Result<GcOutcome, MemoryError> {
        self.sync_db
            .record_peer_ack(peer_device_id, node_id, name, vector, now_ms)
    }

    pub fn upsert_peer_status(
        &self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        state: MemorySyncPeerState,
        now_ms: u64,
        last_error: Option<&str>,
    ) -> Result<(), MemoryError> {
        self.sync_db
            .upsert_peer_status(peer_device_id, node_id, name, state, now_ms, last_error)
    }

    /// Applies a batch of remote sync operations in deterministic HLC/LWW order.
    ///
    /// - Out-of-order ops for a given `origin` (`seq > expected`) are buffered in `sync_inbox`
    ///   (subject to 4096 ops / 8 MiB / 1024 per origin / 1h TTL caps).
    /// - Contiguous ops apply immediately, then drain any newly unblocked inbox ops for that origin.
    /// - LWW conflicts between distinct origins are preserved deterministically at
    ///   `conflicts/<pathSlug>/<hlcMs>-<hlcC>-<deviceId>.md`.
    /// - `Forget` commutes with `Put` in both delivery orders.
    /// - Third-party origin ops are stored in `sync_ops` for store-and-forward relay to other peers.
    pub fn apply_remote_ops(
        &mut self,
        ops: &[MemorySyncOp],
        ts_ms: u64,
    ) -> Result<ApplyBatchOutcome, MemoryError> {
        let mut outcome = ApplyBatchOutcome::default();
        let mut mutations = DiskMutationTracker::default();
        let _ = self.sync_db.prune_expired_inbox(ts_ms)?;

        // Sort incoming batch deterministically by (hlc.ms, hlc.c, origin, seq).
        let mut ordered: Vec<&MemorySyncOp> = ops.iter().collect();
        ordered.sort_by(|a, b| {
            a.hlc
                .ms
                .cmp(&b.hlc.ms)
                .then_with(|| a.hlc.c.cmp(&b.hlc.c))
                .then_with(|| a.origin.cmp(&b.origin))
                .then_with(|| a.seq.cmp(&b.seq))
        });

        for op in ordered {
            self.sync_db.observe_hlc(&op.hlc, ts_ms)?;

            let vv = self.sync_db.version_vector()?;
            let floor = self.sync_db.floor_vector()?;
            let current_seq = vv.get(&op.origin).max(floor.get(&op.origin));

            if op.seq <= current_seq {
                outcome.duplicate_ops = outcome.duplicate_ops.saturating_add(1);
                continue;
            }

            if op.seq > current_seq.saturating_add(1) {
                match self.sync_db.buffer_inbox_op(op, ts_ms)? {
                    InboxInsertResult::Buffered => {
                        outcome.buffered_ops = outcome.buffered_ops.saturating_add(1);
                    }
                    InboxInsertResult::Duplicate => {
                        outcome.duplicate_ops = outcome.duplicate_ops.saturating_add(1);
                    }
                    InboxInsertResult::DroppedCapExceeded => {
                        outcome.dropped_ops = outcome.dropped_ops.saturating_add(1);
                    }
                }
                continue;
            }

            // Contiguous op: apply now, then drain any newly contiguous inbox ops for `op.origin`.
            let (conflicts, rejected) =
                self.apply_single_contiguous_op(op, ts_ms, &mut mutations)?;
            if rejected {
                outcome.dropped_ops = outcome.dropped_ops.saturating_add(1);
            } else {
                outcome.applied_ops = outcome.applied_ops.saturating_add(1);
            }
            outcome.conflicts_created = outcome.conflicts_created.saturating_add(conflicts);

            let mut next_seq = op.seq.saturating_add(1);
            while let Some(buffered) = self.sync_db.pop_ready_inbox_op(&op.origin, next_seq)? {
                let (c, buf_rejected) =
                    self.apply_single_contiguous_op(&buffered, ts_ms, &mut mutations)?;
                if buf_rejected {
                    outcome.dropped_ops = outcome.dropped_ops.saturating_add(1);
                } else {
                    outcome.applied_ops = outcome.applied_ops.saturating_add(1);
                }
                outcome.conflicts_created = outcome.conflicts_created.saturating_add(c);
                next_seq = next_seq.saturating_add(1);
            }
        }

        outcome.snapshot_needed = self.sync_db.snapshot_needed()?;
        outcome.applied_episodic_paths = std::mem::take(&mut mutations.episodic_merges);
        let (written_paths, removed_paths) = mutations.into_sorted_vecs();
        outcome.written_paths = written_paths;
        outcome.removed_paths = removed_paths;
        Ok(outcome)
    }

    pub(super) fn existing_file_bytes(&self, rel_path: &str) -> Result<u64, MemoryError> {
        Ok(safe_read_to_string(&self.root, Path::new(rel_path))?.map_or(0, |s| s.len() as u64))
    }

    /// Validates remote sync / snapshot content before touching disk or FTS5:
    /// enforces secret/PII scanning, per-file size caps (`file_cap_for` & `info.max_bytes`),
    /// conflict-file count cap, and store-wide `files_hard_bytes` budget.
    pub(super) fn validate_remote_write(
        &self,
        info: &MemoryPathInfo,
        content: &str,
        existing_bytes: u64,
    ) -> Result<bool, MemoryError> {
        if scan_for_secrets(content).is_err() {
            return Ok(false);
        }
        let cap = self.file_cap_for(info).min(info.max_bytes);
        if content.len() > cap {
            return Ok(false);
        }
        if info.kind == MemoryFileKind::Conflict && existing_bytes == 0 {
            let conflict_count: usize = self
                .collect_conflicts_by_slug()?
                .values()
                .map(Vec::len)
                .sum();
            if conflict_count >= MAX_REMOTE_CONFLICT_FILES {
                return Ok(false);
            }
        }
        match check_file_write_budget(
            &self.root,
            existing_bytes,
            content.len() as u64,
            self.config.files_hard_bytes,
        ) {
            Ok(()) => Ok(true),
            Err(MemoryError::BudgetExceeded { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }

    pub(super) fn write_remote_conflict_file(
        &mut self,
        conflict_path: &str,
        content: &str,
        extra_reserved_bytes: u64,
        reindex: bool,
        mutations: &mut DiskMutationTracker,
    ) -> Result<bool, MemoryError> {
        let Ok(cinfo) = classify_path(conflict_path) else {
            return Ok(false);
        };
        if !cinfo.synced || cinfo.kind != MemoryFileKind::Conflict {
            return Ok(false);
        }
        let existing_bytes = self.existing_file_bytes(&cinfo.path)?;
        if !self.validate_remote_write(&cinfo, content, existing_bytes)? {
            return Ok(false);
        }
        let growth = (content.len() as u64).saturating_sub(existing_bytes);
        if extra_reserved_bytes > 0 && growth > 0 {
            let current_total = crate::budget::total_memory_files_bytes(&self.root)?;
            if current_total
                .saturating_add(growth)
                .saturating_add(extra_reserved_bytes)
                > self.config.files_hard_bytes
            {
                return Ok(false);
            }
        }
        atomic_write(&self.root, Path::new(&cinfo.path), content.as_bytes())?;
        if reindex {
            self.reindex_regular_file(&cinfo.path)?;
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(&cinfo.path);
            }
        }
        mutations.record_write(cinfo.path);
        Ok(true)
    }

    pub(super) fn apply_remote_episodic_merge(
        &mut self,
        info: &MemoryPathInfo,
        filtered: &str,
        reindex: bool,
        mutations: &mut DiskMutationTracker,
    ) -> Result<bool, MemoryError> {
        if scan_for_secrets(filtered).is_err() {
            return Ok(false);
        }
        let cap = self.file_cap_for(info).min(info.max_bytes);
        if filtered.len() > cap {
            return Ok(false);
        }
        let existing_bytes = self.existing_file_bytes(&info.path)?;
        let current_total = crate::budget::total_memory_files_bytes(&self.root)?;
        let other_files_bytes = current_total.saturating_sub(existing_bytes);
        let budget_room = self
            .config
            .files_hard_bytes
            .saturating_sub(other_files_bytes);
        let effective_shard_cap = (cap as u64).min(budget_room.max(existing_bytes)) as usize;
        match merge_shard_lines(&self.root, &info.path, filtered, effective_shard_cap) {
            Ok(changed) => {
                if changed {
                    mutations.record_write(info.path.clone());
                    mutations.episodic_merges.push(info.path.clone());
                }
                if reindex {
                    self.reindex_episodic_shard_path(&info.path)?;
                }
                Ok(true)
            }
            Err(MemoryError::FileTooLarge { .. } | MemoryError::BudgetExceeded { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }

    pub(super) fn apply_single_contiguous_op(
        &mut self,
        op: &MemorySyncOp,
        ts_ms: u64,
        mutations: &mut DiskMutationTracker,
    ) -> Result<(u32, bool), MemoryError> {
        // Even an early error after a disk mutation must invalidate an in-flight rebuild.
        self.bump_mutation_epoch();
        let mut conflicts_created: u32 = 0;
        let mut rejected = false;

        match op.kind {
            MemoryOpKind::Forget => {
                if let Some(target) = &op.forget_target {
                    let mut tombstone = ForgetTombstone::from_target(
                        target,
                        crate::io::ms_to_rfc3339(op.hlc.ms.max(ts_ms)),
                        format!("sync:{}", op.origin),
                    );
                    tombstone.content_sha256 = op.content_sha256.clone();
                    if tombstone.has_selector() {
                        let forget_res = self.execute_forget(
                            &tombstone,
                            true,
                            false,
                            ThreadPurgeScope::None,
                            Some((op.hlc, op.origin.clone())),
                            ts_ms,
                        )?;
                        for path in forget_res.updated_files {
                            mutations.record_write(path);
                        }
                        for path in forget_res.removed_files {
                            mutations.record_remove(path);
                        }
                    }
                }
            }
            MemoryOpKind::AppendEpisodic => {
                if let Ok(info) = classify_path(&op.path)
                    && info.synced
                    && info.kind == MemoryFileKind::Episodic
                    && !info.virtual_merged
                    && let Some(body) = &op.body
                {
                    let tombstones = read_tombstones(&self.root)?;
                    let superseded = is_superseded_by_whole_path_tombstone(
                        &tombstones,
                        &info.path,
                        &op.hlc,
                        &op.origin,
                    );
                    let already_pruned = safe_read_to_string(&self.root, Path::new(&info.path))?
                        .is_some_and(|existing| is_pruned_stub(&existing));
                    if !superseded && !already_pruned {
                        if scan_for_secrets(body).is_err() {
                            rejected = true;
                        } else {
                            // Filter out any lines matching existing forget tombstones.
                            let filtered = filter_episodic_lines_against_tombstones(
                                body,
                                &info.path,
                                &tombstones,
                            );
                            if !filtered.is_empty()
                                && !self.apply_remote_episodic_merge(
                                    &info, &filtered, true, mutations,
                                )?
                            {
                                rejected = true;
                            }
                        }
                    }
                }
            }
            MemoryOpKind::Conflict => {
                if let Ok(info) = classify_path(&op.path)
                    && info.synced
                    && info.kind == MemoryFileKind::Conflict
                    && let Some(body) = &op.body
                {
                    let tombstones = read_tombstones(&self.root)?;
                    if let Some(clean) =
                        scrub_content_against_tombstones(&tombstones, &info.path, body)
                        && !self
                            .write_remote_conflict_file(&info.path, &clean, 0, true, mutations)?
                    {
                        rejected = true;
                    }
                }
            }
            MemoryOpKind::Put | MemoryOpKind::Delete => {
                if let Ok(info) = classify_path(&op.path) {
                    let is_pruned_episodic_stub_put = op.kind == MemoryOpKind::Put
                        && info.kind == MemoryFileKind::Episodic
                        && !info.virtual_merged
                        && op.body.as_deref().is_some_and(is_pruned_stub);
                    if info.synced && (info.writable_by_edit || is_pruned_episodic_stub_put) {
                        let tombstones = read_tombstones(&self.root)?;
                        let is_delete = op.kind == MemoryOpKind::Delete;
                        let pre_forget_stale = !is_delete
                            && is_superseded_by_whole_path_tombstone(
                                &tombstones,
                                &info.path,
                                &op.hlc,
                                &op.origin,
                            );
                        let incoming_clean = if is_delete || pre_forget_stale {
                            None
                        } else {
                            let raw_body = op.body.as_deref().unwrap_or("");
                            scrub_content_against_tombstones(&tombstones, &info.path, raw_body)
                        };

                        // If tombstoned completely or causally older than a whole-path forget,
                        // Forget wins over Put (commutation).
                        if !is_delete && incoming_clean.is_none() {
                            // Still advance vector below; do not resurrect content or create conflicts.
                        } else {
                            let incoming_deleted = is_delete || incoming_clean.is_none();
                            let incoming_body = incoming_clean.unwrap_or_default();
                            let content_violates_policy = !incoming_deleted
                                && (scan_for_secrets(&incoming_body).is_err()
                                    || incoming_body.len()
                                        > self.file_cap_for(&info).min(info.max_bytes));
                            if content_violates_policy {
                                rejected = true;
                            } else {
                                let existing_bytes = self.existing_file_bytes(&info.path)?;
                                let incoming_sha = if incoming_deleted {
                                    String::new()
                                } else {
                                    sha256_hex(incoming_body.as_bytes())
                                };
                                let existing_lww = self.sync_db.get_lww(&info.path)?;
                                let incoming_base =
                                    op.base_hlc.as_ref().zip(op.base_origin.as_deref());
                                let decision = resolve_lww(
                                    &info.path,
                                    existing_lww.as_ref(),
                                    &op.hlc,
                                    &op.origin,
                                    &incoming_sha,
                                    incoming_deleted,
                                    incoming_base,
                                );

                                match decision {
                                    LwwDecision::IgnoreStale => {}
                                    LwwDecision::AcceptNoConflict => {
                                        if !incoming_deleted
                                            && !self.validate_remote_write(
                                                &info,
                                                &incoming_body,
                                                existing_bytes,
                                            )?
                                        {
                                            rejected = true;
                                        } else {
                                            self.install_canonical_state(
                                                &info,
                                                incoming_deleted,
                                                &incoming_body,
                                                op.hlc,
                                                &op.origin,
                                                &incoming_sha,
                                                mutations,
                                            )?;
                                        }
                                    }
                                    LwwDecision::IncomingWinsWithConflict {
                                        loser_conflict_path,
                                    } => {
                                        if !incoming_deleted
                                            && !self.validate_remote_write(
                                                &info,
                                                &incoming_body,
                                                existing_bytes,
                                            )?
                                        {
                                            rejected = true;
                                        } else {
                                            let canonical_growth = if incoming_deleted {
                                                0
                                            } else {
                                                (incoming_body.len() as u64)
                                                    .saturating_sub(existing_bytes)
                                            };
                                            if !is_pruned_episodic_stub_put
                                                && let Some(prev_content) = safe_read_to_string(
                                                    &self.root,
                                                    Path::new(&info.path),
                                                )?
                                                && let Some(clean_loser) =
                                                    scrub_content_against_tombstones(
                                                        &tombstones,
                                                        &loser_conflict_path,
                                                        &prev_content,
                                                    )
                                                && self.write_remote_conflict_file(
                                                    &loser_conflict_path,
                                                    &clean_loser,
                                                    canonical_growth,
                                                    true,
                                                    mutations,
                                                )?
                                            {
                                                conflicts_created =
                                                    conflicts_created.saturating_add(1);
                                            }
                                            self.install_canonical_state(
                                                &info,
                                                incoming_deleted,
                                                &incoming_body,
                                                op.hlc,
                                                &op.origin,
                                                &incoming_sha,
                                                mutations,
                                            )?;
                                        }
                                    }
                                    LwwDecision::ExistingWinsWithConflict {
                                        loser_conflict_path,
                                    } => {
                                        if !is_pruned_episodic_stub_put && !incoming_deleted {
                                            if self.write_remote_conflict_file(
                                                &loser_conflict_path,
                                                &incoming_body,
                                                0,
                                                true,
                                                mutations,
                                            )? {
                                                conflicts_created =
                                                    conflicts_created.saturating_add(1);
                                            } else {
                                                rejected = true;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Advance causal version vector for `op.origin` even when rejected so sync never wedges.
        self.sync_db.advance_version_vector(&op.origin, op.seq)?;

        // Store third-party op in `sync_ops` for store-and-forward relay only when accepted.
        if !rejected && op.origin != self.device_id {
            self.sync_db.store_relay_op(op, ts_ms)?;
        }

        Ok((conflicts_created, rejected))
    }

    #[allow(clippy::too_many_arguments)] // reason: each argument is one part of the canonical state being installed (moved unchanged)
    pub(super) fn install_canonical_state(
        &mut self,
        info: &MemoryPathInfo,
        deleted: bool,
        body: &str,
        hlc: MemoryHlc,
        origin: &str,
        sha: &str,
        mutations: &mut DiskMutationTracker,
    ) -> Result<(), MemoryError> {
        self.bump_mutation_epoch();
        if deleted {
            let _ = atomic_remove(&self.root, Path::new(&info.path))?;
            if info.kind == MemoryFileKind::Episodic && !info.virtual_merged {
                self.reindex_episodic_shard_path(&info.path)?;
            } else {
                self.index.remove_doc(&info.path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
            }
            mutations.record_remove(info.path.clone());
        } else {
            let existing_bytes = self.existing_file_bytes(&info.path)?;
            if !self.validate_remote_write(info, body, existing_bytes)? {
                return Ok(());
            }
            atomic_write(&self.root, Path::new(&info.path), body.as_bytes())?;
            if info.kind == MemoryFileKind::Episodic && !info.virtual_merged {
                self.reindex_episodic_shard_path(&info.path)?;
            } else {
                self.reindex_regular_file(&info.path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
            }
            mutations.record_write(info.path.clone());
        }
        if self.vector_index.is_available() {
            let _ = self.vector_index.remove_path(&info.path);
        }
        self.sync_db.set_lww(&LwwRecord {
            path: info.path.clone(),
            hlc,
            origin: origin.to_owned(),
            content_sha256: sha.to_owned(),
            deleted,
        })?;
        Ok(())
    }
}
