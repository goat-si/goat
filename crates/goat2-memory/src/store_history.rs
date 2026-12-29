//! `MemoryStore` history runs, external-change records and run reverts.

use super::*;

impl MemoryStore {
    /// Appends one run manifest to `.history/runs.jsonl` under the configured 16 MiB global
    /// `.history/` cap (day-grouping `Extraction` runs per device).
    pub fn append_history_run(
        &self,
        run: MemoryHistoryRun,
    ) -> Result<MemoryHistoryRun, MemoryError> {
        append_history_run(&self.root, run, self.config.history_global_max_bytes)
    }

    /// Records a change an external editor (Obsidian, VS Code, Finder) already made on disk.
    ///
    /// `content: Some(..)` is a save: the new content is indexed in `.index/fts.sqlite`, synced
    /// via a Pen 2 `Put`/`Conflict` op (when `info.synced` and secret/tombstone/cap guards pass),
    /// appended to `.history/<pageId>.jsonl` as a coalesced autosave snapshot (at most one per
    /// 5-minute window per page), and recorded as a non-revertible `Edit` run in
    /// `.history/runs.jsonl`. `content: None` is a deletion: removes the path from FTS/vector
    /// indexes, appends a Pen 2 `Delete` op (when `info.synced`), and records a non-revertible
    /// `Remove` run against the latest recorded revision. Returns `None` when the path is not a
    /// writable memory page, is blocked by secret/tombstone/size guards, or no history run was
    /// emitted.
    pub fn record_external_change(
        &mut self,
        path: &str,
        content: Option<&str>,
        actor: &str,
    ) -> Result<Option<MemoryHistoryRun>, MemoryError> {
        self.record_external_change_with_history(path, content, actor, true)
    }

