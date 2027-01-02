use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// Local `bekko-embedding-v1-a8m` ONNX embedder managing artifact verification (model, tokenizer,
/// and SHA-256), `prewarm()` / `unload()` lifecycle (`ReadyWarm` / `ReadyUnloaded`), and graceful
/// Exact+FTS5 fallback (`Disabled` / `NotDownloaded` / `FallbackFtsOnly` / `Error`).
///
/// The inference session itself is attached via [`BekkoOnnxEmbedder::with_backend`] or
/// [`BekkoOnnxEmbedder::with_default_backend`]; without one ([`BekkoOnnxEmbedder::new`]) the
/// embedder never reports `ReadyWarm`.
#[derive(Clone)]
pub struct BekkoOnnxEmbedder {
    pub(super) config: BekkoOnnxConfig,
    pub(super) backend: Option<Arc<dyn BekkoInferenceBackend>>,
    pub(super) resolved_model_path: Option<PathBuf>,
    pub(super) resolved_tokenizer_path: Option<PathBuf>,
    pub(super) resolved_sha256: String,
    pub(super) state: MemorySemanticState,
    pub(super) last_error: Option<String>,
    pub(super) ram_bytes: u64,
    shutting_down: Arc<AtomicBool>,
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
            shutting_down: Arc::default(),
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
            shutting_down: Arc::default(),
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
            shutting_down: Arc::default(),
        };
        embedder.inspect(false);
        embedder
    }

    /// Once `flag` is set, [Self::prewarm] gives up while it checks the model file, so it starts no load.
    pub fn with_shutdown_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.shutting_down = flag;
        self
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
    pub(super) fn inspect(&mut self, verify: bool) {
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
            let actual_sha = match hash_file_sha256(&model_path, &self.shutting_down) {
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

fn hash_file_sha256(path: &Path, shutting_down: &AtomicBool) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        if shutting_down.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("the host is shutting down"));
        }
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
