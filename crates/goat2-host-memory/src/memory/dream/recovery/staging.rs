use super::super::*;

struct StagedEntryMeta {
    live_content: String,
    staged_content: String,
    live_rev: Option<String>,
    staged_before_content: Option<String>,
}

struct PreparedGroupWrites {
    writes: Vec<FamilyWrite>,
    staged_meta: Vec<StagedEntryMeta>,
    group_invalid: bool,
    transient_io_failure: bool,
}

impl MemoryDreamEngine {
    pub(in super::super) async fn recover_incomplete_dreams_inner(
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
                    let completed = self
                        .recover_committing_manifest(service, &dir_path, &mut manifest)
                        .await;
                    if completed {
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

    /// Rolls forward a `Committing` staging manifest group-by-group. Returns `true` only when
    /// every group succeeded and any recovered history run was published cleanly so the staging
    /// directory may be removed safely.
    async fn recover_committing_manifest(
        &self,
        service: &MemoryService,
        dir_path: &Path,
        manifest: &mut DreamStagingManifest,
    ) -> bool {
        // Enforce dependency order while keeping every page family contiguous:
        // receiving topic pages first, retiring parts after, L1 last.
        manifest.entries.sort_by(|a, b| {
            let a_fam = a.family.as_deref().unwrap_or(&a.path);
            let b_fam = b.family.as_deref().unwrap_or(&b.path);
            (a.is_l1, a_fam, a.retire, &a.path).cmp(&(b.is_l1, b_fam, b.retire, &b.path))
        });

        // Track failed paths, rolled-forward diffs for crash-durable run publication,
        // and whether any transient I/O or unresolved group requires retaining the manifest.
        let mut failed_paths: BTreeSet<String> = BTreeSet::new();
        let mut transient_io_failure = false;
        let mut unresolved_groups = false;
        let mut recovered_diffs: Vec<goat2_contracts::MemoryHistoryRunFileDiff> = Vec::new();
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

            if !self.group_archive_proof_satisfied(group, &failed_paths) {
                unresolved_groups = true;
                for entry in group {
                    failed_paths.insert(entry.path.clone());
                }
                continue;
            }

            let prepared = self
                .validate_and_prepare_staging_group(service, dir_path, &manifest.run_id, group)
                .await;
            if prepared.transient_io_failure {
                transient_io_failure = true;
            }
            if prepared.group_invalid {
                unresolved_groups = true;
                for entry in group {
                    failed_paths.insert(entry.path.clone());
                }
                continue;
            }
            if prepared.writes.is_empty() {
                continue;
            }

            match service
                .write_family_v2(prepared.writes, dream_commit_write_options())
                .await
            {
                Ok(outcomes) => {
                    if outcomes.len() < group.len() {
                        unresolved_groups = true;
                        for entry in &group[outcomes.len()..] {
                            failed_paths.insert(entry.path.clone());
                        }
                    }
                    collect_recovered_group_diffs(
                        group,
                        outcomes,
                        prepared.staged_meta,
                        &mut recovered_diffs,
                        &mut failed_paths,
                        &mut unresolved_groups,
                        &mut transient_io_failure,
                    );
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

        // Publish the revertible run idempotently only after every group settles.
        // Keep the manifest on transient I/O failure.
        if !transient_io_failure && !unresolved_groups && !recovered_diffs.is_empty() {
            let published = self
                .publish_recovered_history_run(service, manifest, recovered_diffs)
                .await;
            if !published {
                transient_io_failure = true;
            }
        }

        !transient_io_failure && !unresolved_groups
    }

    fn group_archive_proof_satisfied(
        &self,
        group: &[StagedFileEntry],
        failed_paths: &BTreeSet<String>,
    ) -> bool {
        let needs_archive_proof = group
            .iter()
            .any(|e| !e.archive_deps.is_empty() || !e.archived_demoted_keys.is_empty());
        if !needs_archive_proof {
            return true;
        }
        let dep_failed = group
            .iter()
            .any(|e| e.archive_deps.iter().any(|dep| failed_paths.contains(dep)));
        if dep_failed {
            return false;
        }
        let on_disk_archived = collect_archived_demoted_keys_from_disk(&self.memory_root);
        !group
            .iter()
            .any(|e| !e.archived_demoted_keys.is_subset(&on_disk_archived))
    }

    /// Whole-group validation BEFORE applying any write in the group: a missing or invalid staged
    /// member aborts the entire group so no partial prefix lands on disk.
    async fn validate_and_prepare_staging_group(
        &self,
        service: &MemoryService,
        dir_path: &Path,
        run_id: &str,
        group: &[StagedFileEntry],
    ) -> PreparedGroupWrites {
        let mut writes = Vec::with_capacity(group.len());
        let mut staged_meta = Vec::with_capacity(group.len());
        let mut group_invalid = false;
        let mut transient_io_failure = false;
        let tombstones = read_tombstones(&self.memory_root).unwrap_or_default();
        let on_disk_archived = collect_archived_demoted_keys_from_disk(&self.memory_root);
        let anti_wipeout = AntiWipeoutGuard::default();

        for entry in group {
            if entry.retire {
                let is_part =
                    goat2_memory::parts::parse_member_path(&entry.path).is_some_and(|m| {
                        matches!(m.member, goat2_memory::parts::FamilyMember::Part(_))
                    });
                if !is_part {
                    group_invalid = true;
                    break;
                }
            }
            let staged_content = match read_staged_rel_file(dir_path, &entry.staged_rel) {
                Ok(s) => s,
                Err(transient) => {
                    transient_io_failure |= transient;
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
            let (live_content, live_rev) = match service.read_file(entry.path.clone(), false).await
            {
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
                // Enforce atomic pin preservation across ALL entries (including family members!).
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
                Some(rel) => match read_staged_rel_file(dir_path, rel) {
                    Ok(s) => Some(s),
                    Err(transient) => {
                        transient_io_failure |= transient;
                        group_invalid = true;
                        break;
                    }
                },
                None => None,
            };
            staged_meta.push(StagedEntryMeta {
                live_content,
                staged_content: staged_content.clone(),
                live_rev,
                staged_before_content,
            });
            writes.push(FamilyWrite {
                req: EditRequest {
                    path: entry.path.clone(),
                    content: staged_content,
                    base_revision: None,
                    require_base_if_exists: false,
                    allow_shrink: entry.allow_shrink || entry.is_l1,
                    actor: DREAM_ACTOR.to_owned(),
                    source: Some(format!("dream-recovery:{run_id}")),
                },
                base_sha256: entry.base_sha256.clone(),
                new_sha256: entry.new_sha256.clone(),
                archive_entries: entry.archive_entries.clone(),
                retire: entry.retire,
            });
        }

        PreparedGroupWrites {
            writes,
            staged_meta,
            group_invalid,
            transient_io_failure,
        }
    }

    async fn publish_recovered_history_run(
        &self,
        service: &MemoryService,
        manifest: &DreamStagingManifest,
        recovered_diffs: Vec<goat2_contracts::MemoryHistoryRunFileDiff>,
    ) -> bool {
        let already_recorded = goat2_memory::history::read_history_runs(&self.memory_root)
            .unwrap_or_default()
            .iter()
            .any(|r| r.run_id == manifest.run_id);
        if already_recorded {
            return true;
        }
        let added: u32 = recovered_diffs.iter().map(|d| d.facts_added).sum();
        let moved: u32 = recovered_diffs
            .iter()
            .map(|d| d.facts_moved_to_history)
            .sum();
        let removed: u32 = recovered_diffs.iter().map(|d| d.facts_removed).sum();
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
            return false;
        }
        true
    }
}

/// Reads a relative file inside a staging directory without traversing symlinks.
/// Returns `Err(true)` on transient I/O errors and `Err(false)` on permanent/missing errors.
fn read_staged_rel_file(dir_path: &Path, rel: &str) -> Result<String, bool> {
    let abs = match resolve_no_symlinks(dir_path, Path::new(rel)) {
        Ok(p) => p,
        Err(MemoryError::Io(_)) => return Err(true),
        Err(_) => return Err(false),
    };
    match fs::read_to_string(&abs) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(false),
        Err(_) => Err(true),
    }
}

fn collect_recovered_group_diffs(
    group: &[StagedFileEntry],
    outcomes: Vec<Result<FamilyWriteOutcome, MemoryError>>,
    staged_meta: Vec<StagedEntryMeta>,
    recovered_diffs: &mut Vec<goat2_contracts::MemoryHistoryRunFileDiff>,
    failed_paths: &mut BTreeSet<String>,
    unresolved_groups: &mut bool,
    transient_io_failure: &mut bool,
) {
    for ((entry, outcome), meta) in group.iter().zip(outcomes).zip(staged_meta) {
        match outcome {
            Ok(FamilyWriteOutcome::Written(res)) => {
                let computed = goat2_memory::history::compute_unified_diff(
                    &entry.path,
                    &meta.live_content,
                    &meta.staged_content,
                );
                recovered_diffs.push(goat2_contracts::MemoryHistoryRunFileDiff {
                    page_id: goat2_memory::io::resolve_page_id(
                        &entry.path,
                        &meta.staged_content,
                        Some(&meta.live_content),
                    ),
                    path: entry.path.clone(),
                    before_revision: meta.live_rev,
                    after_revision: Some(res.revision),
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                });
            }
            Ok(FamilyWriteOutcome::Retired {
                page_id,
                before_revision,
                unified_diff,
                facts_removed,
            }) => {
                recovered_diffs.push(goat2_contracts::MemoryHistoryRunFileDiff {
                    page_id,
                    path: entry.path.clone(),
                    before_revision: Some(before_revision),
                    after_revision: None,
                    unified_diff,
                    facts_added: 0,
                    facts_moved_to_history: 0,
                    facts_removed,
                });
            }
            Ok(FamilyWriteOutcome::AlreadyWritten) => {
                // Reconstruct the revertible diff even when the crash happened after this
                // write/retirement had already landed on disk (`AlreadyWritten`).
                let was_new_file = entry.base_sha256 == sha256_str_hex("");
                if meta.staged_before_content.is_some() || was_new_file {
                    let before_str = meta.staged_before_content.as_deref().unwrap_or("");
                    let after_str = if entry.retire {
                        ""
                    } else {
                        meta.staged_content.as_str()
                    };
                    let computed = goat2_memory::history::compute_unified_diff(
                        &entry.path,
                        before_str,
                        after_str,
                    );
                    let page_id = if entry.retire {
                        goat2_memory::io::resolve_page_id(&entry.path, before_str, None)
                    } else {
                        goat2_memory::io::resolve_page_id(
                            &entry.path,
                            after_str,
                            (!before_str.is_empty()).then_some(before_str),
                        )
                    };
                    recovered_diffs.push(goat2_contracts::MemoryHistoryRunFileDiff {
                        page_id,
                        path: entry.path.clone(),
                        before_revision: entry.base_revision.clone(),
                        after_revision: if entry.retire { None } else { meta.live_rev },
                        unified_diff: computed.unified_diff,
                        facts_added: computed.facts_added,
                        facts_moved_to_history: computed.facts_moved_to_history,
                        facts_removed: computed.facts_removed,
                    });
                }
            }
            Err(err) => {
                *unresolved_groups = true;
                if is_fatal_store_error(&err) {
                    *transient_io_failure = true;
                }
                failed_paths.insert(entry.path.clone());
            }
        }
    }
}