    /// Variant of [`Self::record_external_change`] allowing the caller (e.g. `MemoryService`
    /// watcher callback) to control whether `.history/` snapshots & run records are written while
    /// ALWAYS updating `.index/fts.sqlite`, invalidating stale vectors, and appending Pen 2
    /// `sync_db` `Put`/`Delete` ops for synced paths.
    pub fn record_external_change_with_history(
        &mut self,
        path: &str,
        content: Option<&str>,
        actor: &str,
        record_history: bool,
    ) -> Result<Option<MemoryHistoryRun>, MemoryError> {
        let info = classify_path(path)?;
        if !info.writable_by_edit {
            return Ok(None);
        }
        self.bump_mutation_epoch();
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        match content {
            Some(raw_c) => {
                let normalized = normalize_lf(raw_c);
                // Guard: never sync, index, or archive externally-written secrets, tombstoned
                // text, or files exceeding per-file caps.
                let tombstones = read_tombstones(&self.root)?;
                if !may_index(&self.root, &tombstones, &info.path, raw_c) {
                    // The page may be indexed from before this edit.
                    self.index.remove_doc(&info.path)?;
                    self.vector_index.forget_path(&info.path)?;
                    return Ok(None);
                }
                if normalized.len() > self.file_cap_for(&info) {
                    return Ok(None);
                }

                let revision = revision_for(normalized.as_bytes());
                let sha = sha256_hex(normalized.as_bytes());

                // 1. Keep derived FTS5 index fresh and invalidate stale semantic vectors.
                self.index.upsert_doc(&IndexDoc {
                    path: info.path.clone(),
                    kind: kind_to_str(info.kind).to_owned(),
                    revision: revision.clone(),
                    updated_at: now_str.clone(),
                    bytes: normalized.len() as u64,
                    content: normalized.clone(),
                })?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }

                // 2. Append Pen 2 sync op + update LWW state when synced and content changed.
                if info.synced {
                    let existing_lww = self.sync_db.get_lww(&info.path)?;
                    let lww_unchanged = existing_lww
                        .as_ref()
                        .is_some_and(|r| !r.deleted && r.content_sha256 == sha);
                    if !lww_unchanged {
                        let op_kind = if info.kind == MemoryFileKind::Conflict {
                            MemoryOpKind::Conflict
                        } else {
                            MemoryOpKind::Put
                        };
                        let prior_base = existing_lww.map(|r| (r.hlc, r.origin));
                        let op = self.sync_db.append_local_op(
                            &info.path,
                            op_kind,
                            Some(sha.clone()),
                            Some(normalized.clone()),
                            None,
                            prior_base,
                            ts_ms,
                        )?;
                        self.sync_db.set_lww(&LwwRecord {
                            path: info.path.clone(),
                            hlc: op.hlc,
                            origin: self.device_id.clone(),
                            content_sha256: sha,
                            deleted: false,
                        })?;
                    }
                }

                if !record_history {
                    return Ok(None);
                }

                let slug_page_id = path_to_slug(&info.path);
                let page_id = page_id_for_doc(&info.path, &normalized);
                let previous =
                    crate::history::read_history_for_page(&self.root, &page_id, &info.path)?
                        .pop()
                        .or(if page_id == slug_page_id {
                            None
                        } else {
                            crate::history::read_history_for_page(
                                &self.root,
                                &slug_page_id,
                                &info.path,
                            )?
                            .pop()
                        });
                let previous_revision = previous.as_ref().map(|e| e.revision.clone());
                let previous_content = previous.as_ref().map_or("", |e| e.content.as_str());
                if previous_revision.as_deref() == Some(revision.as_str()) {
                    return Ok(None);
                }

                append_history_for_page(
                    &self.root,
                    &page_id,
                    &info.path,
                    MemoryHistoryEntry {
                        revision: revision.clone(),
                        previous_revision: previous_revision.clone(),
                        at: now_str.clone(),
                        actor: actor.to_owned(),
                        source: Some("external_edit".to_owned()),
                        content: normalized.clone(),
                    },
                    self.config.history_max_versions,
                    self.config.history_max_bytes_per_file,
                    AppendHistoryOptions {
                        pinned: false,
                        autosave: true,
                        coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                        global_max_bytes: self.config.history_global_max_bytes,
                    },
                )?;

                let computed = compute_unified_diff(&info.path, previous_content, &normalized);
                let run = MemoryHistoryRun {
                    run_id: format!("run-{}", generate_ulid()),
                    kind: MemoryHistoryRunKind::Edit,
                    at: now_str,
                    actor: actor.to_owned(),
                    device_id: self.device_id.clone(),
                    summary: format!("Edited {} outside GOAT", info.path),
                    revertible: false,
                    reverted_by: None,
                    files: vec![MemoryHistoryRunFileDiff {
                        page_id,
                        path: info.path,
                        before_revision: previous_revision,
                        after_revision: Some(revision),
                        unified_diff: computed.unified_diff,
                        facts_added: computed.facts_added,
                        facts_moved_to_history: computed.facts_moved_to_history,
                        facts_removed: computed.facts_removed,
                    }],
                };
                append_history_run(&self.root, run, self.config.history_global_max_bytes).map(Some)
            }
            None => {
                // 1. Remove from FTS5 & semantic vector index.
                self.index.remove_doc(&info.path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }

                // 2. Append Pen 2 Delete op + update LWW tombstone state when synced.
                if info.synced {
                    let existing_lww = self.sync_db.get_lww(&info.path)?;
                    let already_deleted = existing_lww.as_ref().is_some_and(|r| r.deleted);
                    if !already_deleted {
                        let prior_base = existing_lww.map(|r| (r.hlc, r.origin));
                        let op = self.sync_db.append_local_op(
                            &info.path,
                            MemoryOpKind::Delete,
                            None,
                            None,
                            None,
                            prior_base,
                            ts_ms,
                        )?;
                        self.sync_db.set_lww(&LwwRecord {
                            path: info.path.clone(),
                            hlc: op.hlc,
                            origin: self.device_id.clone(),
                            content_sha256: String::new(),
                            deleted: true,
                        })?;
                    }
                }

                if !record_history {
                    return Ok(None);
                }

                let page_id = path_to_slug(&info.path);
                let previous =
                    crate::history::read_history_for_page(&self.root, &page_id, &info.path)?.pop();
                let previous_revision = previous.as_ref().map(|e| e.revision.clone());
                let previous_content = previous.as_ref().map_or("", |e| e.content.as_str());
                let computed = compute_unified_diff(&info.path, previous_content, "");
                let run = MemoryHistoryRun {
                    run_id: format!("run-{}", generate_ulid()),
                    kind: MemoryHistoryRunKind::Remove,
                    at: now_str,
                    actor: actor.to_owned(),
                    device_id: self.device_id.clone(),
                    summary: format!("Removed {} outside GOAT", info.path),
                    revertible: false,
                    reverted_by: None,
                    files: vec![MemoryHistoryRunFileDiff {
                        page_id,
                        path: info.path,
                        before_revision: previous_revision,
                        after_revision: None,
                        unified_diff: computed.unified_diff,
                        facts_added: computed.facts_added,
                        facts_moved_to_history: computed.facts_moved_to_history,
                        facts_removed: computed.facts_removed,
                    }],
                };
                append_history_run(&self.root, run, self.config.history_global_max_bytes).map(Some)
            }
        }
    }

    /// Lists recorded history runs from `.history/runs.jsonl` (newest first).
    pub fn list_history_runs(
        &self,
        limit: Option<usize>,
        kind: Option<MemoryHistoryRunKind>,
    ) -> Result<Vec<MemoryHistoryRun>, MemoryError> {
        list_history_runs(&self.root, limit, kind)
    }

    /// Reverts a recorded history run non-destructively via 3-way reverse merge (preserving later
    /// manual edits) with anti-resurrection tombstone re-checking, recording a revertible
    /// `Revert` run in `.history/runs.jsonl`.
    pub fn revert_run(
        &mut self,
        run_id: &str,
        path_filter: Option<&str>,
        actor: &str,
    ) -> Result<MemoryRevertResult, MemoryError> {
        let runs = read_history_runs(&self.root)?;
        let target_run = runs
            .into_iter()
            .find(|r| r.run_id == run_id)
            .ok_or_else(|| MemoryError::NotFound {
                path: format!(".history/runs.jsonl#{run_id}"),
            })?;

        if !target_run.revertible {
            return Err(MemoryError::InvalidRequest(format!(
                "history run `{run_id}` is not revertible"
            )));
        }

        let normalized_filter = path_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_logical_path);

        let tombstones = read_tombstones(&self.root)?;
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        // Phase 1: Pre-validate every file's revisions, reverse-merge, tombstones, secrets, size
        // caps, collisions, and hard budget BEFORE mutating any file on disk (atomic failure!).
        struct PlannedRevertFile {
            info: MemoryPathInfo,
            page_id: String,
            current: Option<String>,
            final_content: Option<String>,
            conflict_preimage: Option<String>,
            had_later_edits: bool,
            skip_all_tombstoned: bool,
        }

        let mut planned: Vec<PlannedRevertFile> = Vec::new();
        let mut skipped_tombstoned: u32 = 0;

        for file_diff in &target_run.files {
            // A split moves claims between a page and its part/history pages in one run, so a
            // filter on any member reverts the whole family together (never half of a move).
            if let Some(ref filter) = normalized_filter
                && !parts::same_page_family(&file_diff.path, filter)
            {
                continue;
            }
            let info = classify_path(&file_diff.path)?;
            if !info.writable_by_edit {
                continue;
            }

            let current = safe_read_to_string(&self.root, Path::new(&info.path))?;
            let before_content = match &file_diff.before_revision {
                Some(rev) => Some(
                    find_revision_content(&self.root, &file_diff.page_id, &info.path, rev)?
                        .ok_or_else(|| {
                            MemoryError::InvalidRequest(format!(
                                "pre-image revision `{rev}` for `{}` is no longer in history",
                                info.path
                            ))
                        })?,
                ),
                None => None,
            };
            // Distinguish `after_revision == None` (true Remove run) from an evicted after-image!
            // If `after_revision` was recorded but its content is no longer in history, refuse
            // rather than silently merging against an empty base.
            let after_content = match &file_diff.after_revision {
                Some(rev) => Some(
                    find_revision_content(&self.root, &file_diff.page_id, &info.path, rev)?
                        .ok_or_else(|| {
                            MemoryError::InvalidRequest(format!(
                                "after-image revision `{rev}` for `{}` is no longer in history",
                                info.path
                            ))
                        })?,
                ),
                None => None,
            };

            let (desired_content, had_later_edits, had_conflicts) =
                match (&before_content, &after_content, &current) {
                    (Some(before), Some(after), Some(cur)) => {
                        let merge = three_way_reverse_merge(before, after, cur);
                        (
                            Some(merge.merged),
                            merge.had_later_edits,
                            merge.had_conflicts,
                        )
                    }
                    (Some(before), None, Some(cur)) => {
                        // Target run was a `Remove`; user later recreated it.
                        let merge = three_way_reverse_merge(before, "", cur);
                        (
                            Some(merge.merged),
                            merge.had_later_edits,
                            merge.had_conflicts,
                        )
                    }
                    (Some(before), _, None) => (Some(before.clone()), false, false),
                    (None, Some(after), Some(cur)) => {
                        if cur == after {
                            (None, false, false)
                        } else {
                            let merge = three_way_reverse_merge("", after, cur);
                            if merge.merged.trim().is_empty() {
                                (None, merge.had_later_edits, merge.had_conflicts)
                            } else {
                                (
                                    Some(merge.merged),
                                    merge.had_later_edits,
                                    merge.had_conflicts,
                                )
                            }
                        }
                    }
                    (None, None, _) | (None, _, None) => (None, false, false),
                };

            // Enforce tombstone anti-resurrection check before accepting candidate content.
            let mut skip_all_tombstoned = false;
            let final_content: Option<String> = match desired_content {
                Some(candidate) => {
                    if check_anti_resurrection(
                        &tombstones,
                        Some(&info.path),
                        None,
                        None,
                        &candidate,
                    )
                    .is_some()
                    {
                        skipped_tombstoned = skipped_tombstoned.saturating_add(1);
                        match scrub_content_against_tombstones(&tombstones, &info.path, &candidate)
                        {
                            Some(clean)
                                if check_anti_resurrection(
                                    &tombstones,
                                    Some(&info.path),
                                    None,
                                    None,
                                    &clean,
                                )
                                .is_none() =>
                            {
                                Some(normalize_lf(&clean))
                            }
                            _ => {
                                skip_all_tombstoned = true;
                                None
                            }
                        }
                    } else {
                        Some(normalize_lf(&candidate))
                    }
                }
                None => None,
            };

            // Validate write guards (collision, secrets/PII, per-file cap, hard budget) upfront!
            if let Some(ref normalized) = final_content {
                check_path_collision(&self.root, &info.path)?;
                if let Err(rules) = scan_for_secrets(normalized) {
                    return Err(MemoryError::SecretRefused { rules });
                }
                let cap = self.file_cap_for(&info);
                if normalized.len() > cap {
                    return Err(MemoryError::FileTooLarge {
                        path: info.path.clone(),
                        bytes: normalized.len() as u64,
                        max_bytes: cap as u64,
                    });
                }
                let old_bytes = current.as_ref().map_or(0u64, |c| c.len() as u64);
                check_file_write_budget(
                    &self.root,
                    old_bytes,
                    normalized.len() as u64,
                    self.config.files_hard_bytes,
                )?;
            }

            // If a true line-level conflict occurred, prepare the displaced pre-run content for
            // `conflicts/<slug>/...` (scrubbed against tombstones & secrets so nothing leaks).
            let conflict_preimage = if had_conflicts
                && let Some(ref pre) = before_content
                && let Some(clean_pre) =
                    scrub_content_against_tombstones(&tombstones, &info.path, pre)
                && scan_for_secrets(&clean_pre).is_ok()
            {
                Some(normalize_lf(&clean_pre))
            } else {
                None
            };

            planned.push(PlannedRevertFile {
                info,
                page_id: file_diff.page_id.clone(),
                current,
                final_content,
                conflict_preimage,
                had_later_edits,
                skip_all_tombstoned,
            });
        }

        // Phase 2: Apply all pre-validated file operations cleanly.
        let mut restored_files: Vec<String> = Vec::new();
        let mut merged_with_later_edits: Vec<String> = Vec::new();
        let mut revert_diffs: Vec<MemoryHistoryRunFileDiff> = Vec::new();

        for plan in planned {
            if plan.skip_all_tombstoned {
                continue;
            }
            let info = plan.info;
            let current = plan.current;
            let current_rev = current.as_ref().map(|c| revision_for(c.as_bytes()));

            // Pin current pre-image before mutating so this revert itself is revertible!
            if let (Some(cur_str), Some(cur_rev)) = (&current, &current_rev) {
                let pinned = pin_history_revision(&self.root, &plan.page_id, cur_rev)?;
                if !pinned {
                    append_history_for_page(
                        &self.root,
                        &plan.page_id,
                        &info.path,
                        MemoryHistoryEntry {
                            revision: cur_rev.clone(),
                            previous_revision: None,
                            at: now_str.clone(),
                            actor: actor.to_owned(),
                            source: Some(format!("revert_preimage:{run_id}")),
                            content: cur_str.clone(),
                        },
                        self.config.history_max_versions,
                        self.config.history_max_bytes_per_file,
                        AppendHistoryOptions {
                            pinned: true,
                            autosave: false,
                            coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                            global_max_bytes: self.config.history_global_max_bytes,
                        },
                    )?;
                }
            }

            // Surface any overlapping 3-way merge conflict as a non-destructive conflict file.
            if let Some(conflict_body) = plan.conflict_preimage {
                let conflict_path = format!(
                    "conflicts/{}/{}-0-revert-{}.md",
                    path_to_slug(&info.path),
                    ts_ms,
                    sanitize_slug(run_id)
                );
                if classify_path(&conflict_path).is_ok() {
                    atomic_write(
                        &self.root,
                        Path::new(&conflict_path),
                        conflict_body.as_bytes(),
                    )?;
                    self.reindex_regular_file(&conflict_path)?;
                }
            }

            if let Some(normalized) = plan.final_content {
                atomic_write(&self.root, Path::new(&info.path), normalized.as_bytes())?;
                let new_rev = revision_for(normalized.as_bytes());
                let new_sha = sha256_hex(normalized.as_bytes());
                let page_id = page_id_for_doc(&info.path, &normalized);

                append_history_for_page(
                    &self.root,
                    &page_id,
                    &info.path,
                    MemoryHistoryEntry {
                        revision: new_rev.clone(),
                        previous_revision: current_rev.clone(),
                        at: now_str.clone(),
                        actor: actor.to_owned(),
                        source: Some(format!("revert:{run_id}")),
                        content: normalized.clone(),
                    },
                    self.config.history_max_versions,
                    self.config.history_max_bytes_per_file,
                    AppendHistoryOptions {
                        pinned: true,
                        autosave: false,
                        coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                        global_max_bytes: self.config.history_global_max_bytes,
                    },
                )?;

                self.index.upsert_doc(&IndexDoc {
                    path: info.path.clone(),
                    kind: kind_to_str(info.kind).to_owned(),
                    revision: new_rev.clone(),
                    updated_at: now_str.clone(),
                    bytes: normalized.len() as u64,
                    content: normalized.clone(),
                })?;
                self.bump_mutation_epoch();
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
                if info.synced {
                    let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
                    let op = self.sync_db.append_local_op(
                        &info.path,
                        MemoryOpKind::Put,
                        Some(new_sha.clone()),
                        Some(normalized.clone()),
                        None,
                        prior_base,
                        ts_ms,
                    )?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: op.hlc,
                        origin: self.device_id.clone(),
                        content_sha256: new_sha,
                        deleted: false,
                    })?;
                }

                let computed =
                    compute_unified_diff(&info.path, current.as_deref().unwrap_or(""), &normalized);
                revert_diffs.push(MemoryHistoryRunFileDiff {
                    page_id,
                    path: info.path.clone(),
                    before_revision: current_rev,
                    after_revision: Some(new_rev),
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                });
            } else {
                let _ = atomic_remove(&self.root, Path::new(&info.path))?;
                self.index.remove_doc(&info.path)?;
                self.bump_mutation_epoch();
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&info.path);
                }
                if info.synced {
                    let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
                    let op = self.sync_db.append_local_op(
                        &info.path,
                        MemoryOpKind::Delete,
                        None,
                        None,
                        None,
                        prior_base,
                        ts_ms,
                    )?;
                    self.sync_db.set_lww(&LwwRecord {
                        path: info.path.clone(),
                        hlc: op.hlc,
                        origin: self.device_id.clone(),
                        content_sha256: String::new(),
                        deleted: true,
                    })?;
                }
                let computed =
                    compute_unified_diff(&info.path, current.as_deref().unwrap_or(""), "");
                revert_diffs.push(MemoryHistoryRunFileDiff {
                    page_id: plan.page_id,
                    path: info.path.clone(),
                    before_revision: current_rev,
                    after_revision: None,
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                });
            }

            if plan.had_later_edits {
                merged_with_later_edits.push(info.path.clone());
            }
            restored_files.push(info.path);
        }

        let revert_run_id = format!("run-{}", generate_ulid());
        let revert_run = MemoryHistoryRun {
            run_id: revert_run_id.clone(),
            kind: MemoryHistoryRunKind::Revert,
            at: now_str,
            actor: actor.to_owned(),
            device_id: self.device_id.clone(),
            summary: format!(
                "Reverted {} ({} file(s) restored, {} merged, {} skipped tombstoned)",
                run_id,
                restored_files.len(),
                merged_with_later_edits.len(),
                skipped_tombstoned
            ),
            revertible: true,
            reverted_by: None,
            files: revert_diffs,
        };
        let _ = append_history_run(&self.root, revert_run, self.config.history_global_max_bytes)?;
        let _ = mark_run_reverted(&self.root, run_id, &revert_run_id)?;

        Ok(MemoryRevertResult {
            revert_run_id,
            target_run_id: run_id.to_owned(),
            restored_files,
            skipped_tombstoned,
            merged_with_later_edits,
        })
    }
}
