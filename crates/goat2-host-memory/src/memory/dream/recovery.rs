//! Incomplete-dream recovery and pending L1 approvals.

use super::*;

/// Maximum age (in days) for an unapproved `.dream/pending_l1_approval.json` proposal before it
/// is automatically expired so stuck proposals can never wedge future dream runs indefinitely.
pub const PENDING_L1_MAX_AGE_DAYS: i64 = 7;

impl MemoryDreamEngine {
    /// Recovers any incomplete `.dream/<runId>/` transactional staging directories left behind
    /// by a crash on boot:
    /// - `staged`: rolls back cleanly by deleting `.dream/<runId>/`.
    /// - `committing`: rolls forward remaining staged files whose on-disk SHA-256 still matches
    ///   `base_sha256` (topic pages first, L1 last), then cleans up `.dream/<runId>/`.
    /// - `committed`: removes the leftover staging directory.
    pub async fn recover_incomplete_dreams(
        &self,
        service: &MemoryService,
    ) -> Result<DreamRecoverySummary, MemoryError> {
        // Atomically acquire `self.running` so recovery cannot race with a live dream run
        // materializing a `Staged` directory (or with another concurrent recovery pass).
        if !self.claim_slot(None) {
            return Ok(DreamRecoverySummary::default());
        }
        let _guard = RunningGuard(self);
        let summary = self.recover_incomplete_dreams_inner(service).await?;
        let now = Utc::now();
        self.expire_stale_pending_l1_approvals_at(service, now)
            .await?;
        if service.is_enabled()
            && !service.dream_require_l1_approval()
            && let Err(err) = self
                .drain_pending_l1_for_auto_apply(service, now, true)
                .await
        {
            tracing::warn!(%err, "failed to auto-apply clean pending L1 approvals on boot");
        }
        Ok(summary)
    }

    pub(super) async fn recover_incomplete_dreams_inner(
        &self,
        service: &MemoryService,
    ) -> Result<DreamRecoverySummary, MemoryError> {
        let root = self.memory_root.clone();
        let dream_dir = resolve_no_symlinks(&root, Path::new(WATERMARK_DIR))?;
        if !dream_dir.exists() {
            return Ok(DreamRecoverySummary::default());
        }

        let mut summary = DreamRecoverySummary::default();
        let mut run_dirs = Vec::new();
        for entry in fs::read_dir(&dream_dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("dream-") {
                    run_dirs.push((name, entry.path()));
                }
            }
        }
        run_dirs.sort_by(|a, b| a.0.cmp(&b.0));

