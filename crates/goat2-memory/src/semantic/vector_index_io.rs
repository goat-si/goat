use super::*;

impl VectorIndex {
    /// Rebuilds `.index/bekko-vectors.{bin,meta.json}` from scratch for `chunks` using `embedder`.
    pub fn rebuild(
        &mut self,
        chunks: &[MemoryChunk],
        embedder: &dyn Embedder,
    ) -> Result<u32, MemoryError> {
        if !embedder.is_ready() {
            return Err(MemoryError::IndexUnavailable(format!(
                "embedder `{}` is not ready ({:?})",
                embedder.model_id(),
                embedder.semantic_state()
            )));
        }
        let mut built = Self::build_in_memory_batched(
            &self.root,
            embedder.model_id(),
            embedder.model_sha256(),
            embedder.dimension(),
            chunks,
            None,
            |texts| embedder.embed(texts),
        )?;
        built.commit_to_disk()?;
        let count = built.meta.as_ref().map_or(0, |m| m.entries.len() as u32);
        self.meta = built.meta;
        self.vectors = built.vectors;
        self.version_mismatch = false;
        Ok(count)
    }

    /// Replaces vector entries for `path` when the index is compatible and `embedder` is ready.
    ///
    /// When the embedder is not ready or the index is incompatible, removes stale entries for
    /// `path` (if loaded) or performs a safe no-op.
    pub fn upsert_path(
        &mut self,
        path: &str,
        chunks: &[MemoryChunk],
        embedder: &dyn Embedder,
    ) -> Result<(), MemoryError> {
        if !self.files_present_on_disk() {
            self.meta = None;
            self.vectors.clear();
            return Ok(());
        }

        if !embedder.is_ready() || !self.is_compatible_with(embedder) {
            return self.remove_path(path);
        }

        let Some(existing_meta) = self.meta.as_ref() else {
            return Ok(());
        };
        let dim = existing_meta.dimension;

        let mut new_entries = Vec::with_capacity(existing_meta.entries.len() + chunks.len());
        let mut new_vectors =
            Vec::with_capacity((existing_meta.entries.len() + chunks.len()).saturating_mul(dim));

        for entry in &existing_meta.entries {
            if entry.path == path {
                continue;
            }
            if let Some(slice) = self.slice_for_entry(entry, dim) {
                let mut cloned = entry.clone();
                cloned.offset = new_vectors.len() as u64;
                new_vectors.extend_from_slice(slice);
                new_entries.push(cloned);
            }
        }

        if !chunks.is_empty() {
            let texts: Vec<String> = chunks.iter().map(|c| c.text.clone()).collect();
            let raw_vecs = embedder.embed(&texts)?;
            if raw_vecs.len() != chunks.len() {
                return Err(MemoryError::IndexUnavailable(format!(
                    "embedder returned {} vectors for {} chunks",
                    raw_vecs.len(),
                    chunks.len()
                )));
            }
            for (chunk, mut vec) in chunks.iter().zip(raw_vecs) {
                if vec.len() != dim {
                    return Err(MemoryError::IndexUnavailable(format!(
                        "embedder vector dimension mismatch: expected {dim}, got {}",
                        vec.len()
                    )));
                }
                l2_normalize(&mut vec);
                let (quantized, scale) = quantize_i8(&vec);
                let offset = new_vectors.len() as u64;
                new_vectors.extend_from_slice(&quantized);
                new_entries.push(entry_from_chunk(chunk, offset, scale));
            }
        }

        let new_meta = VectorIndexMeta {
            format_version: existing_meta.format_version,
            model_id: existing_meta.model_id.clone(),
            model_sha256: existing_meta.model_sha256.clone(),
            chunker_version: existing_meta.chunker_version,
            dimension: dim,
            last_built_at: existing_meta.last_built_at.clone(),
            // An index without a checksum stays without one: rewriting it proves nothing.
            vectors_sha256: existing_meta
                .vectors_sha256
                .as_ref()
                .map(|_| vectors_digest(&new_vectors)),
            entries: new_entries,
        };

        self.persist_atomic(&new_meta, &new_vectors)?;
        self.meta = Some(new_meta);
        self.vectors = new_vectors;
        Ok(())
    }

