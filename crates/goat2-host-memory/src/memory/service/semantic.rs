//! `MemoryService` semantic model and hybrid search: semantic actions, Bekko download and prewarm,
//! FTS and vector rebuilds, prompt previews and hybrid search.

use super::*;

impl MemoryService {
    /// Executes a semantic model lifecycle action (`download | prewarm | unload | rebuild | cancel`).
    pub async fn handle_semantic_action(
        &self,
        action: &str,
    ) -> Result<MemorySemanticStatus, MemoryError> {
        match action.trim() {
            "download" => Ok(self.spawn_background_download(true)),
            "cancel" => {
                self.model_manager.cancel_download();
                self.mark_status_dirty();
                Ok(self.model_manager.status())
            }
            "prewarm" => {
                let mm = Arc::clone(&self.model_manager);
                let status = tokio::task::spawn_blocking(move || mm.prewarm())
                    .await
                    .map_err(|e| {
                        MemoryError::Io(std::io::Error::other(format!(
                            "memory semantic prewarm worker failed: {e}"
                        )))
                    })?;
                self.mark_status_dirty();
                Ok(status)
            }
            "unload" => {
                // Waits for a load or an embedding in progress.
                let mm = Arc::clone(&self.model_manager);
                let status = tokio::task::spawn_blocking(move || mm.unload())
                    .await
                    .map_err(|e| {
                        MemoryError::Io(std::io::Error::other(format!(
                            "memory semantic unload worker failed: {e}"
                        )))
                    })?;
                self.mark_status_dirty();
                Ok(status)
            }
            "rebuild" => {
                self.rebuild_fts_and_vectors(false).await?;
                Ok(self.semantic_status())
            }
            other => Err(MemoryError::InvalidRequest(format!(
                "unsupported memory semantic action: {other}"
            ))),
        }
    }

    pub(super) fn spawn_background_download(&self, force_on_metered: bool) -> MemorySemanticStatus {
        if !self.model_manager.is_enabled() {
            return self.model_manager.status();
        }
        if self.model_manager.is_installed_on_disk() {
            if !self.model_manager.is_vector_ready() && !self.is_memory_pressure_active() {
                self.spawn_prewarm_and_sync_vectors();
            }
            return self.model_manager.status();
        }
        if self
            .download_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return self.model_manager.status();
        }

        let flag_guard = AtomicFlagResetGuard(Arc::clone(&self.download_in_flight));
        let cancel_rx = self.model_manager.prepare_cancel_receiver();
        if !self.model_manager.is_enabled() || self.rebuild_cancel.load(Ordering::Relaxed) {
            drop(flag_guard);
            return self.model_manager.status();
        }

