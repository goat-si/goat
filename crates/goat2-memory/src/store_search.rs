//! `MemoryStore` search, index and vector rebuilds, sources, L1 context, and the disk scans and
//! reindex helpers behind them.

use super::*;

impl MemoryStore {
    /// Hybrid memory search (v1): exact scan first, then FTS5 trigram BM25, Hangul-aware.
    pub fn search(&mut self, req: SearchRequest) -> Result<MemorySearchResult, MemoryError> {
        let docs = self.load_searchable_docs()?;
        run_hybrid_search(
            &req,
            &docs,
            &mut self.index,
            self.config.search_time_budget_ms,
            self.config.search_byte_budget,
        )
    }

    /// Memory v2 3-lane RRF hybrid search (`Exact/2-char Korean` + `FTS5` + `Bekko` semantic)
    /// with section weighting (`Current` ×1.0 vs `History` ×0.5) and absolute relevance gating.
    pub fn search_v2(
        &mut self,
        req: HybridSearchV2Request,
        embedder: Option<&dyn Embedder>,
    ) -> Result<HybridSearchV2Result, MemoryError> {
        let docs = self.load_searchable_docs()?;
        run_hybrid_search_v2(
            &req,
            &docs,
            &mut self.index,
            &self.vector_index,
            embedder,
            self.config.search_time_budget_ms,
            self.config.search_byte_budget,
        )
    }

    /// Runs several hybrid searches (e.g. a per-turn query plan) over ONE load of the searchable
    /// documents, so a multi-probe recall costs one disk scan instead of one per probe.
    pub fn search_v2_batch(
        &mut self,
        reqs: Vec<HybridSearchV2Request>,
        embedder: Option<&dyn Embedder>,
    ) -> Result<Vec<HybridSearchV2Result>, MemoryError> {
        let docs = self.load_searchable_docs()?;
        reqs.iter()
            .map(|req| {
                run_hybrid_search_v2(
                    req,
                    &docs,
                    &mut self.index,
                    &self.vector_index,
                    embedder,
                    self.config.search_time_budget_ms,
                    self.config.search_byte_budget,
                )
            })
            .collect()
    }

    /// Rebuilds `.index/fts.sqlite` from scratch from all Markdown files and virtual episodic views. The
    /// Rebuild action; everything else uses [Self::refresh_index].
    pub fn rebuild_index(&mut self) -> Result<MemoryRebuildIndexResult, MemoryError> {
        let (docs, refused) = self.load_index_docs()?;
        let built = self.index.rebuild(&docs)?;
        self.forget_vectors(&refused)?;
        Ok(self.index_result(built))
    }

    /// Brings `.index/fts.sqlite` in line with the files, writing only what differs. Ends with the same
    /// content as [Self::rebuild_index], and rebuilds when the index is missing or damaged.
    pub fn refresh_index(&mut self) -> Result<MemoryRebuildIndexResult, MemoryError> {
        let (docs, refused) = self.load_index_docs()?;
        let refreshed = self.index.refresh(&docs)?;
        self.forget_vectors(&refused)?;
        Ok(self.index_result(refreshed))
    }

    /// Removes the vectors of pages that may not be indexed; a vector build may not follow.
    fn forget_vectors(&mut self, paths: &[String]) -> Result<(), MemoryError> {
        paths
            .iter()
            .try_for_each(|path| self.vector_index.forget_path(path))
    }

    /// The searchable documents that may be copied into an index, and the paths of the others.
    /// Exact search reads every file.
    fn load_indexable_docs(&self) -> Result<(Vec<SearchableDoc>, Vec<String>), MemoryError> {
        let mut docs = self.load_searchable_docs()?;
        let tombstones = read_tombstones(&self.root)?;
        let refused = self
            .index_guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain_indexable(&self.root, &tombstones, &mut docs);
        Ok((docs, refused))
    }

