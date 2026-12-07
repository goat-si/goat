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
                let status = self.model_manager.unload();
                self.mark_status_dirty();
                Ok(status)
            }
            "rebuild" => {
                self.rebuild_fts_and_vectors().await?;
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
            if !self.model_manager.is_vector_ready() {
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
            if download_res.is_ok() && mm.is_enabled() && !rebuild_cancel.load(Ordering::Relaxed) {
                let mm_for_prewarm = Arc::clone(&mm);
                let _ = tokio::task::spawn_blocking(move || mm_for_prewarm.prewarm()).await;
                if mm.is_vector_ready() && !rebuild_cancel.load(Ordering::Relaxed) {
                    let mm_for_vec = Arc::clone(&mm);
                    let store_for_vec = Arc::clone(&store);
                    let cancel_for_vec = Arc::clone(&rebuild_cancel);
                    let vec_res = tokio::task::spawn_blocking(move || {
                        rebuild_vectors_unlocked(
                            &store_for_vec,
                            &mm_for_vec,
                            &cancel_for_vec,
                            false,
                        )
                    })
                    .await;
                    match vec_res {
                        Ok(Ok(VectorRebuildOutcome::Committed {
                            chunks,
                            cleared_stale,
                        })) => {
                            mm.record_vector_rebuild_complete(chunks, cleared_stale);
                        }
                        Ok(Ok(VectorRebuildOutcome::UpToDate { chunks })) => {
                            let stale = mm.status().stale_files;
                            mm.update_index_counts(chunks, stale);
                        }
                        Ok(Ok(
                            VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped,
                        )) => {}
                        Ok(Err(err)) => {
                            mm.record_semantic_failure(&err);
                            tracing::warn!(target: "goat2_host_memory::memory::service", %err, "semantic index build failed; using Exact+FTS5 fallback after Bekko download");
                        }
                        Err(err) => {
                            tracing::warn!(target: "goat2_host_memory::memory::service", %err, "semantic vector index worker failed after Bekko download");
                        }
                    }
                }
            }
            status_dirty.notify_one();
        });
        status
    }

    pub(super) fn spawn_prewarm_and_sync_vectors(&self) {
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
            if !mm.is_enabled() || rebuild_cancel.load(Ordering::Relaxed) {
                return;
            }
            if !mm.is_vector_ready() {
                let mm_for_prewarm = Arc::clone(&mm);
                let _ = tokio::task::spawn_blocking(move || mm_for_prewarm.prewarm()).await;
            }
            if mm.is_vector_ready() && !rebuild_cancel.load(Ordering::Relaxed) {
                let mm_for_vec = Arc::clone(&mm);
                let store_for_vec = Arc::clone(&store);
                let cancel_for_vec = Arc::clone(&rebuild_cancel);
                let vec_res = tokio::task::spawn_blocking(move || {
                    rebuild_vectors_unlocked(&store_for_vec, &mm_for_vec, &cancel_for_vec, true)
                })
                .await;
                match vec_res {
                    Ok(Ok(VectorRebuildOutcome::Committed {
                        chunks,
                        cleared_stale,
                    })) => {
                        mm.record_vector_rebuild_complete(chunks, cleared_stale);
                    }
                    Ok(Ok(VectorRebuildOutcome::UpToDate { chunks })) => {
                        let stale = mm.status().stale_files;
                        mm.update_index_counts(chunks, stale);
                    }
                    Ok(Ok(VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped)) => {}
                    Ok(Err(err)) => {
                        mm.record_semantic_failure(&err);
                        tracing::warn!(target: "goat2_host_memory::memory::service", %err, "semantic index sync failed; using Exact+FTS5 fallback after prewarm");
                    }
                    Err(err) => {
                        tracing::warn!(target: "goat2_host_memory::memory::service", %err, "semantic vector index worker failed after prewarm");
                    }
                }
            }
            status_dirty.notify_one();
        });
    }

    pub(super) async fn rebuild_fts_and_vectors(
        &self,
    ) -> Result<(MemoryRebuildIndexResult, u32), MemoryError> {
        if self.is_semantic_enabled()
            && !self.model_manager.is_vector_ready()
            && self.model_manager.is_installed_on_disk()
        {
            let mm_prewarm = Arc::clone(&self.model_manager);
            let _ = tokio::task::spawn_blocking(move || mm_prewarm.prewarm()).await;
        }
        let fts = self.run_blocking(|s| s.rebuild_index()).await?;
        let mm = Arc::clone(&self.model_manager);
        let store = Arc::clone(&self.store);
        let cancel = Arc::clone(&self.rebuild_cancel);
        let vec_outcome = tokio::task::spawn_blocking(move || {
            rebuild_vectors_unlocked(&store, &mm, &cancel, false)
        })
        .await
        .map_err(|e| {
            MemoryError::Io(std::io::Error::other(format!(
                "memory vector rebuild worker failed: {e}"
            )))
        })??;
        let vec_chunks = match vec_outcome {
            VectorRebuildOutcome::Committed {
                chunks,
                cleared_stale,
            } => {
                self.model_manager
                    .record_vector_rebuild_complete(chunks, cleared_stale);
                chunks
            }
            VectorRebuildOutcome::UpToDate { chunks } => {
                let stale = self.model_manager.status().stale_files;
                self.model_manager.update_index_counts(chunks, stale);
                chunks
            }
            VectorRebuildOutcome::Superseded | VectorRebuildOutcome::Skipped => {
                let existing = self
                    .run_blocking(|s| Ok(s.vector_index().chunk_count()))
                    .await?;
                let stale = self.model_manager.status().stale_files;
                self.model_manager.update_index_counts(existing, stale);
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
        let out = self
            .run_blocking(move |s| {
                let embedder = vectors
                    .as_ref()
                    .map(|v| v as &dyn goat2_memory::semantic::Embedder);
                s.search_v2(shrink_budget(req, budget, waited), embedder)
            })
            .await;
        // A search that found the embedding worker gone left the model ReadyUnloaded: rewarm now.
        self.maybe_schedule_background_prewarm();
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
        self.maybe_schedule_background_prewarm();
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
