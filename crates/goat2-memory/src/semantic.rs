//! Local semantic embedding contract (`hotchpotch/bekko-embedding-v1-a8m`), deterministic hash
//! test embedder, int8 quantization helpers, and delete-safe `.index/bekko-vectors.*` store.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::{MemorySemanticState, MemorySemanticStatus};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_general_category::{GeneralCategory as Gc, get_general_category};
use unicode_normalization::UnicodeNormalization;

use crate::MemoryError;
use crate::chunker::{CHUNKER_VERSION, ChunkSectionKind, MemoryChunk};
use crate::io::{atomic_remove, atomic_write};
use crate::paths::{INDEX_DIR, resolve_no_symlinks};

mod hash_embedder;
mod onnx;
mod vector_index;
mod vector_index_io;
mod vector_reuse;
#[allow(
    unused_imports,
    reason = "the parent re-exports what hash_embedder defines"
)]
pub use hash_embedder::*;
#[allow(unused_imports, reason = "the parent re-exports what onnx defines")]
pub use onnx::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what vector_index defines"
)]
pub use vector_index::*;
#[allow(
    unused_imports,
    reason = "the parent re-exports what vector_index_io defines"
)]
use vector_index_io::*;
pub use vector_reuse::ReusableVectors;
use vector_reuse::vectors_digest;

#[cfg(test)]
mod tests;

/// Default Hugging Face model ID for local multilingual semantic recall (MIT license).
pub const BEKKO_MODEL_ID: &str = "hotchpotch/bekko-embedding-v1-a8m";
/// Native output dimensionality of `bekko-embedding-v1-a8m`.
pub const BEKKO_EMBEDDING_DIM: usize = 384;
/// Binary/metadata format version for `.index/bekko-vectors.*`. Version 2 covers the multi-window
/// long-input embedding policy, so version-1 vectors are rebuilt instead of mixed with new ones.
pub const VECTOR_INDEX_FORMAT_VERSION: u32 = 2;
/// Packed `i8` vector payload filename inside `.index/`.
pub const VECTOR_INDEX_BIN_FILE: &str = "bekko-vectors.bin";
/// Vector metadata JSON filename inside `.index/`.
pub const VECTOR_INDEX_META_FILE: &str = "bekko-vectors.meta.json";

/// Pluggable text embedding backend (production ONNX runner or deterministic test embedder).
pub trait Embedder: Send + Sync {
    /// Execution provider when the backend can identify it.
    fn execution_provider(&self) -> Option<&str> {
        None
    }
    fn model_id(&self) -> &str;
    fn model_sha256(&self) -> &str {
        ""
    }
    fn dimension(&self) -> usize;
    fn is_ready(&self) -> bool;
    fn semantic_state(&self) -> MemorySemanticState {
        if self.is_ready() {
            MemorySemanticState::ReadyWarm
        } else {
            MemorySemanticState::FallbackFtsOnly
        }
    }
    fn ram_bytes(&self) -> u64 {
        0
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError>;
    fn embed_one(&self, text: &str) -> Result<Vec<f32>, MemoryError> {
        let mut out = self.embed(&[text.to_owned()])?;
        out.pop().ok_or_else(|| {
            MemoryError::IndexUnavailable("embedder returned empty batch".to_owned())
        })
    }
}

/// Configuration for the local `hotchpotch/bekko-embedding-v1-a8m` ONNX embedder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BekkoOnnxConfig {
    pub model_dir: PathBuf,
    pub expected_sha256: Option<String>,
    pub enabled: bool,
    pub model_id: String,
}

impl Default for BekkoOnnxConfig {
    fn default() -> Self {
        Self {
            model_dir: PathBuf::new(),
            expected_sha256: None,
            enabled: true,
            model_id: BEKKO_MODEL_ID.to_owned(),
        }
    }
}

impl BekkoOnnxConfig {
    pub fn new(model_dir: impl Into<PathBuf>) -> Self {
        Self {
            model_dir: model_dir.into(),
            ..Self::default()
        }
    }
}

/// Pluggable ONNX inference session backend (such as [`OrtBekkoInferenceBackend`] when the
/// `semantic-onnx` feature is enabled) attached via [`BekkoOnnxEmbedder::with_backend`],
/// [`BekkoOnnxEmbedder::with_default_backend`], or `BekkoModelManager::set_inference_backend`.
/// Without an attached backend, the embedder reports `FallbackFtsOnly` and hybrid search runs its
/// Exact + FTS5 lanes.
pub trait BekkoInferenceBackend: Send + Sync {
    /// Execution provider when known; custom backends may leave it unspecified.
    fn execution_provider(&self) -> Option<&str> {
        None
    }
    /// Loads the verified ONNX model and `tokenizer.json`, returning estimated resident RAM bytes.
    fn load(&self, model_path: &Path, tokenizer_path: &Path) -> Result<u64, MemoryError>;
    /// Unloads the in-memory session (used by the host's idle auto-unload).
    fn unload(&self);
    /// Returns `true` while the inference session is loaded and ready to embed.
    fn is_loaded(&self) -> bool;
    /// Produces `BEKKO_EMBEDDING_DIM` (384-dim) float32 embeddings for `texts`.
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError>;
    /// Whether a failed load or a lost session may be retried now. A backend whose failures can be
    /// transient (an out-of-process worker that crashed or timed out) returns `true` once its own
    /// backoff allows it; the default `false` keeps a failed in-process load failed.
    fn can_retry_load(&self) -> bool {
        false
    }
}

#[cfg(feature = "semantic-onnx")]
pub use crate::onnx_backend::OrtBekkoInferenceBackend;

thread_local! {
    static EMBED_DEADLINE: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `f` with `deadline` as the embedding deadline of this thread: a backend that can wait for
/// another process ([`embed_deadline`]) stops waiting at that instant and returns an error, so a
/// search falls back to its Exact + FTS5 lanes within its time budget. Nests (the earlier wins).
pub fn with_embed_deadline<R>(deadline: std::time::Instant, f: impl FnOnce() -> R) -> R {
    let previous = EMBED_DEADLINE.with(|cell| cell.get());
    let effective = previous.map_or(deadline, |p| p.min(deadline));
    EMBED_DEADLINE.with(|cell| cell.set(Some(effective)));
    struct Restore(Option<std::time::Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            EMBED_DEADLINE.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(previous);
    f()
}

/// The embedding deadline [`with_embed_deadline`] set on this thread, if any.
pub fn embed_deadline() -> Option<std::time::Instant> {
    EMBED_DEADLINE.with(|cell| cell.get())
}

/// Returns the default compiled-in ONNX inference backend ([`OrtBekkoInferenceBackend`]) when the
/// `semantic-onnx` feature is enabled, or `None` when built without ONNX Runtime support.
pub fn default_onnx_backend() -> Option<Arc<dyn BekkoInferenceBackend>> {
    #[cfg(feature = "semantic-onnx")]
    {
        Some(Arc::new(OrtBekkoInferenceBackend::new()))
    }
    #[cfg(not(feature = "semantic-onnx"))]
    {
        None
    }
}