    fn load_index_docs(&self) -> Result<(Vec<IndexDoc>, Vec<String>), MemoryError> {
        let (docs, refused) = self.load_indexable_docs()?;
        let docs = docs
            .into_iter()
            .map(|d| IndexDoc {
                bytes: d.content.len() as u64,
                path: d.path,
                kind: kind_to_str(d.kind).to_owned(),
                revision: d.revision,
                updated_at: d.updated_at,
                content: d.content,
            })
            .collect();
        Ok((docs, refused))
    }

    fn index_result(
        &mut self,
        (indexed_files, duration_ms): (u32, u64),
    ) -> MemoryRebuildIndexResult {
        MemoryRebuildIndexResult {
            indexed_files,
            duration_ms,
            index_state: self.index.state(),
        }
    }

    /// Snapshots all searchable Markdown chunks for unlocked out-of-band semantic embedding.
    pub fn collect_vector_chunks(&self) -> Result<Vec<crate::chunker::MemoryChunk>, MemoryError> {
        let (searchable, _) = self.load_indexable_docs()?;
        let mut all_chunks = Vec::new();
        for doc in &searchable {
            all_chunks.extend(chunk_markdown_doc(&doc.path, doc.kind, &doc.content));
        }
        Ok(all_chunks)
    }

    /// Commits an in-memory built [`VectorIndex`] to disk and installs it ONLY if no store
    /// mutation (`forget`, `write`, `remove`, `revert`, `sync`, etc.) happened since
    /// `expected_epoch`. Returns `Ok(None)` without touching disk or memory if superseded.
    pub fn commit_rebuilt_vector_index(
        &mut self,
        expected_epoch: u64,
        mut index: VectorIndex,
    ) -> Result<Option<u32>, MemoryError> {
        if self.mutation_epoch != expected_epoch {
            return Ok(None);
        }
        index.commit_to_disk()?;
        let count = index.chunk_count();
        self.vector_index = index;
        Ok(Some(count))
    }

    /// Rebuilds the delete-safe `.index/bekko-vectors.{bin,meta.json}` semantic index from all
    /// Markdown documents using `embedder`. Returns the number of indexed chunks.
    pub fn rebuild_vector_index(&mut self, embedder: &dyn Embedder) -> Result<u32, MemoryError> {
        let all_chunks = self.collect_vector_chunks()?;
        self.vector_index.rebuild(&all_chunks, embedder)
    }

    /// Rebuilds both `.index/fts.sqlite` and (when `embedder` is ready) `.index/bekko-vectors.*`.
    pub fn rebuild_all_indexes(
        &mut self,
        embedder: Option<&dyn Embedder>,
    ) -> Result<(MemoryRebuildIndexResult, u32), MemoryError> {
        let fts_res = self.rebuild_index()?;
        let vec_chunks = if let Some(emb) = embedder
            && emb.is_ready()
        {
            self.rebuild_vector_index(emb)?
        } else {
            0
        };
        Ok((fts_res, vec_chunks))
    }

    /// Extracts provenance source references (`src:<id>`) cited in `path`.
    pub fn read_sources(&self, path: &str) -> Result<MemorySourceResult, MemoryError> {
        let doc = self.read_file(path, false)?;
        let mut sources = Vec::new();
        let mut seen: BTreeSet<(String, u32)> = BTreeSet::new();
        let lines: Vec<&str> = doc.content.lines().collect();

        for (idx, line) in lines.iter().enumerate() {
            let line_no = (idx + 1) as u32;
            for src_id in extract_source_ids(line) {
                if !seen.insert((src_id.clone(), line_no)) {
                    continue;
                }
                let (thread_id, message_id) = split_source_id(&src_id);
                let excerpt_line = if line.trim().starts_with("<!--") {
                    lines.get(idx + 1).copied().unwrap_or(line)
                } else {
                    line
                };
                sources.push(MemorySourceRef {
                    source_id: src_id,
                    thread_id,
                    message_id,
                    line: Some(line_no),
                    excerpt: Some(excerpt_line.trim().chars().take(240).collect()),
                });
            }
        }

        Ok(MemorySourceResult {
            path: doc.path,
            revision: doc.revision,
            sources,
        })
    }

