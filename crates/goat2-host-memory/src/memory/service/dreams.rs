//! `MemoryService` dream stage, L1 approvals, recovery, transactional runs and the dream cycle.

use super::*;

impl MemoryService {
    /// Current live stage of an active transactional dream run, if any.
    pub fn current_dream_stage(&self) -> Option<DreamStage> {
        self.dream.current_stage()
    }

    /// Cancels an in-flight dreaming run if one is currently executing.
    pub fn cancel_dream(&self) -> bool {
        self.dream.cancel_current_dream()
    }

    /// Loads any staged `MEMORY.md` dreaming proposal awaiting explicit user approval.
    pub fn pending_l1_approval(&self) -> Result<Option<MemoryPendingL1Approval>, MemoryError> {
        self.dream.pending_l1_approval()
    }

    /// Approves and commits a staged `MEMORY.md` dreaming proposal, then refreshes status.
    pub async fn approve_pending_l1_approval(
        &self,
        expected_run_id: Option<String>,
    ) -> Result<MemoryPendingL1ActionResult, MemoryError> {
        let applied = self
            .dream
            .approve_pending_l1_matching(self, expected_run_id.as_deref())
            .await?;
        let _ = self.refresh_status_now().await;
        match applied {
            Some((run_id, revision)) => Ok(MemoryPendingL1ActionResult {
                approved: true,
                applied: true,
                run_id: Some(run_id),
                revision: Some(revision),
            }),
            None => Ok(MemoryPendingL1ActionResult {
                approved: true,
                applied: false,
                run_id: expected_run_id,
                revision: None,
            }),
        }
    }

    /// Rejects and discards a staged `MEMORY.md` dreaming proposal without modifying `MEMORY.md`,
    /// then refreshes status.
    pub async fn reject_pending_l1_approval(
        &self,
        expected_run_id: Option<String>,
    ) -> Result<MemoryPendingL1ActionResult, MemoryError> {
        let dream = Arc::clone(&self.dream);
        let exp = expected_run_id.clone();
        let dismissed =
            tokio::task::spawn_blocking(move || dream.dismiss_pending_l1_matching(exp.as_deref()))
                .await
                .map_err(|e| {
                    MemoryError::Io(std::io::Error::other(format!(
                        "pending L1 dismiss worker failed: {e}"
                    )))
                })??;
        let _ = self.refresh_status_now().await;
        match dismissed {
            Some(run_id) => Ok(MemoryPendingL1ActionResult {
                approved: false,
                applied: true,
                run_id: Some(run_id),
                revision: None,
            }),
            None => Ok(MemoryPendingL1ActionResult {
                approved: false,
                applied: false,
                run_id: expected_run_id,
                revision: None,
            }),
        }
    }

    /// Recovers any orphaned `.dream/<runId>/` staging folders on boot.
    pub async fn recover_incomplete_dreams(&self) -> Result<DreamRecoverySummary, MemoryError> {
        self.dream.recover_incomplete_dreams(self).await
    }

    /// Runs the 4-stage Home-leader transactional dreaming pipeline and logs a single `Dreaming`
    /// run in `.history/runs.jsonl` when files are modified.
    pub async fn run_transactional_dream_now(
        &self,
        opts: TransactionalDreamOptions,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        self.run_transactional_dream_at(opts, Utc::now()).await
    }

