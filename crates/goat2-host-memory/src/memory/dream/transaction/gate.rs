use super::*;

impl MemoryDreamEngine {
    pub(super) async fn gate_dream(
        &self,
        service: &MemoryService,
        opts: &TransactionalDreamOptions,
        run: DreamRun,
        stage: Consolidated,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        let needs_cleanup_migration = run.needs_cleanup_migration;
        let executed_mode = run.executed_mode.as_str();
        let Consolidated {
            plans,
            family_conflicts,
            l1_conflicts,
            skipped_paths_pre,
            mut pending_l1_list,
        } = stage;

        run.verify_bindings(plans.iter(), &pending_l1_list)?;
        self.stage_tx.send_replace(Some(DreamStage::Gate));
        if self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(
                run.run_id,
                &run.ts_str,
                run.run_epoch,
            ));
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
                allow_broken_fragments: needs_cleanup_migration
                    && !plan.path.starts_with("projects/"),
                cross_file_preserved_claims: None,
            };
            let phase_a_gate = validate_claim_level_diff_gate_with_cleanup(
                gate_path,
                gate_base,
                gate_new,
                &run.tombstones,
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
                    &run.tombstones,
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
            if let Err(batch_err) = anti_wipeout.check_batch(&batch_deltas, &run.tombstones) {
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

        // Mixed sessions commit under one lock. Validate relocations against additive
        // destinations first and keep those destinations ahead of their sources.
        let allow_cross_file_relocation = needs_cleanup_migration || executed_mode == "agentic";
        if (opts.dry_run || run.mixed_agentic)
            && allow_cross_file_relocation
            && !deferred_relocation_plans.is_empty()
        {
            let mut relocations = Vec::new();
            for mut plan in deferred_relocation_plans.drain(..) {
                let mut phase_a_claims = BTreeSet::new();
                for p in &gated_plans {
                    if !p.is_l1 && agentic::same_scope(&plan.path, &p.path) {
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
                let cleanup_b = CleanupGateOptions {
                    allow_broken_fragments: needs_cleanup_migration
                        && !plan.path.starts_with("projects/"),
                    cross_file_preserved_claims: Some(&phase_a_claims),
                };
                if let Err(gate_err) = validate_claim_level_diff_gate_with_cleanup(
                    &plan.path,
                    &plan.base_content,
                    &plan.new_content,
                    &run.tombstones,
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
                    &run.tombstones,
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
                    plan.allow_shrink = true;
                    relocations.push(plan);
                }
            }
            gated_plans.extend(relocations);
        }

        // Single pages must pass every content check with their original metadata.
        // Apply catalog names before preview and journal hashes, never during replay.
        for plan in &mut gated_plans {
            if !plan.retire && plan.gate.is_none() && plan.path.starts_with("projects/") {
                let name = service.project_page_name(&plan.path);
                goat2_memory::labels::name_project_page(
                    &plan.path,
                    &mut plan.new_content,
                    name.as_deref(),
                );
            }
        }

        // Strict commit ordering: keep members of the same page family contiguous (so commit.rs
        // executes every family in one store-locked `write_family_v2` call), with receiving files
        // (`family_order` lower, `retire == false`) strictly before retiring parts, and L1 last.
        if run.mixed_agentic {
            gated_plans.sort_by_key(|p| (p.is_l1, p.retire));
        } else {
            gated_plans.sort_by_key(|p| {
                (
                    p.is_l1,
                    p.family.clone().unwrap_or_else(|| p.path.clone()),
                    p.retire,
                    p.family_order,
                    p.path.clone(),
                )
            });
        }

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

        if opts.dry_run || run.mixed_agentic {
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
                    &run.pending_l1_archived_keys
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
                            &run.tombstones,
                            archived_dry,
                            cleanup_dry,
                        )
                        .is_ok()
                    && validate_claim_level_diff_gate_with_cleanup(
                        &target_path,
                        &base_mem,
                        &pending.proposed_content,
                        &run.tombstones,
                        archived_dry,
                        cleanup_dry,
                    )
                    .is_ok()
                {
                    gated_pending_l1_dry.push(pending);
                } else {
                    skipped_paths.insert(target_path);
                }
            }
            pending_l1_list = gated_pending_l1_dry;
        }
        if run.mixed_agentic && (!skipped_paths.is_empty() || !run.deferred_entry_ids.is_empty()) {
            return Ok(self.agentic_failure(
                &run.run_id,
                &run.ts_str,
                run.cursor.dream_epoch,
                run.entries.len() as u32,
                "agentic_batch_rejected".into(),
                opts.dry_run,
            ));
        }
        if opts.dry_run {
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
                    facts_removed: plan.facts_removed,
                    retired: plan.retire,
                });
            }
            let DreamRun {
                run_id,
                ts_str,
                started_wall,
                run_epoch,
                entries,
                bounded,
                facts_extracted,
                duplicates_pruned,
                deferred_contradictions,
                executed_mode,
                resolved_model,
                fallback_reason,
                agent_turns,
                usage_summary,
                executed_tier,
                agentic_telemetry,
                ..
            } = run;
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

        let stage = Gated {
            gated_plans,
            deferred_relocation_plans,
            conflicts,
            skipped_paths,
            facts_rejected,
            trust_mode,
            anti_wipeout,
            allow_cross_file_relocation,
            pending_l1_list,
        };
        self.commit_dream(service, opts, run, stage).await
    }
}
