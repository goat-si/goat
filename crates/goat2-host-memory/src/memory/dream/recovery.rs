//! Incomplete-dream recovery and pending L1 approvals.

use super::*;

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
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(DreamRecoverySummary::default());
        }
        self.running_tx.send_replace(true);
        struct RecoveryRunningGuard<'a>(&'a AtomicBool, &'a watch::Sender<bool>);
        impl Drop for RecoveryRunningGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
                self.1.send_replace(false);
            }
        }
        let _guard = RecoveryRunningGuard(&self.running, &self.running_tx);
        let summary = self.recover_incomplete_dreams_inner(service).await?;
        self.expire_stale_pending_l1_approvals(service).await?;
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
                    // Enforce dependency order: topic pages first, L1 last.
                    manifest.entries.sort_by_key(|e| e.is_l1);
                    // A family rolls forward through one store-locked call: members already at
                    // their new hash are skipped, any member edited since the crash stops the whole
                    // family before a write, and a missing staged file ends it at that member.
                    // Track failed paths and enforce verified on-disk L2 archive proofs before any
                    // L1 shrink rolls forward.
                    let mut failed_paths: BTreeSet<String> = BTreeSet::new();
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
                            !e.archive_deps.is_empty()
                                || !e.archived_demoted_keys.is_empty()
                                || (e.is_l1 && e.allow_shrink)
                        });
                        if needs_archive_proof {
                            let dep_failed = group.iter().any(|e| {
                                e.archive_deps.iter().any(|dep| failed_paths.contains(dep))
                            });
                            if dep_failed {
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
                                for entry in group {
                                    failed_paths.insert(entry.path.clone());
                                }
                                continue;
                            }
                        }

                        let mut writes = Vec::with_capacity(group.len());
                        let mut missing_staged = false;
                        let tombstones = read_tombstones(&self.memory_root).unwrap_or_default();
                        let on_disk_archived =
                            collect_archived_demoted_keys_from_disk(&self.memory_root);
                        let anti_wipeout = AntiWipeoutGuard::default();
                        for entry in group {
                            let Ok(staged_abs) =
                                resolve_no_symlinks(&dir_path, Path::new(&entry.staged_rel))
                            else {
                                missing_staged = true;
                                break;
                            };
                            let Ok(staged_content) = fs::read_to_string(&staged_abs) else {
                                missing_staged = true;
                                break;
                            };
                            if sha256_str_hex(&staged_content) != entry.new_sha256 {
                                missing_staged = true;
                                break;
                            }
                            let live_content =
                                match service.read_file(entry.path.clone(), false).await {
                                    Ok(doc) => doc.content,
                                    Err(MemoryError::NotFound { .. }) => String::new(),
                                    Err(_) => {
                                        missing_staged = true;
                                        break;
                                    }
                                };
                            let live_sha = sha256_str_hex(&live_content);
                            // If not already written, re-validate every Committing entry through
                            // Layer 3 MemoryTrustGate and (for non-family entries) Layer 2
                            // AntiWipeoutGuard + claim gate before rolling forward.
                            if live_sha != entry.new_sha256 {
                                if MemoryTrustGate::validate_edit(
                                    &entry.path,
                                    &live_content,
                                    &staged_content,
                                    TrustGateMode::Universal,
                                )
                                .is_err()
                                {
                                    missing_staged = true;
                                    break;
                                }
                                if entry.family.is_none()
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
                                    missing_staged = true;
                                    break;
                                }
                                if entry.is_l1
                                    && entry.allow_shrink
                                    && validate_claim_level_diff_gate_with_archive(
                                        &entry.path,
                                        &live_content,
                                        &staged_content,
                                        &tombstones,
                                        &on_disk_archived,
                                    )
                                    .is_err()
                                {
                                    missing_staged = true;
                                    break;
                                }
                            }
                            writes.push(FamilyWrite {
                                req: EditRequest {
                                    path: entry.path.clone(),
                                    content: staged_content,
                                    base_revision: None,
                                    require_base_if_exists: false,
                                    allow_shrink: entry.allow_shrink,
                                    actor: DREAM_ACTOR.to_owned(),
                                    source: Some(format!("dream-recovery:{}", manifest.run_id)),
                                },
                                base_sha256: entry.base_sha256.clone(),
                                new_sha256: entry.new_sha256.clone(),
                            });
                        }
                        if missing_staged {
                            for entry in group {
                                failed_paths.insert(entry.path.clone());
                            }
                        }
                        if !writes.is_empty() {
                            match service
                                .write_family_v2(writes, dream_commit_write_options())
                                .await
                            {
                                Ok(outcomes) => {
                                    for (idx, entry) in group.iter().enumerate() {
                                        if !matches!(outcomes.get(idx), Some(Ok(_))) {
                                            failed_paths.insert(entry.path.clone());
                                        }
                                    }
                                }
                                Err(_) => {
                                    for entry in group {
                                        failed_paths.insert(entry.path.clone());
                                    }
                                }
                            }
                        }
                    }

                    let _ = fs::remove_dir_all(&dir_path);
                    summary.rolled_forward_runs.push(manifest.run_id);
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
    /// (`MEMORY.md` or `USER.md`).
    ///
    /// Preserves still-fresh items and the `cleanupMigration` envelope flag; removes the file
    /// completely when no fresh items remain. Called at startup outside a runtime, so it never waits:
    /// when an approve, dismiss or commit holds the proposal lock it skips (`Ok(Vec::new())`).
    pub fn expire_stale_pending_l1_approvals_sync(&self) -> Result<Vec<String>, MemoryError> {
        let Ok(_guard) = self.pending_l1_lock.try_lock() else {
            return Ok(Vec::new());
        };
        self.expire_stale_pending_l1_locked()
    }

    /// Expires stale items; the caller holds `pending_l1_lock`.
    fn expire_stale_pending_l1_locked(&self) -> Result<Vec<String>, MemoryError> {
        let (items, cleanup_migration) = self.read_pending_l1_envelope()?;
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let mut surviving = Vec::with_capacity(items.len());
        let mut expired = Vec::new();
        for item in items {
            let target_path = item.path.as_deref().unwrap_or("MEMORY.md");
            if !matches!(target_path, "MEMORY.md" | "USER.md") {
                expired.push(format!("{target_path}@{}", item.run_id));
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
        let expired = {
            let _guard = self.lock_pending_l1().await;
            self.expire_stale_pending_l1_locked()?
        };
        if !expired.is_empty() {
            service.mark_status_dirty();
        }
        Ok(expired)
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
            prepared.push((
                target_path,
                pending.run_id.clone(),
                pending.base_sha256.clone(),
                pending.proposed_content.clone(),
            ));
        }

        // Commit all pending L1 files through one store-locked `write_family_v2` call so every
        // member's SHA-256 is verified atomically before any write lands.
        let allow_shrink = !archived_demoted_keys.is_empty() || cleanup_migration;
        let summary = if prepared.len() > 1 {
            "Approved dreamed MEMORY.md and USER.md updates".to_owned()
        } else {
            format!("Approved dreamed {} update", prepared[0].0)
        };
        let writes: Vec<FamilyWrite> = prepared
            .iter()
            .map(
                |(target_path, run_id, base_sha256, proposed_content)| FamilyWrite {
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
                Ok(FamilyWriteOutcome::AlreadyWritten) => {}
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
