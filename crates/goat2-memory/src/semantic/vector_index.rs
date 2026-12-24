use super::*;

/// Metadata entry for one quantized chunk stored in `.index/bekko-vectors.bin`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorChunkEntry {
    pub chunk_id: String,
    pub page_id: String,
    pub path: String,
    pub section_kind: ChunkSectionKind,
    pub section_title: String,
    pub breadcrumb: String,
    pub start_line: u32,
    pub end_line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_at: Option<String>,
    pub content_sha256: String,
    pub offset: u64,
    pub scale: f32,
}

/// On-disk JSON metadata header written to `.index/bekko-vectors.meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorIndexMeta {
    pub format_version: u32,
    pub model_id: String,
    pub model_sha256: String,
    pub chunker_version: u32,
    pub dimension: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_built_at: Option<String>,
    /// SHA-256 of the vector file this metadata belongs to. The two files are written one after the
    /// other, so a crash in between can pair old metadata with new vectors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vectors_sha256: Option<String>,
    #[serde(default)]
    pub entries: Vec<VectorChunkEntry>,
}

/// Ranked vector similarity hit returned by `VectorIndex::search`.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorSearchHit {
    pub entry: VectorChunkEntry,
    pub cosine: f32,
}

/// Delete-safe, rebuildable int8-quantized vector store under `.index/bekko-vectors.{bin,meta.json}`.
#[derive(Debug, Clone)]
pub struct VectorIndex {
    pub(super) root: PathBuf,
    pub(super) bin_path: PathBuf,
    pub(super) meta_path: PathBuf,
    pub(super) meta: Option<VectorIndexMeta>,
    pub(super) vectors: Vec<i8>,
    pub(super) version_mismatch: bool,
}

