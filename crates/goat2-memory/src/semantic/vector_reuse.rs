//! Vectors an index build copies instead of embedding again.
//!
//! The key is a chunk's `content_sha256`: the hash of the exact text that is embedded, which holds the
//! file path, the section title and the body. The same text under the same model gives the same vector,
//! so only the vector and its scale are copied; every other field comes from the current chunk.

use std::collections::{HashMap, HashSet};

use super::*;

/// Quantized vectors by chunk text hash, all from one model.
#[derive(Debug, Clone, Default)]
pub struct ReusableVectors {
    by_text: HashMap<String, (Vec<i8>, f32)>,
}

impl ReusableVectors {
    pub(super) fn get(&self, chunk: &MemoryChunk) -> Option<&(Vec<i8>, f32)> {
        self.by_text.get(&chunk.content_sha256)
    }

    /// The chunks that still have to be embedded, in order.
    pub fn missing<'c>(&self, chunks: &'c [MemoryChunk]) -> Vec<&'c MemoryChunk> {
        chunks.iter().filter(|c| self.get(c).is_none()).collect()
    }

    /// Adds the vectors of `other` (same model).
    pub fn extend(&mut self, other: Self) {
        self.by_text.extend(other.by_text);
    }
}

/// SHA-256 of the packed vectors, as written to `.index/bekko-vectors.bin`.
pub(super) fn vectors_digest(vectors: &[i8]) -> String {
    use std::fmt::Write as _;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 4096];
    for part in vectors.chunks(buf.len()) {
        for (byte, value) in buf.iter_mut().zip(part) {
            *byte = *value as u8;
        }
        hasher.update(&buf[..part.len()]);
    }
    let mut out = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

impl VectorIndex {
    /// Whether the loaded index has a checksum that proves its vectors belong to its metadata.
    /// Indexes written before the checksum existed can be searched but are not copied from.
    pub fn has_checksum(&self) -> bool {
        self.meta
            .as_ref()
            .is_some_and(|m| m.vectors_sha256.is_some())
    }

    /// Whether the loaded index was built by this model with the current format and chunker.
    pub fn matches_model(&self, model_id: &str, model_sha256: &str, dimension: usize) -> bool {
        self.meta.as_ref().is_some_and(|m| {
            m.format_version == VECTOR_INDEX_FORMAT_VERSION
                && m.chunker_version == CHUNKER_VERSION
                && m.dimension == dimension
                && m.model_id == model_id
                && m.model_sha256 == model_sha256
        })
    }

    /// Whether the index holds a vector for each of `chunks` and nothing else.
    pub fn covers(&self, chunks: &[MemoryChunk]) -> bool {
        let entries = self.meta.as_ref().map_or(&[][..], |m| &m.entries);
        let indexed: HashSet<&str> = entries.iter().map(|e| e.content_sha256.as_str()).collect();
        entries.len() == chunks.len()
            && chunks
                .iter()
                .all(|c| indexed.contains(c.content_sha256.as_str()))
    }

    /// The vectors a new build for this model may copy; none when the index is missing, has no
    /// checksum or belongs to another model.
    pub fn reusable_vectors(
        &self,
        model_id: &str,
        model_sha256: &str,
        dimension: usize,
    ) -> ReusableVectors {
        if !self.has_checksum() || !self.matches_model(model_id, model_sha256, dimension) {
            return ReusableVectors::default();
        }
        let by_text = self
            .meta
            .iter()
            .flat_map(|m| &m.entries)
            .filter_map(|entry| {
                let vector = self.slice_for_entry(entry, dimension)?;
                Some((entry.content_sha256.clone(), (vector.to_vec(), entry.scale)))
            })
            .collect();
        ReusableVectors { by_text }
    }

    /// Removes `path` for a permanent forget. An index that cannot be loaded cannot be edited, so its
    /// files are deleted: they may still name the forgotten path and its section titles.
    pub fn forget_path(&mut self, path: &str) -> Result<(), MemoryError> {
        if self.is_available() {
            return self.remove_path(path);
        }
        for file in [VECTOR_INDEX_META_FILE, VECTOR_INDEX_BIN_FILE] {
            match atomic_remove(&self.root, &Path::new(INDEX_DIR).join(file)) {
                // GOAT never writes or reads through a symlinked index file, so it holds nothing.
                Ok(_) | Err(MemoryError::SymlinkRefused { .. }) => {}
                Err(err) => return Err(err),
            }
        }
        self.meta = None;
        self.vectors.clear();
        self.version_mismatch = false;
        Ok(())
    }
}