    /// Builds the bounded L1 injection block (v1 compatibility: `<= 60 lines`, `<= 2500 chars`).
    pub fn build_l1_context_block(&self) -> Result<Option<String>, MemoryError> {
        context::build_l1_context_block(&self.root)
    }

    /// Builds the Memory v2 frozen L1 system block with independent budgets (`USER.md` 2,000c,
    /// `MEMORY.md` 2,500c, `bots/<botId>/MEMORY.md` 2,000c), excluding `TAXONOMY.md`.
    pub fn build_l1_context_v2(
        &self,
        opts: &L1ContextV2Options,
    ) -> Result<Option<L1ContextV2Result>, MemoryError> {
        context::build_l1_context_v2(&self.root, opts)
    }

    /// Builds a wire-ready Effective Prompt Preview from the exact options a session uses.
    pub fn effective_prompt_preview_with(
        &self,
        opts: &L1ContextV2Options,
    ) -> Result<MemoryEffectivePromptPreview, MemoryError> {
        context::build_effective_prompt_preview(&self.root, opts)
    }

    /// Builds a wire-ready Effective Prompt Preview for shared or per-bot scope.
    pub fn effective_prompt_preview(
        &self,
        bot_id: Option<&str>,
        exclude_shared_memory: bool,
    ) -> Result<MemoryEffectivePromptPreview, MemoryError> {
        context::build_effective_prompt_preview(
            &self.root,
            &L1ContextV2Options {
                bot_id: bot_id.map(str::to_owned),
                exclude_shared_memory,
                ..Default::default()
            },
        )
    }

    // -------------------------------------------------------------------------
    // Internal helpers
    // -------------------------------------------------------------------------

    pub(super) fn file_cap_for(&self, info: &MemoryPathInfo) -> usize {
        match info.kind {
            MemoryFileKind::L1 | MemoryFileKind::Bot => self.config.l1_file_max_bytes,
            MemoryFileKind::Episodic => self.config.episodic_shard_max_bytes,
            MemoryFileKind::Tombstone => usize::MAX,
            _ => self.config.page_max_bytes,
        }
    }

    pub(super) fn build_regular_entry(
        &self,
        logical_path: &str,
        conflicts_by_slug: &BTreeMap<String, Vec<String>>,
    ) -> Result<Option<MemoryFileEntry>, MemoryError> {
        let (info, abs) = resolve_logical_path(&self.root, logical_path)?;
        let Some(bytes) = safe_read_bytes(&self.root, Path::new(&info.path))? else {
            return Ok(None);
        };
        // A file that is not valid UTF-8 is still listed, with the size and revision of its real
        // bytes and labels from a lossy decode, so it never hides the other files; reading it
        // still reports the decode error (#5736).
        let content = String::from_utf8_lossy(&bytes);
        let fm = parse_frontmatter(&content);
        let slug = path_to_slug(&info.path);
        let has_conflict = conflicts_by_slug.get(&slug).is_some_and(|v| !v.is_empty());
        let labels = labels::derive_file_labels(&info.path, &content);

        Ok(Some(MemoryFileEntry {
            path: info.path,
            kind: info.kind,
            bytes: bytes.len() as u64,
            revision: revision_for(&bytes),
            updated_at: file_mtime_rfc3339(&abs),
            synced: info.synced,
            virtual_merged: false,
            has_conflict,
            provenance: fm.provenance().map(str::to_owned),
            title: labels.title,
            subtitle: labels.subtitle,
            summary: labels.summary,
            entity_kind: (info.kind == MemoryFileKind::Entity)
                .then(|| fm.kind().map(str::to_owned))
                .flatten()
                .filter(|k| k != "entity"),
        }))
    }

