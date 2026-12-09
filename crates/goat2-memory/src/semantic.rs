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
use crate::io::atomic_write;
use crate::paths::{INDEX_DIR, resolve_no_symlinks};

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

/// Local `bekko-embedding-v1-a8m` ONNX embedder managing artifact verification (model, tokenizer,
/// and SHA-256), `prewarm()` / `unload()` lifecycle (`ReadyWarm` / `ReadyUnloaded`), and graceful
/// Exact+FTS5 fallback (`Disabled` / `NotDownloaded` / `FallbackFtsOnly` / `Error`).
///
/// The inference session itself is attached via [`BekkoOnnxEmbedder::with_backend`] or
/// [`BekkoOnnxEmbedder::with_default_backend`]; without one ([`BekkoOnnxEmbedder::new`]) the
/// embedder never reports `ReadyWarm`.
#[derive(Clone)]
pub struct BekkoOnnxEmbedder {
    config: BekkoOnnxConfig,
    backend: Option<Arc<dyn BekkoInferenceBackend>>,
    resolved_model_path: Option<PathBuf>,
    resolved_tokenizer_path: Option<PathBuf>,
    resolved_sha256: String,
    state: MemorySemanticState,
    last_error: Option<String>,
    ram_bytes: u64,
}

impl fmt::Debug for BekkoOnnxEmbedder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BekkoOnnxEmbedder")
            .field("config", &self.config)
            .field("has_backend", &self.backend.is_some())
            .field("resolved_model_path", &self.resolved_model_path)
            .field("resolved_tokenizer_path", &self.resolved_tokenizer_path)
            .field("state", &self.state)
            .field("last_error", &self.last_error)
            .field("ram_bytes", &self.ram_bytes)
            .finish()
    }
}

impl BekkoOnnxEmbedder {
    /// Creates a new Bekko embedder without an attached runtime backend (verifies artifacts and
    /// degrades cleanly to `FallbackFtsOnly` until a backend is attached via [`Self::with_backend`]).
    pub fn new(config: BekkoOnnxConfig) -> Self {
        let mut embedder = Self {
            config,
            backend: None,
            resolved_model_path: None,
            resolved_tokenizer_path: None,
            resolved_sha256: String::new(),
            state: MemorySemanticState::NotDownloaded,
            last_error: None,
            ram_bytes: 0,
        };
        embedder.refresh_status();
        embedder
    }

    /// Creates a new Bekko embedder wired to an ONNX inference backend.
    /// Starts in `ReadyUnloaded` once artifacts verify; call [`Self::prewarm`] to transition to
    /// `ReadyWarm` (or `ReadyWarm` immediately if the backend is already loaded).
    pub fn with_backend(config: BekkoOnnxConfig, backend: Arc<dyn BekkoInferenceBackend>) -> Self {
        let mut embedder = Self {
            config,
            backend: Some(backend),
            resolved_model_path: None,
            resolved_tokenizer_path: None,
            resolved_sha256: String::new(),
            state: MemorySemanticState::NotDownloaded,
            last_error: None,
            ram_bytes: 0,
        };
        embedder.refresh_status();
        embedder
    }

    /// Like [Self::new] or [Self::with_backend] without reading the model file: no SHA-256 at
    /// construction (the host builds this while it opens, before it serves). The state follows
    /// which artifacts exist; [Self::prewarm] verifies the hash before anything loads.
    pub fn unverified(
        config: BekkoOnnxConfig,
        backend: Option<Arc<dyn BekkoInferenceBackend>>,
    ) -> Self {
        let mut embedder = Self {
            config,
            backend,
            resolved_model_path: None,
            resolved_tokenizer_path: None,
            resolved_sha256: String::new(),
            state: MemorySemanticState::NotDownloaded,
            last_error: None,
            ram_bytes: 0,
        };
        embedder.inspect(false);
        embedder
    }

