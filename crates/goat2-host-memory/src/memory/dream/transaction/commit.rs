use super::*;

impl MemoryDreamEngine {
    pub(super) async fn commit_dream(
        &self,
        service: &MemoryService,
        opts: &TransactionalDreamOptions,
        run: DreamRun,
        stage: Gated,
    ) -> Result<TransactionalDreamResult, MemoryError> {
        run.verify_bindings(
            stage
                .gated_plans
                .iter()
                .chain(&stage.deferred_relocation_plans),
            &stage.pending_l1_list,
        )?;
        let DreamRun {
            mixed_agentic,
            agentic_bindings: _,
            policy_generation,
            run_id,
            ts_str,
            now,
            started_wall,
            mut cursor,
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
        } = run;
        let Gated {
            gated_plans,
            deferred_relocation_plans,
            mut conflicts,
            mut skipped_paths,
            mut facts_rejected,
            trust_mode,
            anti_wipeout,
            allow_cross_file_relocation,
            mut pending_l1_list,
        } = stage;
        // L1 paths skipped solely because a fresh prior proposal already awaits user review.
        let mut awaiting_approval_paths: BTreeSet<String> = BTreeSet::new();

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

        // A settings withdrawal is exclusive with the whole durable commit. Never
        // start one behind a pending withdrawal or on data collected before it.
        let Some(_permit) = service.try_send_fence_read() else {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        };
        // Approval turned on after this run started: the next run proposes its L1 changes for review.
        let l1_needs_approval = !opts.require_l1_approval
            && service.dream_require_l1_approval()
            && gated_plans
                .iter()
                .any(|p| matches!(p.path.as_str(), "MEMORY.md" | "USER.md"));
        if !service.is_enabled()
            || service.policy_generation() != policy_generation
            || l1_needs_approval
        {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        // Layer 1: Materialize all gated files into `.dream/<runId>/` UNDER the store lock after
        // re-checking live `forgotten.jsonl` tombstones, serializing staging creation against
        // concurrent local and remote `forget` so forgotten text can never be written to staging.
        let stage_root = self.memory_root.clone();
        let stage_run_id = run_id.clone();
        let stage_ts = ts_str.clone();
        let (gated_plans, tombstone_dropped, mut disk_staging) = service
            .run_under_store_lock(move |_store| {
                let (clean_plans, dropped) = staging_overlay::filter_plans_against_live_tombstones(
                    &stage_root,
                    gated_plans,
                )?;
                let session = DiskStagingSession::materialize_to_disk(
                    &stage_root,
                    &stage_run_id,
                    run_epoch,
                    &stage_ts,
                    &clean_plans,
                )?;
                Ok((clean_plans, dropped, session))
            })
            .await?;
        for path in tombstone_dropped {
            skipped_paths.insert(path);
        }

        if self.cancel_flag.load(Ordering::SeqCst) {
            disk_staging.abort();
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        // Mixed runs flip the manifest inside the store lock after preflight.
        if !mixed_agentic {
            disk_staging.mark_committing()?;
        }

        let mut file_changes = Vec::new();
        let mut facts_written: u32 = 0;
        let mut committed_demoted_keys: BTreeSet<String> = BTreeSet::new();
        // Each topic page family (a lone topic page is a family of one) commits through one
        // store-locked call that re-checks every member's hash first, so no sync, edit or forget can
        // land between members; a family stops at its first failed member, whose later members
        // only lose lines to earlier ones, and its main path stays skipped for a retry.
        let mut idx = 0;
        // A mixed dream has one preflight and one rollback boundary, including L1
        // approvals. The empty-plan case still needs to publish pending approvals.
        let mut mixed_pending = mixed_agentic;
        while idx < gated_plans.len() || mixed_pending {
            mixed_pending = false;
            let end = if mixed_agentic {
                gated_plans.len()
            } else {
                match &gated_plans[idx].family {
                    Some(root) => {
                        idx + gated_plans[idx..]
                            .iter()
                            .take_while(|p| p.family.as_ref() == Some(root))
                            .count()
                    }
                    None => idx + 1,
                }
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
                    new_sha256: if plan.retire {
                        sha256_str_hex("")
                    } else {
                        sha256_str_hex(&plan.new_content)
                    },
                    archive_entries: plan.archive_entries.clone(),
                    retire: plan.retire,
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
            let result = if mixed_agentic {
                let rejected = || {
                    self.agentic_failure(
                        &run_id,
                        &ts_str,
                        cursor.dream_epoch,
                        entries.len() as u32,
                        "agentic_commit_rejected".into(),
                        opts.dry_run,
                    )
                };
                // Keep approval state stable across preflight, writes and publish.
                // NEVER abort L2/project writes because an old L1 approval is pending: skip only
                // the conflicting L1 item(s) while preserving the existing proposal on disk.
                let pending_guard = if pending_l1_list.is_empty() {
                    None
                } else {
                    Some(self.lock_pending_l1().await)
                };
                if pending_guard.is_some() {
                    let (existing, _) = self.read_pending_l1_envelope()?;
                    let mut kept = Vec::with_capacity(pending_l1_list.len());
                    for item in pending_l1_list.drain(..) {
                        let path = item.path.as_deref().unwrap_or("MEMORY.md");
                        if existing
                            .iter()
                            .any(|p| p.path.as_deref().unwrap_or("MEMORY.md") == path)
                        {
                            awaiting_approval_paths.insert(path.to_owned());
                        } else {
                            kept.push(item);
                        }
                    }
                    pending_l1_list = kept;
                }
                let engine = Arc::clone(service.dream_engine());
                let mem_root = self.memory_root.clone();
                let publish_pending = !pending_l1_list.is_empty();
                let pending_for_lock = pending_l1_list.clone();
                let Some((staging, results)) = service
                    .write_mixed_dream(
                        writes,
                        dream_commit_write_options(),
                        pending_l1_list.clone(),
                        disk_staging,
                        move || {
                            if publish_pending {
                                // Re-read pending L1 under the store lock and filter against live
                                // tombstones so a racing `forget` can never be overwritten.
                                let (mut fresh, cleanup) = engine.read_pending_l1_envelope()?;
                                fresh.extend(pending_for_lock);
                                let clean =
                                    staging_overlay::filter_pending_l1_against_live_tombstones(
                                        &mem_root, fresh,
                                    )?;
                                engine.write_pending_l1_approvals(
                                    &clean,
                                    cleanup || needs_cleanup_migration,
                                )?;
                            }
                            Ok(())
                        },
                    )
                    .await?
                else {
                    return Ok(rejected());
                };
                disk_staging = staging;
                Ok(results.into_iter().map(Ok).collect())
            } else {
                service
                    .write_family_v2(writes, dream_commit_write_options())
                    .await
            };
            let results = match result {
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
                            facts_removed: plan.facts_removed,
                            retired: false,
                        });
                    }
                    Some(Ok(FamilyWriteOutcome::Retired {
                        before_revision,
                        unified_diff,
                        facts_removed,
                        ..
                    })) => {
                        file_changes.push(DreamRunFileChange {
                            path: plan.path.clone(),
                            before_content: plan.base_content.clone(),
                            after_content: String::new(),
                            before_revision: Some(before_revision),
                            after_revision: None,
                            unified_diff,
                            facts_added: 0,
                            facts_moved_to_history: 0,
                            facts_removed,
                            retired: true,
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
                        || !deferred_paths
                            .iter()
                            .any(|p| agentic::same_scope(p, &meta.path))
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
                    if other_path != &plan.path && agentic::same_scope(&plan.path, other_path) {
                        preserved.extend(claims.iter().cloned());
                    }
                }
                let cleanup_b = CleanupGateOptions {
                    allow_broken_fragments: needs_cleanup_migration
                        && !plan.path.starts_with("projects/"),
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
                    new_sha256: if plan.retire {
                        sha256_str_hex("")
                    } else {
                        sha256_str_hex(&plan.new_content)
                    },
                    archive_entries: plan.archive_entries.clone(),
                    retire: plan.retire,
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
                                facts_removed: plan.facts_removed,
                                retired: false,
                            });
                        }
                        Some(Ok(FamilyWriteOutcome::Retired {
                            before_revision,
                            unified_diff,
                            facts_removed,
                            ..
                        })) => {
                            file_changes.push(DreamRunFileChange {
                                path: plan.path.clone(),
                                before_content: plan.base_content.clone(),
                                after_content: String::new(),
                                before_revision: Some(before_revision),
                                after_revision: None,
                                unified_diff,
                                facts_added: 0,
                                facts_moved_to_history: 0,
                                facts_removed,
                                retired: true,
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
        for target_path in ["MEMORY.md", "USER.md"] {
            let deps = pending_l1_archive_deps.get(target_path);
            let archived_keys = pending_l1_archived_keys.get(target_path);
            let dep_failed = deps.is_some_and(|d| d.iter().any(|dep| skipped_paths.contains(dep)));
            let keys_missing = deps.is_some_and(|d| !d.is_empty())
                && archived_keys.is_some_and(|k| !k.is_subset(&committed_demoted_keys));
            if dep_failed || keys_missing {
                skipped_paths.insert(target_path.to_owned());
                pending_l1_list.retain(|p| p.path.as_deref().unwrap_or("MEMORY.md") != target_path);
            }
        }
        if !mixed_agentic && !pending_l1_list.is_empty() {
            let on_disk_non_l1_claims: Option<BTreeSet<String>> = if needs_cleanup_migration {
                let mut claims = BTreeSet::new();
                if let Ok(files) = service.list_files(None, false).await {
                    for meta in files {
                        if matches!(meta.path.as_str(), "MEMORY.md" | "USER.md" | "TAXONOMY.md")
                            || meta.path.starts_with("episodic/")
                            || meta.path.starts_with("projects/")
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
            let on_disk_archived_keys: BTreeSet<String> = if !prior_pending_run_ids.is_empty() {
                let root = self.memory_root.clone();
                tokio::task::spawn_blocking(move || collect_archived_demoted_keys_from_disk(&root))
                    .await
                    .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))?
            } else {
                BTreeSet::new()
            };
            let _pending_guard = self.lock_pending_l1().await;
            let (existing_items, existing_cleanup_flag) = self.read_pending_l1_envelope()?;
            let current_pending_run_ids: BTreeMap<String, String> = existing_items
                .iter()
                .map(|p| {
                    (
                        p.path.clone().unwrap_or_else(|| "MEMORY.md".to_owned()),
                        p.run_id.clone(),
                    )
                })
                .collect();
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
                let mut archived_pending = pending_l1_archived_keys
                    .get(&target_path)
                    .cloned()
                    .unwrap_or_default();
                if prior_pending_run_ids.contains_key(&target_path) {
                    archived_pending.extend(on_disk_archived_keys.iter().cloned());
                }
                let stale_prior_pending = current_pending_run_ids.get(&target_path)
                    != prior_pending_run_ids.get(&target_path);
                // Agentic edits use the on-disk base, so replacing a prior proposal
                // would silently discard it. Keep both the proposal and the new source.
                let awaiting_approval = executed_mode == "agentic"
                    && existing_items
                        .iter()
                        .any(|p| p.path.as_deref().unwrap_or("MEMORY.md") == target_path);
                if awaiting_approval {
                    awaiting_approval_paths.insert(target_path);
                    continue;
                }
                if sha256_str_hex(&live_mem) != pending.base_sha256 || stale_prior_pending {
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
                    &archived_pending,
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
                    &archived_pending,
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
                // Serialize pending L1 publication against `forget` under the store lock and
                // re-verify live tombstones immediately before writing.
                let engine = Arc::clone(service.dream_engine());
                let mem_root = self.memory_root.clone();
                let cleanup_flag = needs_cleanup_migration || existing_cleanup_flag;
                let filtered = service
                    .run_under_store_lock(move |_store| {
                        let clean = staging_overlay::filter_pending_l1_against_live_tombstones(
                            &mem_root, merged,
                        )?;
                        engine.write_pending_l1_approvals(&clean, cleanup_flag)?;
                        Ok(clean)
                    })
                    .await?;
                let kept_ids: BTreeSet<String> =
                    filtered.iter().map(|p| p.run_id.clone()).collect();
                surviving.retain(|p| kept_ids.contains(&p.run_id));
            }
            pending_l1_list = surviving;
        }
        if !prior_pending_pruned_paths.is_empty() {
            // Pruned carried-over pending L1 candidates (stale/junk): remove only those exact
            // matching prior entries while preserving any unrelated valid pending L1 item.
            let _pending_guard = self.lock_pending_l1().await;
            let (existing_items, existing_cleanup_flag) = self.read_pending_l1_envelope()?;
            let mut changed = false;
            let remaining: Vec<PendingL1Approval> = existing_items
                .into_iter()
                .filter(|p| {
                    let path = p.path.as_deref().unwrap_or("MEMORY.md");
                    if prior_pending_pruned_paths.contains(path)
                        && !skipped_paths.contains(path)
                        && prior_pending_run_ids.get(path).map(String::as_str)
                            == Some(p.run_id.as_str())
                    {
                        changed = true;
                        false
                    } else {
                        true
                    }
                })
                .collect();
            if changed {
                self.write_pending_l1_approvals(&remaining, existing_cleanup_flag)?;
            }
        }
        if !opts.dry_run
            && file_changes
                .iter()
                .any(|c| matches!(c.path.as_str(), "MEMORY.md" | "USER.md"))
        {
            let _ = self
                .expire_stale_pending_l1_approvals_at(service, now)
                .await;
        }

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
            // Advance cleanup_migration_version ONLY when the migration pass actually completed
            // without transient agentic failure, in-loop rejections, or skipped cleanup paths.
            let had_agentic_rejections = agentic_telemetry
                .as_ref()
                .is_some_and(AgenticRunTelemetry::has_rejections_or_errors);
            if needs_cleanup_migration
                && skipped_paths.is_empty()
                && awaiting_approval_paths.is_empty()
                && !had_agentic_rejections
            {
                cursor.cleanup_migration_version = DREAM_CLEANUP_MIGRATION_VERSION;
            }
            if needs_zero_edit_recovery {
                cursor.zero_edit_recovery_version = DREAM_ZERO_EDIT_RECOVERY_VERSION;
            }
            // Rejections or awaiting-approval skips with no accepted edits must leave the evidence retryable.
            let block_cursor_consumption = file_changes.is_empty()
                && pending_l1_list.is_empty()
                && executed_mode == "agentic"
                && (had_agentic_rejections
                    || !conflicts.is_empty()
                    || !skipped_paths.is_empty()
                    || !awaiting_approval_paths.is_empty());
            let mut consumed_count = 0usize;
            let mut unique_consumed_count = 0usize;
            if !block_cursor_consumption {
                for entry in &entries {
                    let any_skipped =
                        entry_target_paths
                            .get(&entry.entry_id)
                            .is_some_and(|targets| {
                                targets.iter().any(|p| {
                                    skipped_paths.contains(p) || awaiting_approval_paths.contains(p)
                                })
                            });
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
            if unique_consumed_count > 0 {
                cursor.last_dream_at = Some(ts_str.clone());
            }
            let cleanup_stalled = needs_cleanup_migration
                && cursor.cleanup_migration_version < DREAM_CLEANUP_MIGRATION_VERSION;
            if !entries.is_empty() || cleanup_stalled {
                cursor.record_run_progress(
                    now,
                    unique_consumed_count,
                    has_more_unconsumed || cleanup_stalled,
                    reached_tail,
                    last_scanned_sort_key,
                    last_scanned_id,
                );
            }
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
            (consumed_count, has_more_unconsumed || cleanup_stalled)
        };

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

        let result = TransactionalDreamResult {
            report,
            dream_epoch: run_epoch,
            entries_consumed: consumed_count,
            pruned_episodic_shards,
            pending_l1_approval: pending_l1_list.first().cloned(),
            pending_l1_approvals: pending_l1_list,
            file_changes,
            cancelled: false,
            note: if opts.pressure_only {
                Some("pressure_dream".into())
            } else if executed_mode == "agentic" && agent_turns.is_none() {
                Some("no_clean_episodic_signal".into())
            } else if executed_mode == "agentic"
                && !entries.is_empty()
                && entries.iter().all(|e| e.scope == "project")
            {
                Some("project_only".into())
            } else {
                None
            },
            executed_tier,
            executed_mode,
            resolved_model,
            fallback_reason,
            agent_turns,
            duration_ms,
            usage_summary,
            agentic_telemetry,
        };

        // Crash-durable ledger publication: publish the revertible Dreaming run in
        // `.history/runs.jsonl` BEFORE marking `.dream/<runId>` Committed and removing the
        // manifest. Retain the `Committing` manifest on ledger error so crash recovery retries.
        let ledger_ok = opts.dry_run
            || result.file_changes.is_empty()
            || publish_dream_history_run(service, &result).await;
        if ledger_ok {
            let _ = disk_staging.mark_committed();
            disk_staging.cleanup_committed();
        }

        Ok(result)
    }
}
