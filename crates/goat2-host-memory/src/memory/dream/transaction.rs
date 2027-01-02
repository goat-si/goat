//! The transactional dream run (`run_transactional_dream`).

use super::*;
use crate::memory::service::SyncOrigin;

pub(super) mod agentic;
use agentic::AgenticBatch;
mod commit;
mod gate;
mod prior_pending;

struct DreamRun {
    policy_generation: u64,
    run_id: String,
    ts_str: String,
    now: DateTime<Utc>,
    started_wall: std::time::Instant,
    cursor: DreamCursor,
    cursor_store: DreamCursorStore,
    sessions_at_load: u32,
    needs_cleanup_migration: bool,
    needs_zero_edit_recovery: bool,
    run_epoch: u64,
    entries: Vec<CollectedEpisodicEntry>,
    bounded: bool,
    reached_tail: bool,
    tombstones: Vec<ForgetTombstone>,
    mixed_agentic: bool,
    agentic_bindings: Option<BTreeMap<String, Option<String>>>,
    entry_target_paths: BTreeMap<String, Vec<String>>,
    facts_extracted: u32,
    deferred_entry_ids: BTreeSet<String>,
    deferred_contradictions: u32,
    duplicates_pruned: u32,
    pending_l1_archived_keys: BTreeMap<String, BTreeSet<String>>,
    pending_l1_archive_deps: BTreeMap<String, BTreeSet<String>>,
    prior_pending_run_ids: BTreeMap<String, String>,
    executed_tier: DreamExecutionTier,
    executed_mode: String,
    resolved_model: Option<String>,
    fallback_reason: Option<String>,
    agent_turns: Option<u32>,
    usage_summary: Option<String>,
    agentic_telemetry: Option<AgenticRunTelemetry>,
    prior_pending_pruned_paths: BTreeSet<String>,
}

struct Consolidated {
    plans: Vec<CandidateFilePlan>,
    family_conflicts: Vec<MemoryDreamConflict>,
    l1_conflicts: Vec<MemoryDreamConflict>,
    skipped_paths_pre: BTreeSet<String>,
    pending_l1_list: Vec<PendingL1Approval>,
}

struct Gated {
    gated_plans: Vec<CandidateFilePlan>,
    deferred_relocation_plans: Vec<CandidateFilePlan>,
    conflicts: Vec<MemoryDreamConflict>,
    skipped_paths: BTreeSet<String>,
    facts_rejected: u32,
    trust_mode: TrustGateMode,
    anti_wipeout: AntiWipeoutGuard,
    allow_cross_file_relocation: bool,
    pending_l1_list: Vec<PendingL1Approval>,
}

impl MemoryDreamEngine {
    /// Collect, consolidate, gate and commit under Home leadership and monotonic `dream_epoch`
    /// fencing. Stage recoverably per run, track consumption outside shards and check hashes
    /// and claims before writing. Bound L1 to user claims with optional approval, then prune
    /// expired episodes.
    pub async fn run_transactional_dream(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
        opts: &TransactionalDreamOptions,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let run_id = format!("dream-{}", Uuid::new_v4().simple());
        self.run_transactional(service, now, opts, run_id, false)
            .await
    }

    /// [`Self::run_transactional_dream`] under a run id the caller chose, so it can publish an
    /// error under the same id a "Dream now" that joined this run follows.
    pub(crate) async fn run_transactional_dream_as(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
        opts: &TransactionalDreamOptions,
        run_id: String,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        self.run_transactional(service, now, opts, run_id, false)
            .await
    }

    /// [`Self::run_transactional_dream`] for a run that already holds the slot through
    /// [`Self::try_admit`]: it keeps the admitted id and leaves the slot to the admission.
    pub async fn run_transactional_dream_admitted(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
        opts: &TransactionalDreamOptions,
        admission: &DreamAdmission,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        if !admission.is_for(self) {
            return Err(MemoryError::Io(std::io::Error::other(
                "dream admission belongs to another engine",
            )));
        }
        self.run_transactional(service, now, opts, admission.run_id().to_owned(), true)
            .await
    }