    /// Creates a new Bekko embedder wired to [`default_onnx_backend`] when the `semantic-onnx`
    /// feature is enabled, or falls back to [`Self::new`] (`FallbackFtsOnly`) when built without it.
    pub fn with_default_backend(config: BekkoOnnxConfig) -> Self {
        match default_onnx_backend() {
            Some(backend) => Self::with_backend(config, backend),
            None => Self::new(config),
        }
    }

    pub fn config(&self) -> &BekkoOnnxConfig {
        &self.config
    }

    pub fn resolved_model_path(&self) -> Option<&Path> {
        self.resolved_model_path.as_deref()
    }

    pub fn resolved_tokenizer_path(&self) -> Option<&Path> {
        self.resolved_tokenizer_path.as_deref()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Loads the verified ONNX model + tokenizer into the attached backend, transitioning to
    /// `MemorySemanticState::ReadyWarm`.
    pub fn prewarm(&mut self) -> Result<(), MemoryError> {
        self.refresh_status();
        let (Some(model_path), Some(tokenizer_path)) = (
            self.resolved_model_path.clone(),
            self.resolved_tokenizer_path.clone(),
        ) else {
            return Err(MemoryError::IndexUnavailable(format!(
                "bekko model artifacts unavailable (state: {:?})",
                self.state
            )));
        };
        let Some(backend) = self.backend.clone() else {
            self.state = MemorySemanticState::FallbackFtsOnly;
            return Err(MemoryError::IndexUnavailable(
                "no ONNX inference backend attached; using Exact+FTS5 fallback".to_owned(),
            ));
        };
        match backend.load(&model_path, &tokenizer_path) {
            Ok(ram_bytes) => {
                self.ram_bytes = ram_bytes;
                self.state = MemorySemanticState::ReadyWarm;
                self.last_error = None;
                Ok(())
            }
            Err(err) => {
                self.ram_bytes = 0;
                self.state = MemorySemanticState::Error;
                self.last_error = Some(err.to_string());
                Err(err)
            }
        }
    }

    /// Unloads the attached ONNX inference session (the host's idle auto-unload),
    /// transitioning from `ReadyWarm` to `ReadyUnloaded`.
    pub fn unload(&mut self) {
        if let Some(backend) = &self.backend {
            backend.unload();
        }
        self.ram_bytes = 0;
        if self.state == MemorySemanticState::ReadyWarm {
            self.state = MemorySemanticState::ReadyUnloaded;
        }
    }

    /// Re-inspects `model_dir` for `model_quantized.onnx` (or `model.onnx`) and `tokenizer.json`,
    /// verifying `expected_sha256` when configured.
    pub fn refresh_status(&mut self) {
        self.inspect(true);
    }

    /// [Self::refresh_status]; without `verify` the model file is not read (no SHA-256) and nothing
    /// is resolved, so only [Self::prewarm], which verifies first, can load it.
    fn inspect(&mut self, verify: bool) {
        self.resolved_model_path = None;
        self.resolved_tokenizer_path = None;
        self.resolved_sha256.clear();
        self.last_error = None;

        if !self.config.enabled {
            self.ram_bytes = 0;
            self.state = MemorySemanticState::Disabled;
            return;
        }

        if self.config.model_dir.as_os_str().is_empty() {
            self.ram_bytes = 0;
            self.state = MemorySemanticState::NotDownloaded;
            return;
        }

        let quantized_path = self.config.model_dir.join("model_quantized.onnx");
        let full_path = self.config.model_dir.join("model.onnx");
        let tokenizer_path = self.config.model_dir.join("tokenizer.json");

        let model_path = if quantized_path.is_file() {
            quantized_path
        } else if full_path.is_file() {
            full_path
        } else {
            self.ram_bytes = 0;
            self.state = MemorySemanticState::NotDownloaded;
            return;
        };

        if !tokenizer_path.is_file() {
            self.ram_bytes = 0;
            self.state = MemorySemanticState::NotDownloaded;
            return;
        }

        if verify {
            let actual_sha = match hash_file_sha256(&model_path) {
                Ok(actual_sha) => actual_sha,
                Err(err) => {
                    self.ram_bytes = 0;
                    self.state = MemorySemanticState::Error;
                    self.last_error = Some(format!("failed to read bekko model artifact: {err}"));
                    return;
                }
            };
            if let Some(expected) = self
                .config
                .expected_sha256
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                && !actual_sha.eq_ignore_ascii_case(expected)
            {
                self.ram_bytes = 0;
                self.state = MemorySemanticState::Error;
                self.last_error = Some(format!(
                    "bekko model sha256 mismatch: expected {expected}, got {actual_sha}"
                ));
                return;
            }
            self.resolved_model_path = Some(model_path);
            self.resolved_tokenizer_path = Some(tokenizer_path);
            self.resolved_sha256 = actual_sha;
        }
        if let Some(backend) = &self.backend {
            // Unverified, a loaded session is not trusted: only prewarm (verified) warms it.
            if verify && backend.is_loaded() {
                self.state = MemorySemanticState::ReadyWarm;
            } else {
                self.ram_bytes = 0;
                self.state = MemorySemanticState::ReadyUnloaded;
            }
        } else {
            self.ram_bytes = 0;
            self.state = MemorySemanticState::FallbackFtsOnly;
            self.last_error =
                Some("no ONNX inference backend attached; using Exact+FTS5 fallback".to_owned());
        }
    }

    /// Builds a wire-compatible `MemorySemanticStatus` snapshot for UI and host reporting.
    pub fn status_snapshot(&self, indexed_chunks: u32, stale_files: u32) -> MemorySemanticStatus {
        MemorySemanticStatus {
            enabled: self.config.enabled,
            state: self.state,
            model_id: self.config.model_id.clone(),
            download_percent: None,
            indexed_chunks,
            stale_files,
            last_built_at: None,
            vector_build: None,
            ram_bytes: self.ram_bytes,
            error: self.last_error.clone(),
        }
    }
}

impl Embedder for BekkoOnnxEmbedder {
    fn execution_provider(&self) -> Option<&str> {
        self.backend
            .as_ref()
            .and_then(|backend| backend.execution_provider())
    }