        for (name, dir_path) in run_dirs {
            let manifest: Option<DreamStagingManifest> =
                resolve_no_symlinks(&dir_path, Path::new("manifest.json"))
                    .ok()
                    .and_then(|manifest_path| fs::read_to_string(&manifest_path).ok())
                    .and_then(|raw| serde_json::from_str(&raw).ok());

            let Some(mut manifest) = manifest else {
                let _ = fs::remove_dir_all(&dir_path);
                summary.rolled_back_runs.push(name);
                continue;
            };

            match manifest.state {
                StagingState::Staged => {
                    let _ = fs::remove_dir_all(&dir_path);
                    summary.rolled_back_runs.push(manifest.run_id);
                }
                StagingState::Committing => {
                    // Enforce dependency order while keeping every page family contiguous:
                    // receiving topic pages first, retiring parts after, L1 last.
                    manifest.entries.sort_by(|a, b| {
                        let a_fam = a.family.as_deref().unwrap_or(&a.path);
                        let b_fam = b.family.as_deref().unwrap_or(&b.path);
                        (a.is_l1, a_fam, a.retire, &a.path)
                            .cmp(&(b.is_l1, b_fam, b.retire, &b.path))
                    });
                    // Track failed paths, rolled-forward diffs for crash-durable run publication,
                    // and whether any transient I/O or unresolved group requires retaining the
                    // manifest.
                    let mut failed_paths: BTreeSet<String> = BTreeSet::new();
                    let mut transient_io_failure = false;
                    let mut unresolved_groups = false;
                    let mut recovered_diffs: Vec<goat2_contracts::MemoryHistoryRunFileDiff> =
                        Vec::new();
                    let mut i = 0;
                    while i < manifest.entries.len() {
                        let end = match &manifest.entries[i].family {
                            Some(root) => {
                                i + manifest.entries[i..]
                                    .iter()
                                    .take_while(|e| e.family.as_ref() == Some(root))
                                    .count()
                            }
                            None => i + 1,
                        };
                        let group = &manifest.entries[i..end];
                        i = end;

                        let needs_archive_proof = group.iter().any(|e| {
                            !e.archive_deps.is_empty() || !e.archived_demoted_keys.is_empty()
                        });
                        if needs_archive_proof {
                            let dep_failed = group.iter().any(|e| {
                                e.archive_deps.iter().any(|dep| failed_paths.contains(dep))
                            });
                            if dep_failed {
                                unresolved_groups = true;
                                for entry in group {
                                    failed_paths.insert(entry.path.clone());
                                }
                                continue;
                            }
                            let on_disk_archived =
                                collect_archived_demoted_keys_from_disk(&self.memory_root);
                            let missing_proof = group
                                .iter()
                                .any(|e| !e.archived_demoted_keys.is_subset(&on_disk_archived));
                            if missing_proof {
                                unresolved_groups = true;
                                for entry in group {
                                    failed_paths.insert(entry.path.clone());
                                }
                                continue;
                            }
                        }

                        // Whole-group validation BEFORE applying any write in the group: a missing
                        // or invalid staged member aborts the entire group so no partial prefix
                        // lands on disk.
                        let mut writes = Vec::with_capacity(group.len());
                        let mut staged_meta: Vec<(String, String, Option<String>, Option<String>)> =
                            Vec::with_capacity(group.len());
                        let mut group_invalid = false;
                        let tombstones = read_tombstones(&self.memory_root).unwrap_or_default();
                        let on_disk_archived =
                            collect_archived_demoted_keys_from_disk(&self.memory_root);
                        let anti_wipeout = AntiWipeoutGuard::default();
                        for entry in group {
                            if entry.retire {
                                let is_part = goat2_memory::parts::parse_member_path(&entry.path)
                                    .is_some_and(|m| {
                                        matches!(
                                            m.member,
                                            goat2_memory::parts::FamilyMember::Part(_)
                                        )
                                    });
                                if !is_part {
                                    group_invalid = true;
                                    break;
                                }
                            }
                            let staged_abs = match resolve_no_symlinks(
                                &dir_path,
                                Path::new(&entry.staged_rel),
                            ) {
                                Ok(p) => p,
                                Err(MemoryError::Io(_)) => {
                                    transient_io_failure = true;
                                    group_invalid = true;
                                    break;
                                }
                                Err(_) => {
                                    group_invalid = true;
                                    break;
                                }
                            };
                            let staged_content = match fs::read_to_string(&staged_abs) {
                                Ok(s) => s,
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                    group_invalid = true;
                                    break;
                                }
                                Err(_) => {
                                    transient_io_failure = true;
                                    group_invalid = true;
                                    break;
                                }
                            };
                            let expected_staged_sha = if entry.retire {
                                sha256_str_hex("")
                            } else {
                                sha256_str_hex(&staged_content)
                            };
                            if expected_staged_sha != entry.new_sha256 {
                                group_invalid = true;
                                break;
                            }
                            let (live_content, live_rev) =
                                match service.read_file(entry.path.clone(), false).await {
                                    Ok(doc) => (doc.content, Some(doc.revision)),
                                    Err(MemoryError::NotFound { .. }) => (String::new(), None),
                                    Err(_) => {
                                        transient_io_failure = true;
                                        group_invalid = true;
                                        break;
                                    }
                                };
                            let live_sha = sha256_str_hex(&live_content);
                            if live_sha != entry.new_sha256 {
                                if !entry.retire
                                    && MemoryTrustGate::validate_edit(
                                        &entry.path,
                                        &live_content,
                                        &staged_content,
                                        TrustGateMode::Universal,
                                    )
                                    .is_err()
                                {
                                    group_invalid = true;
                                    break;
                                }
                                // Enforce atomic pin preservation across ALL entries (including
                                // family members!).
                                if validate_pinned_items_preserved(
                                    &entry.path,
                                    &live_content,
                                    if entry.retire { "" } else { &staged_content },
                                    &tombstones,
                                    None,
                                )
                                .is_err()
                                {
                                    group_invalid = true;
                                    break;
                                }
                                if entry.family.is_none()
                                    && !entry.retire
                                    && anti_wipeout
                                        .check_single_file(
                                            &entry.path,
                                            &live_content,
                                            &staged_content,
                                            &tombstones,
                                            &on_disk_archived,
                                            CleanupGateOptions::default(),
                                        )
                                        .is_err()
                                {
                                    group_invalid = true;
                                    break;
                                }
                                if entry.is_l1
                                    && validate_claim_level_diff_gate_with_archive(
                                        &entry.path,
                                        &live_content,
                                        &staged_content,
                                        &tombstones,
                                        &on_disk_archived,
                                    )
                                    .is_err()
                                {
                                    group_invalid = true;
                                    break;
                                }
                            }
                            let staged_before_content = match &entry.before_rel {
                                Some(rel) => {
                                    let before_abs =
                                        match resolve_no_symlinks(&dir_path, Path::new(rel)) {
                                            Ok(p) => p,
                                            Err(MemoryError::Io(_)) => {
                                                transient_io_failure = true;
                                                group_invalid = true;
                                                break;
                                            }
                                            Err(_) => {
                                                group_invalid = true;
                                                break;
                                            }
                                        };
                                    match fs::read_to_string(&before_abs) {
                                        Ok(s) => Some(s),
                                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                            group_invalid = true;
                                            break;
                                        }
                                        Err(_) => {
                                            transient_io_failure = true;
                                            group_invalid = true;
                                            break;
                                        }
                                    }
                                }
                                None => None,
                            };
                            staged_meta.push((
                                live_content,
                                staged_content.clone(),
                                live_rev,
                                staged_before_content,
                            ));
                            writes.push(FamilyWrite {
                                req: EditRequest {
                                    path: entry.path.clone(),
                                    content: staged_content,
                                    base_revision: None,
                                    require_base_if_exists: false,
                                    allow_shrink: entry.allow_shrink || entry.is_l1,
                                    actor: DREAM_ACTOR.to_owned(),
                                    source: Some(format!("dream-recovery:{}", manifest.run_id)),
                                },
                                base_sha256: entry.base_sha256.clone(),
                                new_sha256: entry.new_sha256.clone(),
                                archive_entries: entry.archive_entries.clone(),
                                retire: entry.retire,
                            });
                        }
                        if group_invalid {
                            unresolved_groups = true;
                            for entry in group {
                                failed_paths.insert(entry.path.clone());
                            }
                            continue;
                        }
                        if !writes.is_empty() {
                            match service
                                .write_family_v2(writes, dream_commit_write_options())
                                .await
                            {
                                Ok(outcomes) => {
                                    if outcomes.len() < group.len() {
                                        unresolved_groups = true;
                                        for entry in &group[outcomes.len()..] {
                                            failed_paths.insert(entry.path.clone());
                                        }
                                    }
                                    for (
                                        (entry, outcome),
                                        (before, after, before_rev, staged_before),
                                    ) in group.iter().zip(outcomes).zip(staged_meta)
                                    {
                                        match outcome {
                                            Ok(FamilyWriteOutcome::Written(res)) => {
                                                let computed =
                                                    goat2_memory::history::compute_unified_diff(
                                                        &entry.path,
                                                        &before,
                                                        &after,
                                                    );
                                                recovered_diffs.push(
                                                    goat2_contracts::MemoryHistoryRunFileDiff {
                                                        page_id: goat2_memory::io::resolve_page_id(
                                                            &entry.path,
                                                            &after,
                                                            Some(&before),
                                                        ),
                                                        path: entry.path.clone(),
                                                        before_revision: before_rev,
                                                        after_revision: Some(res.revision),
                                                        unified_diff: computed.unified_diff,
                                                        facts_added: computed.facts_added,
                                                        facts_moved_to_history: computed
                                                            .facts_moved_to_history,
                                                        facts_removed: computed.facts_removed,
                                                    },
                                                );
                                            }
                                            Ok(FamilyWriteOutcome::Retired {
                                                page_id,
                                                before_revision,
                                                unified_diff,
                                                facts_removed,
                                            }) => {
                                                recovered_diffs.push(
                                                    goat2_contracts::MemoryHistoryRunFileDiff {
                                                        page_id,
                                                        path: entry.path.clone(),
                                                        before_revision: Some(before_revision),
                                                        after_revision: None,
                                                        unified_diff,
                                                        facts_added: 0,
                                                        facts_moved_to_history: 0,
                                                        facts_removed,
                                                    },
                                                );
                                            }
                                            Ok(FamilyWriteOutcome::AlreadyWritten) => {
                                                // Reconstruct the revertible diff even when the
                                                // crash happened after this write/retirement had
                                                // already landed on disk (`AlreadyWritten`).
                                                let was_new_file =
                                                    entry.base_sha256 == sha256_str_hex("");
                                                if staged_before.is_some() || was_new_file {
                                                    let before_str =
                                                        staged_before.as_deref().unwrap_or("");
                                                    let after_str = if entry.retire {
                                                        ""
                                                    } else {
                                                        after.as_str()
                                                    };
                                                    let computed =
                                                        goat2_memory::history::compute_unified_diff(
                                                            &entry.path,
                                                            before_str,
                                                            after_str,
                                                        );
                                                    let page_id = if entry.retire {
                                                        goat2_memory::io::resolve_page_id(
                                                            &entry.path,
                                                            before_str,
                                                            None,
                                                        )
                                                    } else {
                                                        goat2_memory::io::resolve_page_id(
                                                            &entry.path,
                                                            after_str,
                                                            (!before_str.is_empty())
                                                                .then_some(before_str),
                                                        )
                                                    };
                                                    recovered_diffs.push(
                                                        goat2_contracts::MemoryHistoryRunFileDiff {
                                                            page_id,
                                                            path: entry.path.clone(),
                                                            before_revision: entry
                                                                .base_revision
                                                                .clone(),
                                                            after_revision: if entry.retire {
                                                                None
                                                            } else {
                                                                before_rev
                                                            },
                                                            unified_diff: computed.unified_diff,
                                                            facts_added: computed.facts_added,
                                                            facts_moved_to_history: computed
                                                                .facts_moved_to_history,
                                                            facts_removed: computed.facts_removed,
                                                        },
                                                    );
                                                }
                                            }
                                            Err(err) => {
                                                unresolved_groups = true;
                                                if is_fatal_store_error(&err) {
                                                    transient_io_failure = true;
                                                }
                                                failed_paths.insert(entry.path.clone());
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    unresolved_groups = true;
                                    if is_fatal_store_error(&err) {
                                        transient_io_failure = true;
                                    }
                                    for entry in group {
                                        failed_paths.insert(entry.path.clone());
                                    }
                                }
                            }
                        }
                    }

                    // Idempotently publish a revertible Dreaming run in `.history/runs.jsonl` ONLY
                    // once no transient I/O failures or unresolved groups remain, so a partial
                    // recovery pass never publishes an incomplete run or discards an unresolved
                    // manifest.
                    if !transient_io_failure && !unresolved_groups && !recovered_diffs.is_empty() {
                        let already_recorded =
                            goat2_memory::history::read_history_runs(&self.memory_root)
                                .unwrap_or_default()
                                .iter()
                                .any(|r| r.run_id == manifest.run_id);
                        if !already_recorded {
                            let added: u32 = recovered_diffs.iter().map(|d| d.facts_added).sum();
                            let moved: u32 = recovered_diffs
                                .iter()
                                .map(|d| d.facts_moved_to_history)
                                .sum();
                            let removed: u32 =
                                recovered_diffs.iter().map(|d| d.facts_removed).sum();
                            let run_summary = format!(
                                "Recovered Dreaming · +{added} facts added, {moved} moved to History, {removed} removed · {} files",
                                recovered_diffs.len()
                            );
                            let run_record = goat2_contracts::MemoryHistoryRun {
                                run_id: manifest.run_id.clone(),
                                kind: MemoryHistoryRunKind::Dreaming,
                                at: manifest.created_at.clone(),
                                actor: DREAM_ACTOR.to_owned(),
                                device_id: service
                                    .device_id()
                                    .await
                                    .unwrap_or_else(|_| "local".to_owned()),
                                summary: run_summary,
                                revertible: true,
                                reverted_by: None,
                                files: recovered_diffs,
                            };
                            if let Err(err) = service.append_history_run(run_record).await {
                                tracing::warn!(
                                    run_id = %manifest.run_id,
                                    %err,
                                    "failed to publish recovered dreaming history run; retaining manifest for retry"
                                );
                                transient_io_failure = true;
                            }
                        }
                    }

                    if !transient_io_failure && !unresolved_groups {
                        let _ = fs::remove_dir_all(&dir_path);
                        summary.rolled_forward_runs.push(manifest.run_id);
                    }
                }
                StagingState::Committed => {
                    let _ = fs::remove_dir_all(&dir_path);
                    summary.cleaned_runs.push(manifest.run_id);
                }
            }
        }

        Ok(summary)
    }

