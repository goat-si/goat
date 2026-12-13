//! The transactional dream run (`run_transactional_dream`).

use super::*;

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
            self.store_last_report(report.clone());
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
            self.store_last_report(report.clone());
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
        let _guard = RunningGuard {
            flag: &self.running,
            cancel_flag: &self.cancel_flag,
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

        if opts.pressure_only {
            let Some(stamped) = self
                .admit_pressure_dream(&cursor_store, now, &ts_str)
                .await?
            else {
                let mut res = cancelled_transactional_result(run_id, &ts_str, cursor.dream_epoch);
                res.cancelled = false;
                res.note = Some("pressure_spacing_not_met".to_owned());
                self.store_last_report(res.report.clone());
                return Ok(res);
            };
            cursor = stamped;
        } else if !opts.force
            && !needs_cleanup_migration
            && !cursor.should_auto_dream(now, true, opts.auto_interval_secs, opts.auto_min_sessions)
        {
            let report = skipped_report(run_id, &ts_str);
            self.store_last_report(report.clone());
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
        let (entries, bounded, reached_tail, tombstones, consent_cfg) =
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
        let mut agentic_fallback_reason: Option<String> = None;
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
            && agentic_runner.is_configured()
        {
            let pool_candidates = self.provider_pool().list_candidates();
            let resolution =
                resolve_agentic_dream_model(&effective_policy, &consent_cfg, &pool_candidates);
            if matches!(resolution.tier, DreamExecutionTier::Tier0Deterministic) {
                agentic_fallback_reason = resolution.fallback_reason;
            } else {
                let digests = build_agentic_episodic_digests(&entries, &tombstones);
                let digest_bullets: u32 = digests
                    .iter()
                    .map(|d| u32::try_from(d.bullets.len()).unwrap_or(u32::MAX))
                    .sum();
                if digests.is_empty() && !needs_cleanup_migration {
                    agentic_fallback_reason = Some("no_clean_episodic_signal".to_owned());
                } else if let Some(svc_arc) = service.upgrade_arc() {
                    let user_l1_chars = match service.read_file("USER.md".to_owned(), false).await {
                        Ok(doc) => doc.content.chars().count(),
                        Err(_) => 0,
                    };
                    let rules_l1_chars =
                        match service.read_file("MEMORY.md".to_owned(), false).await {
                            Ok(doc) => doc.content.chars().count(),
                            Err(_) => 0,
                        };
                    let bounds = AgenticDreamBounds::default();
                    let sandbox = Arc::new(DreamMemorySandbox::new_with_cleanup(
                        svc_arc,
                        tombstones.clone(),
                        &bounds,
                        needs_cleanup_migration,
                    ));
                    let req = AgenticDreamRequest {
                        run_id: run_id.clone(),
                        tier: resolution.tier.clone(),
                        pinned_options: opts.pinned_options.clone(),
                        today: today.clone(),
                        bounds: bounds.clone(),
                        entries: digests,
                        user_l1_chars,
                        rules_l1_chars,
                        sandbox: Arc::clone(&sandbox),
                        cleanup_migration_mode: needs_cleanup_migration,
                        cleanup_flagged_pages: legacy_cleanup
                            .as_ref()
                            .map(|c| c.flagged_pages.clone())
                            .unwrap_or_default(),
                        cancel_flag: Arc::clone(&self.cancel_flag),
                        cancel_notify: Arc::clone(&self.cancel_notify),
                    };
                    if needs_cleanup_migration {
                        agentic_attempted_for_migration = true;
                    }
                    // Give the outer timeout +15s headroom so the inner event loop always runs
                    // `session.interrupt` + `session.shutdown().await` cleanly (no leaked child).
                    match tokio::time::timeout(
                        bounds.timeout + Duration::from_secs(15),
                        agentic_runner.run_agentic_dream(req),
                    )
                    .await
                    {
                        Ok(Ok(mut out)) => {
                            if out.staged_edits.is_empty() {
                                out.staged_edits = sandbox.snapshot_staged_edits();
                            }
                            if out.tool_calls == 0 {
                                out.tool_calls = sandbox.tool_call_count();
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
                            let mut telemetry = sandbox.snapshot_telemetry();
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
                        }
                        Err(_) => {
                            agentic_failed_at_runtime = true;
                            let mut tel = sandbox.snapshot_telemetry();
                            tel.error_reason = Some("agentic_timeout".to_owned());
                            agentic_failed_telemetry = Some(tel);
                            agentic_fallback_reason = Some("agentic_timeout".to_owned());
                        }
                        Ok(Err(DreamSemanticError::Cancelled)) => {
                            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
                        }
                        Ok(Err(DreamSemanticError::ModelFailure { reason })) => {
                            agentic_failed_at_runtime = true;
                            let mut tel = sandbox.snapshot_telemetry();
                            tel.error_reason = Some(format!("model_failure:{reason}"));
                            agentic_failed_telemetry = Some(tel);
                            agentic_fallback_reason = Some(format!("model_failure:{reason}"));
                        }
                        Ok(Err(DreamSemanticError::PolicyViolation { reason })) => {
                            agentic_failed_at_runtime = true;
                            let mut tel = sandbox.snapshot_telemetry();
                            tel.error_reason = Some(format!("policy_violation:{reason}"));
                            agentic_failed_telemetry = Some(tel);
                            agentic_fallback_reason = Some(format!("policy_violation:{reason}"));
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
                None,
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
                    if !entry.provenance.is_user() {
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

        // ---- Stage 3: GATE ----
        self.stage_tx.send_replace(Some(DreamStage::Gate));
        if self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        let mut gated_plans: Vec<CandidateFilePlan> = Vec::new();
        // During one-time cleanup migration, non-L1 plans that remove relocated facts are held in
        // Phase B until Phase A (additive/destination) plans actually commit, preventing any
        // cross-file relocation from deleting a fact if the destination fails or is unapproved L1.
        let mut deferred_relocation_plans: Vec<CandidateFilePlan> = Vec::new();
        let mut conflicts: Vec<MemoryDreamConflict> = l1_conflicts;
        conflicts.extend(family_conflicts);
        let mut skipped_paths: BTreeSet<String> = skipped_paths_pre;
        let mut facts_rejected: u32 = 0;
        let mut failed_families: BTreeSet<String> = BTreeSet::new();

        let trust_mode = if executed_mode == "deterministic" {
            TrustGateMode::Universal
        } else {
            TrustGateMode::UntrustedLlm
        };
        let anti_wipeout = AntiWipeoutGuard::default();

        for plan in plans {
            if plan
                .family
                .as_ref()
                .is_some_and(|f| failed_families.contains(f))
            {
                skipped_paths.insert(plan.path.clone());
                continue;
            }
            // Claim-level diff gate + Layer 3 MemoryTrustGate + Layer 2 AntiWipeoutGuard; a page
            // family is gated as one page (its merged base against its consolidated result).
            let (gate_path, gate_base, gate_new) = match (&plan.family, &plan.gate) {
                (Some(root), Some((base, new))) => (root.as_str(), base.as_str(), new.as_str()),
                _ => (
                    plan.path.as_str(),
                    plan.base_content.as_str(),
                    plan.new_content.as_str(),
                ),
            };
            if let Err(trust_err) =
                MemoryTrustGate::validate_edit(gate_path, gate_base, gate_new, trust_mode)
            {
                facts_rejected = facts_rejected.saturating_add(1);
                skipped_paths.insert(plan.path.clone());
                if let Some(root) = &plan.family {
                    failed_families.insert(root.clone());
                }
                conflicts.push(MemoryDreamConflict {
                    path: plan.path.clone(),
                    kind: MemoryDreamConflictKind::UnverifiedClaim,
                    existing_fact: String::new(),
                    candidate_fact: format!("{trust_err:?}"),
                    source_turn_id: None,
                    resolution: "rejected_by_trust_gate".to_owned(),
                });
                continue;
            }
            let cleanup_phase_a = CleanupGateOptions {
                allow_broken_fragments: needs_cleanup_migration,
                cross_file_preserved_claims: None,
            };
            let phase_a_gate = validate_claim_level_diff_gate_with_cleanup(
                gate_path,
                gate_base,
                gate_new,
                &tombstones,
                &plan.archived_demoted_keys,
                cleanup_phase_a,
            );
            let allow_cross_file_relocation = needs_cleanup_migration || executed_mode == "agentic";
            let defer_for_relocation = match &phase_a_gate {
                Ok(()) => false,
                Err(
                    ClaimGateFailure::SilentCurrentDrop { .. }
                    | ClaimGateFailure::TopicContentDeleted { .. },
                ) if allow_cross_file_relocation && !plan.is_l1 && plan.family.is_none() => true,
                Err(gate_err) => {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(plan.path.clone());
                    if let Some(root) = &plan.family {
                        failed_families.insert(root.clone());
                    }
                    conflicts.push(MemoryDreamConflict {
                        path: plan.path.clone(),
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{gate_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_claim_gate".to_owned(),
                    });
                    continue;
                }
            };
            if !defer_for_relocation
                && let Err(wipeout_err) = anti_wipeout.check_single_file(
                    gate_path,
                    gate_base,
                    gate_new,
                    &tombstones,
                    &plan.archived_demoted_keys,
                    cleanup_phase_a,
                )
            {
                facts_rejected = facts_rejected.saturating_add(1);
                skipped_paths.insert(plan.path.clone());
                if let Some(root) = &plan.family {
                    failed_families.insert(root.clone());
                }
                conflicts.push(MemoryDreamConflict {
                    path: plan.path.clone(),
                    kind: MemoryDreamConflictKind::UnverifiedClaim,
                    existing_fact: String::new(),
                    candidate_fact: format!("{wipeout_err:?}"),
                    source_turn_id: None,
                    resolution: "rejected_by_anti_wipeout".to_owned(),
                });
                continue;
            }

            // SHA-256 optimistic concurrency check: skip any page actively edited by the user.
            let latest_content = match service.read_file(plan.path.clone(), false).await {
                Ok(doc) => doc.content,
                Err(MemoryError::NotFound { .. }) => String::new(),
                Err(e) => return Err(e),
            };
            let latest_sha = sha256_str_hex(&latest_content);
            if latest_sha != plan.base_sha256 {
                skipped_paths.insert(plan.path.clone());
                if let Some(root) = &plan.family {
                    failed_families.insert(root.clone());
                }
                conflicts.push(MemoryDreamConflict {
                    path: plan.path.clone(),
                    kind: MemoryDreamConflictKind::Contradiction,
                    existing_fact: String::new(),
                    candidate_fact: String::new(),
                    source_turn_id: None,
                    resolution: "skipped_concurrent_user_edit".to_owned(),
                });
                continue;
            }

            if defer_for_relocation {
                deferred_relocation_plans.push(plan);
            } else {
                gated_plans.push(plan);
            }
        }
        // A family commits whole or not at all: drop members of failed families (the main path
        // stays skipped so the family's entries are retried).
        for root in &failed_families {
            skipped_paths.insert(root.clone());
        }
        gated_plans.retain(|p| {
            let failed = p
                .family
                .as_ref()
                .is_some_and(|f| failed_families.contains(f));
            if failed {
                skipped_paths.insert(p.path.clone());
            }
            !failed
        });

        // Layer 2 aggregate batch wipeout check over Stage 3 Phase A gated plans (representing each
        // page family once by its merged `(base, new)` so splits are never double-counted).
        if !gated_plans.is_empty() {
            let mut seen_families: BTreeSet<&str> = BTreeSet::new();
            let mut batch_deltas: Vec<AntiWipeoutFileDelta<'_>> = Vec::new();
            for p in &gated_plans {
                if let (Some(root), Some((base, new))) = (&p.family, &p.gate) {
                    if seen_families.insert(root.as_str()) {
                        batch_deltas.push(AntiWipeoutFileDelta {
                            path: root.as_str(),
                            base_content: base.as_str(),
                            new_content: new.as_str(),
                            archived_demoted_keys: &p.archived_demoted_keys,
                            allow_broken_fragments: needs_cleanup_migration,
                        });
                    }
                } else {
                    batch_deltas.push(AntiWipeoutFileDelta {
                        path: p.path.as_str(),
                        base_content: p.base_content.as_str(),
                        new_content: p.new_content.as_str(),
                        archived_demoted_keys: &p.archived_demoted_keys,
                        allow_broken_fragments: needs_cleanup_migration,
                    });
                }
            }
            if let Err(batch_err) = anti_wipeout.check_batch(&batch_deltas, &tombstones) {
                for p in gated_plans.drain(..) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(p.path.clone());
                    if let Some(root) = p.family {
                        skipped_paths.insert(root);
                    }
                }
                conflicts.push(MemoryDreamConflict {
                    path: "MEMORY.md".to_owned(),
                    kind: MemoryDreamConflictKind::UnverifiedClaim,
                    existing_fact: String::new(),
                    candidate_fact: format!("{batch_err:?}"),
                    source_turn_id: None,
                    resolution: "rejected_by_anti_wipeout_batch".to_owned(),
                });
            }
        }

        // For dry_run preview only, evaluate Phase B relocations against Phase A gated plans
        // (never against unapproved pending_l1_list). Real commits defer Phase B until Phase A
        // has actually committed to disk!
        let allow_cross_file_relocation = needs_cleanup_migration || executed_mode == "agentic";
        if opts.dry_run && allow_cross_file_relocation && !deferred_relocation_plans.is_empty() {
            let mut phase_a_claims = BTreeSet::new();
            for p in &gated_plans {
                if !p.is_l1 {
                    for line in p.new_content.lines() {
                        if is_bullet_line(line) {
                            let norm = normalize_for_dedup(strip_bullet_metadata(line));
                            if !norm.is_empty() {
                                phase_a_claims.insert(norm);
                            }
                        }
                    }
                }
            }
            for plan in deferred_relocation_plans.drain(..) {
                let cleanup_b = CleanupGateOptions {
                    allow_broken_fragments: needs_cleanup_migration,
                    cross_file_preserved_claims: Some(&phase_a_claims),
                };
                if let Err(gate_err) = validate_claim_level_diff_gate_with_cleanup(
                    &plan.path,
                    &plan.base_content,
                    &plan.new_content,
                    &tombstones,
                    &plan.archived_demoted_keys,
                    cleanup_b,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(plan.path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: plan.path.clone(),
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{gate_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_claim_gate".to_owned(),
                    });
                } else if let Err(wipeout_err) = anti_wipeout.check_single_file(
                    &plan.path,
                    &plan.base_content,
                    &plan.new_content,
                    &tombstones,
                    &plan.archived_demoted_keys,
                    cleanup_b,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(plan.path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: plan.path.clone(),
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{wipeout_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_anti_wipeout".to_owned(),
                    });
                } else {
                    gated_plans.push(plan);
                }
            }
        }

        // Strict commit ordering: topic pages FIRST, L1 LAST; inside a page family, the order in
        // which every file receiving lines precedes the file losing them.
        gated_plans.sort_by_key(|p| {
            (
                p.is_l1,
                p.family.clone().unwrap_or_else(|| p.path.clone()),
                p.family_order,
                p.path.clone(),
            )
        });

        // Stage 3 optimistic base-SHA check for pending L1 approvals so any concurrent L1 edit
        // during gating is detected before Stage 4 commit (Stage 4 re-verifies under lock after
        // non-L1 commits for cross-file relocation safety).
        if !pending_l1_list.is_empty() {
            let mut checked_pending = Vec::new();
            for pending in pending_l1_list.drain(..) {
                let target_path = pending.path.as_deref().unwrap_or("MEMORY.md").to_owned();
                let base_mem = match service.read_file(target_path.clone(), false).await {
                    Ok(doc) => doc.content,
                    Err(MemoryError::NotFound { .. }) => String::new(),
                    Err(e) => return Err(e),
                };
                if sha256_str_hex(&base_mem) != pending.base_sha256 {
                    skipped_paths.insert(target_path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: target_path,
                        kind: MemoryDreamConflictKind::Contradiction,
                        existing_fact: String::new(),
                        candidate_fact: String::new(),
                        source_turn_id: None,
                        resolution: "skipped_concurrent_user_edit".to_owned(),
                    });
                    continue;
                }
                checked_pending.push(pending);
            }
            pending_l1_list = checked_pending;
        }

        if opts.dry_run {
            let mut gated_pending_l1_dry = Vec::new();
            for pending in pending_l1_list.drain(..) {
                let target_path = pending.path.as_deref().unwrap_or("MEMORY.md").to_owned();
                let base_mem = match service.read_file(target_path.clone(), false).await {
                    Ok(doc) => doc.content,
                    Err(MemoryError::NotFound { .. }) => String::new(),
                    Err(e) => return Err(e),
                };
                let cleanup_dry = CleanupGateOptions {
                    allow_broken_fragments: needs_cleanup_migration,
                    cross_file_preserved_claims: None,
                };
                let archived_dry = if target_path == "MEMORY.md" {
                    &pending_l1_archived_keys
                } else {
                    static EMPTY: BTreeSet<String> = BTreeSet::new();
                    &EMPTY
                };
                if sha256_str_hex(&base_mem) == pending.base_sha256
                    && MemoryTrustGate::validate_edit(
                        &target_path,
                        &base_mem,
                        &pending.proposed_content,
                        trust_mode,
                    )
                    .is_ok()
                    && anti_wipeout
                        .check_single_file(
                            &target_path,
                            &base_mem,
                            &pending.proposed_content,
                            &tombstones,
                            archived_dry,
                            cleanup_dry,
                        )
                        .is_ok()
                    && validate_claim_level_diff_gate_with_cleanup(
                        &target_path,
                        &base_mem,
                        &pending.proposed_content,
                        &tombstones,
                        archived_dry,
                        cleanup_dry,
                    )
                    .is_ok()
                {
                    gated_pending_l1_dry.push(pending);
                }
            }
            pending_l1_list = gated_pending_l1_dry;
            let mut file_changes = Vec::new();
            let mut facts_written: u32 = 0;
            for plan in &gated_plans {
                facts_written = facts_written.saturating_add(plan.facts_added);
                file_changes.push(DreamRunFileChange {
                    path: plan.path.clone(),
                    before_content: plan.base_content.clone(),
                    after_content: plan.new_content.clone(),
                    before_revision: plan.base_revision.clone(),
                    after_revision: None,
                    unified_diff: build_simple_unified_diff(
                        &plan.path,
                        &plan.base_content,
                        &plan.new_content,
                    ),
                    facts_added: plan.facts_added,
                    facts_moved_to_history: plan.facts_moved_to_history,
                    facts_removed: 0,
                });
            }
            let duration_ms =
                Some(u64::try_from(started_wall.elapsed().as_millis()).unwrap_or(u64::MAX));
            let report = MemoryDreamReport {
                run_id,
                status: MemoryDreamStatus::Completed,
                started_at: ts_str.clone(),
                finished_at: format_rfc3339(Utc::now()),
                threads_scanned: 0,
                turns_scanned: u32::try_from(entries.len()).unwrap_or(u32::MAX),
                facts_extracted,
                facts_verified: facts_written,
                facts_rejected_unverified: facts_rejected,
                facts_written: 0,
                duplicates_pruned,
                stale_entries_decayed: 0,
                deferred_contradictions,
                conflicts,
                watermarks: Vec::new(),
                bounded,
                executed_tier: Some(executed_mode.clone()),
                resolved_model: resolved_model.clone(),
                fallback_reason: fallback_reason.clone(),
                agent_turns,
                duration_ms,
                usage_summary: usage_summary.clone(),
            };
            self.store_last_report(report.clone());
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: run_epoch,
                entries_consumed: entries.len(),
                pruned_episodic_shards: 0,
                pending_l1_approval: pending_l1_list.first().cloned(),
                pending_l1_approvals: pending_l1_list,
                file_changes,
                cancelled: false,
                note: Some("dry_run".to_owned()),
                executed_tier,
                executed_mode,
                resolved_model,
                fallback_reason,
                agent_turns,
                duration_ms,
                usage_summary,
                agentic_telemetry,
            });
        }

        // ---- Stage 4: COMMIT ----
        self.stage_tx.send_replace(Some(DreamStage::Commit));
        if self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        // Fencing check right before staging/commit: verify we are still Home leader and epoch is monotonic!
        let recheck_leader = self.leader_status().await;
        let fresh_cursor = {
            let cs = cursor_store.clone();
            tokio::task::spawn_blocking(move || cs.load())
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??
        };
        if !recheck_leader.is_leader || fresh_cursor.dream_epoch >= run_epoch {
            let report = skipped_report(run_id, &ts_str);
            self.store_last_report(report.clone());
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: fresh_cursor.dream_epoch,
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                pending_l1_approvals: Vec::new(),
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("fenced_out_by_newer_epoch_or_lost_leadership".to_owned()),
                executed_tier,
                executed_mode,
                resolved_model,
                fallback_reason,
                agent_turns,
                duration_ms: None,
                usage_summary,
                agentic_telemetry,
            });
        }

        // Layer 1: DiskStagingSession materializes all gated files into `.dream/<runId>/` with
        // atomic symlink-free writes and RAII rollback if cancelled before `mark_committing()`.
        let mut disk_staging = DiskStagingSession::materialize_to_disk(
            &self.memory_root,
            &run_id,
            run_epoch,
            &ts_str,
            &gated_plans,
        )?;

        if self.cancel_flag.load(Ordering::SeqCst) {
            disk_staging.abort();
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        // Flip manifest to Committing before mutating any live file.
        disk_staging.mark_committing()?;

        let mut file_changes = Vec::new();
        let mut facts_written: u32 = 0;
        let mut committed_demoted_keys: BTreeSet<String> = BTreeSet::new();
        // Each topic page family (a lone topic page is a family of one) commits through one
        // store-locked call that re-checks every member's hash first, so no sync, edit or forget can
        // land between members; a family stops at its first failed member, whose later members
        // only lose lines to earlier ones, and its main path stays skipped for a retry.
        let mut idx = 0;
        while idx < gated_plans.len() {
            let end = match &gated_plans[idx].family {
                Some(root) => {
                    idx + gated_plans[idx..]
                        .iter()
                        .take_while(|p| p.family.as_ref() == Some(root))
                        .count()
                }
                None => idx + 1,
            };
            let group = &gated_plans[idx..end];
            idx = end;
            // Never shrink an L1 file if any of its L2 archive dependencies failed to commit OR
            // if the actually committed L2 content does not verify every archived demoted key!
            let missing_archive_proof = group.iter().any(|p| {
                p.archive_deps.iter().any(|dep| skipped_paths.contains(dep))
                    || (!p.archive_deps.is_empty()
                        && !p.archived_demoted_keys.is_subset(&committed_demoted_keys))
            });
            if missing_archive_proof {
                for plan in group {
                    skipped_paths.insert(plan.path.clone());
                }
                continue;
            }
            // One Dreaming run for the whole commit is recorded by the service; each file pins
            // its pre- and after-image so 1-click revert can reverse-merge it later.
            let writes: Vec<FamilyWrite> = group
                .iter()
                .map(|plan| FamilyWrite {
                    req: EditRequest {
                        path: plan.path.clone(),
                        content: plan.new_content.clone(),
                        base_revision: None,
                        require_base_if_exists: false,
                        allow_shrink: plan.allow_shrink,
                        actor: DREAM_ACTOR.to_owned(),
                        source: Some(format!("dream:{run_id}")),
                    },
                    base_sha256: plan.base_sha256.clone(),
                    new_sha256: sha256_str_hex(&plan.new_content),
                })
                .collect();
            let concurrent_edit = |path: &str| MemoryDreamConflict {
                path: path.to_owned(),
                kind: MemoryDreamConflictKind::Contradiction,
                existing_fact: String::new(),
                candidate_fact: String::new(),
                source_turn_id: None,
                resolution: "skipped_concurrent_user_edit".to_owned(),
            };
            let results = match service
                .write_family_v2(writes, dream_commit_write_options())
                .await
            {
                Ok(results) => results,
                Err(MemoryError::Conflict { .. }) => {
                    for plan in group {
                        skipped_paths.insert(plan.path.clone());
                    }
                    if let Some(root) = &group[0].family {
                        skipped_paths.insert(root.clone());
                    }
                    conflicts.push(concurrent_edit(&group[0].path));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let mut results = results.into_iter();
            let mut stopped = false;
            for plan in group {
                match results.next() {
                    Some(Ok(FamilyWriteOutcome::Written(res))) => {
                        if !plan.is_l1 {
                            collect_demoted_keys_from_markdown(
                                &plan.new_content,
                                &mut committed_demoted_keys,
                            );
                        }
                        facts_written = facts_written.saturating_add(plan.facts_added);
                        file_changes.push(DreamRunFileChange {
                            path: plan.path.clone(),
                            before_content: plan.base_content.clone(),
                            after_content: plan.new_content.clone(),
                            before_revision: plan.base_revision.clone(),
                            after_revision: Some(res.revision),
                            unified_diff: build_simple_unified_diff(
                                &plan.path,
                                &plan.base_content,
                                &plan.new_content,
                            ),
                            facts_added: plan.facts_added,
                            facts_moved_to_history: plan.facts_moved_to_history,
                            facts_removed: 0,
                        });
                    }
                    Some(Ok(FamilyWriteOutcome::AlreadyWritten)) => {
                        if !plan.is_l1 {
                            collect_demoted_keys_from_markdown(
                                &plan.new_content,
                                &mut committed_demoted_keys,
                            );
                        }
                    }
                    Some(Err(MemoryError::Conflict { .. })) => {
                        stopped = true;
                        skipped_paths.insert(plan.path.clone());
                        conflicts.push(concurrent_edit(&plan.path));
                    }
                    Some(Err(err)) if is_fatal_store_error(&err) => return Err(err),
                    Some(Err(err)) => {
                        stopped = true;
                        facts_rejected = facts_rejected.saturating_add(1);
                        skipped_paths.insert(plan.path.clone());
                        conflicts.push(MemoryDreamConflict {
                            path: plan.path.clone(),
                            kind: MemoryDreamConflictKind::UnverifiedClaim,
                            existing_fact: String::new(),
                            candidate_fact: String::new(),
                            source_turn_id: None,
                            resolution: format!("skipped_write_error:{err}"),
                        });
                    }
                    None => {
                        stopped = true;
                        skipped_paths.insert(plan.path.clone());
                    }
                }
            }
            if stopped && let Some(root) = &group[0].family {
                skipped_paths.insert(root.clone());
            }
        }

        // Phase B (cross-file relocations): ONLY after Phase A destination files have ACTUALLY
        // committed to disk, verify each relocation source against already-on-disk non-L1 files
        // (NEVER against unapproved pending L1 proposals).
        if allow_cross_file_relocation && !deferred_relocation_plans.is_empty() {
            let deferred_paths: BTreeSet<String> = deferred_relocation_plans
                .iter()
                .map(|p| p.path.clone())
                .collect();
            let mut verified_on_disk_by_path: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            if let Ok(files) = service.list_files(None, false).await {
                for meta in files {
                    if matches!(meta.path.as_str(), "MEMORY.md" | "USER.md" | "TAXONOMY.md")
                        || meta.path.starts_with("episodic/")
                        || deferred_paths.contains(&meta.path)
                    {
                        continue;
                    }
                    if let Ok(doc) = service.read_file(meta.path.clone(), false).await {
                        let mut set = BTreeSet::new();
                        for line in doc.content.lines() {
                            if is_bullet_line(line) {
                                let norm = normalize_for_dedup(strip_bullet_metadata(line));
                                if !norm.is_empty() {
                                    set.insert(norm);
                                }
                            }
                        }
                        verified_on_disk_by_path.insert(meta.path, set);
                    }
                }
            }
            for plan in deferred_relocation_plans {
                let mut preserved = BTreeSet::new();
                for (other_path, claims) in &verified_on_disk_by_path {
                    if other_path != &plan.path {
                        preserved.extend(claims.iter().cloned());
                    }
                }
                let cleanup_b = CleanupGateOptions {
                    allow_broken_fragments: needs_cleanup_migration,
                    cross_file_preserved_claims: Some(&preserved),
                };
                if let Err(trust_err) = MemoryTrustGate::validate_edit(
                    &plan.path,
                    &plan.base_content,
                    &plan.new_content,
                    trust_mode,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(plan.path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: plan.path.clone(),
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{trust_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_trust_gate".to_owned(),
                    });
                    continue;
                }
                if let Err(wipeout_err) = anti_wipeout.check_single_file(
                    &plan.path,
                    &plan.base_content,
                    &plan.new_content,
                    &tombstones,
                    &plan.archived_demoted_keys,
                    cleanup_b,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(plan.path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: plan.path.clone(),
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{wipeout_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_anti_wipeout".to_owned(),
                    });
                    continue;
                }
                if let Err(gate_err) = validate_claim_level_diff_gate_with_cleanup(
                    &plan.path,
                    &plan.base_content,
                    &plan.new_content,
                    &tombstones,
                    &plan.archived_demoted_keys,
                    cleanup_b,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(plan.path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: plan.path.clone(),
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{gate_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_claim_gate".to_owned(),
                    });
                    continue;
                }
                let write = FamilyWrite {
                    req: EditRequest {
                        path: plan.path.clone(),
                        content: plan.new_content.clone(),
                        base_revision: None,
                        require_base_if_exists: false,
                        allow_shrink: true,
                        actor: DREAM_ACTOR.to_owned(),
                        source: Some(format!("dream:{run_id}")),
                    },
                    base_sha256: plan.base_sha256.clone(),
                    new_sha256: sha256_str_hex(&plan.new_content),
                };
                match service
                    .write_family_v2(vec![write], dream_commit_write_options())
                    .await
                {
                    Ok(mut outcomes) => match outcomes.pop() {
                        Some(Ok(FamilyWriteOutcome::Written(res))) => {
                            facts_written = facts_written.saturating_add(plan.facts_added);
                            file_changes.push(DreamRunFileChange {
                                path: plan.path.clone(),
                                before_content: plan.base_content.clone(),
                                after_content: plan.new_content.clone(),
                                before_revision: plan.base_revision.clone(),
                                after_revision: Some(res.revision),
                                unified_diff: build_simple_unified_diff(
                                    &plan.path,
                                    &plan.base_content,
                                    &plan.new_content,
                                ),
                                facts_added: plan.facts_added,
                                facts_moved_to_history: plan.facts_moved_to_history,
                                facts_removed: 0,
                            });
                        }
                        Some(Ok(FamilyWriteOutcome::AlreadyWritten)) => {}
                        Some(Err(err)) if is_fatal_store_error(&err) => return Err(err),
                        _ => {
                            skipped_paths.insert(plan.path.clone());
                        }
                    },
                    Err(MemoryError::Conflict { .. }) => {
                        skipped_paths.insert(plan.path.clone());
                    }
                    Err(e) => return Err(e),
                }
            }
        }

        // Validate and persist pending L1 approval queue (`MEMORY.md` and/or `USER.md`) AFTER
        // non-L1 topic pages have committed, so cleanup-migration L1 relocations verify strictly
        // against files actually on disk (matching `approve_pending_l1_inner`).
        if pending_l1_archive_deps
            .iter()
            .any(|dep| skipped_paths.contains(dep))
            || (!pending_l1_archive_deps.is_empty()
                && !pending_l1_archived_keys.is_subset(&committed_demoted_keys))
        {
            skipped_paths.insert("MEMORY.md".to_owned());
            pending_l1_list.retain(|p| p.path.as_deref().unwrap_or("MEMORY.md") != "MEMORY.md");
        }
        if !pending_l1_list.is_empty() {
            let on_disk_non_l1_claims: Option<BTreeSet<String>> = if needs_cleanup_migration {
                let mut claims = BTreeSet::new();
                if let Ok(files) = service.list_files(None, false).await {
                    for meta in files {
                        if matches!(meta.path.as_str(), "MEMORY.md" | "USER.md" | "TAXONOMY.md")
                            || meta.path.starts_with("episodic/")
                        {
                            continue;
                        }
                        if let Ok(doc) = service.read_file(meta.path, false).await {
                            for line in doc.content.lines() {
                                if is_bullet_line(line) {
                                    let norm = normalize_for_dedup(strip_leading_date_tag(
                                        strip_bullet_prefix(line.trim()),
                                    ));
                                    if !norm.is_empty() {
                                        claims.insert(norm);
                                    }
                                }
                            }
                        }
                    }
                }
                Some(claims)
            } else {
                None
            };
            let pending_gate_archived = if prior_pending_run_id.is_some() {
                let root = self.memory_root.clone();
                let mut combined = tokio::task::spawn_blocking(move || {
                    collect_archived_demoted_keys_from_disk(&root)
                })
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))?;
                combined.extend(pending_l1_archived_keys.iter().cloned());
                combined
            } else {
                pending_l1_archived_keys.clone()
            };
            let _pending_guard = self.lock_pending_l1()?;
            let (existing_items, existing_cleanup_flag) = self.read_pending_l1_envelope()?;
            let current_pending_run_id = existing_items
                .iter()
                .find(|p| p.path.as_deref().unwrap_or("MEMORY.md") == "MEMORY.md")
                .map(|p| p.run_id.clone());
            let mut surviving = Vec::new();
            for pending in pending_l1_list {
                let target_path = pending.path.as_deref().unwrap_or("MEMORY.md").to_owned();
                let live_mem = match service.read_file(target_path.clone(), false).await {
                    Ok(doc) => doc.content,
                    Err(MemoryError::NotFound { .. }) => String::new(),
                    Err(e) => return Err(e),
                };
                let cleanup_pending = CleanupGateOptions {
                    allow_broken_fragments: needs_cleanup_migration,
                    cross_file_preserved_claims: on_disk_non_l1_claims.as_ref(),
                };
                let archived_pending = if target_path == "MEMORY.md" {
                    &pending_gate_archived
                } else {
                    static EMPTY: BTreeSet<String> = BTreeSet::new();
                    &EMPTY
                };
                let stale_memory_pending =
                    target_path == "MEMORY.md" && current_pending_run_id != prior_pending_run_id;
                if sha256_str_hex(&live_mem) != pending.base_sha256 || stale_memory_pending {
                    skipped_paths.insert(target_path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: target_path,
                        kind: MemoryDreamConflictKind::Contradiction,
                        existing_fact: String::new(),
                        candidate_fact: String::new(),
                        source_turn_id: None,
                        resolution: "skipped_concurrent_user_edit".to_owned(),
                    });
                } else if let Err(trust_err) = MemoryTrustGate::validate_edit(
                    &target_path,
                    &live_mem,
                    &pending.proposed_content,
                    trust_mode,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(target_path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: target_path,
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{trust_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_trust_gate".to_owned(),
                    });
                } else if let Err(wipeout_err) = anti_wipeout.check_single_file(
                    &target_path,
                    &live_mem,
                    &pending.proposed_content,
                    &tombstones,
                    archived_pending,
                    cleanup_pending,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(target_path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: target_path,
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{wipeout_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_anti_wipeout".to_owned(),
                    });
                } else if let Err(gate_err) = validate_claim_level_diff_gate_with_cleanup(
                    &target_path,
                    &live_mem,
                    &pending.proposed_content,
                    &tombstones,
                    archived_pending,
                    cleanup_pending,
                ) {
                    facts_rejected = facts_rejected.saturating_add(1);
                    skipped_paths.insert(target_path.clone());
                    conflicts.push(MemoryDreamConflict {
                        path: target_path,
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: format!("{gate_err:?}"),
                        source_turn_id: None,
                        resolution: "rejected_by_claim_gate".to_owned(),
                    });
                } else {
                    surviving.push(pending);
                }
            }
            if !surviving.is_empty() {
                let updated_paths: BTreeSet<String> = surviving
                    .iter()
                    .map(|p| p.path.as_deref().unwrap_or("MEMORY.md").to_owned())
                    .collect();
                let mut merged = surviving.clone();
                for existing in existing_items {
                    let existing_path = existing.path.as_deref().unwrap_or("MEMORY.md");
                    if !updated_paths.contains(existing_path) {
                        merged.push(existing);
                    }
                }
                self.write_pending_l1_approvals(
                    &merged,
                    needs_cleanup_migration || existing_cleanup_flag,
                )?;
            }
            pending_l1_list = surviving;
        } else if prior_memory_pending_pruned
            && !skipped_paths.contains("MEMORY.md")
            && let Some(ref prior_id) = prior_pending_run_id
        {
            // All carried-over MEMORY.md pending candidates were pruned as stale/junk: remove
            // only that stale MEMORY.md entry while preserving any unrelated valid USER.md item.
            let _pending_guard = self.lock_pending_l1()?;
            let (existing_items, existing_cleanup_flag) = self.read_pending_l1_envelope()?;
            let matches_prior = existing_items.iter().any(|p| {
                p.path.as_deref().unwrap_or("MEMORY.md") == "MEMORY.md" && p.run_id == *prior_id
            });
            if matches_prior {
                let remaining: Vec<PendingL1Approval> = existing_items
                    .into_iter()
                    .filter(|p| p.path.as_deref().unwrap_or("MEMORY.md") != "MEMORY.md")
                    .collect();
                self.write_pending_l1_approvals(&remaining, existing_cleanup_flag)?;
            }
        }

        let _ = disk_staging.mark_committed();

        // Advance `.dream/cursor.json` sidecar (never mutating episodic shards).
        // Do NOT mark entries consumed if any target file they feed (topic page or L1 file) was
        // skipped in Stage 3 or Stage 4 (concurrent edit, conflict, write error, or gate refusal)
        // so their facts are preserved and retried on the next dream cycle.
        let (consumed_count, has_more_unconsumed) = if opts.pressure_only {
            self.commit_pressure_cursor(&cursor_store, run_epoch)
                .await?;
            (0, true)
        } else {
            cursor.dream_epoch = run_epoch;
            cursor.last_dream_at = Some(ts_str.clone());
            // Advance cleanup_migration_version ONLY when the migration pass actually completed
            // without transient agentic failure, in-loop rejections, or skipped cleanup paths.
            let had_agentic_rejections = agentic_telemetry
                .as_ref()
                .is_some_and(AgenticRunTelemetry::has_rejections_or_errors);
            let agentic_migration_ok =
                !agentic_attempted_for_migration || executed_mode == "agentic";
            if needs_cleanup_migration
                && skipped_paths.is_empty()
                && agentic_migration_ok
                && !had_agentic_rejections
            {
                cursor.cleanup_migration_version = DREAM_CLEANUP_MIGRATION_VERSION;
            }
            if needs_zero_edit_recovery {
                cursor.zero_edit_recovery_version = DREAM_ZERO_EDIT_RECOVERY_VERSION;
            }
            // Protect `.dream/cursor.json` from silent data loss:
            // When 0 edits were committed/staged AND there were tool rejections, permission
            // denials, gate denials, conflicts, or a runtime agentic failure falling back to 0-edit
            // Tier 0, do NOT mark newly scanned episodic entries as consumed.
            let no_edits_produced = file_changes.is_empty() && pending_l1_list.is_empty();
            let block_cursor_consumption = no_edits_produced
                && ((executed_mode == "agentic"
                    && (had_agentic_rejections
                        || !conflicts.is_empty()
                        || !skipped_paths.is_empty()))
                    || agentic_failed_at_runtime);
            let mut consumed_count = 0usize;
            let mut unique_consumed_count = 0usize;
            if !block_cursor_consumption {
                for entry in &entries {
                    let any_skipped = entry_target_paths
                        .get(&entry.entry_id)
                        .is_some_and(|targets| targets.iter().any(|p| skipped_paths.contains(p)));
                    if !any_skipped && !deferred_entry_ids.contains(&entry.entry_id) {
                        if cursor.consumed_entry_ids.insert(entry.entry_id.clone()) {
                            unique_consumed_count += 1;
                        }
                        consumed_count += 1;
                    }
                }
            }
            let has_more_unconsumed = bounded || consumed_count < entries.len();
            let last_scanned_id = entries.last().map(|e| e.entry_id.clone());
            let last_scanned_sort_key = entries.last().map(entry_sort_key);
            cursor.record_run_progress(
                now,
                unique_consumed_count,
                has_more_unconsumed,
                reached_tail,
                last_scanned_sort_key,
                last_scanned_id,
            );
            // Keep cursor bounded cleanly if very large.
            while cursor.consumed_entry_ids.len() > 50_000 {
                if let Some(first) = cursor.consumed_entry_ids.iter().next().cloned() {
                    cursor.consumed_entry_ids.remove(&first);
                } else {
                    break;
                }
            }
            {
                let cs = cursor_store.clone();
                let c_snap = cursor.clone();
                tokio::task::spawn_blocking(move || {
                    commit_cursor_snapshot(&cs, &c_snap, sessions_at_load)
                })
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
            }
            (consumed_count, has_more_unconsumed)
        };

        // Remove committed staging dir.
        disk_staging.cleanup_committed();

        // Apply episodic retention pruning (`Never | 30d | 90d`), preserving provenance stub,
        // emitting deletion tombstones into `forgotten.jsonl` + Pen 2 `sync_db`, and suppressing
        // watcher self-echo on the pruned shards.
        // Deferred entries, and entries whose target page or family was skipped, remain in their
        // shards until a later run has consumed them.
        // Only prune expired episodic shards once NO unconsumed backlog remains anywhere
        // (`!has_more_unconsumed`, i.e., `!bounded && consumed_count == entries.len()`) and zero
        // contradictions were deferred, so a bounded batch never erases unscanned expired shards.
        let pruned_episodic_shards =
            if !opts.pressure_only && deferred_contradictions == 0 && !has_more_unconsumed {
                service
                    .prune_expired_episodic(opts.episodic_retention, now)
                    .await?
                    .pruned_shards
            } else {
                0
            };

        let duration_ms =
            Some(u64::try_from(started_wall.elapsed().as_millis()).unwrap_or(u64::MAX));
        let report = MemoryDreamReport {
            run_id,
            status: MemoryDreamStatus::Completed,
            started_at: ts_str,
            finished_at: format_rfc3339(Utc::now()),
            threads_scanned: 0,
            turns_scanned: u32::try_from(entries.len()).unwrap_or(u32::MAX),
            facts_extracted,
            facts_verified: facts_written,
            facts_rejected_unverified: facts_rejected,
            facts_written,
            duplicates_pruned,
            stale_entries_decayed: pruned_episodic_shards,
            deferred_contradictions,
            conflicts,
            watermarks: Vec::new(),
            bounded,
            executed_tier: Some(executed_mode.clone()),
            resolved_model: resolved_model.clone(),
            fallback_reason: fallback_reason.clone(),
            agent_turns,
            duration_ms,
            usage_summary: usage_summary.clone(),
        };
        tracing::info!(
            run_id = %report.run_id,
            executed_tier = ?executed_tier,
            resolved_model = ?resolved_model,
            fallback_reason = ?fallback_reason,
            entries_consumed = consumed_count,
            facts_written,
            files_changed = file_changes.len(),
            "transactional memory dream completed"
        );
        self.store_last_report(report.clone());

        Ok(TransactionalDreamResult {
            report,
            dream_epoch: run_epoch,
            entries_consumed: consumed_count,
            pruned_episodic_shards,
            pending_l1_approval: pending_l1_list.first().cloned(),
            pending_l1_approvals: pending_l1_list,
            file_changes,
            cancelled: false,
            note: opts.pressure_only.then(|| "pressure_dream".to_owned()),
            executed_tier,
            executed_mode,
            resolved_model,
            fallback_reason,
            agent_turns,
            duration_ms,
            usage_summary,
            agentic_telemetry,
        })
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

/// Estimates `(facts_added, facts_moved_to_history)` for one Agentic Dreaming staged edit.
fn count_agentic_fact_deltas(before: &str, after: &str) -> (u32, u32) {
    let old_sections = parse_topic_sections(before);
    let new_sections = parse_topic_sections(after);
    let old_hist: BTreeSet<&str> = old_sections
        .history_lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let moved_to_history = new_sections
        .history_lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !old_hist.contains(l))
        .count();
    let old_lines: BTreeSet<&str> = before
        .lines()
        .map(str::trim)
        .filter(|l| is_bullet_line(l))
        .collect();
    let added = after
        .lines()
        .map(str::trim)
        .filter(|l| is_bullet_line(l) && !old_lines.contains(l))
        .count()
        .saturating_sub(moved_to_history);
    (
        u32::try_from(added).unwrap_or(u32::MAX),
        u32::try_from(moved_to_history).unwrap_or(u32::MAX),
    )
}
