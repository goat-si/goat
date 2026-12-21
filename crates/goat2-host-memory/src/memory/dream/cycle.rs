//! The dream cycle (`run_cycle`) and its report helpers.

use super::*;

impl MemoryDreamEngine {
    /// Executes one bounded, single-flight dreaming consolidation cycle against `service`.
    pub async fn run_cycle(
        &self,
        service: &MemoryService,
        threads: &[DreamThreadInput],
        now: DateTime<Utc>,
    ) -> Result<MemoryDreamReport, MemoryError> {
        self.run_cycle_with_config(service, threads, now, &self.config)
            .await
    }

    /// Executes one bounded, single-flight dreaming cycle with an explicit [`DreamConfig`].
    pub async fn run_cycle_with_config(
        &self,
        service: &MemoryService,
        threads: &[DreamThreadInput],
        now: DateTime<Utc>,
        config: &DreamConfig,
    ) -> Result<MemoryDreamReport, MemoryError> {
        let run_id = format!("dream-{}", Uuid::new_v4().simple());
        let ts_str = now.to_rfc3339_opts(SecondsFormat::Millis, true);

        if !service.is_enabled() {
            let report = skipped_report(run_id, &ts_str);
            self.store_last_report(report.clone());
            return Ok(report);
        }

        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(skipped_report(run_id, &ts_str));
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.running_tx.send_replace(true);
        let _guard = RunningGuard {
            flag: &self.running,
            cancel_flag: &self.cancel_flag,
            running_tx: &self.running_tx,
            stage_tx: &self.stage_tx,
            active_run_id: &self.active_run_id,
        };

        let started_wall = std::time::Instant::now();
        let wm_store = self.watermark_store();
        let wm_store_load = wm_store.clone();
        let mut watermarks = tokio::task::spawn_blocking(move || wm_store_load.load())
            .await
            .map_err(|e| {
                MemoryError::Io(std::io::Error::other(format!(
                    "dream watermark load task failed: {e}"
                )))
            })??;

        let mut threads_scanned: u32 = 0;
        let mut turns_scanned: u32 = 0;
        let mut bytes_scanned: usize = 0;
        let mut facts_extracted: u32 = 0;
        let mut facts_committed_budget: usize = 0;
        let mut facts_verified: u32 = 0;
        let mut facts_rejected_unverified: u32 = 0;
        let mut facts_written: u32 = 0;
        let mut duplicates_pruned: u32 = 0;
        let mut stale_entries_decayed: u32 = 0;
        let mut deferred_contradictions: u32 = 0;
        let mut contradiction_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        let mut conflicts: Vec<MemoryDreamConflict> = Vec::new();
        let mut bounded = false;
        let mut watermarks_dirty = false;

        let mut file_cache: BTreeMap<String, CachedTargetFile> = BTreeMap::new();
        let today_date = now.format("%Y-%m-%d").to_string();

        for thread in threads {
            if thread.source_kind != TurnOriginKind::HumanDirect {
                continue;
            }
            let last_seq = watermarks
                .get(&thread.thread_id)
                .map_or(0, |w| w.last_processed_seq);

            let mut unprocessed: Vec<&DreamTurn> =
                thread.turns.iter().filter(|t| t.seq > last_seq).collect();
            if unprocessed.is_empty() {
                continue;
            }
            unprocessed.sort_by_key(|t| t.seq);

            if (threads_scanned as usize) >= config.max_threads_per_run
                || (turns_scanned as usize) >= config.max_turns_per_run
                || facts_committed_budget >= config.max_facts_per_run
                || bytes_scanned >= config.max_bytes_per_run
            {
                bounded = true;
                break;
            }

            let mut selected_turns: Vec<DreamTurn> = Vec::new();
            for turn in &unprocessed {
                let turn_bytes = turn.text.len();
                if (turns_scanned as usize) + selected_turns.len() >= config.max_turns_per_run {
                    bounded = true;
                    break;
                }
                if bytes_scanned.saturating_add(turn_bytes) > config.max_bytes_per_run {
                    // Always admit at least one oversized turn (clipped safely on UTF-8 boundary)
                    // so a single >max_bytes_per_run turn can never stall a thread permanently.
                    if selected_turns.is_empty() && bytes_scanned == 0 {
                        let mut clipped_turn = (*turn).clone();
                        clipped_turn.text = clip_bytes_utf8(&turn.text, config.max_bytes_per_run);
                        bytes_scanned = config.max_bytes_per_run;
                        selected_turns.push(clipped_turn);
                    }
                    bounded = true;
                    break;
                }
                bytes_scanned = bytes_scanned.saturating_add(turn_bytes);
                selected_turns.push((*turn).clone());
            }

            if selected_turns.is_empty() {
                continue;
            }

            threads_scanned = threads_scanned.saturating_add(1);
            turns_scanned = turns_scanned
                .saturating_add(u32::try_from(selected_turns.len()).unwrap_or(u32::MAX));

            let clean_turns: Vec<DreamTurn> = selected_turns
                .iter()
                .filter_map(|turn| {
                    let text = strip_orchestration_boilerplate(&turn.text);
                    if is_mostly_boilerplate(&turn.text, &text) {
                        return None;
                    }
                    let mut clean = turn.clone();
                    clean.text = text;
                    Some(clean)
                })
                .collect();
            let selected_refs: Vec<&DreamTurn> = clean_turns.iter().collect();
            let mut clean_thread = thread.clone();
            clean_thread.turns = clean_turns.clone();
            let remaining_facts = config
                .max_facts_per_run
                .saturating_sub(facts_committed_budget);
            let extract_limit = remaining_facts
                .saturating_add(1)
                .max(selected_turns.len().saturating_mul(8));
            let candidates = if selected_refs.is_empty() {
                Vec::new()
            } else {
                self.extractor
                    .extract(&clean_thread, &selected_refs, extract_limit)
            };

            let mut thread_verified_delta: u32 = 0;
            let mut dropped_min_seq: Option<u64> = None;
            let mut deferred_min_seq: Option<u64> = None;
            let mut committed_seqs: BTreeSet<u64> = BTreeSet::new();

            for mut candidate in candidates {
                let Some(target_path) = target_path_for_candidate(&candidate) else {
                    // An unbound project fact cannot be saved as a user-wide rule.
                    continue;
                };
                let normalized_candidate_text = neutralize_memory_tags(candidate.text.trim());

                // Pre-check exact duplicates against already-stored facts before consuming the
                // per-run write cap so re-scanning a previously capped turn makes forward
                // progress on remaining facts instead of looping on duplicates.
                let cached =
                    match load_or_fetch_target_file(service, &mut file_cache, &target_path).await {
                        Ok(c) => c,
                        Err(err) if is_fatal_store_error(&err) => return Err(err),
                        Err(err) => {
                            conflicts.push(MemoryDreamConflict {
                                path: target_path,
                                kind: MemoryDreamConflictKind::UnverifiedClaim,
                                existing_fact: String::new(),
                                candidate_fact: safe_conflict_candidate_text(
                                    &normalized_candidate_text,
                                ),
                                source_turn_id: Some(candidate.source_turn_id.clone()),
                                resolution: format!("skipped_read_error:{err}"),
                            });
                            continue;
                        }
                    };

                if matches!(
                    classify_against_existing(&candidate, &cached.bullets),
                    ConflictCheck::Duplicate
                ) {
                    duplicates_pruned = duplicates_pruned.saturating_add(1);
                    continue;
                }

                // Enforce the per-run cap against facts that actually commit writes (or would
                // write in dry-run), so rejected/conflicting unwritten candidates at the start of
                // a turn can never freeze a thread's watermark permanently.
                if facts_committed_budget >= config.max_facts_per_run {
                    bounded = true;
                    dropped_min_seq = Some(
                        dropped_min_seq
                            .map_or(candidate.source_seq, |prev| prev.min(candidate.source_seq)),
                    );
                    continue;
                }

                facts_extracted = facts_extracted.saturating_add(1);

                if let Err(reason) = (if candidate.thread_id == thread.thread_id {
                    Ok(())
                } else {
                    Err(VerificationFailure::MissingSourceTurn)
                })
                .and_then(|()| {
                    verify_pattern_support(&candidate, threads, config.min_grounding_ratio)
                })
                .and_then(|()| {
                    verify_candidate_against_turns(
                        &candidate,
                        &selected_refs,
                        config.min_grounding_ratio,
                    )
                }) {
                    facts_rejected_unverified = facts_rejected_unverified.saturating_add(1);
                    let safe_candidate_fact = match reason {
                        VerificationFailure::ContainsSecret { .. } => {
                            "[redacted: secret refused]".to_owned()
                        }
                        _ => safe_conflict_candidate_text(&normalized_candidate_text),
                    };
                    conflicts.push(MemoryDreamConflict {
                        path: target_path,
                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                        existing_fact: String::new(),
                        candidate_fact: safe_candidate_fact,
                        source_turn_id: Some(candidate.source_turn_id.clone()),
                        resolution: "rejected_unverified".to_owned(),
                    });
                    continue;
                }

                candidate.text = normalized_candidate_text;
                if candidate.subject.trim().is_empty() {
                    candidate.subject = extract_subject(&candidate.text);
                }
                facts_verified = facts_verified.saturating_add(1);
                thread_verified_delta = thread_verified_delta.saturating_add(1);

                match classify_against_existing(&candidate, &cached.bullets) {
                    ConflictCheck::Duplicate => {
                        duplicates_pruned = duplicates_pruned.saturating_add(1);
                    }
                    ConflictCheck::Contradiction { existing_idx } => {
                        let existing_fact = cached.bullets[existing_idx].clean_text.clone();
                        let existing_dream_owned = cached.bullets[existing_idx].owned_by_dream;
                        if candidate.is_correction && existing_dream_owned {
                            let cap = contradiction_counts
                                .entry(target_path.clone())
                                .or_insert_with(|| {
                                    (contradiction_limit(count_live_bullets(&cached.content)), 0)
                                });
                            if cap.1 >= cap.0 {
                                deferred_contradictions = deferred_contradictions.saturating_add(1);
                                deferred_min_seq =
                                    Some(deferred_min_seq.map_or(candidate.source_seq, |old| {
                                        old.min(candidate.source_seq)
                                    }));
                                continue;
                            }
                            let write_res = if config.dry_run {
                                Ok(false)
                            } else {
                                apply_supersede(
                                    service,
                                    cached,
                                    existing_idx,
                                    &candidate,
                                    &today_date,
                                )
                                .await
                            };
                            match write_res {
                                Ok(written) => {
                                    if written || config.dry_run {
                                        cap.1 += 1;
                                    }
                                    conflicts.push(MemoryDreamConflict {
                                        path: target_path.clone(),
                                        kind: MemoryDreamConflictKind::Superseded,
                                        existing_fact,
                                        candidate_fact: candidate.text.clone(),
                                        source_turn_id: Some(candidate.source_turn_id.clone()),
                                        resolution: "superseded_by_newer_verified".to_owned(),
                                    });
                                    if written {
                                        facts_written = facts_written.saturating_add(1);
                                        facts_committed_budget =
                                            facts_committed_budget.saturating_add(1);
                                        committed_seqs.insert(candidate.source_seq);
                                    } else if config.dry_run {
                                        facts_committed_budget =
                                            facts_committed_budget.saturating_add(1);
                                        committed_seqs.insert(candidate.source_seq);
                                    }
                                }
                                Err(err) if is_fatal_store_error(&err) => return Err(err),
                                Err(err) => {
                                    conflicts.push(MemoryDreamConflict {
                                        path: target_path.clone(),
                                        kind: MemoryDreamConflictKind::Contradiction,
                                        existing_fact,
                                        candidate_fact: candidate.text.clone(),
                                        source_turn_id: Some(candidate.source_turn_id.clone()),
                                        resolution: format!("skipped_write_error:{err}"),
                                    });
                                }
                            }
                        } else {
                            let resolution = if candidate.is_correction && !existing_dream_owned {
                                "kept_existing_user_owned_flagged"
                            } else {
                                "kept_existing_flagged"
                            };
                            conflicts.push(MemoryDreamConflict {
                                path: target_path,
                                kind: MemoryDreamConflictKind::Contradiction,
                                existing_fact,
                                candidate_fact: candidate.text.clone(),
                                source_turn_id: Some(candidate.source_turn_id.clone()),
                                resolution: resolution.to_owned(),
                            });
                        }
                    }
                    ConflictCheck::None => {
                        if config.dry_run {
                            facts_committed_budget = facts_committed_budget.saturating_add(1);
                            committed_seqs.insert(candidate.source_seq);
                        } else {
                            match apply_new_fact(service, cached, &candidate, &today_date).await {
                                Ok(true) => {
                                    facts_written = facts_written.saturating_add(1);
                                    facts_committed_budget =
                                        facts_committed_budget.saturating_add(1);
                                    committed_seqs.insert(candidate.source_seq);
                                }
                                Ok(false) => {}
                                Err(err) if is_fatal_store_error(&err) => return Err(err),
                                Err(err) => {
                                    conflicts.push(MemoryDreamConflict {
                                        path: target_path,
                                        kind: MemoryDreamConflictKind::UnverifiedClaim,
                                        existing_fact: String::new(),
                                        candidate_fact: candidate.text.clone(),
                                        source_turn_id: Some(candidate.source_turn_id.clone()),
                                        resolution: format!("skipped_write_error:{err}"),
                                    });
                                }
                            }
                        }
                    }
                }
            }

            let max_selected_seq = selected_turns
                .iter()
                .map(|t| t.seq)
                .max()
                .unwrap_or(last_seq);
            let highest_seq = if let Some(drop_seq) = dropped_min_seq {
                let held = drop_seq.saturating_sub(1).max(last_seq);
                if held == last_seq && !committed_seqs.contains(&drop_seq) {
                    // Forward-progress guard: if holding at drop_seq - 1 would not advance past
                    // last_seq and nothing from drop_seq committed, advance past drop_seq.
                    drop_seq
                } else {
                    held
                }
            } else {
                max_selected_seq
            };
            let highest_seq = deferred_min_seq.map_or(highest_seq, |seq| {
                highest_seq.min(seq.saturating_sub(1).max(last_seq))
            });
            let entry = watermarks
                .entry(thread.thread_id.clone())
                .or_insert_with(|| MemoryDreamWatermark {
                    thread_id: thread.thread_id.clone(),
                    last_processed_seq: 0,
                    last_processed_at: ts_str.clone(),
                    verified_fact_count: 0,
                });
            entry.last_processed_seq = entry.last_processed_seq.max(highest_seq);
            entry.last_processed_at = ts_str.clone();
            entry.verified_fact_count = entry
                .verified_fact_count
                .saturating_add(thread_verified_delta);
            watermarks_dirty = true;
        }

        let maint = prune_and_decay_memory_files(service, config, now).await?;
        duplicates_pruned = duplicates_pruned.saturating_add(maint.duplicates_pruned);
        stale_entries_decayed = stale_entries_decayed.saturating_add(maint.stale_entries_decayed);
        if maint.bounded {
            bounded = true;
        }

        if !config.dry_run && watermarks_dirty {
            let wm_store_save = wm_store.clone();
            let wm_snapshot = watermarks.clone();
            tokio::task::spawn_blocking(move || wm_store_save.save(&wm_snapshot))
                .await
                .map_err(|e| {
                    MemoryError::Io(std::io::Error::other(format!(
                        "dream watermark save task failed: {e}"
                    )))
                })??;
        }

        let finished_now = now
            + chrono::Duration::from_std(started_wall.elapsed())
                .unwrap_or(chrono::Duration::zero());
        let finished_str = format_rfc3339(finished_now);

        let report = MemoryDreamReport {
            run_id,
            status: MemoryDreamStatus::Completed,
            started_at: ts_str,
            finished_at: finished_str,
            threads_scanned,
            turns_scanned,
            facts_extracted,
            facts_verified,
            facts_rejected_unverified,
            facts_written,
            duplicates_pruned,
            stale_entries_decayed,
            deferred_contradictions,
            conflicts,
            watermarks: watermarks.into_values().collect(),
            bounded,
            executed_tier: Some("deterministic".to_owned()),
            resolved_model: None,
            fallback_reason: None,
            agent_turns: None,
            duration_ms: Some(
                u64::try_from(started_wall.elapsed().as_millis()).unwrap_or(u64::MAX),
            ),
            usage_summary: None,
        };
        self.store_last_report(report.clone());
        Ok(report)
    }

