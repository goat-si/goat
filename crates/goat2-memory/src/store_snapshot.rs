//! `MemoryStore` snapshots, garbage collection and compaction, and budget and status snapshots.

use super::*;

impl MemoryStore {
    /// Builds a chunked full snapshot of all synced memory files + `forgotten.jsonl` + version vector.
    pub fn build_snapshot(
        &self,
        max_chunk_bytes: usize,
    ) -> Result<Vec<MemorySnapshotChunkData>, MemoryError> {
        let max_chunk_bytes = max_chunk_bytes.max(64 * 1024);
        let vector = self.sync_db.version_vector()?;
        let forgotten_lines = read_forgotten_lines(&self.root)?;
        let lww_map: BTreeMap<String, LwwRecord> = self
            .sync_db
            .list_lww()?
            .into_iter()
            .map(|r| (r.path.clone(), r))
            .collect();

        let mut all_files: Vec<MemorySnapshotFile> = Vec::new();
        let mut total_bytes: u64 = forgotten_lines.iter().map(|l| l.len() as u64 + 1).sum();

        for rel_path in self.collect_synced_disk_paths()? {
            let Some(content) = safe_read_to_string(&self.root, Path::new(&rel_path))? else {
                continue;
            };
            total_bytes = total_bytes.saturating_add(content.len() as u64);
            if total_bytes > self.config.snapshot_max_bytes {
                return Err(MemoryError::SnapshotTooLarge {
                    bytes: total_bytes,
                    max_bytes: self.config.snapshot_max_bytes,
                });
            }
            let revision = revision_for(content.as_bytes());
            let (hlc, origin) = lww_map
                .get(&rel_path)
                .map(|r| (r.hlc, r.origin.clone()))
                .unwrap_or_else(|| (MemoryHlc { ms: now_ms(), c: 0 }, self.device_id.clone()));
            all_files.push(MemorySnapshotFile {
                path: rel_path,
                hlc,
                origin,
                revision,
                content,
            });
        }

        if all_files.is_empty() {
            return Ok(vec![MemorySnapshotChunkData {
                seq: 0,
                total_chunks: 1,
                files: Vec::new(),
                forgotten_lines,
                vector,
            }]);
        }

        let mut chunks: Vec<Vec<MemorySnapshotFile>> = Vec::new();
        let mut current: Vec<MemorySnapshotFile> = Vec::new();
        let mut cur_bytes: usize = 0;

        for file in all_files {
            let fbytes = file.content.len() + file.path.len() + 128;
            if !current.is_empty() && cur_bytes.saturating_add(fbytes) > max_chunk_bytes {
                chunks.push(std::mem::take(&mut current));
                cur_bytes = 0;
            }
            cur_bytes = cur_bytes.saturating_add(fbytes);
            current.push(file);
        }
        if !current.is_empty() {
            chunks.push(current);
        }

        let total_chunks = chunks.len() as u32;
        let out = chunks
            .into_iter()
            .enumerate()
            .map(|(i, files)| MemorySnapshotChunkData {
                seq: i as u32,
                total_chunks,
                files,
                forgotten_lines: if i == 0 {
                    forgotten_lines.clone()
                } else {
                    Vec::new()
                },
                vector: vector.clone(),
            })
            .collect();
        Ok(out)
    }

    /// Applies a complete single-shot snapshot (convenience wrapper over [`Self::apply_snapshot_chunk`]).
    pub fn apply_snapshot(
        &mut self,
        files: &[MemorySnapshotFile],
        forgotten_lines: &[String],
        vector: &MemoryVersionVector,
        ts_ms: u64,
    ) -> Result<ApplySnapshotOutcome, MemoryError> {
        self.apply_snapshot_chunk(files, forgotten_lines, vector, true, ts_ms)
    }

