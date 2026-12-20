//! `MemoryService` store operations run off the async runtime: history, files, families,
//! remember, forget, search and compaction.

use super::*;

impl MemoryService {
    pub(crate) fn project_page_name(&self, path: &str) -> Option<String> {
        let rest = path.strip_prefix("projects/")?;
        let stem = match rest.split_once('/') {
            Some((key, _)) => key,
            None => rest.strip_suffix(".md")?,
        };
        let resolver = self
            .label_resolver
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        crate::memory::labels::project_names_by_slug(resolver.as_ref())
            .remove(stem)
            .flatten()
    }

    /// Lists day-grouped history runs from `<memory_root>/.history/runs.jsonl` (newest first).
    pub async fn list_history_runs(
        &self,
        limit: Option<usize>,
        kind: Option<MemoryHistoryRunKind>,
    ) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
        self.run_blocking(move |s| s.list_history_runs(limit, kind))
            .await
    }

    /// Reverts a recorded history run (or one file within it) through the store's non-destructive
    /// 3-way reverse merge with tombstone re-checks (Invariants #4 and #10), recording a revertible
    /// `Revert` run.
    pub async fn revert_run(
        &self,
        run_id: String,
        target_path: Option<String>,
    ) -> Result<MemoryRevertResult, MemoryError> {
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = s.revert_run(&run_id, target_path.as_deref(), "ui-revert")?;
                if let Some(guard) = mutation.as_ref() {
                    for path in &res.restored_files {
                        guard.record_sync_from_disk(path);
                    }
                    if !res.merged_with_later_edits.is_empty()
                        && let Ok(conflicts) = s.list_files(Some("conflicts"), true)
                    {
                        let revert_suffix = format!("-0-revert-{}.md", sanitize_slug(&run_id));
                        for entry in conflicts {
                            if entry.path.ends_with(&revert_suffix) {
                                guard.record_sync_from_disk(&entry.path);
                            }
                        }
                    }
                }
                Ok(res)
            })
            .await?;
        if !res.restored_files.is_empty() {
            self.model_manager
                .mark_files_stale(u32::try_from(res.restored_files.len()).unwrap_or(u32::MAX));
            self.schedule_vector_sync();
        }
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    /// Removes a memory page revertibly through [`MemoryStore::remove_file`] (pinned pre-image plus a
    /// revertible `Remove` run). A `base_revision` that no longer matches refuses with `Conflict`.
    pub async fn remove_file(
        &self,
        path: String,
        base_revision: Option<String>,
        actor: &str,
    ) -> Result<MemoryHistoryRun, MemoryError> {
        let actor = actor.to_owned();
        let watcher = self.watcher_handle();
        let run = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                if let Some(expected) = base_revision.as_deref() {
                    let current = s.read_file(&path, false)?;
                    if current.revision != expected {
                        return Err(MemoryError::Conflict {
                            current_revision: current.revision,
                            current_content: current.content,
                        });
                    }
                }
                let run = s.remove_file(&path, &actor)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_remove(&path);
                }
                Ok(run)
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.schedule_vector_sync();
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(run)
    }

    /// Atomically wipes all durable memory scoped to `bot_id` (`bots/<botId>/**`), updates
    /// watcher/index/sync state, and broadcasts a fresh memory status snapshot.
    pub async fn reset_bot_memory(
        &self,
        bot_id: String,
    ) -> Result<goat2_contracts::BotMemoryResetResult, MemoryError> {
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = s.reset_bot_memory(&bot_id)?;
                if let Some(guard) = mutation.as_ref() {
                    for path in &res.removed_files {
                        guard.record_remove(path);
                    }
                }
                Ok(res)
            })
            .await?;
        if res.removed_count > 0 {
            self.model_manager.mark_files_stale(res.removed_count);
            self.schedule_vector_sync();
        }
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(res)
    }

    #[cfg(test)]
    pub(crate) fn set_after_blocking_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self
            .after_blocking_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = hook;
    }

    pub(super) async fn run_blocking<F, T>(&self, f: F) -> Result<T, MemoryError>
    where
        F: FnOnce(&mut MemoryStore) -> Result<T, MemoryError> + Send + 'static,
        T: Send + 'static,
    {
        let store = self.store.clone();
        #[cfg(test)]
        let after_blocking_hook = self
            .after_blocking_hook
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        tokio::task::spawn_blocking(move || {
            let res = {
                let mut guard = store.lock().unwrap_or_else(|p| p.into_inner());
                f(&mut guard)
            };
            #[cfg(test)]
            if let Some(hook) = after_blocking_hook {
                hook();
            }
            res
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(format!("memory worker failed: {e}"))))?
    }

    pub async fn device_id(&self) -> Result<String, MemoryError> {
        self.run_blocking(|s| Ok(s.device_id().to_owned())).await
    }

    pub async fn refresh_status_now(&self) -> Result<MemoryStatusSnapshot, MemoryError> {
        let en = self.is_enabled();
        let sync_en = self.is_sync_enabled();
        let (mut snap, vec_chunks) = self
            .run_blocking(move |s| {
                let snap = s.status_snapshot(en, sync_en)?;
                let vec_chunks = s.vector_index().chunk_count();
                Ok((snap, vec_chunks))
            })
            .await?;

        let leader = self.dream.leader_status().await;
        let dream = Arc::clone(&self.dream);
        let root_for_git = self.memory_root.clone();
        let (cursor, pending_l1_approvals, has_git_dir) = tokio::task::spawn_blocking(move || {
            let cursor = dream.cursor_store().load().unwrap_or_default();
            let pending = dream.pending_l1_approvals().ok().unwrap_or_default();
            let has_git = root_for_git.join(".git").exists();
            (cursor, pending, has_git)
        })
        .await
        .map_err(|e| {
            MemoryError::Io(std::io::Error::other(format!(
                "memory status metadata worker failed: {e}"
            )))
        })?;

        let mut semantic = self.model_manager.status();
        semantic.indexed_chunks = vec_chunks;
        semantic.last_built_at = snap.semantic.last_built_at.clone();

        let last_finished = self.dream.last_report().filter(|r| {
            matches!(
                r.status,
                MemoryDreamStatus::Completed | MemoryDreamStatus::Failed
            )
        });
        let last_completed_report_at = last_finished.as_ref().map(|r| r.finished_at.clone());
        let dream_last_run_at = match (cursor.last_dream_at, last_completed_report_at) {
            (Some(a), Some(b)) => Some(if a >= b { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let dream_model = self.dream_model_config();
        let (resolved, resolved_mode) = self.dream.resolve_effective_model(&dream_model);
        let resolved_model = match &resolved.tier {
            crate::dream::DreamExecutionTier::Tier0Deterministic => None,
            crate::dream::DreamExecutionTier::Tier1AutoProvider {
                provider_instance_id,
                model_id,
                ..
            }
            | crate::dream::DreamExecutionTier::Tier2PinnedOverride {
                provider_instance_id,
                model_id,
            } => Some(format!("{provider_instance_id}/{model_id}")),
        };

        // Surface real last-run failure or non-benign fallback reasons honestly so the top bar
        // never shows a misleading green Agentic badge after a failed/fallback run.
        let last_run_fallback_reason = last_finished.as_ref().and_then(|r| {
            if r.status == MemoryDreamStatus::Failed {
                return r
                    .fallback_reason
                    .clone()
                    .or_else(|| Some("model_failure:dream_failed".to_owned()));
            }
            let reason = r.fallback_reason.as_deref()?;
            if !matches!(
                reason,
                "policy_deterministic_only"
                    | "pressure_dream_tier0_only"
                    | "no_clean_episodic_signal"
            ) {
                Some(reason.to_owned())
            } else {
                None
            }
        });
        let dream_last_run_tier = last_finished.as_ref().and_then(|r| {
            if r.status == MemoryDreamStatus::Failed {
                Some("failed".to_owned())
            } else {
                r.executed_tier.clone()
            }
        });

        snap.memory_root_path = self.memory_root.display().to_string();
        snap.semantic = semantic;
        snap.episodic_retention = self.episodic_retention();
        snap.dream_enabled = self.is_dream_enabled();
        snap.dream_require_l1_approval = self.dream_require_l1_approval();
        snap.dream_leader_device = leader.leader_device;
        snap.dream_pending_sessions = cursor.completed_sessions_since_dream;
        snap.dream_last_run_at = dream_last_run_at;
        snap.dream_stage = self.dream.current_stage().map(|s| s.as_str().to_owned());
        snap.has_git_dir = has_git_dir;
        snap.pending_l1_approval = pending_l1_approvals.first().cloned();
        snap.pending_l1_approvals = pending_l1_approvals;
        snap.dream_model = Some(dream_model);
        snap.dream_resolved_model = resolved_model;
        snap.dream_resolved_mode = Some(resolved_mode.to_owned());
        snap.dream_fallback_reason = last_run_fallback_reason.or(resolved.fallback_reason);
        snap.dream_last_run_tier = dream_last_run_tier;
        snap.dream_last_run_model = last_finished
            .as_ref()
            .and_then(|r| r.resolved_model.clone());
        snap.dream_last_run_summary = last_finished.as_ref().and_then(|r| r.usage_summary.clone());
        snap.tombstone_purge_progress = self.tombstone_purge_progress();

        self.status_tx.send_replace(snap.clone());
        Ok(snap)
    }

    pub async fn list_files(
        &self,
        prefix: Option<String>,
        include_conflicts: bool,
    ) -> Result<Vec<MemoryFileEntry>, MemoryError> {
        let mut files = self
            .run_blocking(move |s| s.list_files(prefix.as_deref(), include_conflicts))
            .await?;
        let resolver = self
            .label_resolver
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(resolver) = resolver {
            crate::memory::labels::apply_host_labels(&mut files, resolver.as_ref());
        }
        Ok(files)
    }

    pub async fn read_file(
        &self,
        path: String,
        include_history: bool,
    ) -> Result<MemoryFileDocument, MemoryError> {
        self.run_blocking(move |s| s.read_file(&path, include_history))
            .await
    }

    pub async fn write_file(&self, req: EditRequest) -> Result<MemoryEditResult, MemoryError> {
        self.write_file_v2(req, WriteV2Options::default())
            .await
            .map(|(res, _)| res)
    }

    /// Writes through `MemoryStore::write_file_v2` (history options, pinned pre-images, and the
    /// typed `.history/runs.jsonl` record), then updates watcher tracking post-I/O and notifies sync links.
    pub async fn write_file_v2(
        &self,
        mut req: EditRequest,
        opts: WriteV2Options,
    ) -> Result<(MemoryEditResult, Option<MemoryHistoryRun>), MemoryError> {
        let name = self.project_page_name(&req.path);
        goat2_memory::labels::name_project_page(&req.path, &mut req.content, name.as_deref());
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let out = s.write_file_v2(req, opts)?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_sync_from_disk(&out.0.path);
                }
                Ok(out)
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.schedule_vector_sync();
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        if pressure::is_shared_l1_path(&res.0.path) {
            self.maybe_trigger_pressure_dream();
        }
        Ok(res)
    }

    pub(super) fn watcher_handle(&self) -> Option<Arc<MemoryWatcherHandle>> {
        self.watcher
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Writes the files of one page family in order under one store lock. Every member's hash is
    /// checked before the first write, so no other store write (sync apply, edit, forget, revert)
    /// can land between the check and the writes. A member that matches neither its base nor its
    /// new hash fails the whole family with `Conflict` before anything is written; a member
    /// already at its new hash is skipped (recovery); a write error stops the family there, so
    /// later members (which only lose lines to earlier ones) stay untouched. The result has one
    /// entry per member reached, in order.
    pub async fn write_family_v2(
        &self,
        writes: Vec<FamilyWrite>,
        opts: WriteV2Options,
    ) -> Result<Vec<Result<FamilyWriteOutcome, MemoryError>>, MemoryError> {
        let watcher = self.watcher_handle();
        let out = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                apply_family_writes(s, writes, &opts, |path| {
                    if let Some(guard) = mutation.as_ref() {
                        guard.record_sync_from_disk(path);
                    }
                })
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.schedule_vector_sync();
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        Ok(out)
    }

    /// Runs `f` against the store synchronously (for callbacks already off the async runtime).
    pub(super) fn with_store<R>(
        &self,
        f: impl FnOnce(&mut MemoryStore) -> Result<R, MemoryError>,
    ) -> Result<R, MemoryError> {
        let mut guard = self.store.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut guard)
    }

    pub async fn remember(
        &self,
        req: RememberRequest,
    ) -> Result<MemoryRememberResult, MemoryError> {
        let project_name = req.project_key.as_deref().and_then(|key| {
            self.project_page_name(&format!(
                "projects/{}.md",
                goat2_memory::paths::sanitize_slug(key)
            ))
        });
        let watcher = self.watcher_handle();
        let res = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let out = s.remember_with_project_name(req, project_name.as_deref())?;
                if let Some(guard) = mutation.as_ref() {
                    guard.record_sync_from_disk(&out.path);
                }
                Ok(out)
            })
            .await?;
        self.model_manager.mark_files_stale(1);
        self.schedule_vector_sync();
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        if pressure::is_shared_l1_path(&res.path) {
            self.maybe_trigger_pressure_dream();
        }
        Ok(res)
    }

    pub async fn forget(&self, req: ForgetRequest) -> Result<MemoryForgetResult, MemoryError> {
        self.forget_with_bot_scope(req, None, false).await
    }

    /// Executes a permanent forget, optionally constraining private `bots/*` purging to
    /// `allowed_bot_id` (or none when `restrict_bots` is true and `allowed_bot_id` is `None`),
    /// then scrubs all in-RAM and on-disk turn receipts across every thread.
    pub async fn forget_with_bot_scope(
        &self,
        req: ForgetRequest,
        allowed_bot_id: Option<String>,
        restrict_bots: bool,
    ) -> Result<MemoryForgetResult, MemoryError> {
        let forgotten_memory_id = req.memory_id.clone();
        let forgotten_sentence = req.sentence.clone();
        let watcher = self.watcher_handle();
        let (res, local_seq, wal_purge) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = if restrict_bots {
                    let bot_scope = match allowed_bot_id.as_deref() {
                        Some(bid) => goat2_memory::forget::BotPurgeScope::OnlyBot(bid),
                        None => goat2_memory::forget::BotPurgeScope::None,
                    };
                    s.forget_with_bot_scope(req, bot_scope)?
                } else {
                    s.forget(req)?
                };
                if let Some(guard) = mutation.as_ref() {
                    guard.record_batch(&res.updated_files, &res.removed_files);
                }
                let seq = s.version_vector()?.get(s.device_id());
                Ok((res, seq, s.pending_wal_purge()))
            })
            .await?;
        if !res.noop || forgotten_memory_id.is_some() || forgotten_sentence.is_some() {
            let receipts = Arc::clone(&self.receipts);
            let removed = res.removed_files.clone();
            let updated = res.updated_files.clone();
            let _ = tokio::task::spawn_blocking(move || {
                receipts.scrub_forgotten_all_threads(
                    forgotten_memory_id.as_deref(),
                    forgotten_sentence.as_deref(),
                    &removed,
                    &updated,
                );
            })
            .await;
        }
        // Track per-device tombstone purge ACK starting with local device ACKed.
        if !res.tombstone_id.is_empty() {
            self.register_tombstone_for_ack(&res.tombstone_id, &self.device_id, local_seq);
        }
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        // Everything above ran; the caller still learns that old page images may sit in a
        // write-ahead log until maintenance retries the purge.
        if let Some(err) = wal_purge {
            return Err(err);
        }
        Ok(res)
    }

    /// Prunes expired episodic shards (both shared and per-bot) into provenance stubs, appends
    /// Pen 2 `sync_db` tombstones + stub puts, suppresses watcher self-echo, scrubs persisted
    /// turn receipts referencing pruned shards, and triggers sync.
    pub async fn prune_expired_episodic(
        &self,
        retention: MemoryEpisodicRetention,
        now: DateTime<Utc>,
    ) -> Result<goat2_memory::PruneExpiredEpisodicResult, MemoryError> {
        let watcher = self.watcher_handle();
        let (res, local_seq) = self
            .run_blocking(move |s| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let res = s.prune_expired_episodic(retention, now)?;
                if res.pruned_shards > 0
                    && let Some(guard) = mutation.as_ref()
                {
                    guard.record_batch(&res.modified_paths, &[]);
                }
                let seq = s.version_vector()?.get(s.device_id());
                Ok((res, seq))
            })
            .await?;
        if res.pruned_shards > 0 {
            let receipts = Arc::clone(&self.receipts);
            let modified = res.modified_paths.clone();
            let _ = tokio::task::spawn_blocking(move || {
                receipts.scrub_forgotten_all_threads(None, None, &[], &modified);
            })
            .await;
            for tid in &res.tombstone_ids {
                self.register_tombstone_for_ack(tid, &self.device_id, local_seq);
            }
            self.mark_status_dirty();
            let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        }
        Ok(res)
    }

    pub async fn search(&self, req: SearchRequest) -> Result<MemorySearchResult, MemoryError> {
        self.run_blocking(move |s| s.search(req)).await
    }

    pub async fn read_sources(&self, path: String) -> Result<MemorySourceResult, MemoryError> {
        self.run_blocking(move |s| s.read_sources(&path)).await
    }

    pub async fn compact(&self) -> Result<MemoryCompactResult, MemoryError> {
        let now = now_unix_ms();
        let res = self.run_blocking(move |s| s.gc_and_compact(now)).await?;
        self.mark_status_dirty();
        Ok(res)
    }

    /// Periodic maintenance: compacts only when the store changed since the last compaction (or
    /// its idle sweep is due), so an idle store does no file reads and sends no status update.
    pub async fn compact_if_needed(&self) -> Result<Option<MemoryCompactResult>, MemoryError> {
        let now = now_unix_ms();
        let res = self.run_blocking(move |s| s.compact_if_needed(now)).await?;
        if res.is_some() {
            self.mark_status_dirty();
        }
        Ok(res)
    }

    /// Computes the maximum safe idle sleep for the background compaction loop without delaying
    /// a pending forget WAL purge, an inbox TTL expiration, or the hourly idle sync GC sweep.
    pub(super) async fn compaction_cap_duration(&self, base: Duration) -> Duration {
        let now = now_unix_ms();
        let base_ms = u64::try_from(base.as_millis()).unwrap_or(60_000);
        match self
            .run_blocking(move |s| Ok(s.next_compaction_cap_ms(now, base_ms)))
            .await
        {
            Ok(ms) => Duration::from_millis(ms),
            Err(_) => base,
        }
    }

    pub async fn rebuild_index(&self) -> Result<MemoryRebuildIndexResult, MemoryError> {
        self.rebuild_fts_and_vectors().await.map(|(fts, _)| fts)
    }

    pub async fn build_l1_context_block(&self) -> Result<Option<String>, MemoryError> {
        self.run_blocking(|s| s.build_l1_context_block()).await
    }
}