    fn model_id(&self) -> &str {
        &self.config.model_id
    }

    fn model_sha256(&self) -> &str {
        &self.resolved_sha256
    }

    fn dimension(&self) -> usize {
        BEKKO_EMBEDDING_DIM
    }

    fn is_ready(&self) -> bool {
        matches!(self.state, MemorySemanticState::ReadyWarm)
            && self
                .backend
                .as_ref()
                .is_some_and(|backend| backend.is_loaded())
    }

    fn semantic_state(&self) -> MemorySemanticState {
        self.state
    }

    fn ram_bytes(&self) -> u64 {
        self.ram_bytes
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        if self.is_ready()
            && let Some(backend) = &self.backend
        {
            let mut vectors = backend.embed_batch(texts)?;
            if vectors.len() != texts.len() {
                return Err(MemoryError::IndexUnavailable(format!(
                    "bekko backend returned {} vectors for {} inputs",
                    vectors.len(),
                    texts.len()
                )));
            }
            for vec in &mut vectors {
                if vec.len() != BEKKO_EMBEDDING_DIM {
                    return Err(MemoryError::IndexUnavailable(format!(
                        "bekko backend dimension mismatch: expected {BEKKO_EMBEDDING_DIM}, got {}",
                        vec.len()
                    )));
                }
                l2_normalize(vec);
            }
            return Ok(vectors);
        }

        let reason = match self.state {
            MemorySemanticState::Disabled => "local semantic search is disabled".to_owned(),
            MemorySemanticState::NotDownloaded => format!(
                "bekko model `{}` is not downloaded in `{}`",
                self.config.model_id,
                self.config.model_dir.display()
            ),
            MemorySemanticState::Downloading => {
                format!(
                    "bekko model `{}` is still downloading",
                    self.config.model_id
                )
            }
            MemorySemanticState::Error => self
                .last_error
                .clone()
                .unwrap_or_else(|| "bekko model failed verification".to_owned()),
            MemorySemanticState::ReadyUnloaded => {
                "bekko ONNX session is unloaded; call prewarm() or use Exact+FTS5 fallback"
                    .to_owned()
            }
            MemorySemanticState::FallbackFtsOnly | MemorySemanticState::ReadyWarm => {
                self.last_error.clone().unwrap_or_else(|| {
                    "bekko ONNX runtime unavailable; falling back to Exact+FTS5".to_owned()
                })
            }
        };
        Err(MemoryError::IndexUnavailable(reason))
    }
}

fn hash_file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Always-unavailable embedder that forces graceful Exact+FTS5 fallback.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEmbedder;

impl Embedder for NoopEmbedder {
    fn model_id(&self) -> &str {
        "noop"
    }

