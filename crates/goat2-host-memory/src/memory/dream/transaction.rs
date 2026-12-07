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

        if !service.is_enabled() {
            let report = skipped_report(run_id, &ts_str);
            self.store_last_report(report.clone());
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: 0,
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("memory_disabled".to_owned()),
            });
        }

        // Single-leader check before acquiring dream slot.
        let leader = self.leader_status().await;
        if !leader.is_leader {
            let report = skipped_report(run_id, &ts_str);
            self.store_last_report(report.clone());
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: leader.raft_term.unwrap_or(0),
                entries_consumed: 0,
                pruned_episodic_shards: 0,
                pending_l1_approval: None,
                file_changes: Vec::new(),
                cancelled: false,
                note: Some(format!(
                    "Queued on Home (leader: {})",
                    leader.leader_device.as_deref().unwrap_or("offline")
                )),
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
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("already_running".to_owned()),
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
            let _ = self.recover_incomplete_dreams(service).await;
        }

        let cursor_store = self.cursor_store();
        let mut cursor = {
            let cs = cursor_store.clone();
            tokio::task::spawn_blocking(move || cs.load())
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??
        };

        if !opts.force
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
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("auto_gate_not_met".to_owned()),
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
        let (entries, bounded, tombstones) = tokio::task::spawn_blocking(move || {
            let (entries, bounded) =
                collect_unconsumed_episodic(&root_for_collect, &consumed_snapshot, max_entries)?;
            let tombstones = read_tombstones(&root_for_collect)?;
            Ok::<_, MemoryError>((entries, bounded, tombstones))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

        // ---- Stage 2: CONSOLIDATE ----
        demote_oversized_l1(service, opts.dry_run).await?;
        self.stage_tx.send_replace(Some(DreamStage::Consolidate));
        if self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        let mut topic_proposals: BTreeMap<String, Vec<CollectedEpisodicEntry>> = BTreeMap::new();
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

        struct CandidateFilePlan {
            path: String,
            is_l1: bool,
            base_content: String,
            base_revision: Option<String>,
            base_sha256: String,
            new_content: String,
            facts_added: u32,
            facts_moved_to_history: u32,
            /// Main page of the page family this file belongs to (all members commit together, in
            /// `family_order`, and are skipped together).
            family: Option<String>,
            family_order: u32,
            /// `(base, new)` the claim gate checks instead of this file alone: the whole family.
            gate: Option<(String, String)>,
            allow_shrink: bool,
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
                    family: Some(path.clone()),
                    family_order: out.order,
                    gate: Some((merged_base.clone(), consolidated.clone())),
                    // A split shrinks single files; the family gate above already proved no loss.
                    allow_shrink: is_family,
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

        let mut l1_conflicts: Vec<MemoryDreamConflict> = Vec::new();

        // Regenerate bounded USER.md strictly from src:user claims (<= 2,000 chars), preserving
        // all hand-written headings, prose, numbered lists, and bullets verbatim.
        if !user_l1_candidates.is_empty() {
            let (base_content, base_revision) =
                match service.read_file("USER.md".to_owned(), false).await {
                    Ok(doc) => (doc.content, Some(doc.revision)),
                    Err(MemoryError::NotFound { .. }) => (String::new(), None),
                    Err(e) => return Err(e),
                };
            let base_sha256 = sha256_str_hex(&base_content);
            let (new_content, added, budget_full) = regenerate_bounded_l1(
                "# User Profile",
                &base_content,
                &user_l1_candidates,
                MEMORY_USER_L1_MAX_CHARS,
                &tombstones,
            );
            if budget_full {
                l1_conflicts.push(MemoryDreamConflict {
                    path: "USER.md".to_owned(),
                    kind: MemoryDreamConflictKind::Duplicate,
                    existing_fact: String::new(),
                    candidate_fact: String::new(),
                    source_turn_id: None,
                    resolution: "l1_budget_full".to_owned(),
                });
            }
            if new_content != base_content {
                plans.push(CandidateFilePlan {
                    path: "USER.md".to_owned(),
                    is_l1: true,
                    base_content,
                    base_revision,
                    base_sha256,
                    new_content,
                    facts_added: added,
                    facts_moved_to_history: 0,
                    family: None,
                    family_order: 0,
                    gate: None,
                    allow_shrink: false,
                });
            }
        }

        // Regenerate bounded MEMORY.md strictly from src:user claims (<= 2,500 chars), preserving
        // all hand-written headings, prose, numbered lists, and bullets verbatim.
        let mut pending_l1: Option<PendingL1Approval> = None;
        let existing_pending_l1 = if opts.require_l1_approval {
            self.pending_l1_approval()?
        } else {
            None
        };
        let prior_pending_run_id = existing_pending_l1.as_ref().map(|p| p.run_id.clone());
        if !rules_l1_candidates.is_empty() || existing_pending_l1.is_some() {
            let (base_content, base_revision) =
                match service.read_file("MEMORY.md".to_owned(), false).await {
                    Ok(doc) => (doc.content, Some(doc.revision)),
                    Err(MemoryError::NotFound { .. }) => (String::new(), None),
                    Err(e) => return Err(e),
                };
            let base_sha256 = sha256_str_hex(&base_content);
            // If approval is required and a prior unapproved proposal is already staged:
            // - On the same MEMORY.md base SHA, build on top of its proposed content.
            // - If the user edited MEMORY.md concurrently (base SHA changed), extract the
            //   previously proposed rule bullets from its unified diff and rebase them cleanly
            //   onto the user's edited base_content so earlier dreamed rules are never lost.
            let mut combined_candidates: Vec<(String, String)> = Vec::new();
            let mut seed_content = base_content.clone();
            if let Some(ref existing) = existing_pending_l1 {
                if existing.base_sha256 == base_sha256 {
                    seed_content = existing.proposed_content.clone();
                } else {
                    for diff_line in existing.unified_diff.lines() {
                        if let Some(added_bullet) = diff_line.strip_prefix("+- ") {
                            let trimmed = added_bullet.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if let Some(rest) = trimmed.strip_prefix('[')
                                && let Some((date_part, body)) = rest.split_once("] ")
                                && date_part.len() == 10
                                && !body.trim().is_empty()
                            {
                                combined_candidates
                                    .push((date_part.to_owned(), body.trim().to_owned()));
                            } else {
                                combined_candidates.push((today.clone(), trimmed.to_owned()));
                            }
                        }
                    }
                }
            }
            combined_candidates.extend(rules_l1_candidates.iter().cloned());
            let (new_content, added, budget_full) = regenerate_bounded_l1(
                "# Global Operating Rules",
                &seed_content,
                &combined_candidates,
                MEMORY_RULES_L1_MAX_CHARS,
                &tombstones,
            );
            if budget_full {
                l1_conflicts.push(MemoryDreamConflict {
                    path: "MEMORY.md".to_owned(),
                    kind: MemoryDreamConflictKind::Duplicate,
                    existing_fact: String::new(),
                    candidate_fact: String::new(),
                    source_turn_id: None,
                    resolution: "l1_budget_full".to_owned(),
                });
            }
            if new_content != base_content {
                if opts.require_l1_approval {
                    let diff = build_simple_unified_diff("MEMORY.md", &base_content, &new_content);
                    pending_l1 = Some(PendingL1Approval {
                        run_id: run_id.clone(),
                        at: ts_str.clone(),
                        base_sha256,
                        proposed_content: new_content,
                        unified_diff: diff,
                    });
                } else {
                    plans.push(CandidateFilePlan {
                        path: "MEMORY.md".to_owned(),
                        is_l1: true,
                        base_content,
                        base_revision,
                        base_sha256,
                        new_content,
                        facts_added: added,
                        facts_moved_to_history: 0,
                        family: None,
                        family_order: 0,
                        gate: None,
                        allow_shrink: false,
                    });
                }
            }
        }

        // ---- Stage 3: GATE ----
        self.stage_tx.send_replace(Some(DreamStage::Gate));
        if self.cancel_flag.load(Ordering::SeqCst) {
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        let mut gated_plans: Vec<CandidateFilePlan> = Vec::new();
        let mut conflicts: Vec<MemoryDreamConflict> = l1_conflicts;
        conflicts.extend(family_conflicts);
        let mut skipped_paths: BTreeSet<String> = skipped_paths_pre;
        let mut facts_rejected: u32 = 0;
        let mut failed_families: BTreeSet<String> = BTreeSet::new();

        for plan in plans {
            if plan
                .family
                .as_ref()
                .is_some_and(|f| failed_families.contains(f))
            {
                skipped_paths.insert(plan.path.clone());
                continue;
            }
            // Claim-level diff gate + secret/PII + shrink + L1 budget; a page family is gated as
            // one page (its merged base against its consolidated result).
            let (gate_path, gate_base, gate_new) = match (&plan.family, &plan.gate) {
                (Some(root), Some((base, new))) => (root.as_str(), base.as_str(), new.as_str()),
                _ => (
                    plan.path.as_str(),
                    plan.base_content.as_str(),
                    plan.new_content.as_str(),
                ),
            };
            if let Err(gate_err) =
                validate_claim_level_diff_gate(gate_path, gate_base, gate_new, &tombstones)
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
                    candidate_fact: format!("{gate_err:?}"),
                    source_turn_id: None,
                    resolution: "rejected_by_claim_gate".to_owned(),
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

            gated_plans.push(plan);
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

        // Also validate pending MEMORY.md approval through the same gate and optimistic SHA check.
        if let Some(ref pending) = pending_l1 {
            let base_mem = match service.read_file("MEMORY.md".to_owned(), false).await {
                Ok(doc) => doc.content,
                Err(MemoryError::NotFound { .. }) => String::new(),
                Err(e) => return Err(e),
            };
            if sha256_str_hex(&base_mem) != pending.base_sha256 {
                skipped_paths.insert("MEMORY.md".to_owned());
                conflicts.push(MemoryDreamConflict {
                    path: "MEMORY.md".to_owned(),
                    kind: MemoryDreamConflictKind::Contradiction,
                    existing_fact: String::new(),
                    candidate_fact: String::new(),
                    source_turn_id: None,
                    resolution: "skipped_concurrent_user_edit_or_proposal_change".to_owned(),
                });
                pending_l1 = None;
            } else if let Err(gate_err) = validate_claim_level_diff_gate(
                "MEMORY.md",
                &base_mem,
                &pending.proposed_content,
                &tombstones,
            ) {
                facts_rejected = facts_rejected.saturating_add(1);
                skipped_paths.insert("MEMORY.md".to_owned());
                conflicts.push(MemoryDreamConflict {
                    path: "MEMORY.md".to_owned(),
                    kind: MemoryDreamConflictKind::UnverifiedClaim,
                    existing_fact: String::new(),
                    candidate_fact: format!("{gate_err:?}"),
                    source_turn_id: None,
                    resolution: "rejected_by_claim_gate".to_owned(),
                });
                pending_l1 = None;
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
                    facts_removed: 0,
                });
            }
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
                duplicates_pruned: 0,
                stale_entries_decayed: 0,
                deferred_contradictions,
                conflicts,
                watermarks: Vec::new(),
                bounded,
            };
            self.store_last_report(report.clone());
            return Ok(TransactionalDreamResult {
                report,
                dream_epoch: run_epoch,
                entries_consumed: entries.len(),
                pruned_episodic_shards: 0,
                pending_l1_approval: pending_l1,
                file_changes,
                cancelled: false,
                note: Some("dry_run".to_owned()),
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
                file_changes: Vec::new(),
                cancelled: false,
                note: Some("fenced_out_by_newer_epoch_or_lost_leadership".to_owned()),
            });
        }

        // Stage all gated files into `.dream/<runId>/` with manifest.json.
        let staging_dir =
            resolve_no_symlinks(&self.memory_root, &Path::new(WATERMARK_DIR).join(&run_id))?;
        let files_dir = staging_dir.join("files");
        fs::create_dir_all(&files_dir)?;

        let mut manifest_entries = Vec::with_capacity(gated_plans.len());
        for (idx, plan) in gated_plans.iter().enumerate() {
            let staged_rel = format!("files/{idx:04}-{}.md", sanitize_slug(&plan.path));
            let staged_abs = staging_dir.join(&staged_rel);
            atomic_write_bytes_no_symlinks(&staged_abs, plan.new_content.as_bytes())?;
            manifest_entries.push(StagedFileEntry {
                path: plan.path.clone(),
                staged_rel,
                base_sha256: plan.base_sha256.clone(),
                new_sha256: sha256_str_hex(&plan.new_content),
                is_l1: plan.is_l1,
                family: plan.family.clone(),
                allow_shrink: plan.allow_shrink,
            });
        }

        let mut manifest = DreamStagingManifest {
            run_id: run_id.clone(),
            epoch: run_epoch,
            state: StagingState::Staged,
            created_at: ts_str.clone(),
            entries: manifest_entries,
        };
        let manifest_path = staging_dir.join("manifest.json");
        atomic_write_bytes_no_symlinks(&manifest_path, &serde_json::to_vec_pretty(&manifest)?)?;

        if self.cancel_flag.load(Ordering::SeqCst) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Ok(cancelled_transactional_result(run_id, &ts_str, run_epoch));
        }

        // Flip manifest to Committing before mutating any live file.
        manifest.state = StagingState::Committing;
        atomic_write_bytes_no_symlinks(&manifest_path, &serde_json::to_vec_pretty(&manifest)?)?;

        let mut file_changes = Vec::new();
        let mut facts_written: u32 = 0;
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

        // Persist pending MEMORY.md approval queue if enabled and MEMORY.md was not concurrently edited.
        if let Some(ref pending) = pending_l1 {
            let _pending_guard = self.lock_pending_l1()?;
            let live_mem = match service.read_file("MEMORY.md".to_owned(), false).await {
                Ok(doc) => doc.content,
                Err(MemoryError::NotFound { .. }) => String::new(),
                Err(e) => return Err(e),
            };
            let current_pending_run_id = self.read_pending_l1_approval()?.map(|p| p.run_id);
            if sha256_str_hex(&live_mem) != pending.base_sha256
                || current_pending_run_id != prior_pending_run_id
            {
                skipped_paths.insert("MEMORY.md".to_owned());
                conflicts.push(MemoryDreamConflict {
                    path: "MEMORY.md".to_owned(),
                    kind: MemoryDreamConflictKind::Contradiction,
                    existing_fact: String::new(),
                    candidate_fact: String::new(),
                    source_turn_id: None,
                    resolution: "skipped_concurrent_user_edit".to_owned(),
                });
                pending_l1 = None;
            } else {
                ensure_dir_no_symlinks(&self.memory_root, Path::new(WATERMARK_DIR))?;
                let abs =
                    resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
                atomic_write_bytes_no_symlinks(&abs, &serde_json::to_vec_pretty(pending)?)?;
            }
        }

        manifest.state = StagingState::Committed;
        let _ =
            atomic_write_bytes_no_symlinks(&manifest_path, &serde_json::to_vec_pretty(&manifest)?);

        // Advance `.dream/cursor.json` sidecar (never mutating episodic shards).
        // Do NOT mark entries consumed if any target file they feed (topic page or L1 file) was
        // skipped in Stage 3 or Stage 4 (concurrent edit, conflict, write error, or gate refusal)
        // so their facts are preserved and retried on the next dream cycle.
        cursor.dream_epoch = run_epoch;
        cursor.last_dream_at = Some(ts_str.clone());
        cursor.completed_sessions_since_dream = 0;
        let mut consumed_count = 0usize;
        for entry in &entries {
            let any_skipped = entry_target_paths
                .get(&entry.entry_id)
                .is_some_and(|targets| targets.iter().any(|p| skipped_paths.contains(p)));
            if !any_skipped && !deferred_entry_ids.contains(&entry.entry_id) {
                cursor.consumed_entry_ids.insert(entry.entry_id.clone());
                consumed_count += 1;
            }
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
            tokio::task::spawn_blocking(move || cs.save(&c_snap))
                .await
                .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;
        }

        // Remove committed staging dir.
        let _ = fs::remove_dir_all(&staging_dir);

        // Apply episodic retention pruning (`Never | 30d | 90d`), preserving provenance stub,
        // emitting deletion tombstones into `forgotten.jsonl` + Pen 2 `sync_db`, and suppressing
        // watcher self-echo on the pruned shards.
        // Deferred entries, and entries whose target page or family was skipped, remain in their
        // shards until a later run has consumed them.
        let pruned_episodic_shards =
            if deferred_contradictions == 0 && consumed_count == entries.len() {
                service
                    .prune_expired_episodic(opts.episodic_retention, now)
                    .await?
                    .pruned_shards
            } else {
                0
            };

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
            duplicates_pruned: 0,
            stale_entries_decayed: pruned_episodic_shards,
            deferred_contradictions,
            conflicts,
            watermarks: Vec::new(),
            bounded,
        };
        self.store_last_report(report.clone());

        Ok(TransactionalDreamResult {
            report,
            dream_epoch: run_epoch,
            entries_consumed: consumed_count,
            pruned_episodic_shards,
            pending_l1_approval: pending_l1,
            file_changes,
            cancelled: false,
            note: None,
        })
    }
}
