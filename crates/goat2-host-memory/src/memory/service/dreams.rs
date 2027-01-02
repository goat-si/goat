//! `MemoryService` dream stage, L1 approvals, recovery, transactional runs and the dream cycle.

use super::*;

impl MemoryService {
    /// Revalidate the exact target after a potentially slow strict session startup.
    pub(crate) fn may_send_dream(&self, selection: &goat2_contracts::ModelSelection) -> bool {
        use crate::memory::dream::DreamModelPolicy;
        let id = selection.instance_id.as_str();
        self.is_enabled()
            && DreamModelPolicy::from_contract(&self.dream_model_config())
                != DreamModelPolicy::DeterministicOnly
            && self.dream.current_consent().is_ok_and(|c| {
                c.policy != DreamModelPolicy::DeterministicOnly && c.is_provider_authorized(id)
            })
            && self
                .dream
                .provider_pool()
                .list_candidates()
                .iter()
                .any(|p| {
                    p.provider_instance_id == id
                        && p.ready
                        && p.authenticated
                        && p.supports_agentic_sandbox
                        && p.models.iter().any(|m| m.id == selection.model)
                })
    }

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
        let dismissed = self
            .dream
            .dismiss_pending_l1_matching(expected_run_id.as_deref())
            .await?;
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

    /// Expires any stale `.dream/pending_l1_approval.json` entries whose `base_sha256` no longer
    /// matches current on-disk `MEMORY.md` / `USER.md`.
    pub async fn expire_stale_pending_l1_approvals(&self) -> Result<Vec<String>, MemoryError> {
        self.dream.expire_stale_pending_l1_approvals(self).await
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
        // The service names the run so an error is published under the id a joined "Dream now"
        // follows (the engine reports this id as the active run).
        let run_id = format!("dream-{}", Uuid::new_v4().simple());
        let result = self
            .dream
            .run_transactional_dream_as(self, now, &opts, run_id.clone())
            .await;
        self.settle_transactional_dream(&opts, result, run_id).await
    }

    /// Answers "Dream now" at once: claims the run slot, starts the run in the background and
    /// returns a `running` report with its id. While another transactional run is active it returns
    /// that run's id instead (the caller follows it in `dreamRecentOutcomes`); while recovery or the
    /// legacy cycle holds the slot it returns a `skipped` report, as before.
    pub fn start_dream_now(self: &Arc<Self>, opts: TransactionalDreamOptions) -> MemoryDreamReport {
        let Some(admission) = self.dream.try_admit() else {
            return match self.dream.active_run_id() {
                Some(active) => crate::memory::dream::running_report(active),
                None => crate::memory::dream::busy_report(),
            };
        };
        let run_id = admission.run_id().to_owned();
        let svc = Arc::clone(self);
        let panicked_id = run_id.clone();
        tokio::spawn(async move {
            let worker = Arc::clone(&svc);
            let run = tokio::spawn(async move {
                let result = worker
                    .dream
                    .run_transactional_dream_admitted(&worker, Utc::now(), &opts, &admission)
                    .await;
                let run_id = admission.run_id().to_owned();
                // The outcome is published before the slot is freed.
                let _ = worker
                    .settle_transactional_dream(&opts, result, run_id)
                    .await;
                drop(admission);
            });
            if let Err(err) = run.await {
                tracing::error!(target: "goat2_host_memory::memory::dream", run_id = %panicked_id, %err, "background dream run task failed");
                svc.dream
                    .record_failed_run(panicked_id, "dream_task_panicked".to_owned(), false);
                svc.mark_status_dirty();
            }
        });
        crate::memory::dream::running_report(run_id)
    }