    fn dimension(&self) -> usize {
        BEKKO_EMBEDDING_DIM
    }

    fn is_ready(&self) -> bool {
        false
    }

    fn semantic_state(&self) -> MemorySemanticState {
        MemorySemanticState::FallbackFtsOnly
    }

    fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Err(MemoryError::IndexUnavailable(
            "noop embedder: semantic vectors unavailable".to_owned(),
        ))
    }
}

/// Deterministic, dependency-free L2-normalized embedding backend using SHA-256 signed sparse
/// random projections over NFC lowercased word tokens and character n-grams (English + Korean).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeterministicHashEmbedder {
    dim: usize,
}

impl Default for DeterministicHashEmbedder {
    fn default() -> Self {
        Self {
            dim: BEKKO_EMBEDDING_DIM,
        }
    }
}

impl DeterministicHashEmbedder {
    pub fn new(dim: usize) -> Self {
        Self { dim: dim.max(1) }
    }

    fn embed_single(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0f32; self.dim];
        let normalized: String = text.nfc().collect::<String>().to_lowercase();
        let tokens = extract_word_tokens(&normalized);
        if tokens.is_empty() {
            return vec;
        }

        let mut features: BTreeMap<String, (u32, f32)> = BTreeMap::new();
        for tok in &tokens {
            // Only all-Hangul tokens are stemmed here, as before the mixed-script particle rule in
            // `strip_hangul_suffix`: this embedder's model id names its features, so they must not move.
            let stem = if tok.chars().all(is_hangul_syllable) {
                crate::search::strip_hangul_suffix(tok)
            } else {
                tok.clone()
            };
            let entry = features.entry(format!("w:{stem}")).or_insert((0, 2.2));
            entry.0 = entry.0.saturating_add(1);

            let chars: Vec<char> = stem.chars().collect();
            if chars.len() >= 3 {
                for window in chars.windows(3) {
                    let gram: String = window.iter().collect();
                    let e = features.entry(format!("g3:{gram}")).or_insert((0, 1.0));
                    e.0 = e.0.saturating_add(1);
                }
            }
            if chars.len() >= 2 && chars.iter().all(|&c| is_hangul_syllable(c)) {
                for window in chars.windows(2) {
                    let gram: String = window.iter().collect();
                    let e = features.entry(format!("g2:{gram}")).or_insert((0, 1.4));
                    e.0 = e.0.saturating_add(1);
                }
            }
        }

        for (feat, (count, base_weight)) in features {
            let weight = base_weight * (1.0 + (count as f32).ln());
            let digest = Sha256::digest(feat.as_bytes());
            // Project each feature into 4 sparse signed coordinates for low-variance cosines.
            for k in 0..4 {
                let idx_raw = u16::from_le_bytes([digest[k * 4], digest[k * 4 + 1]]) as usize;
                let idx = idx_raw % self.dim;
                let sign = if (digest[k * 4 + 2] & 1) == 0 {
                    1.0f32
                } else {
                    -1.0f32
                };
                vec[idx] += sign * weight;
            }
        }

        l2_normalize(&mut vec);
        vec
    }
}

