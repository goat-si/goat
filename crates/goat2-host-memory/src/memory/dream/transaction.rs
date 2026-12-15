//! The transactional dream run (`run_transactional_dream`).

use super::*;

mod commit;
mod gate;

struct DreamRun {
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
    agentic_failed_at_runtime: bool,
    agentic_attempted_for_migration: bool,
    entry_target_paths: BTreeMap<String, Vec<String>>,
    facts_extracted: u32,
    deferred_entry_ids: BTreeSet<String>,
    deferred_contradictions: u32,
    duplicates_pruned: u32,
    pending_l1_archived_keys: BTreeSet<String>,
    pending_l1_archive_deps: BTreeSet<String>,
    prior_pending_run_id: Option<String>,
    executed_tier: DreamExecutionTier,
    executed_mode: String,
    resolved_model: Option<String>,
    fallback_reason: Option<String>,
    agent_turns: Option<u32>,
    usage_summary: Option<String>,
    agentic_telemetry: Option<AgenticRunTelemetry>,
    prior_memory_pending_pruned: bool,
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
    /// Executes the full Memory v2 4-stage Home-leader transactional dreaming pipeline:
    /// `collect -> consolidate -> gate -> commit`, with single-leader election + monotonic
    /// `dream_epoch` fencing, `.dream/cursor.json` sidecar (never mutating episodic shards),
    /// `.dream/<runId>/` staging + crash recovery, `src:user`-only bounded L1 regeneration,
    /// claim-level diff gate (0 silent `Current` drops, 0 `History` deletions), SHA-256
    /// optimistic concurrency, optional `MEMORY.md` approval queue, and episodic retention pruning.
    pub async fn run_transactional_dream(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
        opts: &TransactionalDreamOptions,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let run_id = format!("dream-{}", Uuid::new_v4().simple());
        let ts_str = format_rfc3339(now);
        let today = now.format("%Y-%m-%d").to_string();
        let started_wall = std::time::Instant::now();

        if !service.is_enabled() {
            let report = skipped_report(run_id, &ts_str);
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: 0,
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                pending_l1_approvals: Vec::new(),
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("memory_disabled".to_owned()),
                executed_tier: DreamExecutionTier::Tier0Deterministic,
                executed_mode: "deterministic".to_owned(),
                resolved_model: None,
                fallback_reason: None,
                agent_turns: None,
                duration_ms: None,
                usage_summary: None,
                agentic_telemetry: None,
            });
        }

        // Single-leader check before acquiring dream slot.
        let leader = self.leader_status().await;
        if !leader.is_leader {
            // Non-hub devices proactively sync with the elected Home / Pen Hub so local episodic
            // shards reach the leader and consolidated pages flow back without manual intervention.
            if !opts.dry_run && service.is_sync_enabled() {
                service.request_sync_now(leader.leader_device.clone());
            }
            let report = skipped_report(run_id, &ts_str);
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: leader.raft_term.unwrap_or(0),
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                pending_l1_approvals: Vec::new(),
                file_changes: Vec::new(),
                cancelled: false,
                note: Some(format!(
                    "Queued on Home (leader: {})",
                    leader.leader_device.as_deref().unwrap_or("offline")
                )),
                executed_tier: DreamExecutionTier::Tier0Deterministic,
                executed_mode: "deterministic".to_owned(),
                resolved_model: None,
                fallback_reason: None,
                agent_turns: None,
                duration_ms: None,
                usage_summary: None,
                agentic_telemetry: None,
            });
        }

        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(TransactionalDreamResult {
                report: skipped_report(run_id, &ts_str),
                dream_epoch: 0,
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                pending_l1_approvals: Vec::new(),
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("already_running".to_owned()),
                executed_tier: DreamExecutionTier::Tier0Deterministic,
                executed_mode: "deterministic".to_owned(),
                resolved_model: None,
                fallback_reason: None,
                agent_turns: None,
                duration_ms: None,
                usage_summary: None,
                agentic_telemetry: None,
            });
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.running_tx.send_replace(true);
        let _guard = RunningGuard {
            flag: &self.running,
            cancel_flag: &self.cancel_flag,
            running_tx: &self.running_tx,
            stage_tx: &self.stage_tx,
        };

        // ---- Stage 1: COLLECT ----
        self.stage_tx.send_replace(Some(DreamStage::Collect));
        if !opts.dry_run {
            let _ = self.recover_incomplete_dreams_inner(service).await;
            let _ = self.expire_stale_pending_l1_approvals(service).await;
        }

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
                let mut res = cancelled_transactional_result(run_id, &ts_str, cursor.dream_epoch);
                res.cancelled = false;
                res.note = Some("pressure_spacing_not_met".to_owned());
                return Ok(res);
            };
            cursor = stamped;
        } else if !opts.force
            && (!needs_cleanup_migration || cursor.next_eligible_at.is_some())
            && !cursor.should_auto_dream(now, true, opts.auto_interval_secs, min_sessions)
        {
            let report = skipped_report(run_id, &ts_str);
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: cursor.dream_epoch,
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                pending_l1_approvals: Vec::new(),
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("auto_gate_not_met".to_owned()),
                executed_tier: DreamExecutionTier::Tier0Deterministic,
                executed_mode: "deterministic".to_owned(),
                resolved_model: None,
                fallback_reason: None,
                agent_turns: None,
                duration_ms: None,
                usage_summary: None,
                agentic_telemetry: None,
            });
        }

        let run_epoch = cursor
            .dream_epoch
            .saturating_add(1)
            .max(leader.raft_term.unwrap_or(0));

        if self.cancel_flag.load(Ordering::SeqCst) {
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
                let consent = DreamModelConsentStore::new(root_for_collect).load()?;
                Ok::<_, MemoryError>((entries, bounded, reached_tail, tombstones, consent))
            })
            .await
            .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

        // ---- Stage 2: CONSOLIDATE ----
        self.stage_tx.send_replace(Some(DreamStage::Consolidate));
        if self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        let effective_policy = opts
            .model_policy
            .clone()
            .unwrap_or_else(|| consent_cfg.policy.clone());

        struct AgenticStage2Outcome {
            plans: Vec<CandidateFilePlan>,
            pending_l1: Vec<PendingL1Approval>,
            entry_targets: BTreeMap<String, Vec<String>>,
            facts_extracted: u32,
            tier: DreamExecutionTier,
            resolved_label: Option<String>,
            turns: Option<u32>,
            usage: Option<String>,
            telemetry: AgenticRunTelemetry,
        }

        // Attempt multi-turn sandboxed Agentic Dreaming first when configured and not a zero-LLM
        // pressure run. Any model/provider failure or unavailable pool falls back cleanly to Tier 0.
        // Model-assisted consolidation can combine pages. Keep project-scoped batches on
        // the deterministic topic path even during the one-time cleanup pass.
        let project_batch = entries.iter().any(|e| e.scope == "project");
        let mut agentic_fallback_reason = project_batch.then(|| "project_scope".to_owned());
        let mut agentic_failed_at_runtime = false;
        let mut agentic_failed_telemetry: Option<AgenticRunTelemetry> = None;
        let mut agentic_stage2: Option<AgenticStage2Outcome> = None;
        let mut agentic_attempted_for_migration = false;

        // Safe deterministic pre-cleanup scan for pre-20261212.2 stores (runs for all users,
        // including offline/Tier 0, and supplies flagged pages to the Agentic Store Audit pass).
        let legacy_cleanup = if needs_cleanup_migration {
            Some(
                scan_and_build_deterministic_cleanup(
                    service,
                    &run_id,
                    &ts_str,
                    opts.require_l1_approval,
                )
                .await?,
            )
        } else {
            None
        };

        let agentic_runner = self.agentic_runner();
        if !opts.pressure_only
            && (!entries.is_empty() || needs_cleanup_migration)
            && !project_batch
            && agentic_runner.is_configured()
        {
            let pool = self.provider_pool();
            let mut digests = build_agentic_episodic_digests(&entries, &tombstones);
            let limit = agentic_batch_len(&digests);
            let omitted = digests.get(limit).map(|d| d.entry_id.clone());
            digests.truncate(limit);
            let digest_bullets: u32 = digests
                .iter()
                .map(|d| u32::try_from(d.bullets.len()).unwrap_or(u32::MAX))
                .sum();
            if digests.is_empty() && !needs_cleanup_migration {
                agentic_fallback_reason = Some("no_clean_episodic_signal".to_owned());
            } else if effective_policy == DreamModelPolicy::DeterministicOnly {
                agentic_fallback_reason = Some("policy_deterministic_only".into());
            } else if let Some(svc_arc) = service.upgrade_arc() {
                pool.refresh_for_memory().await;
                let user_l1_chars = match service.read_file("USER.md".to_owned(), false).await {
                    Ok(doc) => doc.content.chars().count(),
                    Err(_) => 0,
                };
                let rules_l1_chars = match service.read_file("MEMORY.md".to_owned(), false).await {
                    Ok(doc) => doc.content.chars().count(),
                    Err(_) => 0,
                };
                let bounds = AgenticDreamBounds::default();
                let mut failed = None;
                for _ in 0..2 {
                    if self.cancel_flag.load(Ordering::SeqCst) {
                        return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                    }
                    let live = self.model_consent_store().load()?;
                    if live.policy != consent_cfg.policy || !service.is_enabled() {
                        agentic_fallback_reason = Some("memory_policy_changed".into());
                        break;
                    }
                    let candidates = pool.list_candidates();
                    let resolution = match &failed {
                        None => resolve_agentic_dream_model(&effective_policy, &live, &candidates),
                        Some(tier) => retry_agentic(&live, candidates, tier),
                    };
                    if failed.is_none() {
                        agentic_fallback_reason = resolution.fallback_reason;
                    }
                    if matches!(resolution.tier, DreamExecutionTier::Tier0Deterministic) {
                        break;
                    }
                    let sandbox = Arc::new(DreamMemorySandbox::new_with_cleanup(
                        Arc::clone(&svc_arc),
                        tombstones.clone(),
                        &bounds,
                        needs_cleanup_migration,
                    ));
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
                        bounds: bounds.clone(),
                        entries: digests.clone(),
                        user_l1_chars,
                        rules_l1_chars,
                        sandbox: Arc::clone(&sandbox),
                        cleanup_migration_mode: needs_cleanup_migration,
                        cleanup_flagged_pages: legacy_cleanup
                            .as_ref()
                            .map(|c| {
                                c.flagged_pages
                                    .iter()
                                    .filter(|path| !path.starts_with("projects/"))
                                    .cloned()
                                    .collect()
                            })
                            .unwrap_or_default(),
                        cancel_flag: Arc::clone(&self.cancel_flag),
                        cancel_notify: Arc::clone(&self.cancel_notify),
                    };
                    if needs_cleanup_migration {
                        agentic_attempted_for_migration = true;
                    }
                    // Give the outer timeout +15s headroom so the inner event loop always runs
                    // `session.interrupt` + `session.shutdown().await` cleanly (no leaked child).
                    let attempt = tokio::time::timeout(
                        bounds.timeout + Duration::from_secs(15),
                        agentic_runner.run_agentic_dream(req),
                    )
                    .await;
                    let mut telemetry = sandbox.snapshot_telemetry();
                    let result = match attempt {
                        Err(_) => Err(DreamSemanticError::ModelFailure {
                            reason: "agentic_timeout".into(),
                        }),
                        Ok(Ok(mut out)) => {
                            if out.staged_edits.is_empty() {
                                out.staged_edits = sandbox.snapshot_staged_edits();
                            }
                            if out.staged_edits.is_empty()
                                && !telemetry.has_rejections_or_errors()
                                && (sandbox.tool_call_count() == 0
                                    || out.summary.as_deref().is_none_or(|s| s.trim().is_empty()))
                            {
                                Err(DreamSemanticError::ModelFailure {
                                    reason: "empty_output".into(),
                                })
                            } else {
                                Ok(out)
                            }
                        }
                        Ok(Err(e)) => Err(e),
                    };
                    match result {
                        Ok(out) => {
                            // Only an accepted agent run is limited to its visible prefix.
                            if let Some(next) = &omitted
                                && let Some(pos) = entries.iter().position(|e| &e.entry_id == next)
                            {
                                reached_tail = entries[..=pos].windows(2).any(|pair| {
                                    entry_sort_key(&pair[0]) > entry_sort_key(&pair[1])
                                });
                                entries.truncate(pos);
                                bounded = true;
                            }
                            let mut agent_plans = Vec::new();
                            let mut agent_pending_l1 = Vec::new();
                            let mut touched_paths = Vec::new();
                            for edit in &out.staged_edits {
                                touched_paths.push(edit.path.clone());
                                if edit.is_l1 && opts.require_l1_approval {
                                    agent_pending_l1.push(PendingL1Approval {
                                        run_id: run_id.clone(),
                                        at: ts_str.clone(),
                                        base_sha256: edit.base_sha256.clone(),
                                        proposed_content: edit.new_content.clone(),
                                        unified_diff: build_simple_unified_diff(
                                            &edit.path,
                                            &edit.base_content,
                                            &edit.new_content,
                                        ),
                                        path: Some(edit.path.clone()),
                                    });
                                } else {
                                    let (added, moved) = count_agentic_fact_deltas(
                                        &edit.base_content,
                                        &edit.new_content,
                                    );
                                    agent_plans.push(CandidateFilePlan {
                                        path: edit.path.clone(),
                                        is_l1: edit.is_l1,
                                        base_content: edit.base_content.clone(),
                                        base_revision: edit.base_revision.clone(),
                                        base_sha256: edit.base_sha256.clone(),
                                        new_content: edit.new_content.clone(),
                                        facts_added: added,
                                        facts_moved_to_history: moved,
                                        family: None,
                                        family_order: 0,
                                        gate: None,
                                        allow_shrink: false,
                                        archived_demoted_keys: BTreeSet::new(),
                                        archive_deps: BTreeSet::new(),
                                    });
                                }
                            }
                            let mut entry_targets = BTreeMap::new();
                            if !touched_paths.is_empty() {
                                for entry in &entries {
                                    entry_targets
                                        .insert(entry.entry_id.clone(), touched_paths.clone());
                                }
                            }
                            let resolved_label = resolved_model_for_tier(&resolution.tier);
                            let usage = Some(out.usage_summary());
                            if telemetry.agent_summary.is_none()
                                && let Some(ref s) = out.summary
                            {
                                let clean = sanitize_summary_fragment(s, 240);
                                if !clean.is_empty() {
                                    telemetry.agent_summary = Some(clean);
                                }
                            }
                            agentic_stage2 = Some(AgenticStage2Outcome {
                                plans: agent_plans,
                                pending_l1: agent_pending_l1,
                                entry_targets,
                                facts_extracted: digest_bullets,
                                tier: resolution.tier,
                                resolved_label,
                                turns: Some(out.turns.max(1)),
                                usage,
                                telemetry,
                            });
                            agentic_failed_at_runtime = false;
                            break;
                        }
                        Err(DreamSemanticError::Cancelled) => {
                            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                        }
                        Err(error) => {
                            let retryable =
                                matches!(error, DreamSemanticError::ModelFailure { .. });
                            let reason = agentic_failure_code(&error);
                            telemetry.error_reason = Some(reason.clone());
                            agentic_failed_at_runtime = true;
                            agentic_failed_telemetry = Some(telemetry);
                            agentic_fallback_reason = Some(match agentic_fallback_reason {
                                Some(prior) => format!("{prior}, {reason}"),
                                None => reason,
                            });
                            if !retryable {
                                break;
                            }
                            failed = Some(resolution.tier);
                        }
                    }
                }
            }
        }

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
            prior_pending_run_id,
            executed_tier,
            executed_mode,
            resolved_model,
            fallback_reason,
            agent_turns,
            usage_summary,
            agentic_telemetry,
        ) = if let Some(AgenticStage2Outcome {
            plans: agent_plans,
            pending_l1: agent_pending_l1,
            entry_targets: agent_entry_targets,
            facts_extracted: agent_facts_extracted,
            tier,
            resolved_label,
            turns,
            usage,
            telemetry,
        }) = agentic_stage2
        {
            let prior_pending_run_id = if opts.require_l1_approval {
                self.pending_l1_approvals()?
                    .into_iter()
                    .find(|p| p.path.as_deref().unwrap_or("MEMORY.md") == "MEMORY.md")
                    .map(|p| p.run_id)
            } else {
                None
            };
            (
                agent_plans,
                agent_entry_targets,
                agent_facts_extracted,
                BTreeSet::new(),
                0u32,
                BTreeSet::new(),
                Vec::new(),
                Vec::new(),
                0u32,
                agent_pending_l1,
                BTreeSet::new(),
                BTreeSet::new(),
                prior_pending_run_id,
                tier,
                "agentic".to_owned(),
                resolved_label,
                agentic_fallback_reason,
                turns,
                usage,
                Some(telemetry),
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
                if self.cancel_flag.load(Ordering::SeqCst) {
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
                        family: is_family.then(|| path.clone()),
                        family_order: out.order,
                        gate: is_family.then(|| (merged_base.clone(), consolidated.clone())),
                        // A split shrinks single files; the family gate above already proved no loss.
                        allow_shrink: is_family,
                        archived_demoted_keys: BTreeSet::new(),
                        archive_deps: BTreeSet::new(),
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
            let mut l1_conflicts = staged_l1.conflicts;
            let duplicates_pruned = staged_l1.duplicates_pruned;
            let mut pending_l1 = staged_l1.pending_l1;
            let pending_l1_archived_keys = staged_l1.pending_l1_archived_keys;
            let pending_l1_archive_deps = staged_l1.pending_l1_archive_deps;
            let prior_pending_run_id = staged_l1.prior_pending_run_id;

            // Optional Tier 1 / Tier 2 semantic consolidation (model-unpinned Auto / Pinned).
            // A Pressure Dream is Tier 0 only: neither the provider pool nor the consolidator is touched.
            let semantic_outcome = if opts.pressure_only {
                SemanticTierOutcome::pressure_tier0_only()
            } else if agentic_fallback_reason.is_some() {
                SemanticTierOutcome {
                    executed_tier: DreamExecutionTier::Tier0Deterministic,
                    resolved_model: None,
                    fallback_reason: agentic_fallback_reason.clone(),
                    accepted_rewrites: BTreeMap::new(),
                    conflicts: Vec::new(),
                }
            } else {
                let mut tier_inputs: Vec<(String, bool, String, String, BTreeSet<String>)> = plans
                    .iter()
                    .filter(|p| p.family.is_none())
                    .map(|p| {
                        (
                            p.path.clone(),
                            p.is_l1,
                            p.base_content.clone(),
                            p.new_content.clone(),
                            p.archived_demoted_keys.clone(),
                        )
                    })
                    .collect();
                if let Some(ref pend) = pending_l1 {
                    let base_mem = match service.read_file("MEMORY.md".to_owned(), false).await {
                        Ok(doc) => doc.content,
                        Err(_) => String::new(),
                    };
                    tier_inputs.push((
                        "MEMORY.md".to_owned(),
                        true,
                        base_mem,
                        pend.proposed_content.clone(),
                        pending_l1_archived_keys.clone(),
                    ));
                }
                let pool = self.provider_pool();
                let consolidator = self.semantic_consolidator();
                run_optional_semantic_tier(
                    &effective_policy,
                    &consent_cfg,
                    pool.as_ref(),
                    consolidator.as_ref(),
                    &tier_inputs,
                    &tombstones,
                )
                .await
            };
            l1_conflicts.extend(semantic_outcome.conflicts);
            for (path, rewritten) in semantic_outcome.accepted_rewrites {
                if let Some(plan) = plans.iter_mut().find(|p| p.path == path) {
                    plan.new_content = rewritten;
                } else if path == "MEMORY.md"
                    && let Some(ref mut pend) = pending_l1
                {
                    let base_mem = match service.read_file("MEMORY.md".to_owned(), false).await {
                        Ok(doc) => doc.content,
                        Err(_) => String::new(),
                    };
                    pend.unified_diff =
                        build_simple_unified_diff("MEMORY.md", &base_mem, &rewritten);
                    pend.proposed_content = rewritten;
                }
            }
            let executed_mode = if matches!(
                semantic_outcome.executed_tier,
                DreamExecutionTier::Tier0Deterministic
            ) {
                "deterministic".to_owned()
            } else {
                "semantic".to_owned()
            };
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
                pending_l1.into_iter().collect::<Vec<_>>(),
                pending_l1_archived_keys,
                pending_l1_archive_deps,
                prior_pending_run_id,
                semantic_outcome.executed_tier,
                executed_mode,
                semantic_outcome.resolved_model,
                semantic_outcome.fallback_reason,
                None,
                None,
                agentic_failed_telemetry,
            )
        };

        // Merge deterministic legacy cleanup repairs for any file not already edited by Stage 2.
        if let Some(cleanup_scan) = legacy_cleanup {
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

        // True ONLY when Stage 2 (deterministic/semantic) explicitly pruned every carried-over
        // MEMORY.md pending candidate as stale/junk before Stage 3/4 gating begins.
        // Never true when Stage 3 or Stage 4 later rejects/skips a valid MEMORY.md proposal.
        let prior_memory_pending_pruned = executed_mode != "agentic"
            && prior_pending_run_id.is_some()
            && !skipped_paths_pre.contains("MEMORY.md")
            && pending_l1_list
                .iter()
                .all(|p| p.path.as_deref().unwrap_or("MEMORY.md") != "MEMORY.md");

        let run = DreamRun {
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
            agentic_failed_at_runtime,
            agentic_attempted_for_migration,
            entry_target_paths,
            facts_extracted,
            deferred_entry_ids,
            deferred_contradictions,
            duplicates_pruned,
            pending_l1_archived_keys,
            pending_l1_archive_deps,
            prior_pending_run_id,
            executed_tier,
            executed_mode,
            resolved_model,
            fallback_reason,
            agent_turns,
            usage_summary,
            agentic_telemetry,
            prior_memory_pending_pruned,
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