    async fn run_transactional(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
        opts: &TransactionalDreamOptions,
        run_id: String,
        admitted: bool,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let ts_str = format_rfc3339(now);
        let today = now.format("%Y-%m-%d").to_string();
        let started_wall = std::time::Instant::now();

        let policy_generation = service.policy_generation();
        let withdrawn =
            || !service.is_enabled() || service.policy_generation() != policy_generation;
        let skip = |epoch, note: String| TransactionalDreamResult {
            cancelled: false,
            note: Some(note),
            ..cancelled_transactional_result(run_id.clone(), &ts_str, epoch)
        };
        if !service.is_enabled() {
            return Ok(skip(0, "memory_disabled".into()));
        }

        const DREAM_RUN_WATCHDOG_SECS: u64 = 450;
        const DREAM_REFRESH_TIMEOUT: Duration = Duration::from_secs(25);
        const DREAM_MAX_AGENTIC_GROUPS_PER_RUN: usize = 4;

        // Single-leader check before acquiring dream slot (bounded & cancel-aware when admitted).
        let leader = if admitted {
            tokio::select! {
                biased;
                _ = agentic_mcp::wait_cancelled(&self.cancel_flag, &self.cancel_notify) => {
                    return Ok(cancelled_transactional_result(run_id, &ts_str, 0));
                }
                status = self.leader_status_bounded() => status,
            }
        } else {
            self.leader_status_bounded().await
        };
        if !leader.is_leader {
            // Non-hub devices proactively sync with the elected Home / Pen Hub so local episodic
            // shards reach the leader and consolidated pages flow back without manual intervention.
            if !opts.dry_run && service.is_sync_enabled() {
                service.request_sync(leader.leader_device.clone(), SyncOrigin::Automatic);
            }
            return Ok(skip(
                leader.raft_term.unwrap_or(0),
                format!(
                    "Queued on Home (leader: {})",
                    leader.leader_device.as_deref().unwrap_or("offline")
                ),
            ));
        }
        if withdrawn() {
            return Ok(cancelled_transactional_result(run_id, &ts_str, 0));
        }

        // An admitted run already holds the slot (and a Cancel since admission stays set).
        let _guard = if admitted {
            None
        } else {
            if !self.claim_slot(Some(run_id.clone())) {
                return Ok(skip(0, "already_running".into()));
            }
            Some(RunningGuard(self))
        };

        self.stage_tx.send_replace(Some(DreamStage::Collect));
        let cursor_store = self.cursor_store();
        let mut cursor = {
            let cs = cursor_store.clone();
            tokio::task::spawn_blocking(move || cs.load())
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??
        };
        let sessions_at_load = cursor.completed_sessions_since_dream;

        // One-time bounded recovery for stores upgraded from builds where 0-edit agentic runs
        // silently marked recent episodic entries consumed without committing any edits.
        let needs_zero_edit_recovery = !opts.dry_run
            && !opts.pressure_only
            && cursor.zero_edit_recovery_version < DREAM_ZERO_EDIT_RECOVERY_VERSION
            && !cursor.consumed_entry_ids.is_empty();
        if needs_zero_edit_recovery {
            let root_for_rec = self.memory_root.clone();
            let mut cursor_for_rec = cursor.clone();
            let recovered_cursor = tokio::task::spawn_blocking(move || {
                let _ = requeue_recent_zero_edit_entries(
                    &root_for_rec,
                    &mut cursor_for_rec,
                    now,
                    DREAM_ZERO_EDIT_RECOVERY_WINDOW_DAYS,
                    DREAM_ZERO_EDIT_RECOVERY_MAX_ENTRIES,
                )?;
                Ok::<_, MemoryError>(cursor_for_rec)
            })
            .await
            .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
            cursor = recovered_cursor;
        }

        let needs_cleanup_migration = !opts.pressure_only
            && cursor.cleanup_migration_version < DREAM_CLEANUP_MIGRATION_VERSION
            && (cursor.last_dream_at.is_some()
                || !cursor.consumed_entry_ids.is_empty()
                || has_legacy_dream_pollution(&self.memory_root));

        // Bootstrap the first useful batch on a standalone Hub. Preserve subsequent cadence
        // and multi-machine consensus thresholds.
        let min_sessions = if cursor.last_dream_at.is_none()
            && (leader.raft_term.is_none() || leader.reason == "zero_bound_peers_local_home")
        {
            opts.auto_min_sessions.min(1)
        } else {
            opts.auto_min_sessions
        };
        if opts.pressure_only {
            let Some(stamped) = self
                .admit_pressure_dream(&cursor_store, now, &ts_str)
                .await?
            else {
                return Ok(skip(cursor.dream_epoch, "pressure_spacing_not_met".into()));
            };
            cursor = stamped;
        } else if !opts.force
            && (!needs_cleanup_migration || cursor.next_eligible_at.is_some())
            && !cursor.should_auto_dream(now, true, opts.auto_interval_secs, min_sessions)
        {
            return Ok(skip(cursor.dream_epoch, "auto_gate_not_met".into()));
        }

        let run_epoch = cursor
            .dream_epoch
            .saturating_add(1)
            .max(leader.raft_term.unwrap_or(0));

        if withdrawn() || self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        let max_entries = opts.max_entries_per_run.max(1);
        let root_for_collect = self.memory_root.clone();
        let consumed_snapshot = cursor.consumed_entry_ids.clone();
        let start_after_sort_key = cursor.last_attempted_sort_key.clone();
        let start_after = cursor.last_attempted_after_id.clone();
        let pressure_only = opts.pressure_only;
        let (mut entries, mut bounded, mut reached_tail, tombstones, consent_cfg) =
            tokio::task::spawn_blocking(move || {
                // A Pressure Dream maintains L1 only: it never consumes episodic entries.
                let (entries, bounded, reached_tail) = if pressure_only {
                    (Vec::new(), false, false)
                } else {
                    collect_unconsumed_episodic_after(
                        &root_for_collect,
                        &consumed_snapshot,
                        max_entries,
                        start_after_sort_key.as_deref(),
                        start_after.as_deref(),
                    )?
                };
                let tombstones = read_tombstones(&root_for_collect)?;
                let consent = DreamModelConsentStore::new(root_for_collect).load();
                Ok::<_, MemoryError>((entries, bounded, reached_tail, tombstones, consent))
            })
            .await
            .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

        self.stage_tx.send_replace(Some(DreamStage::Consolidate));
        if withdrawn() || self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        // A scheduler snapshot can predate an awaited leader or catalog check.
        // A current denial from either settings or the durable sidecar always wins.
        let policy_now = |live: &DreamModelConsentConfig| {
            let configured = DreamModelPolicy::from_contract(&service.dream_model_config());
            if live.policy == DreamModelPolicy::DeterministicOnly
                || configured == DreamModelPolicy::DeterministicOnly
            {
                DreamModelPolicy::DeterministicOnly
            } else {
                opts.model_policy
                    .clone()
                    .unwrap_or_else(|| live.policy.clone())
            }
        };
        // Fail closed before entering the local planner. A missing model, a torn policy
        // or an exhausted retry is not permission to consolidate locally.
        let scanned = entries.len() as u32;
        let fail = |reason: String| {
            self.agentic_failure(
                &run_id,
                &ts_str,
                cursor.dream_epoch,
                scanned,
                reason,
                opts.dry_run,
            )
        };
        let consent_cfg = match consent_cfg {
            Ok(cfg) => cfg,
            Err(_)
                if opts.pressure_only
                    || opts.model_policy == Some(DreamModelPolicy::DeterministicOnly)
                    || DreamModelPolicy::from_contract(&service.dream_model_config())
                        == DreamModelPolicy::DeterministicOnly =>
            {
                DreamModelConsentConfig {
                    policy: DreamModelPolicy::DeterministicOnly,
                    ..Default::default()
                }
            }
            Err(_) => return Ok(fail("memory_policy_unavailable".into())),
        };
        let effective_policy = policy_now(&consent_cfg);
        let local = opts.pressure_only || effective_policy == DreamModelPolicy::DeterministicOnly;

        if local && !opts.dry_run {
            self.recover_incomplete_dreams_inner(service).await?;
            self.expire_stale_pending_l1_approvals_at(service, now)
                .await?;
            if !opts.require_l1_approval {
                let _ = self
                    .drain_pending_l1_for_auto_apply(service, now, true)
                    .await?;
            }
        }

        // Bound the original ordered scan before partitioning. All sessions share a single
        // manifest and cursor. A failed session discards every overlay before staging.
        let mut digests = Vec::new();
        if !local {
            digests = build_agentic_episodic_digests(&entries, &tombstones);
            let mut limit = agentic_batch_len(&digests);
            let mut seen_groups: BTreeSet<Option<&str>> = BTreeSet::new();
            for (idx, digest) in digests.iter().take(limit).enumerate() {
                let key = (digest.scope == "project")
                    .then_some(digest.project_key.as_deref())
                    .flatten();
                if !seen_groups.contains(&key)
                    && seen_groups.len() >= DREAM_MAX_AGENTIC_GROUPS_PER_RUN
                {
                    limit = idx;
                    break;
                }
                seen_groups.insert(key);
            }
            if let Some(next) = digests.get(limit)
                && let Some(pos) = entries.iter().position(|e| e.entry_id == next.entry_id)
            {
                reached_tail = entries[..=pos]
                    .windows(2)
                    .any(|pair| entry_sort_key(&pair[0]) > entry_sort_key(&pair[1]));
                entries.truncate(pos);
                bounded = true;
            }
            digests.truncate(limit);
        }
        let needs_cleanup_migration = needs_cleanup_migration
            && (local || entries.is_empty() || digests.iter().any(|d| d.scope != "project"));
        let legacy_cleanup = if needs_cleanup_migration {
            Some(
                scan_legacy_cleanup(service, &run_id, &ts_str, opts.require_l1_approval, local)
                    .await?,
            )
        } else {
            None
        };

        let mut mixed_agentic = false;
        let mut agentic_stage2 = if local {
            None
        } else {
            let mut groups: BTreeMap<Option<String>, Vec<AgenticEpisodicDigest>> = BTreeMap::new();
            for digest in digests {
                let key = if digest.scope == "project" {
                    let Some(key) = digest.project_key.clone() else {
                        return Ok(fail("invalid_project_binding".into()));
                    };
                    Some(key)
                } else {
                    None
                };
                groups.entry(key).or_default().push(digest);
            }
            if needs_cleanup_migration {
                groups.entry(None).or_default();
            }
            mixed_agentic = groups.len() > 1;
            let mut batch = AgenticBatch::default();
            let agentic_runner = self.agentic_runner();
            let pool = self.provider_pool();
            if !groups.is_empty() {
                if !agentic_runner.is_configured() {
                    return Ok(fail("agentic_runner_unconfigured".into()));
                }
                tokio::select! {
                    biased;
                    _ = agentic_mcp::wait_cancelled(&self.cancel_flag, &self.cancel_notify) => {
                        return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                    }
                    res = tokio::time::timeout(DREAM_REFRESH_TIMEOUT, pool.refresh_for_memory()) => {
                        if res.is_err() {
                            tracing::warn!(
                                target: "goat2_host_memory::memory::dream",
                                "provider refresh for memory timed out after {}s; continuing with cached inventory",
                                DREAM_REFRESH_TIMEOUT.as_secs()
                            );
                        }
                    }
                }
            }
            let Some(svc_arc) = service.upgrade_arc() else {
                return Ok(fail("memory_service_unavailable".into()));
            };
            let mut pre_run_pending_cleaned = false;
            let run_deadline =
                tokio::time::Instant::now() + Duration::from_secs(DREAM_RUN_WATCHDOG_SECS);
            let base_bounds = AgenticDreamBounds::default();
            for (project, digests) in groups {
                let cleanup = project.is_none() && needs_cleanup_migration;
                let compaction_targets = scan_compaction_targets(service, project.as_deref()).await;
                let mut failed = None;
                let mut reason = None;
                loop {
                    if withdrawn() || self.cancel_flag.load(Ordering::SeqCst) {
                        return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                    }
                    let remaining_run =
                        run_deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining_run < Duration::from_secs(15) {
                        return Ok(fail("agentic_run_watchdog_timeout".into()));
                    }
                    let mut bounds = base_bounds.clone();
                    bounds.timeout = bounds.timeout.min(remaining_run);
                    let Ok(live) = self.current_consent() else {
                        return Ok(fail("memory_policy_unavailable".into()));
                    };
                    if live.policy != consent_cfg.policy || policy_now(&live) != effective_policy {
                        return Ok(fail("memory_policy_changed".into()));
                    }
                    let candidates = pool.list_candidates();
                    let resolution = match &failed {
                        None => resolve_agentic_dream_model(&effective_policy, &live, &candidates),
                        Some(tier) => retry_agentic(&live, candidates, tier),
                    };
                    if failed.is_none() {
                        reason = resolution.fallback_reason;
                    }
                    if matches!(resolution.tier, DreamExecutionTier::Tier0Deterministic) {
                        return Ok(fail(
                            reason.unwrap_or_else(|| "no_eligible_model_in_authorized_pool".into()),
                        ));
                    }
                    // Only shared live runs expire stale or week-old proposals and apply clean
                    // ones when approval is off. Wait for model availability to keep failures
                    // read-only. Finish before agent reads so subsequent edits reach conflict
                    // checks.
                    if project.is_none() && !opts.dry_run && !pre_run_pending_cleaned {
                        pre_run_pending_cleaned = true;
                        self.expire_stale_pending_l1_approvals_at(service, now)
                            .await?;
                        if !opts.require_l1_approval {
                            let _ = self
                                .drain_pending_l1_for_auto_apply(service, now, true)
                                .await?;
                        }
                    }
                    let (user_l1_chars, rules_l1_chars) = if project.is_none() {
                        (
                            service
                                .read_file("USER.md".into(), false)
                                .await
                                .map_or(0, |d| d.content.chars().count()),
                            service
                                .read_file("MEMORY.md".into(), false)
                                .await
                                .map_or(0, |d| d.content.chars().count()),
                        )
                    } else {
                        (0, 0)
                    };
                    let sandbox = Arc::new(match &project {
                        Some(key) => DreamMemorySandbox::for_project(
                            svc_arc.clone(),
                            tombstones.clone(),
                            &bounds,
                            key,
                        )?,
                        None => DreamMemorySandbox::new_with_cleanup(
                            svc_arc.clone(),
                            tombstones.clone(),
                            &bounds,
                            cleanup,
                        ),
                    });
                    const TEARDOWN_GRACE: Duration = Duration::from_secs(13);
                    let remaining =
                        run_deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining <= TEARDOWN_GRACE {
                        return Ok(fail("agentic_run_watchdog_timeout".into()));
                    }
                    let mut req_bounds = bounds.clone();
                    req_bounds.timeout = bounds.timeout.min(remaining - TEARDOWN_GRACE);
                    let req = AgenticDreamRequest {
                        run_id: run_id.clone(),
                        tier: resolution.tier.clone(),
                        pinned_options: if matches!(
                            resolution.tier,
                            DreamExecutionTier::Tier2PinnedOverride { .. }
                        ) {
                            opts.pinned_options.clone()
                        } else {
                            None
                        },
                        today: today.clone(),
                        bounds: req_bounds.clone(),
                        entries: digests.clone(),
                        user_l1_chars,
                        rules_l1_chars,
                        sandbox: Arc::clone(&sandbox),
                        cleanup_migration_mode: cleanup,
                        cleanup_flagged_pages: legacy_cleanup
                            .as_ref()
                            .filter(|_| cleanup)
                            .map(|c| {
                                c.flagged_pages
                                    .iter()
                                    .filter(|path| !path.starts_with("projects/"))
                                    .cloned()
                                    .collect()
                            })
                            .unwrap_or_default(),
                        compaction_targets: compaction_targets.clone(),
                        cancel_flag: Arc::clone(&self.cancel_flag),
                        cancel_notify: Arc::clone(&self.cancel_notify),
                    };

                    // Let the inner runner interrupt and shut down cleanly on both timeout and cancel.
                    let outer_wait = req_bounds.timeout + TEARDOWN_GRACE;
                    let run_fut = agentic_runner.run_agentic_dream(req.clone());
                    tokio::pin!(run_fut);
                    let attempt = tokio::select! {
                        res = &mut run_fut => Ok(res),
                        _ = agentic_mcp::wait_cancelled(&self.cancel_flag, &self.cancel_notify) => {
                            let _ = tokio::time::timeout(TEARDOWN_GRACE, &mut run_fut).await;
                            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                        }
                        _ = tokio::time::sleep(outer_wait) => Err(()),
                    };
                    if withdrawn() || self.cancel_flag.load(Ordering::SeqCst) {
                        return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                    }
                    let result = attempt
                        .unwrap_or_else(|_| {
                            Err(DreamSemanticError::ModelFailure {
                                reason: "agentic_timeout".into(),
                            })
                        })
                        .and_then(|mut out| {
                            // Only the validated, scope-bound overlay is authoritative. A runner
                            // cannot inject a path or mislabel L1 when returning its own edits.
                            let staged = sandbox.snapshot_staged_edits();
                            if !out.staged_edits.is_empty() && out.staged_edits != staged {
                                return Err(DreamSemanticError::PolicyViolation {
                                    reason: "unverified_staged_edits".into(),
                                });
                            }
                            out.staged_edits = staged;
                            if out.staged_edits.is_empty()
                                && !sandbox.snapshot_telemetry().has_rejections_or_errors()
                                && (sandbox.tool_call_count() == 0
                                    || out.summary.as_deref().is_none_or(|s| s.trim().is_empty()))
                            {
                                return Err(DreamSemanticError::ModelFailure {
                                    reason: "empty_output".into(),
                                });
                            }
                            Ok(out)
                        });
                    match result {
                        Ok(out) => {
                            batch.accept(&req, out, &ts_str, opts.require_l1_approval, &tombstones);
                            if reason.is_some() {
                                batch.reason = reason;
                            }
                            break;
                        }
                        Err(DreamSemanticError::Cancelled) => {
                            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                        }
                        Err(error) => {
                            let code = agentic_failure_code(&error);
                            let detail = match reason {
                                Some(prior) => format!("{prior}, {code}"),
                                None => code,
                            };
                            if failed.is_some()
                                || !matches!(error, DreamSemanticError::ModelFailure { .. })
                            {
                                return Ok(fail(detail));
                            }
                            failed = Some(resolution.tier);
                            reason = Some(detail);
                        }
                    }
                }
            }
            // A failed provider attempt must be read-only, including housekeeping. Boot
            // recovery is independent. Only a successful shared run may maintain global state.
            if !opts.dry_run
                && !mixed_agentic
                && batch.usage.turns > 0
                && (entries.is_empty() || entries.iter().any(|e| e.scope != "project"))
            {
                self.recover_incomplete_dreams_inner(service).await?;
                // A concurrent user edit may have changed an L1 base while the
                // model ran. Preserve existing approvals for the commit gate.
            }
            batch.bind_retiring_families();
            Some(batch)
        };

        let agentic_bindings = agentic_stage2
            .as_mut()
            .map(|batch| std::mem::take(&mut batch.bindings));
        let (
            mut plans,
            entry_target_paths,
            facts_extracted,
            deferred_entry_ids,
            deferred_contradictions,
            skipped_paths_pre,
            family_conflicts,
            l1_conflicts,
            duplicates_pruned,
            mut pending_l1_list,
            pending_l1_archived_keys,
            pending_l1_archive_deps,
            prior_pending_run_ids,
            executed_tier,
            executed_mode,
            resolved_model,
            fallback_reason,
            agent_turns,
            usage_summary,
            agentic_telemetry,
        ) = if let Some(batch) = agentic_stage2 {
            let prior_pending_run_ids: BTreeMap<String, String> = if !batch.pending_l1.is_empty() {
                self.pending_l1_approvals()?
                    .into_iter()
                    .map(|p| (p.path.unwrap_or_else(|| "MEMORY.md".to_owned()), p.run_id))
                    .collect()
            } else {
                BTreeMap::new()
            };
            let ran = batch.usage.turns > 0;
            let label = resolved_model_for_tier(&batch.tier);
            (
                batch.plans,
                batch.targets,
                batch.facts,
                batch.deferred,
                0u32,
                BTreeSet::new(),
                Vec::new(),
                Vec::new(),
                0u32,
                batch.pending_l1,
                BTreeMap::new(),
                BTreeMap::new(),
                prior_pending_run_ids,
                batch.tier,
                "agentic".to_owned(),
                label,
                batch.reason,
                ran.then_some(batch.usage.turns),
                ran.then(|| batch.usage.usage_summary()),
                Some(batch.telemetry),
            )
        } else {
            let mut topic_proposals: BTreeMap<String, Vec<CollectedEpisodicEntry>> =
                BTreeMap::new();
            let mut entry_target_paths: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let mut user_l1_candidates: Vec<(String, String, String)> = Vec::new();
            let mut rules_l1_candidates: Vec<(String, String, String)> = Vec::new();
            let mut facts_extracted: u32 = 0;
            let concept_facts = ConceptFactIndex::load(service).await?;

            for entry in &entries {
                if withdrawn() || self.cancel_flag.load(Ordering::SeqCst) {
                    return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                }
                let target_topic =
                    topic_path_for_episodic(entry, &memory_page_exists(service), &concept_facts);
                let targets = entry_target_paths
                    .entry(entry.entry_id.clone())
                    .or_default();
                if !targets.contains(&target_topic) {
                    targets.push(target_topic.clone());
                }
                topic_proposals
                    .entry(target_topic)
                    .or_default()
                    .push(entry.clone());

                for bullet in &entry.bullets {
                    let clean = bullet.trim();
                    if clean.is_empty() || clean.starts_with("Touched:") {
                        continue;
                    }
                    facts_extracted = facts_extracted.saturating_add(1);

                    // Invariant #1: STRICTLY `src: user` claims may EVER promote to `USER.md` / `MEMORY.md`!
                    if !matches!(entry.scope.as_str(), "shared" | "user")
                        || !entry.provenance.is_user()
                    {
                        continue;
                    }
                    if scan_for_secrets_and_pii(clean).is_err() {
                        continue;
                    }
                    if tombstones
                        .iter()
                        .any(|t| t.matches_item(None, None, None, clean))
                    {
                        continue;
                    }
                    if is_user_profile_fact(clean) {
                        user_l1_candidates.push((
                            entry.observed_date.clone(),
                            clean.to_owned(),
                            entry.entry_id.clone(),
                        ));
                        if !targets.iter().any(|p| p == "USER.md") {
                            targets.push("USER.md".to_owned());
                        }
                    } else if is_operating_rule_fact(clean) {
                        rules_l1_candidates.push((
                            entry.observed_date.clone(),
                            clean.to_owned(),
                            entry.entry_id.clone(),
                        ));
                        if !targets.iter().any(|p| p == "MEMORY.md") {
                            targets.push("MEMORY.md".to_owned());
                        }
                    }
                }
            }

            let mut plans: Vec<CandidateFilePlan> = Vec::new();
            let mut deferred_entry_ids = BTreeSet::new();
            let mut deferred_contradictions: u32 = 0;
            // Pages whose family split was refused before the gate (entries stay unconsumed).
            let mut skipped_paths_pre: BTreeSet<String> = BTreeSet::new();
            let mut family_conflicts: Vec<MemoryDreamConflict> = Vec::new();

            // Build topic page updates first: each page is consolidated with its part and history
            // pages as one family, gated as a whole, then laid back out over its files.
            for (path, group) in &topic_proposals {
                let family = PageFamily::load(service, path).await?;
                let merged_base = family.merged_base();
                let family_tombstones = family.family_tombstones(&tombstones);
                let (consolidated, added, moved, deferred, count) =
                    consolidate_topic_page(path, &merged_base, group, &today, &family_tombstones);
                deferred_entry_ids.extend(deferred);
                deferred_contradictions = deferred_contradictions.saturating_add(count);
                if consolidated == merged_base {
                    continue;
                }
                let outputs = match family.split(&consolidated, &today) {
                    Ok(outputs) => outputs,
                    Err(reason) => {
                        skipped_paths_pre.insert(path.clone());
                        family_conflicts.push(MemoryDreamConflict {
                            path: path.clone(),
                            kind: MemoryDreamConflictKind::UnverifiedClaim,
                            existing_fact: String::new(),
                            candidate_fact: reason,
                            source_turn_id: None,
                            resolution: "rejected_by_family_split".to_owned(),
                        });
                        continue;
                    }
                };
                // The gate always checks the whole family (identical to the page alone when it has no
                // members); members commit and fail together.
                let is_family = family.has_members() || outputs.iter().any(|o| o.path != *path);
                let mut first = true;
                for out in outputs {
                    plans.push(CandidateFilePlan {
                        path: out.path,
                        is_l1: false,
                        base_sha256: sha256_str_hex(&out.base_content),
                        base_content: out.base_content,
                        base_revision: out.base_revision,
                        new_content: out.new_content,
                        // Fact counts are reported once per family.
                        facts_added: if first { added } else { 0 },
                        facts_moved_to_history: if first { moved } else { 0 },
                        facts_removed: 0,
                        family: is_family.then(|| path.clone()),
                        family_order: out.order,
                        gate: is_family.then(|| (merged_base.clone(), consolidated.clone())),
                        // A split shrinks single files; the family gate above already proved no loss.
                        allow_shrink: true,
                        archived_demoted_keys: BTreeSet::new(),
                        archive_deps: BTreeSet::new(),
                        archive_entries: Vec::new(),
                        retire: false,
                    });
                    first = false;
                }
            }

            let user_l1_candidates: Vec<_> = user_l1_candidates
                .into_iter()
                .filter(|(_, _, id)| !deferred_entry_ids.contains(id))
                .map(|(date, text, _)| (date, text))
                .collect();
            let rules_l1_candidates: Vec<_> = rules_l1_candidates
                .into_iter()
                .filter(|(_, _, id)| !deferred_entry_ids.contains(id))
                .map(|(date, text, _)| (date, text))
                .collect();

            let staged_l1 = stage_l1_and_archive_plans(
                self,
                service,
                opts,
                &run_id,
                &ts_str,
                &today,
                &user_l1_candidates,
                &rules_l1_candidates,
                &tombstones,
                &mut plans,
            )
            .await?;
            let l1_conflicts = staged_l1.conflicts;
            let duplicates_pruned = staged_l1.duplicates_pruned;
            let pending_l1 = staged_l1.pending_l1;
            let pending_l1_archived_keys = staged_l1.pending_l1_archived_keys;
            let pending_l1_archive_deps = staged_l1.pending_l1_archive_deps;
            let prior_pending_run_ids = staged_l1.prior_pending_run_ids;

            (
                plans,
                entry_target_paths,
                facts_extracted,
                deferred_entry_ids,
                deferred_contradictions,
                skipped_paths_pre,
                family_conflicts,
                l1_conflicts,
                duplicates_pruned,
                pending_l1,
                pending_l1_archived_keys,
                pending_l1_archive_deps,
                prior_pending_run_ids,
                DreamExecutionTier::Tier0Deterministic,
                "deterministic".into(),
                None,
                Some(
                    if opts.pressure_only {
                        "pressure_dream_tier0_only"
                    } else {
                        "policy_deterministic_only"
                    }
                    .into(),
                ),
                None,
                None,
                None,
            )
        };

        // Merge deterministic legacy cleanup repairs for any file not already edited by Stage 2.
        if local && let Some(cleanup_scan) = legacy_cleanup {
            let existing_plan_paths: BTreeSet<String> =
                plans.iter().map(|p| p.path.clone()).collect();
            for cplan in cleanup_scan.plans {
                if !existing_plan_paths.contains(&cplan.path) {
                    plans.push(cplan);
                }
            }
            let existing_pending_paths: BTreeSet<String> = pending_l1_list
                .iter()
                .map(|p| p.path.clone().unwrap_or_else(|| "MEMORY.md".to_owned()))
                .collect();
            for cpending in cleanup_scan.pending_l1 {
                let target = cpending
                    .path
                    .clone()
                    .unwrap_or_else(|| "MEMORY.md".to_owned());
                if !existing_pending_paths.contains(&target) {
                    pending_l1_list.push(cpending);
                }
            }
        }

        // Track only prior L1 candidates pruned during local consolidation. Later gate and
        // commit failures must remain retryable.
        let prior_pending_pruned_paths: BTreeSet<String> = if executed_mode != "agentic" {
            prior_pending_run_ids
                .keys()
                .filter(|path| {
                    !skipped_paths_pre.contains(path.as_str())
                        && pending_l1_list
                            .iter()
                            .all(|p| p.path.as_deref().unwrap_or("MEMORY.md") != path.as_str())
                })
                .cloned()
                .collect()
        } else {
            BTreeSet::new()
        };

        let run = DreamRun {
            mixed_agentic,
            agentic_bindings,
            policy_generation,
            run_id,
            ts_str,
            now,
            started_wall,
            cursor,
            cursor_store,
            sessions_at_load,
            needs_cleanup_migration,
            needs_zero_edit_recovery,
            run_epoch,
            entries,
            bounded,
            reached_tail,
            tombstones,
            entry_target_paths,
            facts_extracted,
            deferred_entry_ids,
            deferred_contradictions,
            duplicates_pruned,
            pending_l1_archived_keys,
            pending_l1_archive_deps,
            prior_pending_run_ids,
            executed_tier,
            executed_mode,
            resolved_model,
            fallback_reason,
            agent_turns,
            usage_summary,
            agentic_telemetry,
            prior_pending_pruned_paths,
        };
        let stage = Consolidated {
            plans,
            family_conflicts,
            l1_conflicts,
            skipped_paths_pre,
            pending_l1_list,
        };
        self.gate_dream(service, opts, run, stage).await
    }

    /// Explicitly requeues up to `max_entries` recently consumed episodic entries (within
    /// `window_days` of `now`) from dates without a committed file-editing Dreaming run.
    pub fn reprocess_recent_episodic(
        &self,
        window_days: u32,
        max_entries: usize,
        now: DateTime<Utc>,
    ) -> Result<usize, MemoryError> {
        let mut requeued = 0usize;
        let root = self.memory_root.clone();
        self.cursor_store().try_update(|cursor| {
            requeued =
                requeue_recent_zero_edit_entries(&root, cursor, now, window_days, max_entries)?;
            Ok(requeued > 0)
        })?;
        Ok(requeued)
    }
}