    pub(super) fn collect_conflicts_by_slug(
        &self,
    ) -> Result<BTreeMap<String, Vec<String>>, MemoryError> {
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let conflicts_dir = resolve_no_symlinks(&self.root, Path::new("conflicts"))?;
        if !conflicts_dir.exists() {
            return Ok(map);
        }
        for slug_entry in fs::read_dir(&conflicts_dir)? {
            let slug_entry = slug_entry?;
            if !slug_entry.file_type()?.is_dir() {
                continue;
            }
            let Some(slug) = slug_entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if slug.starts_with('.') {
                continue;
            }
            let mut list = Vec::new();
            for file_entry in fs::read_dir(slug_entry.path())? {
                let file_entry = file_entry?;
                let Some(fname) = file_entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if fname.ends_with(".md") && !fname.starts_with('.') {
                    list.push(format!("conflicts/{slug}/{fname}"));
                }
            }
            list.sort();
            if !list.is_empty() {
                map.insert(slug, list);
            }
        }
        Ok(map)
    }

    pub(super) fn collect_synced_disk_paths(&self) -> Result<Vec<String>, MemoryError> {
        let mut out = Vec::new();
        for &l1 in L1_FILES {
            if resolve_no_symlinks(&self.root, Path::new(l1))?.exists() {
                out.push(l1.to_owned());
            }
        }
        for &dir_name in crate::paths::SCOPED_PAGE_DIRS {
            let dir = resolve_no_symlinks(&self.root, Path::new(dir_name))?;
            if !dir.exists() {
                continue;
            }
            for item in fs::read_dir(&dir)? {
                let item = item?;
                let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !name.ends_with(".md") || name.starts_with('.') {
                    continue;
                }
                let rel = format!("{dir_name}/{name}");
                if let Ok(info) = classify_path(&rel)
                    && info.synced
                {
                    out.push(rel);
                }
            }
            for rel in parts::list_member_pages(&self.root, dir_name)? {
                if classify_path(&rel).is_ok_and(|info| info.synced) {
                    out.push(rel);
                }
            }
        }
        // Bot memory & routines & bot episodic shards
        let bots_dir = resolve_no_symlinks(&self.root, Path::new("bots"))?;
        if bots_dir.exists() {
            for bot_item in fs::read_dir(&bots_dir)? {
                let bot_item = bot_item?;
                if !bot_item.file_type()?.is_dir() {
                    continue;
                }
                let Some(bot_id) = bot_item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if bot_id.starts_with('.') {
                    continue;
                }
                let mem_rel = format!("bots/{bot_id}/MEMORY.md");
                if resolve_no_symlinks(&self.root, Path::new(&mem_rel))?.exists() {
                    out.push(mem_rel);
                }
                out.extend(parts::list_bot_taxonomy_pages(&self.root, &bot_id)?);
                let routines_dir = resolve_no_symlinks(
                    &self.root,
                    &Path::new("bots").join(&bot_id).join("routines"),
                )?;
                if routines_dir.exists() {
                    for r_item in fs::read_dir(&routines_dir)? {
                        let r_item = r_item?;
                        if let Some(name) = r_item.file_name().to_str()
                            && name.ends_with(".md")
                            && !name.starts_with('.')
                        {
                            out.push(format!("bots/{bot_id}/routines/{name}"));
                        }
                    }
                }
                let bot_ep_dir = resolve_no_symlinks(
                    &self.root,
                    &Path::new("bots").join(&bot_id).join("episodic"),
                )?;
                if bot_ep_dir.exists() {
                    for date_item in fs::read_dir(&bot_ep_dir)? {
                        let date_item = date_item?;
                        if !date_item.file_type()?.is_dir() {
                            continue;
                        }
                        let Some(date) = date_item.file_name().to_str().map(str::to_owned) else {
                            continue;
                        };
                        if date.starts_with('.') {
                            continue;
                        }
                        for shard_item in fs::read_dir(date_item.path())? {
                            let shard_item = shard_item?;
                            if let Some(name) = shard_item.file_name().to_str()
                                && (name.ends_with(".md") || name.ends_with(".jsonl"))
                                && !name.starts_with('.')
                            {
                                out.push(format!("bots/{bot_id}/episodic/{date}/{name}"));
                            }
                        }
                    }
                }
            }
        }
        // Episodic shards (both `.md` and legacy `.jsonl`)
        for date in list_dates(&self.root)? {
            let date_dir = resolve_no_symlinks(&self.root, &Path::new("episodic").join(&date))?;
            if !date_dir.exists() {
                continue;
            }
            for item in fs::read_dir(&date_dir)? {
                let item = item?;
                let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if (name.ends_with(".md") || name.ends_with(".jsonl")) && !name.starts_with('.') {
                    out.push(format!("episodic/{date}/{name}"));
                }
            }
        }
        // Conflicts
        for paths in self.collect_conflicts_by_slug()?.into_values() {
            out.extend(paths);
        }
        out.sort();
        Ok(out)
    }

