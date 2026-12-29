//! `MemoryStore` file reads and writes: listing, reading, v1 and v2 writes and removal.

use super::*;

struct PreparedEdit {
    info: MemoryPathInfo,
    existing: Option<String>,
    previous_revision: Option<String>,
    content: String,
    now_str: String,
}

impl MemoryStore {
    /// Lists memory files (including virtual merged `episodic/YYYY-MM-DD.md` views).
    pub fn list_files(
        &self,
        prefix: Option<&str>,
        include_conflicts: bool,
    ) -> Result<Vec<MemoryFileEntry>, MemoryError> {
        let conflicts_by_slug = self.collect_conflicts_by_slug()?;
        let mut entries = Vec::new();

        // 1-2. Pages with a file of their own
        for page in self.page_paths()? {
            if let Some(entry) = self.build_regular_entry(&page, &conflicts_by_slug)? {
                entries.push(entry);
            }
        }

        // 3. Episodic virtual merged views (`episodic/YYYY-MM-DD.md`)
        for date in list_dates(&self.root)? {
            if let Some(merged) = render_merged_date(&self.root, &date)? {
                let labels = labels::derive_file_labels(&merged.path, &merged.content);
                entries.push(MemoryFileEntry {
                    entity_kind: None,
                    path: merged.path,
                    kind: MemoryFileKind::Episodic,
                    bytes: merged.bytes,
                    revision: merged.revision,
                    updated_at: merged.updated_at,
                    synced: true,
                    virtual_merged: true,
                    has_conflict: false,
                    provenance: None,
                    title: labels.title,
                    subtitle: labels.subtitle,
                    summary: labels.summary,
                });
            }
        }

        // 4. Optional conflict files
        if include_conflicts {
            for paths in conflicts_by_slug.values() {
                for cpath in paths {
                    if let Some(entry) = self.build_regular_entry(cpath, &conflicts_by_slug)? {
                        entries.push(entry);
                    }
                }
            }
        }

        // 5. Filter by optional prefix
        if let Some(pref) = prefix {
            let pref = pref.trim();
            if !pref.is_empty() {
                entries.retain(|e| e.path.starts_with(pref));
            }
        }

        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    /// How many files [Self::list_files] shows without a prefix or conflicts, without reading them.
    pub(super) fn count_files(&self) -> Result<u32, MemoryError> {
        let mut count = 0;
        for date in list_dates(&self.root)? {
            for shard in episodic::shard_paths(&self.root, &date)? {
                resolve_no_symlinks(&self.root, Path::new(&shard))?;
            }
            count += 1;
        }
        for page in self.page_paths()? {
            let (_, abs) = resolve_logical_path(&self.root, &page)?;
            match fs::metadata(&abs) {
                Ok(meta) => count += usize::from(meta.is_file()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
        }
        Ok(count as u32)
    }

    /// Paths of every page with a file of its own; the merged episodic days are not among them.
    /// The fixed ones (`MEMORY.md` and the like) are included whether or not they exist.
    fn page_paths(&self) -> Result<Vec<String>, MemoryError> {
        let mut pages = Vec::new();

        // 1. L1 files
        for &l1 in L1_FILES {
            pages.push(l1.to_owned());
        }

        // 2. Scoped markdown directories (v1 + v2 machines/companies)
        for &dir_name in crate::paths::SCOPED_PAGE_DIRS.iter().chain(&["threads"]) {
            let dir = resolve_no_symlinks(&self.root, Path::new(dir_name))?;
            if !dir.exists() {
                continue;
            }
            let mut names = Vec::new();
            for item in fs::read_dir(&dir)? {
                let item = item?;
                if let Some(name) = item.file_name().to_str()
                    && name.ends_with(".md")
                    && !name.starts_with('.')
                {
                    names.push(name.to_owned());
                }
            }
            names.sort();
            for name in names {
                let rel = format!("{dir_name}/{name}");
                pages.push(rel);
            }
            for rel in parts::list_member_pages(&self.root, dir_name)? {
                pages.push(rel);
            }
        }

        // 2b. Bot directories (`bots/<botId>/MEMORY.md` and `bots/<botId>/routines/<id>.md`)
        let bots_dir = resolve_no_symlinks(&self.root, Path::new("bots"))?;
        if bots_dir.exists() {
            let mut bot_ids = Vec::new();
            for item in fs::read_dir(&bots_dir)? {
                let item = item?;
                if item.file_type()?.is_dir()
                    && let Some(bot_id) = item.file_name().to_str()
                    && !bot_id.starts_with('.')
                {
                    bot_ids.push(bot_id.to_owned());
                }
            }
            bot_ids.sort();
            for bot_id in bot_ids {
                let mem_rel = format!("bots/{bot_id}/MEMORY.md");
                pages.push(mem_rel);
                for rel in parts::list_bot_taxonomy_pages(&self.root, &bot_id)? {
                    pages.push(rel);
                }
                let routines_rel = Path::new("bots").join(&bot_id).join("routines");
                let routines_dir = resolve_no_symlinks(&self.root, &routines_rel)?;
                if routines_dir.exists() {
                    let mut rnames = Vec::new();
                    for item in fs::read_dir(&routines_dir)? {
                        let item = item?;
                        if let Some(name) = item.file_name().to_str()
                            && name.ends_with(".md")
                            && !name.starts_with('.')
                        {
                            rnames.push(name.to_owned());
                        }
                    }
                    rnames.sort();
                    for name in rnames {
                        let rel = format!("bots/{bot_id}/routines/{name}");
                        pages.push(rel);
                    }
                }
                let bot_ep_rel = Path::new("bots").join(&bot_id).join("episodic");
                let bot_ep_dir = resolve_no_symlinks(&self.root, &bot_ep_rel)?;
                if bot_ep_dir.exists() {
                    let mut dates = Vec::new();
                    for date_item in fs::read_dir(&bot_ep_dir)? {
                        let date_item = date_item?;
                        if date_item.file_type()?.is_dir()
                            && let Some(date) = date_item.file_name().to_str()
                            && !date.starts_with('.')
                        {
                            dates.push(date.to_owned());
                        }
                    }
                    dates.sort();
                    for date in dates {
                        let date_rel = bot_ep_rel.join(&date);
                        let date_dir = resolve_no_symlinks(&self.root, &date_rel)?;
                        let mut shards = Vec::new();
                        for shard_item in fs::read_dir(&date_dir)? {
                            let shard_item = shard_item?;
                            let ft = shard_item.file_type()?;
                            if ft.is_symlink() || !ft.is_file() {
                                continue;
                            }
                            if let Some(name) = shard_item.file_name().to_str()
                                && (name.ends_with(".md") || name.ends_with(".jsonl"))
                                && !name.starts_with('.')
                            {
                                shards.push(name.to_owned());
                            }
                        }
                        shards.sort();
                        for name in shards {
                            let rel = format!("bots/{bot_id}/episodic/{date}/{name}");
                            pages.push(rel);
                        }
                    }
                }
            }
        }

        Ok(pages)
    }

    /// Reads one memory file (or virtual merged `episodic/YYYY-MM-DD.md`) with optional history & conflict paths.
    pub fn read_file(
        &self,
        path: &str,
        include_history: bool,
    ) -> Result<MemoryFileDocument, MemoryError> {
        let info = classify_path(path)?;

        if info.virtual_merged {
            let date =
                episodic_date_from_path(&info.path).ok_or_else(|| MemoryError::InvalidPath {
                    path: info.path.clone(),
                    reason: "invalid episodic date".to_owned(),
                })?;
            let merged =
                render_merged_date(&self.root, date)?.ok_or_else(|| MemoryError::NotFound {
                    path: info.path.clone(),
                })?;
            return Ok(MemoryFileDocument {
                path: merged.path,
                kind: MemoryFileKind::Episodic,
                content: merged.content,
                revision: merged.revision,
                bytes: merged.bytes,
                updated_at: merged.updated_at,
                synced: true,
                virtual_merged: true,
                history: if include_history {
                    Some(Vec::new())
                } else {
                    None
                },
                conflicts: Vec::new(),
            });
        }

        let (_, abs) = resolve_logical_path(&self.root, &info.path)?;
        let content = safe_read_to_string(&self.root, Path::new(&info.path))?.ok_or_else(|| {
            MemoryError::NotFound {
                path: info.path.clone(),
            }
        })?;
        let bytes = content.len() as u64;
        let revision = revision_for(content.as_bytes());
        let updated_at = file_mtime_rfc3339(&abs);
        let page_id = page_id_for_doc(&info.path, &content);
        let history = if include_history {
            Some(read_history_for_page(&self.root, &page_id, &info.path)?)
        } else {
            None
        };
        let conflicts = self
            .collect_conflicts_by_slug()?
            .remove(&path_to_slug(&info.path))
            .unwrap_or_default();

        Ok(MemoryFileDocument {
            path: info.path,
            kind: info.kind,
            content,
            revision,
            bytes,
            updated_at,
            synced: info.synced,
            virtual_merged: false,
            history,
            conflicts,
        })
    }

    /// Creates or edits a memory Markdown file with secret/PII guard, size cap, shrink gate,
    /// hard file budget, optimistic concurrency, NFC/LF normalization, collision refusal,
    /// atomic write, page-ID history append, run ledger recording, FTS update, and sync op.
    pub fn write_file(&mut self, req: EditRequest) -> Result<MemoryEditResult, MemoryError> {
        let (res, _) = self.write_file_v2(req, WriteV2Options::default())?;
        Ok(res)
    }

    /// Validate a set of distinct page edits before publishing any history or sync
    /// operations. Call under the same store lock as the subsequent writes. Each
    /// write still runs every check again to defend against external file edits.
    pub fn preflight_edits<'a>(
        &self,
        edits: impl Iterator<Item = &'a EditRequest>,
        opts: &WriteV2Options,
    ) -> Result<(), MemoryError> {
        let mut paths = BTreeMap::new();
        let mut old = 0u64;
        let mut new = 0u64;
        let mut peak = 0u64;
        for req in edits {
            let edit = self.prepare_edit(req, opts)?;
            let mut prefix = String::new();
            for segment in edit.info.path.split('/') {
                prefix.push('/');
                prefix.push_str(segment);
                if let Some(other) = paths.insert(prefix.to_lowercase(), prefix.clone())
                    && other != prefix
                {
                    return Err(MemoryError::InvalidPath {
                        path: edit.info.path,
                        reason: "case collision within write batch".into(),
                    });
                }
            }
            old += edit.existing.as_ref().map_or(0, |s| s.len() as u64);
            new += edit.content.len() as u64;
            peak = peak.max(new.saturating_sub(old));
        }
        check_file_write_budget(&self.root, 0, peak, self.config.files_hard_bytes)
    }

    fn prepare_edit(
        &self,
        req: &EditRequest,
        opts: &WriteV2Options,
    ) -> Result<PreparedEdit, MemoryError> {
        let info = classify_path(&req.path)?;
        if !info.writable_by_edit {
            return Err(MemoryError::ReadOnlyPath { path: info.path });
        }

        // 0. Refuse NFC-vs-NFD and case-insensitive sibling path collisions.
        check_path_collision(&self.root, &info.path)?;

        // Read existing content early so `ensure_ulid` preserves an existing page's ULID rather
        // than minting a new ID when an edit omits frontmatter.
        let existing = safe_read_to_string(&self.root, Path::new(&info.path))?;
        let old_bytes = existing.as_ref().map_or(0usize, String::len);
        let existing_with_revision = existing.as_ref().map(|c| (c, revision_for(c.as_bytes())));
        let previous_revision = existing_with_revision
            .as_ref()
            .map(|(_, revision)| revision.clone());

        // Normalize line endings to LF before scanning, hashing, and writing.
        let mut content = normalize_lf(&req.content);
        let now_str = now_rfc3339();
        if opts.ensure_ulid {
            if parse_frontmatter(&content).id().is_none()
                && let Some(existing_id) = existing
                    .as_deref()
                    .and_then(|prev| parse_frontmatter(prev).id().map(str::to_owned))
                    .filter(|id| crate::io::is_valid_ulid(id))
            {
                let fm = parse_frontmatter(&content);
                if fm.body_start_offset > 0 {
                    // Existing frontmatter block without `id:` -> insert preserved ULID.
                    let after_open = content.find('\n').map_or(0, |i| i + 1);
                    let mut rebuilt = String::with_capacity(content.len() + 40);
                    rebuilt.push_str(&content[..after_open]);
                    rebuilt.push_str(&format!("id: {existing_id}\n"));
                    rebuilt.push_str(&content[after_open..]);
                    content = rebuilt;
                } else {
                    content = format!(
                        "---\nid: {existing_id}\nkind: {}\nupdated: {now_str}\n---\n\n{content}",
                        kind_to_str(info.kind)
                    );
                }
            } else {
                let (with_ulid, _) = ensure_frontmatter_ulid(
                    &content,
                    Some(kind_to_str(info.kind)),
                    None,
                    Some(&now_str),
                );
                content = with_ulid;
            }
        }

        // 1. Secret & PII refusal guard (never echoes secrets/PII)
        if let Err(rules) = scan_for_secrets(&content) {
            return Err(MemoryError::SecretRefused { rules });
        }

        // 2. Per-file size cap (L1 / Bot MEMORY.md = 8 KiB, topic pages = 64 KiB)
        let cap = self.file_cap_for(&info);
        let new_bytes = content.len();
        if new_bytes > cap {
            return Err(MemoryError::FileTooLarge {
                path: info.path,
                bytes: new_bytes as u64,
                max_bytes: cap as u64,
            });
        }

        // 3. Anti-resurrection check against `forgotten.jsonl`
        let tombstones = read_tombstones(&self.root)?;
        if let Some(ts) = check_anti_resurrection(
            &tombstones,
            Some(&info.path),
            None,
            req.source.as_deref(),
            &content,
        ) {
            return Err(MemoryError::Forgotten {
                tombstone_id: ts.tombstone_id.clone(),
            });
        }

        // 5. Optimistic concurrency check
        if let Some((cur_content, cur_rev)) = &existing_with_revision {
            match &req.base_revision {
                Some(base) if base != cur_rev => {
                    return Err(MemoryError::Conflict {
                        current_revision: cur_rev.clone(),
                        current_content: (*cur_content).clone(),
                    });
                }
                None if req.require_base_if_exists => {
                    return Err(MemoryError::Conflict {
                        current_revision: cur_rev.clone(),
                        current_content: (*cur_content).clone(),
                    });
                }
                _ => {}
            }
        } else if let Some(base) = &req.base_revision
            && !base.is_empty()
        {
            return Err(MemoryError::Conflict {
                current_revision: String::new(),
                current_content: String::new(),
            });
        }

        // 6. Shrink gate: refuse >50% drop on files > 4 KiB unless `allow_shrink` is true
        if !req.allow_shrink
            && old_bytes > self.config.shrink_gate_min_bytes
            && new_bytes < old_bytes
        {
            let dropped = old_bytes - new_bytes;
            let drop_percent = (dropped * 100) / old_bytes;
            if drop_percent > self.config.shrink_gate_max_drop_percent {
                return Err(MemoryError::ShrinkGateRefused {
                    path: info.path,
                    old_bytes: old_bytes as u64,
                    new_bytes: new_bytes as u64,
                    drop_percent: drop_percent as u64,
                });
            }
        }

        Ok(PreparedEdit {
            info,
            existing,
            previous_revision,
            content,
            now_str,
        })
    }

    /// Memory v2 write supporting optional ULID injection, external autosave coalescing,
    /// pinned dream/revert pre-images, and typed `.history/runs.jsonl` recording.
    pub fn write_file_v2(
        &mut self,
        req: EditRequest,
        opts: WriteV2Options,
    ) -> Result<(MemoryEditResult, Option<MemoryHistoryRun>), MemoryError> {
        let PreparedEdit {
            info,
            existing,
            previous_revision,
            content,
            now_str,
        } = self.prepare_edit(&req, &opts)?;
        let created = existing.is_none();
        let old_bytes = existing.as_ref().map_or(0, String::len);
        let new_bytes = content.len();
        // 7. Hard file budget (64 MiB): shrinking writes (new_bytes <= old_bytes) ALWAYS allowed!
        check_file_write_budget(
            &self.root,
            old_bytes as u64,
            new_bytes as u64,
            self.config.files_hard_bytes,
        )?;

        // Determine stable page ID (prefer frontmatter ULID `id`, fall back to existing frontmatter
        // `id`, else deterministic NFC path slug).
        let page_id = crate::io::resolve_page_id(&info.path, &content, existing.as_deref());

        // Pin existing pre-image before writing if requested (e.g. Dreaming or Revert).
        if opts.pin_preimage
            && let (Some(prev_content), Some(prev_rev)) = (&existing, &previous_revision)
        {
            let pinned_existing = pin_history_revision(&self.root, &page_id, prev_rev)?;
            if !pinned_existing {
                append_history_for_page(
                    &self.root,
                    &page_id,
                    &info.path,
                    MemoryHistoryEntry {
                        revision: prev_rev.clone(),
                        previous_revision: None,
                        at: now_str.clone(),
                        actor: req.actor.clone(),
                        source: Some("preimage".to_owned()),
                        content: prev_content.clone(),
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

        // 8. Atomic write
        if req.base_revision.as_deref() == Some("") {
            match crate::io::atomic_write_new(&self.root, Path::new(&info.path), content.as_bytes())
            {
                Err(MemoryError::Io(err)) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let current = safe_read_to_string(&self.root, Path::new(&info.path))?;
                    return Err(MemoryError::Conflict {
                        current_revision: current
                            .as_ref()
                            .map_or_else(String::new, |c| revision_for(c.as_bytes())),
                        current_content: current.unwrap_or_default(),
                    });
                }
                result => result?,
            }
        } else {
            atomic_write(&self.root, Path::new(&info.path), content.as_bytes())?;
        }
        let revision = revision_for(content.as_bytes());
        let sha = sha256_hex(content.as_bytes());
        let ts_ms = now_ms();

        // 9. Append local page-ID history (per-file + 16 MiB global cap + 5m autosave coalesce).
        // When `pin_preimage` is set (Dreaming/Revert), also pin the after-image so 3-way reverse
        // merge still has an exact base even after >20 later edits!
        append_history_for_page(
            &self.root,
            &page_id,
            &info.path,
            MemoryHistoryEntry {
                revision: revision.clone(),
                previous_revision: previous_revision.clone(),
                at: now_str.clone(),
                actor: req.actor.clone(),
                source: req.source.clone(),
                content: content.clone(),
            },
            self.config.history_max_versions,
            self.config.history_max_bytes_per_file,
            AppendHistoryOptions {
                pinned: opts.pin_preimage,
                autosave: opts.autosave,
                coalesce_window_secs: self.config.history_autosave_coalesce_secs,
                global_max_bytes: self.config.history_global_max_bytes,
            },
        )?;

        // 9b. Append run manifest to `.history/runs.jsonl` when content changed.
        // Coalesced autosaves overwrite previous snapshots and are recorded as non-revertible.
        let recorded_run = if opts.record_run && existing.as_deref() != Some(content.as_str()) {
            let computed =
                compute_unified_diff(&info.path, existing.as_deref().unwrap_or(""), &content);
            let summary = opts.run_summary.unwrap_or_else(|| {
                if created {
                    format!("Created {} (+{} facts)", info.path, computed.facts_added)
                } else {
                    format!(
                        "Updated {} (+{} added, {} moved to History, {} removed)",
                        info.path,
                        computed.facts_added,
                        computed.facts_moved_to_history,
                        computed.facts_removed
                    )
                }
            });
            let run = MemoryHistoryRun {
                run_id: format!("run-{}", generate_ulid()),
                kind: opts.run_kind,
                at: now_str.clone(),
                actor: req.actor,
                device_id: self.device_id.clone(),
                summary,
                revertible: !opts.autosave,
                reverted_by: None,
                files: vec![MemoryHistoryRunFileDiff {
                    page_id,
                    path: info.path.clone(),
                    before_revision: previous_revision.clone(),
                    after_revision: Some(revision.clone()),
                    unified_diff: computed.unified_diff,
                    facts_added: computed.facts_added,
                    facts_moved_to_history: computed.facts_moved_to_history,
                    facts_removed: computed.facts_removed,
                }],
            };
            Some(append_history_run(
                &self.root,
                run,
                self.config.history_global_max_bytes,
            )?)
        } else {
            None
        };

        // 10. Update derived FTS index and invalidate stale vector entries for this path
        self.index.upsert_doc(&IndexDoc {
            path: info.path.clone(),
            kind: kind_to_str(info.kind).to_owned(),
            revision: revision.clone(),
            updated_at: now_str,
            bytes: new_bytes as u64,
            content: content.clone(),
        })?;
        self.bump_mutation_epoch();
        if self.vector_index.is_available() {
            let _ = self.vector_index.remove_path(&info.path);
        }

        // 11. Emit sync op (only for synced paths!) and update LWW record
        if info.synced {
            let kind = if info.kind == MemoryFileKind::Conflict {
                MemoryOpKind::Conflict
            } else {
                MemoryOpKind::Put
            };
            let prior_base = self.sync_db.get_lww(&info.path)?.map(|r| (r.hlc, r.origin));
            let op = self.sync_db.append_local_op(
                &info.path,
                kind,
                Some(sha.clone()),
                Some(content),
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

        Ok((
            MemoryEditResult {
                path: info.path,
                revision,
                previous_revision,
                bytes: new_bytes as u64,
                created,
            },
            recorded_run,
        ))
    }

    /// Normal revertible file removal (distinct from Permanent Forget: pins pre-image in
    /// `.history/<pageId>.jsonl`, records a revertible `Remove` run in `.history/runs.jsonl`,
    /// and does NOT write a tombstone to `forgotten.jsonl`).
    pub fn remove_file(
        &mut self,
        path: &str,
        actor: &str,
    ) -> Result<MemoryHistoryRun, MemoryError> {
        let info = classify_path(path)?;
        if !info.writable_by_edit {
            return Err(MemoryError::ReadOnlyPath { path: info.path });
        }
        let existing =
            safe_read_to_string(&self.root, Path::new(&info.path))?.ok_or_else(|| {
                MemoryError::NotFound {
                    path: info.path.clone(),
                }
            })?;
        let page_id = page_id_for_doc(&info.path, &existing);
        let prev_rev = revision_for(existing.as_bytes());
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        // Ensure pre-image exists and is pinned in `.history/<pageId>.jsonl`.
        let pinned_existing = pin_history_revision(&self.root, &page_id, &prev_rev)?;
        if !pinned_existing {
            append_history_for_page(
                &self.root,
                &page_id,
                &info.path,
                MemoryHistoryEntry {
                    revision: prev_rev.clone(),
                    previous_revision: None,
                    at: now_str.clone(),
                    actor: actor.to_owned(),
                    source: Some("remove_preimage".to_owned()),
                    content: existing.clone(),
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

        let computed = compute_unified_diff(&info.path, &existing, "");
        let run = MemoryHistoryRun {
            run_id: format!("run-{}", generate_ulid()),
            kind: MemoryHistoryRunKind::Remove,
            at: now_str,
            actor: actor.to_owned(),
            device_id: self.device_id.clone(),
            summary: format!("Removed {}", info.path),
            revertible: true,
            reverted_by: None,
            files: vec![MemoryHistoryRunFileDiff {
                page_id,
                path: info.path,
                before_revision: Some(prev_rev),
                after_revision: None,
                unified_diff: computed.unified_diff,
                facts_added: computed.facts_added,
                facts_moved_to_history: computed.facts_moved_to_history,
                facts_removed: computed.facts_removed,
            }],
        };
        append_history_run(&self.root, run, self.config.history_global_max_bytes)
    }

    /// Appends rotated/trimmed `## History` entries idempotently to `.archive/<path>` under the
    /// store's serialized lock, re-reading live `forgotten.jsonl` tombstones fail-closed.
    pub fn archive_history_entries(
        &self,
        logical_path: &str,
        entries: &[Vec<String>],
    ) -> Result<usize, MemoryError> {
        if entries.is_empty() {
            return Ok(0);
        }
        let tombstones = read_tombstones(&self.root)?;
        crate::archive::append_entries_to_archive(&self.root, logical_path, entries, &tombstones)
    }

    /// Retires an emptied redundant page-family part (`<dir>/<stem>/part-<n>.md`) as part of a
    /// transactional Dreaming commit: pins its pre-image in `.history/<pageId>.jsonl`, removes the
    /// file atomically, cleans FTS5/vector indexes, emits a Pen 2 `Delete` sync op, and returns
    /// `(page_id, before_revision, computed_diff)` so the caller includes it in the single
    /// revertible `Dreaming` run record.
    ///
    /// Fail-closed: refuses any path that is not a `FamilyMember::Part(_)`.
    pub fn retire_part_file_for_dream(
        &mut self,
        path: &str,
        actor: &str,
    ) -> Result<(String, String, crate::history::ComputedDiff), MemoryError> {
        let info = classify_path(path)?;
        let is_part = crate::parts::parse_member_path(&info.path)
            .is_some_and(|m| matches!(m.member, crate::parts::FamilyMember::Part(_)));
        if !info.writable_by_edit || !is_part {
            return Err(MemoryError::InvalidRequest(format!(
                "only page-family part pages (<dir>/<stem>/part-<n>.md) may be retired by dreaming: {}",
                info.path
            )));
        }
        let existing =
            safe_read_to_string(&self.root, Path::new(&info.path))?.ok_or_else(|| {
                MemoryError::NotFound {
                    path: info.path.clone(),
                }
            })?;
        let page_id = page_id_for_doc(&info.path, &existing);
        let prev_rev = revision_for(existing.as_bytes());
        let now_str = now_rfc3339();
        let ts_ms = now_ms();

        let pinned_existing = pin_history_revision(&self.root, &page_id, &prev_rev)?;
        if !pinned_existing {
            append_history_for_page(
                &self.root,
                &page_id,
                &info.path,
                MemoryHistoryEntry {
                    revision: prev_rev.clone(),
                    previous_revision: None,
                    at: now_str,
                    actor: actor.to_owned(),
                    source: Some("dream_retire_preimage".to_owned()),
                    content: existing.clone(),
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

        let computed = compute_unified_diff(&info.path, &existing, "");
        Ok((page_id, prev_rev, computed))
    }
}