impl VectorIndex {
    /// Opens `.index/bekko-vectors.{bin,meta.json}` if present and valid.
    ///
    /// Delete-safe: missing, corrupt, incompatible, or symlinked files never fail and instead
    /// yield an empty unavailable index until `rebuild()` runs.
    pub fn open(root: &Path) -> Self {
        let bin_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_BIN_FILE);
        let meta_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_META_FILE);
        let bin_path = root.join(&bin_rel);
        let meta_path = root.join(&meta_rel);

        let mut idx = Self {
            root: root.to_path_buf(),
            bin_path,
            meta_path,
            meta: None,
            vectors: Vec::new(),
            version_mismatch: false,
        };

        let Ok(resolved_bin) = resolve_no_symlinks(root, &bin_rel) else {
            return idx;
        };
        let Ok(resolved_meta) = resolve_no_symlinks(root, &meta_rel) else {
            return idx;
        };

        let Ok(meta_bytes) = fs::read(&resolved_meta) else {
            return idx;
        };
        let Ok(meta) = serde_json::from_slice::<VectorIndexMeta>(&meta_bytes) else {
            return idx;
        };

        if meta.format_version != VECTOR_INDEX_FORMAT_VERSION
            || meta.chunker_version != CHUNKER_VERSION
        {
            idx.version_mismatch = true;
            return idx;
        }
        if meta.dimension == 0 {
            return idx;
        }

        let Ok(bin_bytes) = fs::read(&resolved_bin) else {
            return idx;
        };
        let Some(expected_len) = meta.entries.len().checked_mul(meta.dimension) else {
            return idx;
        };
        if bin_bytes.len() < expected_len {
            return idx;
        }

        let all_offsets_valid = meta.entries.iter().all(|e| {
            usize::try_from(e.offset)
                .ok()
                .and_then(|off| off.checked_add(meta.dimension))
                .is_some_and(|end| end <= bin_bytes.len())
        });
        if !all_offsets_valid {
            return idx;
        }

        let vectors: Vec<i8> = bin_bytes.into_iter().map(|b| b as i8).collect();
        if meta
            .vectors_sha256
            .as_ref()
            .is_some_and(|expected| *expected != vectors_digest(&vectors))
        {
            return idx;
        }

        idx.vectors = vectors;
        idx.meta = Some(meta);
        idx
    }

    pub(super) fn files_present_on_disk(&self) -> bool {
        let bin_ok = fs::symlink_metadata(&self.bin_path)
            .map(|m| !m.file_type().is_symlink() && m.is_file())
            .unwrap_or(false);
        let meta_ok = fs::symlink_metadata(&self.meta_path)
            .map(|m| !m.file_type().is_symlink() && m.is_file())
            .unwrap_or(false);
        bin_ok && meta_ok
    }

    /// Returns `true` when the vector index is loaded and its on-disk files still exist.
    pub fn is_available(&self) -> bool {
        self.meta.is_some() && self.files_present_on_disk()
    }

    /// Whether opening the index found an obsolete format or chunker version.
    pub fn version_mismatch(&self) -> bool {
        self.version_mismatch
    }

    /// Returns `true` when the loaded index matches the given `embedder`'s model, checksum,
    /// dimensionality, format version, and chunker version.
    pub fn is_compatible_with(&self, embedder: &dyn Embedder) -> bool {
        let Some(meta) = &self.meta else {
            return false;
        };
        if !self.files_present_on_disk() {
            return false;
        }
        meta.format_version == VECTOR_INDEX_FORMAT_VERSION
            && meta.chunker_version == CHUNKER_VERSION
            && meta.dimension == embedder.dimension()
            && meta.model_id == embedder.model_id()
            && meta.model_sha256 == embedder.model_sha256()
    }

    pub fn chunk_count(&self) -> u32 {
        if self.is_available() {
            self.meta.as_ref().map_or(0, |m| m.entries.len() as u32)
        } else {
            0
        }
    }

    pub fn model_id(&self) -> Option<&str> {
        if self.is_available() {
            self.meta.as_ref().map(|m| m.model_id.as_str())
        } else {
            None
        }
    }

    pub fn meta(&self) -> Option<&VectorIndexMeta> {
        if self.is_available() {
            self.meta.as_ref()
        } else {
            None
        }
    }

    /// [`Self::build_incremental_batched`] with nothing to reuse: embeds every chunk.
    pub fn build_in_memory_batched<F>(
        root: &Path,
        model_id: &str,
        model_sha256: &str,
        dimension: usize,
        chunks: &[MemoryChunk],
        cancel: Option<&AtomicBool>,
        embed_batch: F,
    ) -> Result<Self, MemoryError>
    where
        F: FnMut(&[String]) -> Result<Vec<Vec<f32>>, MemoryError>,
    {
        Self::build_incremental_batched(
            root,
            model_id,
            model_sha256,
            dimension,
            chunks,
            &ReusableVectors::default(),
            cancel,
            embed_batch,
        )
    }

    /// Builds an in-memory [`VectorIndex`] from `chunks` WITHOUT writing to disk yet: copies the
    /// vectors `reuse` holds and embeds the other chunks.
    ///
    /// Invokes `embed_batch` once per small batch (callers release their locks between batches, so a
    /// waiting search gets its turn) and checks `cancel` before every batch and before returning.
    /// Call [`MemoryStore::commit_rebuilt_vector_index`] under the store lock to verify the
    /// snapshot `mutation_epoch`, persist atomically to disk, and install the index.
    #[allow(clippy::too_many_arguments)] // reason: the model identity, the chunks and the build controls are separate inputs
    pub fn build_incremental_batched<F>(
        root: &Path,
        model_id: &str,
        model_sha256: &str,
        dimension: usize,
        chunks: &[MemoryChunk],
        reuse: &ReusableVectors,
        cancel: Option<&AtomicBool>,
        mut embed_batch: F,
    ) -> Result<Self, MemoryError>
    where
        F: FnMut(&[String]) -> Result<Vec<Vec<f32>>, MemoryError>,
    {
        const VECTOR_EMBED_BATCH_SIZE: usize = 4;

        if dimension == 0 {
            return Err(MemoryError::IndexUnavailable(
                "embedder returned zero dimension".to_owned(),
            ));
        }

        let missing = reuse.missing(chunks);
        let mut embedded = Vec::with_capacity(missing.len());
        for chunk_batch in missing.chunks(VECTOR_EMBED_BATCH_SIZE) {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                return Err(MemoryError::IndexUnavailable(
                    "vector index rebuild cancelled".to_owned(),
                ));
            }
            let texts: Vec<String> = chunk_batch.iter().map(|c| c.text.clone()).collect();
            let raw_vecs = embed_batch(&texts)?;
            if raw_vecs.len() != chunk_batch.len() {
                return Err(MemoryError::IndexUnavailable(format!(
                    "embedder returned {} vectors for {} chunks",
                    raw_vecs.len(),
                    chunk_batch.len()
                )));
            }

            for mut vec in raw_vecs {
                if vec.len() != dimension {
                    return Err(MemoryError::IndexUnavailable(format!(
                        "embedder vector dimension mismatch: expected {dimension}, got {}",
                        vec.len()
                    )));
                }
                l2_normalize(&mut vec);
                embedded.push(quantize_i8(&vec));
            }
        }

        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(MemoryError::IndexUnavailable(
                "vector index rebuild cancelled".to_owned(),
            ));
        }

        let mut entries = Vec::with_capacity(chunks.len());
        let mut vectors = Vec::with_capacity(chunks.len().saturating_mul(dimension));
        let mut fresh = embedded.iter();
        for chunk in chunks {
            let Some((vector, scale)) = reuse.get(chunk).or_else(|| fresh.next()) else {
                return Err(MemoryError::IndexUnavailable(
                    "a memory chunk has no vector".to_owned(),
                ));
            };
            entries.push(entry_from_chunk(chunk, vectors.len() as u64, *scale));
            vectors.extend_from_slice(vector);
        }

        let meta = VectorIndexMeta {
            format_version: VECTOR_INDEX_FORMAT_VERSION,
            model_id: model_id.to_owned(),
            model_sha256: model_sha256.to_owned(),
            chunker_version: CHUNKER_VERSION,
            dimension,
            last_built_at: None,
            vectors_sha256: Some(vectors_digest(&vectors)),
            entries,
        };

        let bin_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_BIN_FILE);
        let meta_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_META_FILE);
        Ok(Self {
            root: root.to_path_buf(),
            bin_path: root.join(&bin_rel),
            meta_path: root.join(&meta_rel),
            meta: Some(meta),
            vectors,
            version_mismatch: false,
        })
    }

    /// Atomically persists an in-memory built [`VectorIndex`] to `.index/bekko-vectors.{bin,meta.json}`.
    /// Must be called under the owning `MemoryStore` lock after verifying `mutation_epoch`.
    pub fn commit_to_disk(&mut self) -> Result<(), MemoryError> {
        let Some(mut meta) = self.meta.clone() else {
            return Err(MemoryError::IndexUnavailable(
                "cannot commit empty vector index".to_owned(),
            ));
        };
        meta.last_built_at =
            Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        self.persist_atomic(&meta, &self.vectors)?;
        self.meta = Some(meta);
        Ok(())
    }
}