    pub(super) fn load_searchable_docs(&self) -> Result<Vec<SearchableDoc>, MemoryError> {
        let entries = self.list_files(None, false)?;
        let mut docs = Vec::with_capacity(entries.len());
        for entry in entries {
            if let Ok(doc) = self.read_file(&entry.path, false) {
                docs.push(SearchableDoc {
                    path: doc.path,
                    kind: doc.kind,
                    revision: doc.revision,
                    updated_at: doc.updated_at,
                    content: doc.content,
                });
            }
        }
        Ok(docs)
    }

    pub(super) fn reindex_regular_file(&mut self, logical_path: &str) -> Result<(), MemoryError> {
        let Ok((info, abs)) = resolve_logical_path(&self.root, logical_path) else {
            return Ok(());
        };
        let content = safe_read_to_string(&self.root, Path::new(&info.path))?;
        let tombstones = read_tombstones(&self.root)?;
        if let Some(content) = content.filter(|c| may_index(&self.root, &tombstones, &info.path, c))
        {
            self.index.upsert_doc(&IndexDoc {
                path: info.path,
                kind: kind_to_str(info.kind).to_owned(),
                revision: revision_for(content.as_bytes()),
                updated_at: file_mtime_rfc3339(&abs),
                bytes: content.len() as u64,
                content,
            })?;
        } else {
            self.index.remove_doc(&info.path)?;
        }
        Ok(())
    }

    pub(super) fn reindex_episodic_shard_path(
        &mut self,
        logical_path: &str,
    ) -> Result<(), MemoryError> {
        if is_shared_episodic_path(logical_path) {
            if let Some(date) = episodic_date_from_path(logical_path).map(str::to_owned) {
                self.reindex_episodic_date(&date)?;
                if self.vector_index.is_available()
                    && let Ok(vpath) = episodic::virtual_logical_path(&date)
                {
                    let _ = self.vector_index.remove_path(&vpath);
                }
            }
        } else {
            self.reindex_regular_file(logical_path)?;
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(logical_path);
            }
        }
        Ok(())
    }

    pub(super) fn reindex_episodic_date(&mut self, date: &str) -> Result<(), MemoryError> {
        let vpath = episodic::virtual_logical_path(date)?;
        let merged = render_merged_date(&self.root, date)?;
        let tombstones = read_tombstones(&self.root)?;
        if let Some(merged) =
            merged.filter(|m| may_index(&self.root, &tombstones, &m.path, &m.content))
        {
            self.index.upsert_doc(&IndexDoc {
                path: merged.path,
                kind: kind_to_str(MemoryFileKind::Episodic).to_owned(),
                revision: merged.revision,
                updated_at: merged.updated_at,
                bytes: merged.bytes,
                content: merged.content,
            })?;
        } else {
            self.index.remove_doc(&vpath)?;
        }
        Ok(())
    }
}