        let status = if force_on_metered {
            self.model_manager.mark_download_starting()
        } else {
            self.model_manager.status()
        };
        self.mark_status_dirty();

        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let status_dirty = Arc::clone(&self.status_dirty);
        let rebuild_cancel = Arc::clone(&self.rebuild_cancel);
        tokio::spawn(async move {
            let _guard = flag_guard;
            let download_res = mm.download_with_cancel(cancel_rx, force_on_metered).await;
            if download_res.is_ok()
                && mm.is_enabled()
                && !mm.is_memory_pressure_active()
                && !rebuild_cancel.load(Ordering::Relaxed)
            {
                let mm_for_prewarm = Arc::clone(&mm);
                let _ = tokio::task::spawn_blocking(move || mm_for_prewarm.prewarm()).await;
                if mm.is_vector_ready() && mm.is_memory_pressure_active() {
                    let mm_unload = Arc::clone(&mm);
                    let _ = tokio::task::spawn_blocking(move || mm_unload.unload()).await;
                    status_dirty.notify_one();
                    return;
                }
                if mm.is_vector_ready()
                    && !mm.is_memory_pressure_active()
                    && !rebuild_cancel.load(Ordering::Relaxed)
                {
                    sync_vectors_in_background(store, mm, rebuild_cancel, "download").await;
                }
            }
            status_dirty.notify_one();
        });
        status
    }

    /// Startup lazy vector sync: checks whether `.index/bekko-vectors` already covers all
    /// chunks BEFORE spawning `--memory-embed-worker`. If everything is up-to-date, zero worker
    /// process is spawned and idle RAM stays at 0 MiB; if chunks are missing, `build_pass` lazily
    /// prewarms the worker, embeds the delta, and lets the idle reaper unload it afterwards.
    pub(super) fn spawn_startup_vector_sync(&self) {
        if self.is_memory_pressure_active() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .prewarm_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let flag_guard = AtomicFlagResetGuard(Arc::clone(&self.prewarm_in_flight));
        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let status_dirty = Arc::clone(&self.status_dirty);
        let rebuild_cancel = Arc::clone(&self.rebuild_cancel);
        rt.spawn(async move {
            let _guard = flag_guard;
            if !mm.is_enabled()
                || mm.is_memory_pressure_active()
                || rebuild_cancel.load(Ordering::Relaxed)
            {
                return;
            }
            sync_vectors_in_background(store, mm, rebuild_cancel, "startup").await;
            status_dirty.notify_one();
        });
    }

    pub(super) fn spawn_prewarm_and_sync_vectors(&self) {
        if self.is_memory_pressure_active() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .prewarm_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let flag_guard = AtomicFlagResetGuard(Arc::clone(&self.prewarm_in_flight));
        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let status_dirty = Arc::clone(&self.status_dirty);
        let rebuild_cancel = Arc::clone(&self.rebuild_cancel);
        rt.spawn(async move {
            let _guard = flag_guard;
            if !mm.is_enabled()
                || mm.is_memory_pressure_active()
                || rebuild_cancel.load(Ordering::Relaxed)
            {
                return;
            }
            if !mm.is_vector_ready() {
                let mm_for_prewarm = Arc::clone(&mm);
                let _ = tokio::task::spawn_blocking(move || mm_for_prewarm.prewarm()).await;
                if mm.is_vector_ready() && mm.is_memory_pressure_active() {
                    let mm_unload = Arc::clone(&mm);
                    let _ = tokio::task::spawn_blocking(move || mm_unload.unload()).await;
                    status_dirty.notify_one();
                    return;
                }
            }
            if mm.is_vector_ready()
                && !mm.is_memory_pressure_active()
                && !rebuild_cancel.load(Ordering::Relaxed)
            {
                sync_vectors_in_background(store, mm, rebuild_cancel, "prewarm").await;
            }
            status_dirty.notify_one();
        });
    }

    /// Brings the FTS and vector indexes up to date: only what changed with `only_if_needed`, both from
    /// scratch without it.
    pub(super) async fn rebuild_fts_and_vectors(
        &self,
        only_if_needed: bool,
    ) -> Result<(MemoryRebuildIndexResult, u32), MemoryError> {
        let fts = self
            .run_blocking(move |s| {
                if only_if_needed {
                    s.refresh_index()
                } else {
                    s.rebuild_index()
                }
            })
            .await?;
        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let cancel = Arc::clone(&self.rebuild_cancel);
        let vec_outcome = tokio::task::spawn_blocking(move || {
            rebuild_vectors_unlocked(&store, &mm, &cancel, only_if_needed)
        })
        .await
        .map_err(|e| {
            MemoryError::Io(std::io::Error::other(format!(
                "memory vector rebuild worker failed: {e}"
            )))
        })??;
        let vec_chunks = match vec_outcome {
            VectorRebuildOutcome::Committed { chunks }
            | VectorRebuildOutcome::UpToDate { chunks } => chunks,
            VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped => {
                let existing = self
                    .run_blocking(|s| Ok(s.vector_index().chunk_count()))
                    .await?;
                self.model_manager
                    .record_vector_rebuild_complete(existing, 0);
                existing
            }
        };
        self.mark_status_dirty();
        Ok((fts, vec_chunks))
    }

    /// Returns the current wire [`MemorySemanticStatus`].
    pub fn semantic_status(&self) -> MemorySemanticStatus {
        let mut status = self.model_manager.status();
        let store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        status.last_built_at = store
            .vector_index()
            .meta()
            .and_then(|m| m.last_built_at.clone());
        status
    }

    /// Renders the exact frozen L1 block a session for `bot_id` would receive (the same
    /// `MemoryStore::build_l1_context_v2_with` call sessions use), with per-slot budget accounting.
    pub async fn effective_prompt_preview(
        &self,
        bot_id: Option<String>,
        exclude_shared_memory: bool,
    ) -> Result<MemoryEffectivePromptPreview, MemoryError> {
        let opts = crate::memory::context::l1_options_for(
            self.memory_root(),
            bot_id,
            exclude_shared_memory,
        );
        let memory_root = self.memory_root().to_path_buf();
        let mut preview = self
            .run_blocking(move |s| s.effective_prompt_preview_with(&opts))
            .await?;
        crate::memory::context::compact_rendered_provenance(
            &memory_root,
            &preview.slots,
            &mut preview.rendered,
            &mut preview.l1_hash,
        );
        Ok(preview)
    }

    /// Memory v2 hybrid search (Exact / 2-char Korean + FTS5 + Bekko semantic, RRF fused, with the
    /// absolute relevance gate). The semantic lane runs only while the Bekko embedder is loaded;
    /// otherwise the Exact + FTS5 lanes answer.
    pub async fn search_hybrid(
        &self,
        req: HybridSearchV2Request,
    ) -> Result<HybridSearchV2Result, MemoryError> {
        self.maybe_schedule_background_prewarm();
        let mm = Arc::clone(&self.model_manager);
        // The query is embedded first, holding only the embedder and within the search budget; the
        // store lock never waits for the embedder (a rebuild batch, a slow worker).
        let budget = self.search_budget(req.time_budget_ms);
        let queries = vec![req.query.clone()];
        let (vectors, waited) = self.embed_queries_off_lock(mm, queries, budget).await?;
        let embedded = vectors.is_some();
        let out = self
            .run_blocking(move |s| {
                let embedder = vectors
                    .as_ref()
                    .map(|v| v as &dyn goat2_memory::semantic::Embedder);
                s.search_v2(shrink_budget(req, budget, waited), embedder)
            })
            .await;
        // Rewarm after a search only when embedding did NOT run (e.g., the worker had crashed or
        // exited before answering). When `embedded` is true and the worker unloaded itself via a
        // clean RSS/age recycle (`recycling: true`), do NOT immediately respawn it until the next
        // search or turn actually needs it.
        if !embedded {
            self.maybe_schedule_background_prewarm();
        }
        out
    }

    /// Runs a batch of hybrid searches over one document load (per-turn recall query plans).
    pub async fn search_hybrid_batch(
        &self,
        reqs: Vec<HybridSearchV2Request>,
    ) -> Result<Vec<HybridSearchV2Result>, MemoryError> {
        self.maybe_schedule_background_prewarm();
        let mm = Arc::clone(&self.model_manager);
        // One embedding call for the whole plan, bounded by its primary (largest) budget.
        let budget = reqs
            .iter()
            .map(|r| self.search_budget(r.time_budget_ms))
            .max()
            .unwrap_or_default();
        let queries = reqs.iter().map(|r| r.query.clone()).collect();
        let (vectors, waited) = self.embed_queries_off_lock(mm, queries, budget).await?;
        let embedded = vectors.is_some();
        let default_ms = self.search_time_budget_ms;
        let out = self
            .run_blocking(move |s| {
                let reqs = reqs
                    .into_iter()
                    .map(|r| {
                        let own = Duration::from_millis(r.time_budget_ms.unwrap_or(default_ms));
                        shrink_budget(r, own, waited)
                    })
                    .collect();
                let embedder = vectors
                    .as_ref()
                    .map(|v| v as &dyn goat2_memory::semantic::Embedder);
                s.search_v2_batch(reqs, embedder)
            })
            .await;
        if !embedded {
            self.maybe_schedule_background_prewarm();
        }
        out
    }

    /// A search request's time budget: its own, else the store default.
    pub(super) fn search_budget(&self, requested_ms: Option<u64>) -> Duration {
        Duration::from_millis(requested_ms.unwrap_or(self.search_time_budget_ms))
    }

    pub(super) async fn embed_queries_off_lock(
        &self,
        mm: Arc<BekkoModelManager>,
        queries: Vec<String>,
        budget: Duration,
    ) -> Result<(Option<PrecomputedQueryEmbedder>, Duration), MemoryError> {
        tokio::task::spawn_blocking(move || precompute_query_vectors(&mm, &queries, budget))
            .await
            .map_err(|e| {
                MemoryError::Io(std::io::Error::other(format!(
                    "memory query embedding worker failed: {e}"
                )))
            })
    }
}