impl Embedder for DeterministicHashEmbedder {
    fn model_id(&self) -> &str {
        "deterministic-hash-v1"
    }

    fn model_sha256(&self) -> &str {
        "deterministic-hash-v1"
    }

    fn dimension(&self) -> usize {
        self.dim
    }

    fn is_ready(&self) -> bool {
        true
    }

    fn semantic_state(&self) -> MemorySemanticState {
        MemorySemanticState::ReadyWarm
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Ok(texts.iter().map(|t| self.embed_single(t)).collect())
    }
}

#[inline]
fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

fn is_word_char(c: char) -> bool {
    c == '_'
        || matches!(
            get_general_category(c),
            Gc::UppercaseLetter
                | Gc::LowercaseLetter
                | Gc::TitlecaseLetter
                | Gc::ModifierLetter
                | Gc::OtherLetter
                | Gc::DecimalNumber
                | Gc::LetterNumber
                | Gc::OtherNumber
        )
}

fn extract_word_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Normalizes `vec` in place to unit L2 norm (leaves zero/non-finite vectors unchanged).
pub fn l2_normalize(vec: &mut [f32]) {
    let norm_sq: f32 = vec.iter().map(|&v| v * v).sum();
    let norm = norm_sq.sqrt();
    if norm > f32::EPSILON && norm.is_finite() {
        let inv = 1.0 / norm;
        for v in vec.iter_mut() {
            *v *= inv;
        }
    }
}

/// Symmetric per-vector `i8` quantization (`v_i8 = round(v / scale)` where `scale = max(|v|) / 127`).
pub fn quantize_i8(vec: &[f32]) -> (Vec<i8>, f32) {
    let max_abs = vec.iter().fold(
        0.0f32,
        |acc, &v| {
            if v.is_finite() { acc.max(v.abs()) } else { acc }
        },
    );
    if max_abs <= f32::EPSILON || !max_abs.is_finite() {
        return (vec![0i8; vec.len()], 0.0);
    }
    let scale = max_abs / 127.0;
    let inv_scale = 127.0 / max_abs;
    let quantized = vec
        .iter()
        .map(|&v| {
            if v.is_finite() {
                (v * inv_scale).round().clamp(-127.0, 127.0) as i8
            } else {
                0i8
            }
        })
        .collect();
    (quantized, scale)
}