    /// Post-run work shared by every transactional run, then the run's published outcome: every
    /// settled run except an "already_running" skip (dry runs too: a "Dream now" may have joined
    /// one), and a failed outcome for an error.
    async fn settle_transactional_dream(
        &self,
        opts: &TransactionalDreamOptions,
        result: Result<TransactionalDreamResult, MemoryError>,
        run_id: String,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let mut outcome = match result {
            Ok(outcome) => outcome,
            Err(err) => {
                self.dream
                    .record_failed_run(run_id, err.to_string(), opts.dry_run);
                self.mark_status_dirty();
                return Err(err);
            }
        };
        if !opts.dry_run
            && !outcome.cancelled
            && self.is_enabled()
            && !matches!(
                outcome.note.as_deref(),
                Some("project_only" | "no_clean_episodic_signal")
            )
            && outcome.report.status == goat2_contracts::MemoryDreamStatus::Completed
        {
            // Memory v3: resolved tasks move to History, and external folders catch up once per
            // cycle (the only periodic pass they get; there is no watcher or timer of their own).
            if let Err(e) = self.archive_resolved_task_pages().await {
                tracing::warn!(%e, "archiving resolved tasks after the dream cycle failed");
            }
            // Detach external folder refresh so slow mounts never hold the dream slot in Commit.
            if let Some(svc_arc) = self.upgrade_arc() {
                tokio::spawn(async move {
                    svc_arc.refresh_all_external_sources().await;
                });
            } else {
                self.refresh_all_external_sources().await;
            }
        }
        if !opts.dry_run
            && !outcome.cancelled
            && self.is_enabled()
            && !matches!(
                outcome.note.as_deref(),
                Some("project_only" | "no_clean_episodic_signal")
            )
            && outcome.report.status == goat2_contracts::MemoryDreamStatus::Completed
        {
            // Bounded post-run automatic `## History` archival (>10 entries -> `.archive/<path>`)
            // and retirement of emptied redundant `part-<n>.md` pages. The sweep stages its own
            // crash-durable manifest and records its own revertible `Dreaming` run before cleanup.
            match crate::memory::dream::run_compaction_and_archive_sweep(
                self,
                false,
                crate::memory::dream::DEFAULT_COMPACTION_SWEEP_MAX_PAGES,
            )
            .await
            {
                Ok(sweep) if !sweep.file_changes.is_empty() => {
                    outcome.file_changes.extend(sweep.file_changes);
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(%e, "post-dream history archival and part compaction sweep failed");
                }
            }
        }
        if !opts.dry_run
            && !outcome.cancelled
            && outcome.report.status == goat2_contracts::MemoryDreamStatus::Completed
        {
            // `commit_dream` already persisted the revertible run before removing its staging
            // manifest whenever the dream mutated files. Record the summary run here only if not
            // already present (e.g., 0-edit or pending-L1-only runs).
            let already_recorded = goat2_memory::history::read_history_runs(&self.memory_root)
                .unwrap_or_default()
                .iter()
                .any(|r| r.run_id == outcome.report.run_id);
            if !already_recorded {
                let summary = crate::memory::dream::format_dream_history_summary(&outcome);
                let files: Vec<MemoryHistoryRunFileDiff> = outcome
                    .file_changes
                    .iter()
                    .filter(|f| {
                        f.after_revision.is_some() || (f.retired && f.before_revision.is_some())
                    })
                    .map(|f| MemoryHistoryRunFileDiff {
                        page_id: if f.retired {
                            resolve_page_id(&f.path, &f.before_content, None)
                        } else {
                            resolve_page_id(&f.path, &f.after_content, Some(&f.before_content))
                        },
                        path: f.path.clone(),
                        before_revision: f.before_revision.clone(),
                        after_revision: f.after_revision.clone(),
                        unified_diff: f.unified_diff.clone(),
                        facts_added: f.facts_added,
                        facts_moved_to_history: f.facts_moved_to_history,
                        facts_removed: f.facts_removed,
                    })
                    .collect();
                let run = MemoryHistoryRun {
                    run_id: outcome.report.run_id.clone(),
                    kind: MemoryHistoryRunKind::Dreaming,
                    at: outcome.report.finished_at.clone(),
                    actor: "memory-dream".to_owned(),
                    device_id: self.device_id.clone(),
                    summary,
                    revertible: !files.is_empty(),
                    reverted_by: None,
                    files,
                };
                if let Err(err) = self.run_blocking(move |s| s.append_history_run(run)).await {
                    tracing::warn!(target: "goat2_host_memory::memory::service", %err, "failed to record dreaming run in .history/runs.jsonl");
                }
            }
        }
        if outcome.note.as_deref() != Some("already_running") {
            self.dream
                .record_outcome(crate::memory::dream::outcome_of(&outcome));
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