    /// Removes all vector entries belonging to `path` and rewrites `.index/bekko-vectors.*`
    /// atomically (required by Permanent Forget and file removal).
    pub fn remove_path(&mut self, path: &str) -> Result<(), MemoryError> {
        if !self.files_present_on_disk() {
            self.meta = None;
            self.vectors.clear();
            return Ok(());
        }

        let Some(existing_meta) = self.meta.as_ref() else {
            return Ok(());
        };
        if !existing_meta.entries.iter().any(|e| e.path == path) {
            return Ok(());
        }

        let dim = existing_meta.dimension;
        let mut new_entries = Vec::with_capacity(existing_meta.entries.len());
        let mut new_vectors = Vec::with_capacity(self.vectors.len());

        for entry in &existing_meta.entries {
            if entry.path == path {
                continue;
            }
            if let Some(slice) = self.slice_for_entry(entry, dim) {
                let mut cloned = entry.clone();
                cloned.offset = new_vectors.len() as u64;
                new_vectors.extend_from_slice(slice);
                new_entries.push(cloned);
            }
        }

        let new_meta = VectorIndexMeta {
            format_version: existing_meta.format_version,
            model_id: existing_meta.model_id.clone(),
            model_sha256: existing_meta.model_sha256.clone(),
            chunker_version: existing_meta.chunker_version,
            dimension: dim,
            last_built_at: existing_meta.last_built_at.clone(),
            // An index without a checksum stays without one: rewriting it proves nothing.
            vectors_sha256: existing_meta
                .vectors_sha256
                .as_ref()
                .map(|_| vectors_digest(&new_vectors)),
            entries: new_entries,
        };

        self.persist_atomic(&new_meta, &new_vectors)?;
        self.meta = Some(new_meta);
        self.vectors = new_vectors;
        Ok(())
    }

    /// Searches all indexed chunks against `query_vec` and returns up to `top_k` hits sorted by
    /// descending cosine similarity (tie-breaking deterministically by `chunk_id`).
    ///
    /// Delete-safe: returns empty `Vec` if `.index/bekko-vectors.*` were deleted externally.
    pub fn search(&self, query_vec: &[f32], top_k: usize) -> Vec<VectorSearchHit> {
        if top_k == 0 || query_vec.is_empty() || !self.files_present_on_disk() {
            return Vec::new();
        }
        let Some(meta) = &self.meta else {
            return Vec::new();
        };
        if query_vec.len() != meta.dimension {
            return Vec::new();
        }

        let mut normalized_query = query_vec.to_vec();
        l2_normalize(&mut normalized_query);
        let q_norm_sq: f32 = normalized_query.iter().map(|&v| v * v).sum();
        if q_norm_sq <= f32::EPSILON || !q_norm_sq.is_finite() {
            return Vec::new();
        }

        let dim = meta.dimension;
        let mut hits = Vec::with_capacity(meta.entries.len());
        for entry in &meta.entries {
            let Some(slice) = self.slice_for_entry(entry, dim) else {
                continue;
            };
            let cosine = dot_f32_i8(&normalized_query, slice, entry.scale);
            if !cosine.is_finite() {
                continue;
            }
            hits.push(VectorSearchHit {
                entry: entry.clone(),
                cosine,
            });
        }

        hits.sort_by(|a, b| {
            b.cosine
                .total_cmp(&a.cosine)
                .then_with(|| a.entry.chunk_id.cmp(&b.entry.chunk_id))
        });
        hits.truncate(top_k);
        hits
    }

    pub(super) fn slice_for_entry(&self, entry: &VectorChunkEntry, dim: usize) -> Option<&[i8]> {
        let start = usize::try_from(entry.offset).ok()?;
        let end = start.checked_add(dim)?;
        self.vectors.get(start..end)
    }

    pub(super) fn persist_atomic(
        &self,
        meta: &VectorIndexMeta,
        vectors: &[i8],
    ) -> Result<(), MemoryError> {
        let bin_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_BIN_FILE);
        let meta_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_META_FILE);

        let bin_bytes: Vec<u8> = vectors.iter().map(|&v| v as u8).collect();
        let meta_bytes = serde_json::to_vec_pretty(meta)?;

        atomic_write(&self.root, &bin_rel, &bin_bytes)?;
        atomic_write(&self.root, &meta_rel, &meta_bytes)?;
        Ok(())
    }
}

pub(super) fn entry_from_chunk(chunk: &MemoryChunk, offset: u64, scale: f32) -> VectorChunkEntry {
    VectorChunkEntry {
        chunk_id: chunk.chunk_id.clone(),
        page_id: chunk.page_id.clone(),
        path: chunk.path.clone(),
        section_kind: chunk.section_kind,
        section_title: chunk.section_title.clone(),
        breadcrumb: chunk.breadcrumb.clone(),
        start_line: chunk.start_line,
        end_line: chunk.end_line,
        observed_at: chunk.observed_at.clone(),
        superseded_at: chunk.superseded_at.clone(),
        content_sha256: chunk.content_sha256.clone(),
        offset,
        scale,
    }
}