impl MemoryService {
    /// Commit all scopes under one store lock, including the final pending-approval
    /// write. On rejection restore only pages written by this call that still
    /// match our post-image. Never undo a concurrent user's change.
    pub(crate) async fn write_mixed_dream(
        &self,
        writes: Vec<FamilyWrite>,
        opts: WriteV2Options,
        pending: Vec<MemoryPendingL1Approval>,
        finish: impl FnOnce() -> Result<(), MemoryError> + Send + 'static,
    ) -> Result<Vec<Result<FamilyWriteOutcome, MemoryError>>, MemoryError> {
        let watcher = self.watcher_handle();
        let root = self.memory_root.clone();
        let out = self
            .run_blocking(move |store| {
                let mutation = watcher.as_ref().map(|w| w.begin_internal_mutation());
                let mut before = BTreeMap::new();
                for write in &writes {
                    let path = &write.req.path;
                    goat2_memory::paths::check_path_collision(&root, path)?;
                    let doc = match store.read_file(path, false) {
                        Ok(doc) => Some(doc.content),
                        Err(MemoryError::NotFound { .. }) => None,
                        Err(err) => return Err(err),
                    };
                    before.insert(path.clone(), (doc, write.new_sha256.clone()));
                }
                let mut applied = Vec::new();
                let result = (|| {
                    let results = apply_family_writes(store, writes, &opts, |path| {
                        applied.push(path.to_owned());
                        if let Some(guard) = &mutation {
                            guard.record_sync_from_disk(path);
                        }
                    })?
                    .into_iter()
                    .collect::<Result<Vec<_>, _>>()?;
                    for item in pending {
                        let path = item.path.as_deref().unwrap_or("MEMORY.md");
                        if current_sha(store, path)? != item.base_sha256 {
                            return Err(MemoryError::Conflict {
                                current_revision: path.to_owned(),
                                current_content: String::new(),
                            });
                        }
                    }
                    finish()?;
                    Ok(results.into_iter().map(Ok).collect())
                })();
                if result.is_err() {
                    for path in applied.into_iter().rev() {
                        let (prior, ours) = &before[&path];
                        if current_sha(store, &path)? != *ours {
                            continue;
                        }
                        if let Some(content) = prior {
                            let revision = store.read_file(&path, false)?.revision;
                            store.write_file_v2(
                                EditRequest {
                                    path: path.clone(),
                                    content: content.clone(),
                                    base_revision: Some(revision),
                                    require_base_if_exists: true,
                                    allow_shrink: true,
                                    actor: "memory-dream".into(),
                                    source: Some("dream rollback".into()),
                                },
                                opts.clone(),
                            )?;
                            if let Some(guard) = &mutation {
                                guard.record_sync_from_disk(&path);
                            }
                        } else {
                            store.remove_file(&path, "memory-dream")?;
                            if let Some(guard) = &mutation {
                                guard.record_remove(&path);
                            }
                        }
                    }
                }
                result
            })
            .await;
        self.model_manager.mark_files_stale(1);
        self.schedule_vector_sync();
        self.mark_status_dirty();
        let _ = self.sync_triggers.send(SyncTrigger::LocalWrite);
        out
    }
}
