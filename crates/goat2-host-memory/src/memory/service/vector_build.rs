//! Builds of the semantic vector index, off the store and embedder locks.

use goat2_memory::semantic::{ReusableVectors, VectorIndex};

use super::*;

/// Passes one build makes when edits keep landing while it embeds. Each pass keeps the vectors of the
/// one before, so it embeds only what changed.
const MAX_BUILD_PASSES: usize = 3;
/// Cap on transparent worker re-prewarms within one build pass when a worker cleanly self-recycles
/// (RSS/age threshold), preventing infinite reload loops under an aggressively low override.
const MAX_RECYCLE_RELOADS_PER_PASS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VectorRebuildOutcome {
    /// Built in memory, then persisted and installed at a matching `mutation_epoch`.
    Committed { chunks: u32 },
    /// The index is compatible and holds exactly the current chunks.
    UpToDate { chunks: u32 },
    /// Edits landed during every pass; nothing was written.
    Superseded,
    /// Semantic search is off, the model is not available or the build was cancelled.
    Skipped,
}

/// What one build has embedded and copied so far, over all its passes.
#[derive(Default)]
struct BuildProgress {
    /// Vectors embedded by earlier passes of this build.
    carried: ReusableVectors,
    embedded_paths: BTreeSet<String>,
    embedded_chunks: usize,
    status: Option<goat2_contracts::MemoryVectorBuildStatus>,
}

/// Brings `.index/bekko-vectors.{bin,meta.json}` up to date and records the result in the semantic
/// status. With `only_if_needed` it does nothing when the index matches the files and copies the vectors
/// of unchanged chunks; without it (the Rebuild action) it embeds every chunk.
///
/// Neither the store nor the embedder lock is held across the whole build:
/// 1. Under `store`: snapshot the chunks, the `mutation_epoch` and the reusable vectors.
/// 2. Embed the missing chunks in small batches, taking the embedder lock per batch. The model is
///    loaded only when a chunk is missing.
/// 3. Under `store`: commit only at the same `mutation_epoch`, so a permanent forget or an edit that
///    landed meanwhile is never undone. Otherwise start over from a new snapshot.
pub(super) fn rebuild_vectors_unlocked(
    store: &Arc<Mutex<MemoryStore>>,
    mm: &Arc<BekkoModelManager>,
    cancel: &AtomicBool,
    only_if_needed: bool,
) -> Result<VectorRebuildOutcome, MemoryError> {
    let _build_guard = mm
        .vector_build_lock
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let started = Instant::now();
    let mut progress = BuildProgress::default();
    let mut result = Ok(VectorRebuildOutcome::Superseded);
    for _ in 0..MAX_BUILD_PASSES {
        result = build_pass(store, mm, cancel, only_if_needed, &mut progress);
        if !matches!(result, Ok(VectorRebuildOutcome::Superseded)) {
            break;
        }
    }
    let Some(mut status) = progress.status else {
        return result;
    };
    // ONNX Runtime freed each run's tensors to glibc, which keeps them (PERF-P0-01).
    goat2_host_kit::heap::release_free_heap();
    let duration_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
    status.duration_ms = Some(duration_ms);
    status.outcome = match &result {
        Ok(VectorRebuildOutcome::Committed { .. }) => "committed",
        Ok(VectorRebuildOutcome::Superseded) => "superseded",
        Ok(VectorRebuildOutcome::Skipped) => "cancelled",
        Ok(VectorRebuildOutcome::UpToDate { .. }) => "up_to_date",
        Err(_) => "failed",
    }
    .to_owned();
    status.error = result.as_ref().err().map(ToString::to_string);
    tracing::info!(
        reason = %status.reason,
        provider = %status.provider,
        items = status.items,
        chunks = status.chunks,
        reused_chunks = status.reused_chunks,
        duration_ms,
        outcome = %status.outcome,
        error = status.error.as_deref(),
        "semantic vector index build finished"
    );
    mm.update_vector_build(status);
    result
}