/// Computes the dot product between a float query vector and a quantized `i8` vector with per-vector `scale`.
pub fn dot_f32_i8(query: &[f32], quantized: &[i8], scale: f32) -> f32 {
    if query.len() != quantized.len() || scale == 0.0 || !scale.is_finite() {
        return 0.0;
    }
    let acc: f32 = query
        .iter()
        .zip(quantized.iter())
        .map(|(&q, &v)| q * f32::from(v))
        .sum();
    acc * scale
}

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
    root: PathBuf,
    bin_path: PathBuf,
    meta_path: PathBuf,
    meta: Option<VectorIndexMeta>,
    vectors: Vec<i8>,
    version_mismatch: bool,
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

        idx.vectors = bin_bytes.into_iter().map(|b| b as i8).collect();
        idx.meta = Some(meta);
        idx
    }

    fn files_present_on_disk(&self) -> bool {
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

    /// Builds an in-memory [`VectorIndex`] from `chunks` WITHOUT writing to disk yet.
    ///
    /// Invokes `embed_batch` once per 16-chunk micro-batch (allowing callers to release locks
    /// between batches) and checks `cancel` before every batch and before returning.
    /// Call [`MemoryStore::commit_rebuilt_vector_index`] under the store lock to verify the
    /// snapshot `mutation_epoch`, persist atomically to disk, and install the index.
    pub fn build_in_memory_batched<F>(
        root: &Path,
        model_id: &str,
        model_sha256: &str,
        dimension: usize,
        chunks: &[MemoryChunk],
        cancel: Option<&AtomicBool>,
        mut embed_batch: F,
    ) -> Result<Self, MemoryError>
    where
        F: FnMut(&[String]) -> Result<Vec<Vec<f32>>, MemoryError>,
    {
        const VECTOR_EMBED_BATCH_SIZE: usize = 16;

        if dimension == 0 {
            return Err(MemoryError::IndexUnavailable(
                "embedder returned zero dimension".to_owned(),
            ));
        }

        let mut entries = Vec::with_capacity(chunks.len());
        let mut vectors = Vec::with_capacity(chunks.len().saturating_mul(dimension));

        for chunk_batch in chunks.chunks(VECTOR_EMBED_BATCH_SIZE) {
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

            for (chunk, mut vec) in chunk_batch.iter().zip(raw_vecs) {
                if vec.len() != dimension {
                    return Err(MemoryError::IndexUnavailable(format!(
                        "embedder vector dimension mismatch: expected {dimension}, got {}",
                        vec.len()
                    )));
                }
                l2_normalize(&mut vec);
                let (quantized, scale) = quantize_i8(&vec);
                let offset = vectors.len() as u64;
                vectors.extend_from_slice(&quantized);
                entries.push(entry_from_chunk(chunk, offset, scale));
            }
        }

        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(MemoryError::IndexUnavailable(
                "vector index rebuild cancelled".to_owned(),
            ));
        }

        let meta = VectorIndexMeta {
            format_version: VECTOR_INDEX_FORMAT_VERSION,
            model_id: model_id.to_owned(),
            model_sha256: model_sha256.to_owned(),
            chunker_version: CHUNKER_VERSION,
            dimension,
            last_built_at: None,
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

    fn slice_for_entry(&self, entry: &VectorChunkEntry, dim: usize) -> Option<&[i8]> {
        let start = usize::try_from(entry.offset).ok()?;
        let end = start.checked_add(dim)?;
        self.vectors.get(start..end)
    }

    fn persist_atomic(&self, meta: &VectorIndexMeta, vectors: &[i8]) -> Result<(), MemoryError> {
        let bin_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_BIN_FILE);
        let meta_rel = Path::new(INDEX_DIR).join(VECTOR_INDEX_META_FILE);

        let bin_bytes: Vec<u8> = vectors.iter().map(|&v| v as u8).collect();
        let meta_bytes = serde_json::to_vec_pretty(meta)?;

        atomic_write(&self.root, &bin_rel, &bin_bytes)?;
        atomic_write(&self.root, &meta_rel, &meta_bytes)?;
        Ok(())
    }
}

