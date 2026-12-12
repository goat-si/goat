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
            let manifest_path = dir_path.join("manifest.json");
            let manifest: Option<DreamStagingManifest> = fs::read_to_string(&manifest_path)
                .ok()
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
                        for entry in group {
                            let staged_abs = dir_path.join(&entry.staged_rel);
                            let Ok(staged_content) = fs::read_to_string(&staged_abs) else {
                                missing_staged = true;
                                break;
                            };
                            if entry.is_l1 && entry.allow_shrink {
                                let live_content =
                                    match service.read_file(entry.path.clone(), false).await {
                                        Ok(doc) => doc.content,
                                        Err(MemoryError::NotFound { .. }) => String::new(),
                                        Err(_) => {
                                            missing_staged = true;
                                            break;
                                        }
                                    };
                                let on_disk_archived =
                                    collect_archived_demoted_keys_from_disk(&self.memory_root);
                                let tombstones =
                                    read_tombstones(&self.memory_root).unwrap_or_default();
                                if validate_claim_level_diff_gate_with_archive(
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

    /// On-disk envelope supporting both legacy single-object `.dream/pending_l1_approval.json`
    /// and multi-file L1 approvals (`MEMORY.md` + `USER.md`).
    pub(super) fn read_pending_l1_approvals(&self) -> Result<Vec<PendingL1Approval>, MemoryError> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum StoredPending {
            Multi { items: Vec<PendingL1Approval> },
            Single(PendingL1Approval),
        }
        let abs = resolve_no_symlinks(&self.memory_root, Path::new(DREAM_PENDING_L1_REL_PATH))?;
        match fs::read_to_string(&abs) {
            Ok(raw) if !raw.trim().is_empty() => match serde_json::from_str::<StoredPending>(&raw)?
            {
                StoredPending::Multi { items } => Ok(items),
                StoredPending::Single(item) => Ok(vec![item]),
            },
            Ok(_) => Ok(Vec::new()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(MemoryError::Io(e)),
        }
    }

    /// Writes pending L1 approvals atomically (single item serialized as the legacy object for
    /// backwards compatibility; multiple items serialized as `{ "items": [...] }`).
    pub(super) fn write_pending_l1_approvals(
        &self,
        items: &[PendingL1Approval],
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
        let bytes = if items.len() == 1 {
            serde_json::to_vec_pretty(&items[0])?
        } else {
            serde_json::to_vec_pretty(&serde_json::json!({ "items": items }))?
        };
        atomic_write_bytes_no_symlinks(&abs, &bytes)
    }

    /// Loads the primary pending L1 approval staged by dreaming (`MEMORY.md` first if present).
    pub(super) fn read_pending_l1_approval(
        &self,
    ) -> Result<Option<PendingL1Approval>, MemoryError> {
        Ok(self.read_pending_l1_approvals()?.into_iter().next())
    }

    pub(super) fn lock_pending_l1(&self) -> Result<tokio::sync::MutexGuard<'_, ()>, MemoryError> {
        self.pending_l1_lock
            .try_lock()
            .map_err(|_| MemoryError::Conflict {
                current_revision: "dream_l1_pending".to_owned(),
                current_content: String::new(),
            })
    }

    pub fn pending_l1_approval(&self) -> Result<Option<PendingL1Approval>, MemoryError> {
        let _guard = self.lock_pending_l1()?;
        self.read_pending_l1_approval()
    }

    /// Loads all staged L1 dreaming approvals (`MEMORY.md` and/or `USER.md`).
    pub fn pending_l1_approvals(&self) -> Result<Vec<PendingL1Approval>, MemoryError> {
        let _guard = self.lock_pending_l1()?;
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
        let _guard = self.lock_pending_l1()?;
        let items = self.read_pending_l1_approvals()?;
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
            if let Err(gate_err) = validate_claim_level_diff_gate_with_archive(
                &target_path,
                current_content,
                &pending.proposed_content,
                &tombstones,
                &archived_demoted_keys,
            ) {
                return Err(MemoryError::InvalidRequest(format!(
                    "pending {target_path} approval failed safety gate: {gate_err:?}"
                )));
            }
            prepared.push((
                target_path,
                pending.run_id.clone(),
                pending.proposed_content.clone(),
                current.map(|d| d.revision),
            ));
        }

        let allow_shrink = !archived_demoted_keys.is_empty();
        let mut last_revision = String::new();
        for (target_path, run_id, proposed_content, base_revision) in prepared {
            let (edit_res, _) = service
                .write_file_v2(
                    EditRequest {
                        path: target_path.clone(),
                        content: proposed_content,
                        base_revision,
                        require_base_if_exists: false,
                        allow_shrink,
                        actor: DREAM_ACTOR.to_owned(),
                        source: Some(format!("dream-l1-approved:{run_id}")),
                    },
                    WriteV2Options {
                        pin_preimage: true,
                        run_kind: MemoryHistoryRunKind::Dreaming,
                        run_summary: Some(format!("Approved dreamed {target_path} update")),
                        ..WriteV2Options::default()
                    },
                )
                .await?;
            last_revision = edit_res.revision;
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
    pub fn dismiss_pending_l1(&self, expected_run_id: Option<String>) -> Result<bool, MemoryError> {
        Ok(self
            .dismiss_pending_l1_inner(expected_run_id.as_deref(), false)?
            .is_some())
    }

    /// Dismisses a proposal and returns its run id, reporting a mismatched id as a conflict.
    pub fn dismiss_pending_l1_matching(
        &self,
        expected_run_id: Option<&str>,
    ) -> Result<Option<String>, MemoryError> {
        self.dismiss_pending_l1_inner(expected_run_id, true)
    }

    pub(super) fn dismiss_pending_l1_inner(
        &self,
        expected_run_id: Option<&str>,
        conflict_on_mismatch: bool,
    ) -> Result<Option<String>, MemoryError> {
        let _guard = self.lock_pending_l1()?;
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
