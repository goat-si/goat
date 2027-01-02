use super::super::*;

struct PendingL1VerificationContext {
    tombstones: Vec<ForgetTombstone>,
    archived_demoted_keys: BTreeSet<String>,
    on_disk_non_l1_claims: Option<BTreeSet<String>>,
}

struct PreparedPendingL1 {
    target_path: String,
    run_id: String,
    base_sha256: String,
    capped_content: String,
    archive_entries: Vec<Vec<String>>,
}

impl PreparedPendingL1 {
    fn into_family_write(self, source_prefix: &str) -> FamilyWrite {
        let new_sha256 = sha256_str_hex(&self.capped_content);
        FamilyWrite {
            req: EditRequest {
                path: self.target_path,
                content: self.capped_content,
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: true,
                actor: DREAM_ACTOR.to_owned(),
                source: Some(format!("{source_prefix}:{}", self.run_id)),
            },
            base_sha256: self.base_sha256,
            new_sha256,
            archive_entries: self.archive_entries,
            retire: false,
        }
    }
}

enum PendingL1ValidationFailure {
    NonL1Path(String),
    ShaMismatch {
        current_revision: String,
        current_content: String,
    },
    TrustGate(String),
    AntiWipeout(String),
    ClaimGate(String),
}

impl MemoryDreamEngine {
    async fn load_pending_l1_verification_context(
        &self,
        service: &MemoryService,
        cleanup_migration: bool,
    ) -> Result<PendingL1VerificationContext, MemoryError> {
        let root_for_verify = self.memory_root.clone();
        let (tombstones, archived_demoted_keys) = tokio::task::spawn_blocking(move || {
            let tombstones = read_tombstones(&root_for_verify)?;
            let archived = collect_archived_demoted_keys_from_disk(&root_for_verify);
            Ok::<_, MemoryError>((tombstones, archived))
        })
        .await
        .map_err(|e| MemoryError::Io(std::io::Error::other(e.to_string())))??;

        let on_disk_non_l1_claims = if cleanup_migration {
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

        Ok(PendingL1VerificationContext {
            tombstones,
            archived_demoted_keys,
            on_disk_non_l1_claims,
        })
    }

    fn validate_and_prepare_pending_l1(
        &self,
        pending: &PendingL1Approval,
        current_content: &str,
        current_revision: Option<&str>,
        ctx: &PendingL1VerificationContext,
        cleanup_migration: bool,
    ) -> Result<PreparedPendingL1, PendingL1ValidationFailure> {
        let target_path = pending.path.as_deref().unwrap_or("MEMORY.md").to_owned();
        if target_path != "MEMORY.md" && target_path != "USER.md" {
            return Err(PendingL1ValidationFailure::NonL1Path(target_path));
        }
        let current_sha = sha256_str_hex(current_content);
        if current_sha != pending.base_sha256 {
            return Err(PendingL1ValidationFailure::ShaMismatch {
                current_revision: current_revision.unwrap_or_default().to_owned(),
                current_content: current_content.to_owned(),
            });
        }
        if let Err(trust_err) = MemoryTrustGate::validate_edit(
            &target_path,
            current_content,
            &pending.proposed_content,
            TrustGateMode::Universal,
        ) {
            return Err(PendingL1ValidationFailure::TrustGate(format!(
                "{trust_err:?}"
            )));
        }
        let cleanup_opts = CleanupGateOptions {
            allow_broken_fragments: cleanup_migration,
            cross_file_preserved_claims: if cleanup_migration {
                ctx.on_disk_non_l1_claims.as_ref()
            } else {
                None
            },
        };
        if let Err(wipeout_err) = AntiWipeoutGuard::default().check_single_file(
            &target_path,
            current_content,
            &pending.proposed_content,
            &ctx.tombstones,
            &ctx.archived_demoted_keys,
            cleanup_opts,
        ) {
            return Err(PendingL1ValidationFailure::AntiWipeout(format!(
                "{wipeout_err:?}"
            )));
        }
        let gate_res = if cleanup_migration {
            validate_claim_level_diff_gate_with_cleanup(
                &target_path,
                current_content,
                &pending.proposed_content,
                &ctx.tombstones,
                &ctx.archived_demoted_keys,
                cleanup_opts,
            )
        } else {
            validate_claim_level_diff_gate_with_archive(
                &target_path,
                current_content,
                &pending.proposed_content,
                &ctx.tombstones,
                &ctx.archived_demoted_keys,
            )
        };
        if let Err(gate_err) = gate_res {
            return Err(PendingL1ValidationFailure::ClaimGate(format!(
                "{gate_err:?}"
            )));
        }
        let (capped_content, archive_entries) = prepare_history_archival(
            &self.memory_root,
            &target_path,
            current_content,
            &pending.proposed_content,
            &ctx.tombstones,
        );
        Ok(PreparedPendingL1 {
            target_path,
            run_id: pending.run_id.clone(),
            base_sha256: pending.base_sha256.clone(),
            capped_content,
            archive_entries,
        })
    }

    /// Auto-applies clean pending L1 approvals on Home when `require_l1_approval == false`.
    ///
    /// Safety invariants:
    /// - Home-leader only (`leader_status().await.is_leader`), checked again right before each
    ///   write; followers never auto-apply and a leader that lost Home keeps what is left. As in
    ///   the dream commit, leadership is a snapshot: a write already handed to the store still lands
    ///   when Home moves meanwhile, checked against its base hash and synced like any other edit.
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
        if !self.leader_status_bounded().await.is_leader {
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

        let ctx = self
            .load_pending_l1_verification_context(service, cleanup_migration)
            .await?;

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
            let current_revision = current.as_ref().map(|d| d.revision.as_str());
            let prepared = match self.validate_and_prepare_pending_l1(
                &pending,
                current_content,
                current_revision,
                &ctx,
                cleanup_migration,
            ) {
                Ok(p) => p,
                Err(PendingL1ValidationFailure::NonL1Path(_)) => continue,
                Err(PendingL1ValidationFailure::ShaMismatch { .. }) => {
                    tracing::info!(
                        path = %target_path,
                        run_id = %pending.run_id,
                        "dropping stale pending L1 during auto-apply drain (SHA mismatch)"
                    );
                    continue;
                }
                Err(PendingL1ValidationFailure::TrustGate(err)) => {
                    tracing::warn!(
                        path = %target_path,
                        run_id = %pending.run_id,
                        trust_err = %err,
                        "dropping pending L1 during auto-apply drain (trust gate)"
                    );
                    continue;
                }
                Err(PendingL1ValidationFailure::AntiWipeout(err)) => {
                    tracing::warn!(
                        path = %target_path,
                        run_id = %pending.run_id,
                        wipeout_err = %err,
                        "dropping pending L1 during auto-apply drain (anti-wipeout guard)"
                    );
                    continue;
                }
                Err(PendingL1ValidationFailure::ClaimGate(err)) => {
                    tracing::warn!(
                        path = %target_path,
                        run_id = %pending.run_id,
                        gate_err = %err,
                        "dropping pending L1 during auto-apply drain (claim gate)"
                    );
                    continue;
                }
            };
            let write = prepared.into_family_write("dream-l1-auto-applied");
            if !self.leader_status_bounded().await.is_leader {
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

    pub(in super::super) async fn approve_pending_l1_inner(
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

        let ctx = self
            .load_pending_l1_verification_context(service, cleanup_migration)
            .await?;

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
            let current_revision = current.as_ref().map(|d| d.revision.as_str());
            let item = self
                .validate_and_prepare_pending_l1(
                    pending,
                    current_content,
                    current_revision,
                    &ctx,
                    cleanup_migration,
                )
                .map_err(|failure| match failure {
                    PendingL1ValidationFailure::NonL1Path(path) => MemoryError::InvalidRequest(
                        format!("pending L1 approval targets non-L1 path: {path}"),
                    ),
                    PendingL1ValidationFailure::ShaMismatch {
                        current_revision,
                        current_content,
                    } => MemoryError::Conflict {
                        current_revision,
                        current_content,
                    },
                    PendingL1ValidationFailure::TrustGate(err) => MemoryError::InvalidRequest(
                        format!("pending {target_path} approval failed trust gate: {err}"),
                    ),
                    PendingL1ValidationFailure::AntiWipeout(err) => MemoryError::InvalidRequest(
                        format!("pending {target_path} approval failed anti-wipeout guard: {err}"),
                    ),
                    PendingL1ValidationFailure::ClaimGate(err) => MemoryError::InvalidRequest(
                        format!("pending {target_path} approval failed safety gate: {err}"),
                    ),
                })?;
            prepared.push(item);
        }

        // Commit all pending L1 files through one store-locked `write_family_v2` call so every
        // member's SHA-256 is verified atomically before any write lands.
        let summary = if prepared.len() > 1 {
            "Approved dreamed MEMORY.md and USER.md updates".to_owned()
        } else {
            format!("Approved dreamed {} update", prepared[0].target_path)
        };
        let writes: Vec<FamilyWrite> = prepared
            .into_iter()
            .map(|item| item.into_family_write("dream-l1-approved"))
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
}