fn entry_from_chunk(chunk: &MemoryChunk, offset: u64, scale: f32) -> VectorChunkEntry {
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

#[cfg(test)]
mod tests {
    use goat2_contracts::MemoryFileKind;

    use super::*;
    use crate::chunker::chunk_markdown_doc;

    fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
    }

    #[test]
    fn int8_quantization_preserves_cosine_within_0_02() {
        let embedder = DeterministicHashEmbedder::default();
        let samples = vec![
            "GOAT 2 folder-first markdown memory architecture with Pen 2 sync".to_owned(),
            "folder-first markdown memory storage for GOAT 2 projects".to_owned(),
            "병준은 마크다운 기반 로컬 메모리와 시맨틱 검색을 사용한다".to_owned(),
            "병준 로컬 메모리 시맨틱 검색 설정".to_owned(),
            "completely unrelated astronomy nebula telescope supernova".to_owned(),
        ];
        let vecs = embedder.embed(&samples).unwrap();

        for i in 0..vecs.len() {
            let (q_i8, scale) = quantize_i8(&vecs[i]);
            for j in 0..vecs.len() {
                let exact = dot_f32(&vecs[j], &vecs[i]);
                let approx = dot_f32_i8(&vecs[j], &q_i8, scale);
                let err = (exact - approx).abs();
                assert!(
                    err < 0.02,
                    "quantization cosine error too high for pair ({i}, {j}): exact={exact}, approx={approx}, err={err}"
                );
            }
        }

        // Overlapping texts have high cosine (>= 0.45); unrelated texts stay low (< 0.20).
        let en_sim = dot_f32(&vecs[0], &vecs[1]);
        let ko_sim = dot_f32(&vecs[2], &vecs[3]);
        let unrelated = dot_f32(&vecs[0], &vecs[4]);
        assert!(
            en_sim >= 0.45,
            "expected English overlap >= 0.45, got {en_sim}"
        );
        assert!(
            ko_sim >= 0.45,
            "expected Korean overlap >= 0.45, got {ko_sim}"
        );
        assert!(
            unrelated.abs() < 0.20,
            "expected unrelated cosine < 0.20, got {unrelated}"
        );
    }

    #[test]
    fn vector_index_delete_safe_recovery_and_remove_path() {
        let dir = tempfile::tempdir().unwrap();
        let embedder = DeterministicHashEmbedder::default();

        let chunks_a = chunk_markdown_doc(
            "projects/goat2.md",
            MemoryFileKind::Project,
            "## Current\n- Folder-first Markdown memory with Pen 2 P2P sync.\n",
        );
        let chunks_b = chunk_markdown_doc(
            "people/jun.md",
            MemoryFileKind::People,
            "## Current\n- 병준은 Rust와 로컬 시맨틱 검색을 선호한다.\n",
        );
        let mut all_chunks = Vec::new();
        all_chunks.extend(chunks_a);
        all_chunks.extend(chunks_b);

        let mut idx = VectorIndex::open(dir.path());
        assert!(!idx.is_available());

        let count = idx.rebuild(&all_chunks, &embedder).unwrap();
        assert_eq!(count, 2);
        assert!(idx.is_available());
        assert!(idx.is_compatible_with(&embedder));
        assert_eq!(idx.chunk_count(), 2);

        let q = embedder
            .embed_one("folder-first markdown memory Pen 2")
            .unwrap();
        let hits_before = idx.search(&q, 5);
        assert_eq!(hits_before.len(), 2);
        assert_eq!(hits_before[0].entry.path, "projects/goat2.md");

        // Reopen from disk and verify persistence.
        let mut reopened = VectorIndex::open(dir.path());
        assert!(reopened.is_available());
        assert_eq!(reopened.chunk_count(), 2);
        let built_at = idx.meta().unwrap().last_built_at.clone().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(&built_at).is_ok());
        assert_eq!(
            reopened.meta().unwrap().last_built_at.as_ref(),
            Some(&built_at)
        );

        // Old formats must be distinguishable from a missing index for rebuild reporting.
        let meta_path = dir.path().join(INDEX_DIR).join(VECTOR_INDEX_META_FILE);
        let original_meta = fs::read(&meta_path).unwrap();
        let mut legacy: serde_json::Value = serde_json::from_slice(&original_meta).unwrap();
        legacy.as_object_mut().unwrap().remove("lastBuiltAt");
        fs::write(&meta_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let legacy_index = VectorIndex::open(dir.path());
        assert!(legacy_index.is_available());
        assert_eq!(legacy_index.meta().unwrap().last_built_at, None);
        fs::write(&meta_path, &original_meta).unwrap();
        let failed = VectorIndex::build_in_memory_batched(
            dir.path(),
            "test",
            "",
            2,
            &all_chunks,
            None,
            |_| Err(MemoryError::IndexUnavailable("failed".into())),
        );
        assert!(failed.is_err());
        assert_eq!(
            VectorIndex::open(dir.path())
                .meta()
                .unwrap()
                .last_built_at
                .as_ref(),
            Some(&built_at)
        );
        let mut old_meta: VectorIndexMeta = serde_json::from_slice(&original_meta).unwrap();
        old_meta.format_version = VECTOR_INDEX_FORMAT_VERSION + 1;
        fs::write(&meta_path, serde_json::to_vec(&old_meta).unwrap()).unwrap();
        let old = VectorIndex::open(dir.path());
        assert!(!old.is_available());
        assert!(old.version_mismatch());
        fs::write(&meta_path, original_meta).unwrap();

        // remove_path must permanently remove vectors for the forgotten path.
        reopened.remove_path("projects/goat2.md").unwrap();
        assert_eq!(
            VectorIndex::open(dir.path())
                .meta()
                .unwrap()
                .last_built_at
                .as_ref(),
            Some(&built_at)
        );
        assert_eq!(reopened.chunk_count(), 1);
        let after_remove = reopened.search(&q, 5);
        assert_eq!(after_remove.len(), 1);
        assert_eq!(after_remove[0].entry.path, "people/jun.md");

        // Delete `.index/bekko-vectors.*` externally -> search must degrade cleanly (delete-safe!).
        fs::remove_file(dir.path().join(INDEX_DIR).join(VECTOR_INDEX_BIN_FILE)).unwrap();
        fs::remove_file(dir.path().join(INDEX_DIR).join(VECTOR_INDEX_META_FILE)).unwrap();
        assert!(!reopened.is_available());
        assert!(reopened.search(&q, 5).is_empty());

        // Reopen on missing files never errors, and rebuild restores identical top hits.
        let mut recovered = VectorIndex::open(dir.path());
        assert!(!recovered.is_available());
        recovered.rebuild(&all_chunks, &embedder).unwrap();
        let hits_after = recovered.search(&q, 5);
        assert_eq!(hits_after.len(), hits_before.len());
        assert_eq!(hits_after[0].entry.chunk_id, hits_before[0].entry.chunk_id);
    }

    #[test]
    fn bekko_onnx_embedder_graceful_fallback_states() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Disabled
        let disabled = BekkoOnnxEmbedder::new(BekkoOnnxConfig {
            model_dir: dir.path().to_path_buf(),
            expected_sha256: None,
            enabled: false,
            model_id: BEKKO_MODEL_ID.to_owned(),
        });
        assert!(!disabled.is_ready());
        assert_eq!(disabled.semantic_state(), MemorySemanticState::Disabled);
        assert!(disabled.embed_one("hello").is_err());

        // 2. Missing model files -> NotDownloaded
        let missing = BekkoOnnxEmbedder::new(BekkoOnnxConfig::new(dir.path()));
        assert!(!missing.is_ready());
        assert_eq!(missing.semantic_state(), MemorySemanticState::NotDownloaded);
        let snap = missing.status_snapshot(0, 3);
        assert!(snap.enabled);
        assert_eq!(snap.state, MemorySemanticState::NotDownloaded);
        assert_eq!(snap.model_id, BEKKO_MODEL_ID);
        assert_eq!(snap.stale_files, 3);
        assert!(matches!(
            missing.embed_one("hello"),
            Err(MemoryError::IndexUnavailable(_))
        ));

        // 3. Present files with mismatched SHA-256 -> Error
        fs::write(dir.path().join("model_quantized.onnx"), b"fake-onnx-bytes").unwrap();
        fs::write(dir.path().join("tokenizer.json"), b"{}").unwrap();
        let bad_sha = BekkoOnnxEmbedder::new(BekkoOnnxConfig {
            model_dir: dir.path().to_path_buf(),
            expected_sha256: Some("0".repeat(64)),
            enabled: true,
            model_id: BEKKO_MODEL_ID.to_owned(),
        });
        assert!(!bad_sha.is_ready());
        assert_eq!(bad_sha.semantic_state(), MemorySemanticState::Error);

        // 4. Present files with valid SHA-256 without ONNX runtime feature -> FallbackFtsOnly
        let present = BekkoOnnxEmbedder::new(BekkoOnnxConfig::new(dir.path()));
        assert!(!present.is_ready());
        assert_eq!(
            present.semantic_state(),
            MemorySemanticState::FallbackFtsOnly
        );
        assert_eq!(present.model_sha256().len(), 64);
        assert!(matches!(
            present.embed_one("hello"),
            Err(MemoryError::IndexUnavailable(_))
        ));
    }
}