/// An incremental build for the background tasks, on the blocking pool. A failed build turns the status to
/// the Exact + FTS5 fallback there too, because that waits for the embedder.
pub(super) async fn sync_vectors_in_background(
    store: Arc<Mutex<MemoryStore>>,
    mm: Arc<BekkoModelManager>,
    cancel: Arc<AtomicBool>,
    after: &'static str,
) -> Option<VectorRebuildOutcome> {
    let built = tokio::task::spawn_blocking(move || {
        rebuild_vectors_unlocked(&store, &mm, &cancel, true)
            .inspect_err(|err| mm.record_semantic_failure(err))
    })
    .await;
    match built {
        Ok(Ok(outcome)) => return Some(outcome),
        Ok(Err(err)) => {
            tracing::warn!(target: "goat2_host_memory::memory::service", after, %err, "semantic index sync failed; using Exact+FTS5 fallback");
        }
        Err(err) => {
            tracing::warn!(target: "goat2_host_memory::memory::service", after, %err, "semantic index sync worker failed");
        }
    }
    None
}

fn build_pass(
    store: &Arc<Mutex<MemoryStore>>,
    mm: &Arc<BekkoModelManager>,
    cancel: &AtomicBool,
    only_if_needed: bool,
    progress: &mut BuildProgress,
) -> Result<VectorRebuildOutcome, MemoryError> {
    if cancel.load(Ordering::Relaxed)
        || !mm.is_enabled()
        || mm.is_memory_pressure_active()
        || !(mm.is_vector_ready() || mm.is_installed_on_disk())
    {
        return Ok(VectorRebuildOutcome::Skipped);
    }
    let Some(model) = mm.embedding_model() else {
        return Ok(VectorRebuildOutcome::Skipped);
    };
    let (root, epoch, stale, chunks, from_index, reason) = {
        let s = store.lock().unwrap_or_else(|p| p.into_inner());
        let idx = s.vector_index();
        let stale = mm.status().stale_files;
        let same_model = idx.matches_model(&model.id, &model.sha256, model.dimension);
        let chunks = s.collect_vector_chunks()?;
        // The stale count starts at 0 with the host, so an edit from before a restart (made while the
        // model was missing, say) shows only in the files themselves.
        if only_if_needed && stale == 0 && idx.is_available() && same_model && idx.covers(&chunks) {
            let chunks = idx.chunk_count();
            mm.record_vector_rebuild_complete(chunks, 0);
            return Ok(VectorRebuildOutcome::UpToDate { chunks });
        }
        let reason = if idx.version_mismatch() {
            "version_bump"
        } else if !idx.is_available() {
            "missing_or_invalid_index"
        } else if !only_if_needed {
            "requested"
        } else if !same_model {
            "provider_changed"
        } else if !idx.has_checksum() {
            "version_bump"
        } else {
            "changed_files"
        };
        let from_index = if reason == "changed_files" {
            idx.reusable_vectors(&model.id, &model.sha256, model.dimension)
        } else {
            ReusableVectors::default()
        };
        (
            s.root().to_path_buf(),
            s.mutation_epoch(),
            stale,
            chunks,
            from_index,
            reason,
        )
    };

    let reused = chunks.len() - from_index.missing(&chunks).len();
    let mut reuse = from_index;
    reuse.extend(std::mem::take(&mut progress.carried));
    let missing = reuse.missing(&chunks);
    if !missing.is_empty() {
        if cancel.load(Ordering::Relaxed) || mm.is_memory_pressure_active() {
            return Ok(VectorRebuildOutcome::Skipped);
        }
        // Counts as a use first, so the idle reaper cannot unload the model before the first batch. A
        // warm model stays as it is; a worker that died while idle is started again.
        mm.touch_used();
        mm.prewarm();
        if !mm.is_vector_ready() {
            return Ok(VectorRebuildOutcome::Skipped);
        }
    }
    progress.embedded_chunks += missing.len();
    progress
        .embedded_paths
        .extend(missing.iter().map(|chunk| chunk.path.clone()));
    let status = goat2_contracts::MemoryVectorBuildStatus {
        // A later pass finds the same index; the first reason explains the build.
        reason: progress
            .status
            .take()
            .map_or_else(|| reason.to_owned(), |first| first.reason),
        provider: model.provider,
        items: u32::try_from(progress.embedded_paths.len()).unwrap_or(u32::MAX),
        chunks: u32::try_from(progress.embedded_chunks).unwrap_or(u32::MAX),
        reused_chunks: Some(u32::try_from(reused).unwrap_or(u32::MAX)),
        outcome: "building".to_owned(),
        duration_ms: None,
        error: None,
    };
    mm.update_vector_build(status.clone());
    progress.status = Some(status);

    let is_clean_recycle_err = |err: &MemoryError| {
        matches!(
            err,
            MemoryError::IndexUnavailable(msg) if msg == super::super::embed_helper::RECYCLED_MESSAGE
        )
    };
    let mut recycle_reloads = 0usize;
    let mut clean_recycle_exhausted = false;
    let built = match VectorIndex::build_incremental_batched(
        &root,
        &model.id,
        &model.sha256,
        model.dimension,
        &chunks,
        &reuse,
        Some(cancel),
        |texts| {
            if cancel.load(Ordering::Relaxed) || mm.is_memory_pressure_active() {
                return Err(MemoryError::IndexUnavailable(
                    "embedder skipped due to cancellation or memory pressure".to_owned(),
                ));
            }
            let first = mm.with_ready_embedder(|emb| match emb {
                Some(e) => Ok(e.embed(texts)),
                None => Err(()),
            });
            match first {
                Ok(Ok(vectors)) => Ok(vectors),
                Ok(Err(err))
                    if is_clean_recycle_err(&err)
                        && !cancel.load(Ordering::Relaxed)
                        && !mm.is_memory_pressure_active()
                        && mm.status().state
                            == goat2_contracts::MemorySemanticState::ReadyUnloaded =>
                {
                    if recycle_reloads >= MAX_RECYCLE_RELOADS_PER_PASS {
                        clean_recycle_exhausted = true;
                        return Err(err);
                    }
                    // The worker cleanly self-recycled before answering this batch; rewarm once.
                    recycle_reloads += 1;
                    mm.prewarm();
                    let retry = mm.with_ready_embedder(|emb| match emb {
                        Some(e) => e.embed(texts),
                        None => Err(err),
                    });
                    if let Err(ref retry_err) = retry
                        && is_clean_recycle_err(retry_err)
                    {
                        clean_recycle_exhausted = true;
                    }
                    retry
                }
                Ok(Err(err)) => Err(err),
                Err(())
                    if !cancel.load(Ordering::Relaxed)
                        && !mm.is_memory_pressure_active()
                        && mm.status().state
                            == goat2_contracts::MemorySemanticState::ReadyUnloaded =>
                {
                    if recycle_reloads >= MAX_RECYCLE_RELOADS_PER_PASS {
                        clean_recycle_exhausted = true;
                        return Err(MemoryError::IndexUnavailable(
                            super::super::embed_helper::RECYCLED_MESSAGE.to_owned(),
                        ));
                    }
                    // The worker cleanly self-recycled after the previous batch; rewarm once and
                    // continue embedding without discarding already-embedded batches.
                    recycle_reloads += 1;
                    mm.prewarm();
                    let retry = mm.with_ready_embedder(|emb| match emb {
                        Some(e) => e.embed(texts),
                        None => {
                            clean_recycle_exhausted = true;
                            Err(MemoryError::IndexUnavailable(
                                super::super::embed_helper::RECYCLED_MESSAGE.to_owned(),
                            ))
                        }
                    });
                    if let Err(ref retry_err) = retry
                        && is_clean_recycle_err(retry_err)
                    {
                        clean_recycle_exhausted = true;
                    }
                    retry
                }
                Err(()) => Err(MemoryError::IndexUnavailable(
                    "embedder unloaded during vector rebuild".to_owned(),
                )),
            }
        },
    ) {
        Ok(built) => built,
        Err(_)
            if cancel.load(Ordering::Relaxed)
                || mm.is_memory_pressure_active()
                || clean_recycle_exhausted =>
        {
            // A watchdog unload, clean recycle cap, or cancellation interrupted the build cleanly;
            // never wedge `MemorySemanticState` into `FallbackFtsOnly`.
            return Ok(VectorRebuildOutcome::Skipped);
        }
        Err(err) => return Err(err),
    };
    if cancel.load(Ordering::Relaxed) {
        return Ok(VectorRebuildOutcome::Skipped);
    }
    let embedded = built.reusable_vectors(&model.id, &model.sha256, model.dimension);
    let committed = store
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .commit_rebuilt_vector_index(epoch, built)?;
    Ok(match committed {
        Some(chunks) => {
            // Still under the build lock, so the next build cannot count the same stale files again.
            mm.record_vector_rebuild_complete(chunks, stale);
            VectorRebuildOutcome::Committed { chunks }
        }
        None => {
            progress.carried = embedded;
            VectorRebuildOutcome::Superseded
        }
    })
}

#[cfg(test)]
mod tests;