    /// Applies one snapshot chunk. Only when `is_final` is `true` (after the last chunk arrives)
    /// are the version/floor vectors committed, `snapshot_needed` cleared, and the FTS5 index
    /// rebuilt — preventing data loss on mid-transfer drops and avoiding quadratic rebuilds.
    ///
    /// Returns [`ApplySnapshotOutcome`] containing every relative path written or removed on disk
    /// so the host watcher can suppress self-echo cleanly.
    pub fn apply_snapshot_chunk(
        &mut self,
        files: &[MemorySnapshotFile],
        forgotten_lines: &[String],
        vector: &MemoryVersionVector,
        is_final: bool,
        ts_ms: u64,
    ) -> Result<ApplySnapshotOutcome, MemoryError> {
        let mut mutations = DiskMutationTracker::default();
        let mut conflicts_created: u32 = 0;

        // 1. Merge and enforce any new forget tombstones first.
        self.bump_mutation_epoch();
        let newly_added = merge_forgotten_lines(&self.root, forgotten_lines)?;
        for ts in &newly_added {
            let stamp = ts.hlc.zip(ts.origin.clone());
            let forget_res =
                self.execute_forget(ts, false, false, ThreadPurgeScope::None, stamp, ts_ms)?;
            for path in forget_res.updated_files {
                mutations.record_write(path);
            }
            for path in forget_res.removed_files {
                mutations.record_remove(path);
            }
        }
        let all_tombstones = read_tombstones(&self.root)?;

        // 2. Apply every synced snapshot file deterministically via LWW / episodic merge.
        for file in files {
            self.sync_db.observe_hlc(&file.hlc, ts_ms)?;
            let Ok(info) = classify_path(&file.path) else {
                continue;
            };
            if !info.synced {
                continue;
            }
            let is_episodic_shard = info.kind == MemoryFileKind::Episodic && !info.virtual_merged;
            let is_pruned_episodic_stub = is_episodic_shard && is_pruned_stub(&file.content);

            if is_episodic_shard && !is_pruned_episodic_stub {
                let superseded = is_superseded_by_whole_path_tombstone(
                    &all_tombstones,
                    &info.path,
                    &file.hlc,
                    &file.origin,
                );
                let already_pruned = safe_read_to_string(&self.root, Path::new(&info.path))?
                    .is_some_and(|existing| is_pruned_stub(&existing));
                if !superseded && !already_pruned {
                    let filtered = filter_episodic_lines_against_tombstones(
                        &file.content,
                        &info.path,
                        &all_tombstones,
                    );
                    if !filtered.is_empty() {
                        let _ = self.apply_remote_episodic_merge(
                            &info,
                            &filtered,
                            false,
                            &mut mutations,
                        )?;
                    }
                }
                continue;
            }

            if is_superseded_by_whole_path_tombstone(
                &all_tombstones,
                &info.path,
                &file.hlc,
                &file.origin,
            ) {
                continue;
            }

            let Some(clean) =
                scrub_content_against_tombstones(&all_tombstones, &info.path, &file.content)
            else {
                continue;
            };

            if info.kind == MemoryFileKind::Conflict {
                let _ =
                    self.write_remote_conflict_file(&info.path, &clean, 0, false, &mut mutations)?;
                continue;
            }

            if scan_for_secrets(&clean).is_err()
                || clean.len() > self.file_cap_for(&info).min(info.max_bytes)
            {
                continue;
            }

            let existing_bytes = self.existing_file_bytes(&info.path)?;
            let sha = sha256_hex(clean.as_bytes());
            let existing_lww = self.sync_db.get_lww(&info.path)?;
            match resolve_lww(
                &info.path,
                existing_lww.as_ref(),
                &file.hlc,
                &file.origin,
                &sha,
                false,
                None,
            ) {
                LwwDecision::IgnoreStale => {}
                LwwDecision::AcceptNoConflict => {
                    if !self.validate_remote_write(&info, &clean, existing_bytes)? {
                        continue;
                    }
                    atomic_write(&self.root, Path::new(&info.path), clean.as_bytes())?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: file.hlc,
                        origin: file.origin.clone(),
                        content_sha256: sha,
                        deleted: false,
                    })?;
                    mutations.record_write(info.path);
                }
                LwwDecision::IncomingWinsWithConflict {
                    loser_conflict_path,
                } => {
                    if !self.validate_remote_write(&info, &clean, existing_bytes)? {
                        continue;
                    }
                    let canonical_growth = (clean.len() as u64).saturating_sub(existing_bytes);
                    if !is_pruned_episodic_stub
                        && let Some(prev) = safe_read_to_string(&self.root, Path::new(&info.path))?
                        && let Some(clean_loser) = scrub_content_against_tombstones(
                            &all_tombstones,
                            &loser_conflict_path,
                            &prev,
                        )
                        && self.write_remote_conflict_file(
                            &loser_conflict_path,
                            &clean_loser,
                            canonical_growth,
                            false,
                            &mut mutations,
                        )?
                    {
                        conflicts_created = conflicts_created.saturating_add(1);
                    }
                    atomic_write(&self.root, Path::new(&info.path), clean.as_bytes())?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: file.hlc,
                        origin: file.origin.clone(),
                        content_sha256: sha,
                        deleted: false,
                    })?;
                    mutations.record_write(info.path);
                }
                LwwDecision::ExistingWinsWithConflict {
                    loser_conflict_path,
                } => {
                    if !is_pruned_episodic_stub
                        && self.write_remote_conflict_file(
                            &loser_conflict_path,
                            &clean,
                            0,
                            false,
                            &mut mutations,
                        )?
                    {
                        conflicts_created = conflicts_created.saturating_add(1);
                    }
                }
            }
        }

        // 3. Commit version/floor vectors and rebuild FTS5 ONCE after the final chunk arrives.
        if is_final {
            self.sync_db.apply_snapshot_vector(vector)?;
            let _ = self.rebuild_index()?;
        }
        let (written_paths, removed_paths) = mutations.into_sorted_vecs();
        Ok(ApplySnapshotOutcome {
            conflicts_created,
            written_paths,
            removed_paths,
        })
    }

    /// Runs journal GC, inbox expiry pruning, history trimming, and SQLite incremental vacuum.
    pub fn gc_and_compact(&mut self, ts_ms: u64) -> Result<MemoryCompactResult, MemoryError> {
        let ack_gc = self.sync_db.gc_acked_ops(ts_ms)?;
        let cap_gc = self.sync_db.enforce_journal_cap(ts_ms)?;
        let (inbox_pruned_ops, inbox_reclaimed) = self.sync_db.prune_expired_inbox(ts_ms)?;
        let (history_trimmed_entries, history_reclaimed) = trim_all_history_with_global_cap(
            &self.root,
            self.config.history_max_versions,
            self.config.history_max_bytes_per_file,
            self.config.history_global_max_bytes,
        )?;
        self.sync_db.run_incremental_vacuum_with_checkpoint(true)?;
        self.index.maintain(true);
        if self.wal_purge_pending.is_some() {
            self.purge_wals()?;
        }
        self.mark_compacted(ts_ms)?;

        let journal_deleted_ops = ack_gc
            .ack_deleted_ops
            .saturating_add(cap_gc.ack_deleted_ops)
            .saturating_add(cap_gc.cap_evicted_ops);
        let reclaimed_bytes = ack_gc
            .reclaimed_bytes
            .saturating_add(cap_gc.reclaimed_bytes)
            .saturating_add(inbox_reclaimed)
            .saturating_add(history_reclaimed);

        let budget = self.budget_snapshot()?;
        Ok(MemoryCompactResult {
            journal_deleted_ops,
            inbox_pruned_ops,
            history_trimmed_entries,
            reclaimed_bytes,
            budget,
        })
    }

    /// Computes live storage budget accounting across files, history, index, sync journal, and inbox.
    pub fn budget_snapshot(&self) -> Result<goat2_contracts::MemoryBudgetSnapshot, MemoryError> {
        let (_, sync_journal_bytes) = self.sync_db.journal_stats()?;
        let (inbox_ops, inbox_bytes) = self.sync_db.inbox_stats()?;
        build_budget_snapshot(
            &self.root,
            BudgetLimits {
                files_target_bytes: self.config.files_target_bytes,
                files_hard_bytes: self.config.files_hard_bytes,
                sync_journal_target_bytes: self.config.sync_limits.journal_target_bytes,
                sync_journal_hard_bytes: self.config.sync_limits.journal_hard_bytes,
            },
            sync_journal_bytes,
            inbox_ops,
            inbox_bytes,
        )
    }

    /// Returns a full `MemoryStatusSnapshot` suitable for UI status subscriptions and tools.
    pub fn status_snapshot(
        &self,
        enabled: bool,
        sync_enabled: bool,
    ) -> Result<MemoryStatusSnapshot, MemoryError> {
        let files = self.list_files(None, false)?;
        let conflicts = self.collect_conflicts_by_slug()?;
        let conflict_count: u32 = conflicts.values().map(|v| v.len() as u32).sum();
        let tombstone_count = read_tombstones(&self.root)?.len() as u32;
        let (index_state, index_error) = self.index.state_readonly();
        let budget = self.budget_snapshot()?;
        let sync = self.sync_db.status_snapshot(sync_enabled)?;

        let semantic = MemorySemanticStatus {
            indexed_chunks: self.vector_index.chunk_count(),
            last_built_at: self
                .vector_index
                .meta()
                .and_then(|m| m.last_built_at.clone()),
            model_id: self
                .vector_index
                .model_id()
                .map_or_else(|| MemorySemanticStatus::default().model_id, str::to_owned),
            ..Default::default()
        };

        Ok(MemoryStatusSnapshot {
            enabled,
            sync_enabled,
            device_id: self.device_id.clone(),
            file_count: files.len() as u32,
            conflict_count,
            tombstone_count,
            index_state,
            index_error,
            budget,
            sync,
            updated_at: now_rfc3339(),
            memory_root_path: self.root.display().to_string(),
            semantic,
            episodic_retention: MemoryEpisodicRetention::default(),
            dream_enabled: false,
            dream_require_l1_approval: false,
            dream_leader_device: None,
            dream_pending_sessions: 0,
            dream_last_run_at: None,
            dream_stage: None,
            pending_l1_approval: None,
            pending_l1_approvals: Vec::new(),
            dream_model: None,
            dream_resolved_model: None,
            dream_resolved_mode: None,
            dream_fallback_reason: None,
            dream_last_run_tier: None,
            dream_last_run_model: None,
            dream_last_run_summary: None,
            dream_recent_outcomes: Vec::new(),
            tombstone_purge_progress: Vec::new(),
            has_git_dir: has_git_dir(&self.root),
        })
    }
}