    /// Synchronously expires any staged `.dream/pending_l1_approval.json` items whose
    /// `base_sha256` no longer matches the current on-disk SHA-256 of their target L1 file
    /// (`MEMORY.md` or `USER.md`) OR whose RFC3339 `at` timestamp is older than
    /// [`PENDING_L1_MAX_AGE_DAYS`] days.
    ///
    /// Preserves still-fresh items and the `cleanupMigration` envelope flag; removes the file
    /// completely when no fresh items remain. Called at startup outside a runtime, so it never waits:
    /// when an approve, dismiss or commit holds the proposal lock it skips (`Ok(Vec::new())`).
    pub fn expire_stale_pending_l1_approvals_sync(&self) -> Result<Vec<String>, MemoryError> {
        let Ok(_guard) = self.pending_l1_lock.try_lock() else {
            return Ok(Vec::new());
        };
        self.expire_stale_pending_l1_locked_at(Utc::now())
    }

    /// Expires stale items relative to `now`; the caller holds `pending_l1_lock`.
    fn expire_stale_pending_l1_locked_at(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, MemoryError> {
        let (items, cleanup_migration) = self.read_pending_l1_envelope()?;
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let max_age = chrono::Duration::days(PENDING_L1_MAX_AGE_DAYS);
        let mut surviving = Vec::with_capacity(items.len());
        let mut expired = Vec::new();
        for item in items {
            let target_path = item.path.as_deref().unwrap_or("MEMORY.md");
            if !matches!(target_path, "MEMORY.md" | "USER.md") {
                expired.push(format!("{target_path}@{}", item.run_id));
                continue;
            }
            let age_expired = DateTime::parse_from_rfc3339(&item.at)
                .is_ok_and(|at| now.signed_duration_since(at.with_timezone(&Utc)) > max_age);
            if age_expired {
                expired.push(format!("{target_path}@{} (age>7d)", item.run_id));
                continue;
            }
            let abs = resolve_no_symlinks(&self.memory_root, Path::new(target_path))?;
            let current_content = match fs::read_to_string(&abs) {
                Ok(text) => text,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(e) => return Err(MemoryError::Io(e)),
            };
            let current_sha = sha256_str_hex(&current_content);
            if current_sha != item.base_sha256 {
                expired.push(format!("{target_path}@{}", item.run_id));
            } else {
                surviving.push(item);
            }
        }
        if !expired.is_empty() {
            self.write_pending_l1_approvals(&surviving, cleanup_migration)?;
            tracing::info!(
                expired = ?expired,
                remaining = surviving.len(),
                "auto-expired stale pending L1 dreaming approval(s)"
            );
        }
        Ok(expired)
    }

    /// Like [`Self::expire_stale_pending_l1_approvals_sync`], but waits for a busy proposal lock, and
    /// marks `MemoryService` status dirty when any stale approval was cleared.
    pub async fn expire_stale_pending_l1_approvals(
        &self,
        service: &MemoryService,
    ) -> Result<Vec<String>, MemoryError> {
        self.expire_stale_pending_l1_approvals_at(service, Utc::now())
            .await
    }

    /// Expires stale pending L1 approvals relative to an explicit `now` timestamp.
    pub async fn expire_stale_pending_l1_approvals_at(
        &self,
        service: &MemoryService,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, MemoryError> {
        let expired = {
            let _guard = self.lock_pending_l1().await;
            self.expire_stale_pending_l1_locked_at(now)?
        };
        if !expired.is_empty() {
            service.mark_status_dirty();
        }
        Ok(expired)
    }

    /// Auto-applies clean pending L1 approvals on Home when `require_l1_approval == false`.
    ///
    /// Safety invariants:
    /// - Home-leader only (`leader_status().await.is_leader`), checked again right before each
    ///   write; followers never auto-apply and a leader that lost Home keeps what is left. As in the
    ///   dream commit, leadership is a snapshot: a write already handed to the store still lands when
    ///   Home moves meanwhile, checked against its base hash and synced like any other edit.
    /// - Waits for an active dream run to free the slot when `!already_holds_slot`, and then
    ///   expires against the later of `now` and the clock.
    /// - Acquires `service.try_send_fence_read()` and re-checks `service.is_enabled()` and
    ///   `!service.dream_require_l1_approval()` while holding `pending_l1_lock`.
    /// - Expires stale items (SHA mismatch or age > 7 days), validates each surviving item
    ///   individually through `MemoryTrustGate`, `AntiWipeoutGuard`, claim-level diff gate
    ///   (honoring `cleanupMigration`), tombstones, and `prepare_history_archival`, and commits
    ///   clean items via `write_family_v2` (recording a revertible Dreaming run in `.history/runs.jsonl`).
    /// - Drops individually invalid/stale items with a warning log (never letting one bad item
    ///   block another clean item); preserves items only on transient/fatal I/O errors.
    pub async fn drain_pending_l1_for_auto_apply(
        &self,
        service: &MemoryService,
        mut now: DateTime<Utc>,
        already_holds_slot: bool,
    ) -> Result<usize, MemoryError> {
        if !service.is_enabled() || service.dream_require_l1_approval() {
            return Ok(0);
        }
        if !self.leader_status().await.is_leader {
            return Ok(0);
        }
        let _slot_guard = if already_holds_slot {
            None
        } else {
            self.claim_slot_when_free().await;
            now = now.max(Utc::now());
            Some(RunningGuard(self))
        };
        let Some(_permit) = service.try_send_fence_read() else {
            return Ok(0);
        };
        let _pending_guard = self.lock_pending_l1().await;
        if !service.is_enabled() || service.dream_require_l1_approval() {
            return Ok(0);
        }

        let expired = self.expire_stale_pending_l1_locked_at(now)?;
        let (items, cleanup_migration) = self.read_pending_l1_envelope()?;
        if items.is_empty() {
            if !expired.is_empty() {
                service.mark_status_dirty();
            }
            return Ok(0);
        }

        let root_for_verify = self.memory_root.clone();
        let (tombstones, archived_demoted_keys) = tokio::task::spawn_blocking(move || {
            let tombstones = read_tombstones(&root_for_verify)?;
            let archived = collect_archived_demoted_keys_from_disk(&root_for_verify);
            Ok::<_, MemoryError>((tombstones, archived))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

        let on_disk_non_l1_claims: Option<BTreeSet<String>> = if cleanup_migration {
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

        let mut applied_count = 0usize;
        let mut retry_items = Vec::new();
        let mut items = items.into_iter();
        while let Some(pending) = items.next() {
            let target_path = pending.path.as_deref().unwrap_or("MEMORY.md").to_owned();
            if target_path != "MEMORY.md" && target_path != "USER.md" {
                continue;
            }
            let current = match service.read_file(target_path.clone(), false).await {
                Ok(doc) => Some(doc),
                Err(MemoryError::NotFound { .. }) => None,
                Err(err) if is_fatal_store_error(&err) => {
                    retry_items.push(pending);
                    continue;
                }
                Err(err) => {
                    tracing::warn!(path = %target_path, %err, "dropping unreadable pending L1 during auto-apply drain");
                    continue;
                }
            };
            let current_content = current
                .as_ref()
                .map(|d| d.content.as_str())
                .unwrap_or_default();
            let current_sha = sha256_str_hex(current_content);
            if current_sha != pending.base_sha256 {
                tracing::info!(
                    path = %target_path,
                    run_id = %pending.run_id,
                    "dropping stale pending L1 during auto-apply drain (SHA mismatch)"
                );
                continue;
            }
            if let Err(trust_err) = MemoryTrustGate::validate_edit(
                &target_path,
                current_content,
                &pending.proposed_content,
                TrustGateMode::Universal,
            ) {
                tracing::warn!(
                    path = %target_path,
                    run_id = %pending.run_id,
                    ?trust_err,
                    "dropping pending L1 during auto-apply drain (trust gate)"
                );
                continue;
            }
            let cleanup_opts = CleanupGateOptions {
                allow_broken_fragments: cleanup_migration,
                cross_file_preserved_claims: if cleanup_migration {
                    on_disk_non_l1_claims.as_ref()
                } else {
                    None
                },
            };
            if let Err(wipeout_err) = AntiWipeoutGuard::default().check_single_file(
                &target_path,
                current_content,
                &pending.proposed_content,
                &tombstones,
                &archived_demoted_keys,
                cleanup_opts,
            ) {
                tracing::warn!(
                    path = %target_path,
                    run_id = %pending.run_id,
                    ?wipeout_err,
                    "dropping pending L1 during auto-apply drain (anti-wipeout guard)"
                );
                continue;
            }
            let gate_res = if cleanup_migration {
                validate_claim_level_diff_gate_with_cleanup(
                    &target_path,
                    current_content,
                    &pending.proposed_content,
                    &tombstones,
                    &archived_demoted_keys,
                    cleanup_opts,
                )
            } else {
                validate_claim_level_diff_gate_with_archive(
                    &target_path,
                    current_content,
                    &pending.proposed_content,
                    &tombstones,
                    &archived_demoted_keys,
                )
            };
            if let Err(gate_err) = gate_res {
                tracing::warn!(
                    path = %target_path,
                    run_id = %pending.run_id,
                    ?gate_err,
                    "dropping pending L1 during auto-apply drain (claim gate)"
                );
                continue;
            }
            let (capped_content, archive_entries) = prepare_history_archival(
                &self.memory_root,
                &target_path,
                current_content,
                &pending.proposed_content,
                &tombstones,
            );
            let write = FamilyWrite {
                req: EditRequest {
                    path: target_path.clone(),
                    content: capped_content.clone(),
                    base_revision: None,
                    require_base_if_exists: false,
                    allow_shrink: true,
                    actor: DREAM_ACTOR.to_owned(),
                    source: Some(format!("dream-l1-auto-applied:{}", pending.run_id)),
                },
                base_sha256: pending.base_sha256.clone(),
                new_sha256: sha256_str_hex(&capped_content),
                archive_entries,
                retire: false,
            };
            if !self.leader_status().await.is_leader {
                retry_items.push(pending);
                retry_items.extend(items);
                break;
            }
            match service
                .write_family_v2(
                    vec![write],
                    WriteV2Options {
                        pin_preimage: true,
                        run_kind: MemoryHistoryRunKind::Dreaming,
                        run_summary: Some(format!(
                            "Auto-applied pending dreamed {target_path} update"
                        )),
                        ..WriteV2Options::default()
                    },
                )
                .await
            {
                Ok(mut outcomes) => match outcomes.pop() {
                    Some(Ok(
                        FamilyWriteOutcome::Written(_)
                        | FamilyWriteOutcome::AlreadyWritten
                        | FamilyWriteOutcome::Retired { .. },
                    )) => {
                        applied_count += 1;
                    }
                    Some(Err(err)) if is_fatal_store_error(&err) => {
                        retry_items.push(pending);
                    }
                    Some(Err(err)) => {
                        tracing::warn!(
                            path = %target_path,
                            run_id = %pending.run_id,
                            %err,
                            "dropping pending L1 after non-fatal write failure during auto-apply drain"
                        );
                    }
                    None => {}
                },
                Err(MemoryError::Conflict { .. }) => {
                    tracing::info!(
                        path = %target_path,
                        run_id = %pending.run_id,
                        "dropping stale pending L1 during auto-apply drain (concurrent edit conflict)"
                    );
                }
                Err(err) if is_fatal_store_error(&err) => {
                    retry_items.push(pending);
                }
                Err(err) => {
                    tracing::warn!(
                        path = %target_path,
                        run_id = %pending.run_id,
                        %err,
                        "dropping pending L1 after non-fatal error during auto-apply drain"
                    );
                }
            }
        }

        self.write_pending_l1_approvals(&retry_items, cleanup_migration)?;
        service.mark_status_dirty();
        Ok(applied_count)
    }

    /// On-disk envelope supporting both legacy single-object `.dream/pending_l1_approval.json`
    /// and multi-file L1 approvals (`MEMORY.md` + `USER.md`) with optional cleanup-migration flag.
    pub(super) fn read_pending_l1_envelope(
        &self,
    ) -> Result<(Vec<PendingL1Approval>, bool), MemoryError> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum StoredPending {
            Multi {
                items: Vec<PendingL1Approval>,
                #[serde(default, rename = "cleanupMigration")]
                cleanup_migration: bool,
            },
            Single(PendingL1Approval),
        }
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        match fs::read_to_string(&abs) {
            Ok(raw) if !raw.trim().is_empty() => match serde_json::from_str::<StoredPending>(&raw)?
            {
                StoredPending::Multi {
                    items,
                    cleanup_migration,
                } => Ok((items, cleanup_migration)),
                StoredPending::Single(item) => Ok((vec![item], false)),
            },
            Ok(_) => Ok((Vec::new(), false)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), false)),
            Err(e) => Err(MemoryError::Io(e)),
        }
    }

    pub(super) fn read_pending_l1_approvals(&self) -> Result<Vec<PendingL1Approval>, MemoryError> {
        Ok(self.read_pending_l1_envelope()?.0)
    }

    /// Writes pending L1 approvals atomically (single non-migration item serialized as the legacy
    /// object for backwards compatibility; multi-file or cleanup-migration items serialized with
    /// the envelope `{ "items": [...], "cleanupMigration": ... }`).
    pub(super) fn write_pending_l1_approvals(
        &self,
        items: &[PendingL1Approval],
        cleanup_migration: bool,
    ) -> Result<(), MemoryError> {
        ensure_dir_no_symlinks(&self.memory_root, Path::new(WATERMARK_DIR))?;
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        if items.is_empty() {
            match fs::remove_file(&abs) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(MemoryError::Io(e)),
            }
        }
        let bytes = if items.len() == 1 && !cleanup_migration {
            serde_json::to_vec_pretty(&items[0])?
        } else {
            serde_json::to_vec_pretty(&serde_json::json!({
                "items": items,
                "cleanupMigration": cleanup_migration,
            }))?
        };
        atomic_write_bytes_no_symlinks(&abs, &bytes)
    }

    /// Loads the primary pending L1 approval staged by dreaming (`MEMORY.md` first if present).
    pub(super) fn read_pending_l1_approval(
        &self,
    ) -> Result<Option<PendingL1Approval>, MemoryError> {
        Ok(self.read_pending_l1_approvals()?.into_iter().next())
    }

    /// Waits for the proposal lock. Every writer of `.dream/pending_l1_approval.json` (commit,
    /// approve, dismiss, expiry) holds it, so their read-check-write steps never interleave. A busy
    /// lock is never an error: it used to surface as a false "revision mismatch" (2026-12-21).
    pub(super) async fn lock_pending_l1(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.pending_l1_lock.lock().await
    }

    /// Loads the primary staged L1 approval without taking the lock: writers replace the file
    /// atomically, so a reader sees it before or after a write, never a partial one.
    pub fn pending_l1_approval(&self) -> Result<Option<PendingL1Approval>, MemoryError> {
        self.read_pending_l1_approval()
    }

    /// Loads all staged L1 dreaming approvals (`MEMORY.md` and/or `USER.md`) without taking the
    /// lock (see [`Self::pending_l1_approval`]). An approve in flight may already have written its L1
    /// file; use [`Self::pending_l1_approvals_settled`] when that matters.
    pub fn pending_l1_approvals(&self) -> Result<Vec<PendingL1Approval>, MemoryError> {
        self.read_pending_l1_approvals()
    }

    /// Loads the staged approvals after any approve, dismiss or commit in flight has finished, so the
    /// proposals and the L1 files on disk belong to the same state.
    pub(super) async fn pending_l1_approvals_settled(
        &self,
    ) -> Result<Vec<PendingL1Approval>, MemoryError> {
        let _guard = self.lock_pending_l1().await;
        self.read_pending_l1_approvals()
    }

    /// Approves a proposal using the existing UI's no-op behavior for a stale run id.
    pub async fn approve_pending_l1(
        &self,
        service: &MemoryService,
        expected_run_id: Option<String>,
    ) -> Result<bool, MemoryError> {
        Ok(self
            .approve_pending_l1_inner(service, expected_run_id.as_deref(), false)
            .await?
            .is_some())
    }

    /// Approves a proposal and returns its run id and resulting revision.
    pub async fn approve_pending_l1_matching(
        &self,
        service: &MemoryService,
        expected_run_id: Option<&str>,
    ) -> Result<Option<(String, String)>, MemoryError> {
        self.approve_pending_l1_inner(service, expected_run_id, true)
            .await
    }

    pub(super) async fn approve_pending_l1_inner(
        &self,
        service: &MemoryService,
        expected_run_id: Option<&str>,
        conflict_on_mismatch: bool,
    ) -> Result<Option<(String, String)>, MemoryError> {
        let _guard = self.lock_pending_l1().await;
        let (items, cleanup_migration) = self.read_pending_l1_envelope()?;
        let Some(first) = items.first() else {
            return Ok(None);
        };
        let target_run_id = first.run_id.clone();
        if expected_run_id.is_some_and(|id| id != target_run_id) {
            if conflict_on_mismatch {
                return Err(MemoryError::Conflict {
                    current_revision: first.run_id.clone(),
                    current_content: first.proposed_content.clone(),
                });
            }
            return Ok(None);
        }

        let root_for_verify = self.memory_root.clone();
        let (tombstones, archived_demoted_keys) = tokio::task::spawn_blocking(move || {
            let tombstones = read_tombstones(&root_for_verify)?;
            let archived = collect_archived_demoted_keys_from_disk(&root_for_verify);
            Ok::<_, MemoryError>((tombstones, archived))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

        let on_disk_non_l1_claims: Option<BTreeSet<String>> = if cleanup_migration {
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

        // Validate every pending L1 file (MEMORY.md and/or USER.md) BEFORE writing any of them.
        let mut prepared = Vec::with_capacity(items.len());
        for pending in &items {
            let target_path = pending.path.as_deref().unwrap_or("MEMORY.md").to_owned();
            if target_path != "MEMORY.md" && target_path != "USER.md" {
                return Err(MemoryError::InvalidRequest(format!(
                    "pending L1 approval targets non-L1 path: {target_path}"
                )));
            }
            let current = match service.read_file(target_path.clone(), false).await {
                Ok(doc) => Some(doc),
                Err(MemoryError::NotFound { .. }) => None,
                Err(e) => return Err(e),
            };
            let current_content = current
                .as_ref()
                .map(|d| d.content.as_str())
                .unwrap_or_default();
            let current_sha = sha256_str_hex(current_content);
            if current_sha != pending.base_sha256 {
                return Err(MemoryError::Conflict {
                    current_revision: current
                        .as_ref()
                        .map(|d| d.revision.clone())
                        .unwrap_or_default(),
                    current_content: current_content.to_owned(),
                });
            }
            if let Err(trust_err) = MemoryTrustGate::validate_edit(
                &target_path,
                current_content,
                &pending.proposed_content,
                TrustGateMode::Universal,
            ) {
                return Err(MemoryError::InvalidRequest(format!(
                    "pending {target_path} approval failed trust gate: {trust_err:?}"
                )));
            }
            let cleanup_approve = CleanupGateOptions {
                allow_broken_fragments: cleanup_migration,
                cross_file_preserved_claims: if cleanup_migration {
                    on_disk_non_l1_claims.as_ref()
                } else {
                    None
                },
            };
            if let Err(wipeout_err) = AntiWipeoutGuard::default().check_single_file(
                &target_path,
                current_content,
                &pending.proposed_content,
                &tombstones,
                &archived_demoted_keys,
                cleanup_approve,
            ) {
                return Err(MemoryError::InvalidRequest(format!(
                    "pending {target_path} approval failed anti-wipeout guard: {wipeout_err:?}"
                )));
            }
            let gate_res = if cleanup_migration {
                validate_claim_level_diff_gate_with_cleanup(
                    &target_path,
                    current_content,
                    &pending.proposed_content,
                    &tombstones,
                    &archived_demoted_keys,
                    CleanupGateOptions {
                        allow_broken_fragments: true,
                        cross_file_preserved_claims: on_disk_non_l1_claims.as_ref(),
                    },
                )
            } else {
                validate_claim_level_diff_gate_with_archive(
                    &target_path,
                    current_content,
                    &pending.proposed_content,
                    &tombstones,
                    &archived_demoted_keys,
                )
            };
            if let Err(gate_err) = gate_res {
                return Err(MemoryError::InvalidRequest(format!(
                    "pending {target_path} approval failed safety gate: {gate_err:?}"
                )));
            }
            let (capped_content, archive_entries) = prepare_history_archival(
                &self.memory_root,
                &target_path,
                current_content,
                &pending.proposed_content,
                &tombstones,
            );
            prepared.push((
                target_path,
                pending.run_id.clone(),
                pending.base_sha256.clone(),
                capped_content,
                archive_entries,
            ));
        }

        // Commit all pending L1 files through one store-locked `write_family_v2` call so every
        // member's SHA-256 is verified atomically before any write lands.
        let allow_shrink = true;
        let summary = if prepared.len() > 1 {
            "Approved dreamed MEMORY.md and USER.md updates".to_owned()
        } else {
            format!("Approved dreamed {} update", prepared[0].0)
        };
        let writes: Vec<FamilyWrite> = prepared
            .iter()
            .map(
                |(target_path, run_id, base_sha256, proposed_content, archive_entries)| {
                    FamilyWrite {
                        req: EditRequest {
                            path: target_path.clone(),
                            content: proposed_content.clone(),
                            base_revision: None,
                            require_base_if_exists: false,
                            allow_shrink,
                            actor: DREAM_ACTOR.to_owned(),
                            source: Some(format!("dream-l1-approved:{run_id}")),
                        },
                        base_sha256: base_sha256.clone(),
                        new_sha256: sha256_str_hex(proposed_content),
                        archive_entries: archive_entries.clone(),
                        retire: false,
                    }
                },
            )
            .collect();
        let outcomes = service
            .write_family_v2(
                writes,
                WriteV2Options {
                    pin_preimage: true,
                    run_kind: MemoryHistoryRunKind::Dreaming,
                    run_summary: Some(summary),
                    ..WriteV2Options::default()
                },
            )
            .await?;

        let mut last_revision = String::new();
        let mut remaining = Vec::new();
        let mut first_err: Option<MemoryError> = None;
        for (item, outcome) in items.into_iter().zip(outcomes) {
            match outcome {
                Ok(FamilyWriteOutcome::Written(res)) => {
                    last_revision = res.revision;
                }
                Ok(FamilyWriteOutcome::AlreadyWritten | FamilyWriteOutcome::Retired { .. }) => {}
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                    remaining.push(item);
                }
            }
        }
        if let Some(err) = first_err {
            // Preserve only the unwritten item(s) so a retry never conflicts on an already-written file.
            let _ = self.write_pending_l1_approvals(&remaining, cleanup_migration);
            return Err(err);
        }
        // Do not delete a newer proposal staged during the awaited write.
        let current = self.read_pending_l1_approval()?;
        if current.as_ref().map(|p| p.run_id.as_str()) != Some(target_run_id.as_str()) {
            return Ok(None);
        }
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        let _ = fs::remove_file(abs);
        service.mark_status_dirty();
        Ok(Some((target_run_id, last_revision)))
    }

    /// Dismisses a proposal using the existing UI's no-op behavior for a stale run id.
    pub async fn dismiss_pending_l1(
        &self,
        expected_run_id: Option<String>,
    ) -> Result<bool, MemoryError> {
        Ok(self
            .dismiss_pending_l1_inner(expected_run_id.as_deref(), false)
            .await?
            .is_some())
    }

    /// Dismisses a proposal and returns its run id, reporting a mismatched id as a conflict.
    pub async fn dismiss_pending_l1_matching(
        &self,
        expected_run_id: Option<&str>,
    ) -> Result<Option<String>, MemoryError> {
        self.dismiss_pending_l1_inner(expected_run_id, true).await
    }

    pub(super) async fn dismiss_pending_l1_inner(
        &self,
        expected_run_id: Option<&str>,
        conflict_on_mismatch: bool,
    ) -> Result<Option<String>, MemoryError> {
        let _guard = self.lock_pending_l1().await;
        let Some(pending) = self.read_pending_l1_approval()? else {
            return Ok(None);
        };
        if expected_run_id.is_some_and(|id| id != pending.run_id) {
            if conflict_on_mismatch {
                return Err(MemoryError::Conflict {
                    current_revision: pending.run_id,
                    current_content: pending.proposed_content,
                });
            }
            return Ok(None);
        }
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        match fs::remove_file(&abs) {
            Ok(()) => Ok(Some(pending.run_id)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(MemoryError::Io(e)),
        }
    }
}