    /// [`Self::run_transactional_dream_now`] at an explicit wall-clock time.
    pub async fn run_transactional_dream_at(
        &self,
        opts: TransactionalDreamOptions,
        now: DateTime<Utc>,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let outcome = self.dream.run_transactional_dream(self, now, &opts).await?;
        if !opts.dry_run && !outcome.cancelled {
            // Memory v3: resolved tasks move to History, and external folders catch up once per
            // cycle (the only periodic pass they get; there is no watcher or timer of their own).
            if let Err(e) = self.archive_resolved_task_pages().await {
                tracing::warn!(%e, "archiving resolved tasks after the dream cycle failed");
            }
            self.refresh_all_external_sources().await;
        }
        if !opts.dry_run && !outcome.cancelled && !outcome.file_changes.is_empty() {
            let total_added: u32 = outcome.file_changes.iter().map(|f| f.facts_added).sum();
            let total_moved: u32 = outcome
                .file_changes
                .iter()
                .map(|f| f.facts_moved_to_history)
                .sum();
            let prefix = if outcome.executed_mode == "agentic" {
                let mut parts = vec!["Agentic".to_owned()];
                if let Some(ref model) = outcome.resolved_model {
                    parts.push(model.clone());
                }
                if let Some(ref usage) = outcome.usage_summary {
                    parts.push(usage.clone());
                }
                format!("{} · ", parts.join(" · "))
            } else {
                String::new()
            };
            let summary = format!(
                "{prefix}+{total_added} facts added, {total_moved} moved to History, 0 removed · {} files",
                outcome.file_changes.len()
            );
            let files: Vec<MemoryHistoryRunFileDiff> = outcome
                .file_changes
                .iter()
                .filter(|f| f.after_revision.is_some())
                .map(|f| MemoryHistoryRunFileDiff {
                    page_id: resolve_page_id(&f.path, &f.after_content, Some(&f.before_content)),
                    path: f.path.clone(),
                    before_revision: f.before_revision.clone(),
                    after_revision: f.after_revision.clone(),
                    unified_diff: f.unified_diff.clone(),
                    facts_added: f.facts_added,
                    facts_moved_to_history: f.facts_moved_to_history,
                    facts_removed: f.facts_removed,
                })
                .collect();
            if !files.is_empty() {
                let run = MemoryHistoryRun {
                    run_id: outcome.report.run_id.clone(),
                    kind: MemoryHistoryRunKind::Dreaming,
                    at: outcome.report.finished_at.clone(),
                    actor: "memory-dream".to_owned(),
                    device_id: self.device_id.clone(),
                    summary,
                    revertible: true,
                    reverted_by: None,
                    files,
                };
                if let Err(err) = self.run_blocking(move |s| s.append_history_run(run)).await {
                    tracing::warn!(target: "goat2_host_memory::memory::service", %err, "failed to record dreaming run in .history/runs.jsonl");
                }
            }
        }
        if !opts.dry_run && !outcome.cancelled {
            self.mark_status_dirty();
        }
        Ok(outcome)
    }

    /// Runs one bounded, fact-checked dreaming consolidation cycle against `threads`.
    pub async fn run_dream_cycle(
        &self,
        threads: &[DreamThreadInput],
        now: DateTime<Utc>,
    ) -> Result<MemoryDreamReport, MemoryError> {
        self.dream.run_cycle(self, threads, now).await
    }

    /// Returns the most recent dreaming consolidation report, if one has run.
    pub fn last_dream_report(&self) -> Option<MemoryDreamReport> {
        self.dream.last_report()
    }

    /// Spawns a safe background dreaming scheduler hooked to `source`.
    pub fn start_dream_scheduler(
        self: &Arc<Self>,
        source: Arc<dyn DreamTurnSource>,
        schedule: DreamScheduleConfig,
    ) -> DreamSchedulerHandle {
        spawn_dream_scheduler(Arc::clone(self), Arc::clone(&self.dream), source, schedule)
    }
}

impl MemoryService {
    /// Moves resolved items (`[x]`, `[-]`) of every shared `tasks/` page to its `## History`.
    /// Returns how many pages changed.
    pub async fn archive_resolved_task_pages(&self) -> Result<u32, MemoryError> {
        let mut changed = 0;
        for entry in self.list_files(None, false).await? {
            if entry.kind != goat2_contracts::MemoryFileKind::Task
                || entry.path.starts_with("bots/")
            {
                continue;
            }
            let doc = match self.read_file(entry.path.clone(), false).await {
                Ok(doc) => doc,
                Err(MemoryError::NotFound { .. }) => continue,
                Err(e) => return Err(e),
            };
            let (archived, moved) = goat2_memory::taxonomy::archive_resolved_tasks(&doc.content);
            if moved == 0 {
                continue;
            }
            self.write_file(goat2_memory::EditRequest {
                path: entry.path,
                content: archived,
                base_revision: Some(doc.revision),
                require_base_if_exists: true,
                allow_shrink: true,
                actor: "memory-dream".to_owned(),
                source: None,
            })
            .await?;
            changed += 1;
        }
        Ok(changed)
    }
}