    pub(super) fn store_last_report(&self, report: MemoryDreamReport) {
        *self.last_report.lock().unwrap_or_else(|p| p.into_inner()) = Some(report);
    }
}

pub(super) fn format_rfc3339(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(super) fn skipped_report(run_id: String, ts: &str) -> MemoryDreamReport {
    MemoryDreamReport {
        run_id,
        status: MemoryDreamStatus::Skipped,
        started_at: ts.to_owned(),
        finished_at: ts.to_owned(),
        threads_scanned: 0,
        turns_scanned: 0,
        facts_extracted: 0,
        facts_verified: 0,
        facts_rejected_unverified: 0,
        facts_written: 0,
        duplicates_pruned: 0,
        stale_entries_decayed: 0,
        deferred_contradictions: 0,
        conflicts: Vec::new(),
        watermarks: Vec::new(),
        bounded: false,
        executed_tier: None,
        resolved_model: None,
        fallback_reason: None,
        agent_turns: None,
        duration_ms: None,
        usage_summary: None,
    }
}

pub(super) fn failed_report(run_id: String, ts: &str) -> MemoryDreamReport {
    MemoryDreamReport {
        run_id,
        status: MemoryDreamStatus::Failed,
        started_at: ts.to_owned(),
        finished_at: ts.to_owned(),
        threads_scanned: 0,
        turns_scanned: 0,
        facts_extracted: 0,
        facts_verified: 0,
        facts_rejected_unverified: 0,
        facts_written: 0,
        duplicates_pruned: 0,
        stale_entries_decayed: 0,
        deferred_contradictions: 0,
        conflicts: Vec::new(),
        watermarks: Vec::new(),
        bounded: false,
        executed_tier: None,
        resolved_model: None,
        fallback_reason: None,
        agent_turns: None,
        duration_ms: None,
        usage_summary: None,
    }
}

pub(super) fn is_fatal_store_error(err: &MemoryError) -> bool {
    matches!(
        err,
        MemoryError::Io(_) | MemoryError::Sqlite(_) | MemoryError::SymlinkRefused { .. }
    )
}

pub(super) fn clip_bytes_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

pub(super) fn safe_conflict_candidate_text(text: &str) -> String {
    if scan_for_secrets(text).is_err() {
        "[redacted: secret refused]".to_owned()
    } else {
        text.to_owned()
    }
}
