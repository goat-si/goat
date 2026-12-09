//! Local semantic embedding model manager for `hotchpotch/bekko-embedding-v1-a8m` (MIT, ONNX int8).
//!
//! Modeled on [`crate::speech::models`]:
//! - Strict manifest validation (path traversal refusal, HTTPS-only URLs, 64-char hex SHA-256,
//!   non-zero sizes, unique filenames).
//! - Per-artifact resumable `.part` downloads over HTTP `Range`, constant-time SHA-256
//!   verification, symlink rejection, and atomic `sync_all` + rename promotion.
//! - Live status broadcasting (`watch::Receiver<MemorySemanticStatus>`) with aggregate progress
//!   across all manifest artifacts, proxy/offline error classification, metered-network deferral,
//!   and idle auto-unload a fixed time after the last embedding call, whether or not engine
//!   sessions are active (PERF-P0-01: a busy host always has one, so the model never unloaded).

pub use goat2_memory::semantic::BEKKO_MODEL_ID;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{MemorySemanticState, MemorySemanticStatus};
use goat2_memory::MemoryError;
use goat2_memory::semantic::{BekkoInferenceBackend, BekkoOnnxConfig, BekkoOnnxEmbedder, Embedder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::http_guard::constant_time_eq;

/// Default pinned Hugging Face commit revision for `hotchpotch/bekko-embedding-v1-a8m`
/// under `<data_dir>/models/bekko-embedding-v1-a8m/`.
pub const BEKKO_DEFAULT_REVISION: &str = "c721113d59a1d91b447450324f51c4b3332c924a";

/// SHA-256 of an empty 0-byte input — explicitly rejected by manifest validation so placeholder
/// digests can never slip into production manifests.
const EMPTY_INPUT_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Local MIT attribution notice written beside installed Bekko artifacts (`NOTICE.txt`).
const BEKKO_NOTICE_TEXT: &str = "\
Model: hotchpotch/bekko-embedding-v1-a8m\n\
Revision: c721113d59a1d91b447450324f51c4b3332c924a\n\
License: MIT\n\
Source: https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m\n";

/// Estimated resident set size (~89 MiB) when `bekko-embedding-v1-a8m` ONNX int8 is loaded.
pub const BEKKO_ESTIMATED_RAM_BYTES: u64 = 89 * 1024 * 1024;

/// Upstream license string for `hotchpotch/bekko-embedding-v1-a8m`.
pub const BEKKO_LICENSE: &str = "MIT";

/// Storage folder name under `<data_dir>/models/`.
const BEKKO_MODELS_SUBDIR: &str = "bekko-embedding-v1-a8m";

/// Read/hash streaming buffer size.
const STREAM_BUFFER_BYTES: usize = 16 * 1024;

/// Duplex pipe capacity used to bridge `reqwest::Response::chunk()` into `AsyncRead`.
const DUPLEX_BRIDGE_CAPACITY_BYTES: usize = 64 * 1024;

/// One downloadable artifact within a [`BekkoModelManifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BekkoArtifactSpec {
    pub filename: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
}

impl BekkoArtifactSpec {
    /// Validates filename (no traversal), HTTPS URL, 64-char lowercase hex SHA-256, and non-zero size.
    pub fn validate(&self) -> Result<(), BekkoDownloadError> {
        validate_safe_filename(&self.filename)?;
        validate_https_url(&self.url)?;
        validate_sha256_hex(&self.sha256)?;
        if self.size_bytes == 0 {
            return Err(BekkoDownloadError::InvalidManifest(format!(
                "artifact `{}` size_bytes must be greater than zero",
                self.filename
            )));
        }
        Ok(())
    }
}

/// Complete integrity manifest for a pinned revision of `hotchpotch/bekko-embedding-v1-a8m`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BekkoModelManifest {
    pub model_id: String,
    pub revision: String,
    pub license: String,
    pub artifacts: Vec<BekkoArtifactSpec>,
}

impl BekkoModelManifest {
    /// Returns the default pinned manifest for `hotchpotch/bekko-embedding-v1-a8m` at commit
    /// `c721113d59a1d91b447450324f51c4b3332c924a` (`onnx/model.onnx` + `tokenizer.json`;
    /// `NOTICE.txt` is written locally alongside the downloaded artifacts).
    pub fn default_manifest() -> Self {
        Self {
            model_id: BEKKO_MODEL_ID.to_owned(),
            revision: BEKKO_DEFAULT_REVISION.to_owned(),
            license: BEKKO_LICENSE.to_owned(),
            artifacts: vec![
                BekkoArtifactSpec {
                    filename: "model.onnx".to_owned(),
                    url: format!(
                        "https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m/resolve/{BEKKO_DEFAULT_REVISION}/onnx/model.onnx"
                    ),
                    sha256: "96d8cc6199e96357b21b2fb12f6d7ffd2d4abc7b182fe94b5468fbd6dc819af7"
                        .to_owned(),
                    size_bytes: 130_099_079,
                },
                BekkoArtifactSpec {
                    filename: "tokenizer.json".to_owned(),
                    url: format!(
                        "https://huggingface.co/hotchpotch/bekko-embedding-v1-a8m/resolve/{BEKKO_DEFAULT_REVISION}/tokenizer.json"
                    ),
                    sha256: "8bd47075711f75a143d1b78e01a41cc65c1c591b00d3cfeffc23db07adce1392"
                        .to_owned(),
                    size_bytes: 34_363_442,
                },
            ],
        }
    }

    /// Validates revision token, metadata, all artifact specs, and filename uniqueness.
    pub fn validate(&self) -> Result<(), BekkoDownloadError> {
        if self.model_id.trim().is_empty() || self.model_id.len() > 200 {
            return Err(BekkoDownloadError::InvalidManifest(
                "model_id must be 1..=200 characters".to_owned(),
            ));
        }
        validate_safe_token(&self.revision, "revision", 128)?;
        if self.license.trim().is_empty() {
            return Err(BekkoDownloadError::InvalidManifest(
                "license must be non-empty".to_owned(),
            ));
        }
        if self.artifacts.is_empty() {
            return Err(BekkoDownloadError::InvalidManifest(
                "manifest must declare at least one artifact".to_owned(),
            ));
        }

        let mut seen_filenames = HashSet::new();
        for artifact in &self.artifacts {
            artifact.validate()?;
            if !seen_filenames.insert(artifact.filename.as_str()) {
                return Err(BekkoDownloadError::InvalidManifest(format!(
                    "duplicate artifact filename: {}",
                    artifact.filename
                )));
            }
        }
        Ok(())
    }

    /// Total expected byte size across all artifacts in the manifest.
    pub fn total_bytes(&self) -> u64 {
        self.artifacts
            .iter()
            .fold(0u64, |acc, a| acc.saturating_add(a.size_bytes))
    }
}

/// Errors returned while validating, downloading, resuming, or verifying Bekko model artifacts.
#[derive(Debug, thiserror::Error)]
pub enum BekkoDownloadError {
    #[error("invalid bekko model manifest: {0}")]
    InvalidManifest(String),
    #[error("proxy error while downloading bekko model: {0}")]
    ProxyError(String),
    #[error("network offline or unreachable while downloading bekko model: {0}")]
    OfflineOrNetwork(String),
    #[error("unexpected HTTP status {status} while downloading `{url}`")]
    HttpStatus { status: u16, url: String },
    #[error("bekko model download deferred on metered network")]
    MeteredNetworkDeferred,
    #[error(
        "bekko artifact `{filename}` size mismatch: expected {expected} bytes, got {actual} bytes"
    )]
    SizeMismatch {
        filename: String,
        expected: u64,
        actual: u64,
    },
    #[error("bekko artifact `{filename}` SHA-256 mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch {
        filename: String,
        expected: String,
        actual: String,
    },
    #[error("bekko model download was cancelled")]
    Cancelled,
    #[error("bekko model storage I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Detailed install outcome returned by [`BekkoModelManager::ensure_downloaded`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BekkoInstallOutcome {
    /// Every artifact in the manifest was already on disk with verified size and SHA-256.
    AlreadyInstalled {
        model_dir: PathBuf,
        status: MemorySemanticStatus,
    },
    /// One or more artifacts were downloaded (or resumed), verified, and atomically promoted.
    Downloaded {
        model_dir: PathBuf,
        resumed_from_bytes: u64,
        status: MemorySemanticStatus,
    },
}

impl BekkoInstallOutcome {
    pub fn status(&self) -> &MemorySemanticStatus {
        match self {
            Self::AlreadyInstalled { status, .. } | Self::Downloaded { status, .. } => status,
        }
    }
}

/// Stream returned by a [`BekkoByteSource`] for a full or ranged download.
pub struct BekkoByteStream {
    /// Byte offset where `reader` starts (`0` on HTTP 200 full restart, or `range_start` on HTTP 206).
    pub start_offset: u64,
    /// Optional total artifact size reported by the upstream response.
    pub total_bytes: Option<u64>,
    pub reader: Pin<Box<dyn AsyncRead + Send>>,
}

/// Pluggable byte source supporting HTTP `Range` resumption and deterministic test mocks.
#[async_trait]
pub trait BekkoByteSource: Send + Sync {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<BekkoByteStream, BekkoDownloadError>;
}

/// Production [`BekkoByteSource`] backed by `reqwest::Client`.
///
/// Bridges `reqwest::Response::chunk()` through `tokio::io::duplex` so no `reqwest/stream`
/// Cargo feature is required, while still propagating mid-stream transport errors.
#[derive(Debug, Clone)]
pub struct ReqwestBekkoByteSource {
    client: reqwest::Client,
}

impl ReqwestBekkoByteSource {
    /// Builds a default HTTP client with connect/request timeouts suitable for model downloads.
    pub fn new() -> Result<Self, BekkoDownloadError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .user_agent("goat2-host/bekko-model-manager")
            .build()
            .map_err(classify_reqwest_error)?;
        Ok(Self { client })
    }

    /// Wraps an existing configured [`reqwest::Client`].
    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl BekkoByteSource for ReqwestBekkoByteSource {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<BekkoByteStream, BekkoDownloadError> {
        let mut req = self.client.get(url);
        if range_start > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={range_start}-"));
        }

        let mut resp = req.send().await.map_err(classify_reqwest_error)?;
        let status = resp.status();

        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return Err(BekkoDownloadError::ProxyError(
                "HTTP 407 Proxy Authentication Required".to_owned(),
            ));
        }

        let (start_offset, total_bytes) = if status == reqwest::StatusCode::PARTIAL_CONTENT {
            let total = parse_content_range_total(resp.headers()).or_else(|| {
                resp.content_length()
                    .map(|len| range_start.saturating_add(len))
            });
            (range_start, total)
        } else if status == reqwest::StatusCode::OK {
            (0u64, resp.content_length())
        } else {
            return Err(BekkoDownloadError::HttpStatus {
                status: status.as_u16(),
                url: url.to_owned(),
            });
        };

        let (mut writer, reader) = tokio::io::duplex(DUPLEX_BRIDGE_CAPACITY_BYTES);
        let stream_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let stream_error_writer = Arc::clone(&stream_error);

        tokio::spawn(async move {
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        if writer.write_all(&chunk).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = writer.shutdown().await;
                        break;
                    }
                    Err(err) => {
                        let classified = classify_reqwest_error(err);
                        *stream_error_writer
                            .lock()
                            .unwrap_or_else(|p| p.into_inner()) = Some(classified.to_string());
                        break;
                    }
                }
            }
        });

        Ok(BekkoByteStream {
            start_offset,
            total_bytes,
            reader: Box::pin(DuplexErrorReader {
                inner: reader,
                stream_error,
            }),
        })
    }
}

struct DuplexErrorReader {
    inner: DuplexStream,
    stream_error: Arc<Mutex<Option<String>>>,
}

impl AsyncRead for DuplexErrorReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Ready(Ok(())) => {
                if buf.filled().len() == before
                    && let Some(msg) = self
                        .stream_error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .take()
                {
                    return Poll::Ready(Err(std::io::Error::other(msg)));
                }
                Poll::Ready(Ok(()))
            }
        }
    }
}

/// Manages download, SHA-256 verification, prewarm, status broadcasting, and idle
/// auto-unload for `hotchpotch/bekko-embedding-v1-a8m`.
pub struct BekkoModelManager {
    model_dir: PathBuf,
    manifest: BekkoModelManifest,
    source: Arc<dyn BekkoByteSource>,
    enabled: AtomicBool,
    active_sessions: AtomicUsize,
    metered_override: Mutex<Option<bool>>,
    loaded: AtomicBool,
    last_used_at: Mutex<Instant>,
    idle_unload_after: Duration,
    download_lock: tokio::sync::Mutex<()>,
    cancel_tx: Mutex<watch::Sender<bool>>,
    status_tx: watch::Sender<MemorySemanticStatus>,
    status_state: Mutex<MemorySemanticStatus>,
    pub vector_build_lock: Mutex<()>,
    /// Attached ONNX inference backend, if configured via [`Self::set_inference_backend`].
    backend: Mutex<Option<Arc<dyn BekkoInferenceBackend>>>,
    /// M1 ONNX embedder over `model_dir`; it only reaches `ReadyWarm` once an inference backend
    /// is attached with [`Self::set_inference_backend`] and loads the verified artifacts.
    embedder: Mutex<BekkoOnnxEmbedder>,
    /// Searches waiting in [`Self::with_ready_embedder_within`]; other users yield to them briefly.
    search_waiters: AtomicUsize,
}

impl BekkoModelManager {
    /// Creates a new model manager using the default Bekko `a8m` manifest, `reqwest` byte source,
    /// and the idle auto-unload timeout (`MEMORY_SEMANTIC_IDLE_UNLOAD_SECS` after the last embedding).
    pub fn new(data_dir: PathBuf, enabled: bool) -> Arc<Self> {
        Self::with_idle_unload(
            data_dir,
            enabled,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        )
    }

    /// Like [`Self::new`] with another idle auto-unload timeout (the out-of-process embedding helper
    /// stops its worker after `super::embed_helper::HELPER_IDLE_UNLOAD`).
    pub fn with_idle_unload(
        data_dir: PathBuf,
        enabled: bool,
        idle_unload_after: Duration,
    ) -> Arc<Self> {
        let manifest = BekkoModelManifest::default_manifest();
        let source: Arc<dyn BekkoByteSource> = match ReqwestBekkoByteSource::new() {
            Ok(src) => Arc::new(src),
            Err(_) => Arc::new(ReqwestBekkoByteSource::with_client(reqwest::Client::new())),
        };
        Self::with_manifest_and_source(data_dir, enabled, manifest, source, idle_unload_after)
    }

    /// Creates a model manager with an explicit manifest, pluggable byte source, and idle timeout.
    pub fn with_manifest_and_source(
        data_dir: PathBuf,
        enabled: bool,
        manifest: BekkoModelManifest,
        source: Arc<dyn BekkoByteSource>,
        idle_unload_after: Duration,
    ) -> Arc<Self> {
        let rev_segment = if validate_safe_token(&manifest.revision, "revision", 128).is_ok() {
            manifest.revision.as_str()
        } else {
            BEKKO_DEFAULT_REVISION
        };
        let model_dir = data_dir
            .join("models")
            .join(BEKKO_MODELS_SUBDIR)
            .join(rev_segment);

        let installed = check_manifest_installed_sync(&model_dir, &manifest);
        let initial_state = if !enabled {
            MemorySemanticState::Disabled
        } else if installed {
            MemorySemanticState::ReadyUnloaded
        } else {
            MemorySemanticState::NotDownloaded
        };
        let initial_status = MemorySemanticStatus {
            enabled,
            state: initial_state,
            model_id: manifest.model_id.clone(),
            download_percent: if installed { Some(100) } else { None },
            indexed_chunks: 0,
            stale_files: 0,
            last_built_at: None,
            vector_build: None,
            ram_bytes: 0,
            error: None,
        };

        let (status_tx, _) = watch::channel(initial_status.clone());
        let (cancel_tx, _) = watch::channel(false);

        let embedder_config = BekkoOnnxConfig {
            model_dir: model_dir.clone(),
            expected_sha256: manifest_onnx_sha256(&manifest),
            enabled,
            model_id: manifest.model_id.clone(),
        };
        Arc::new(Self {
            model_dir,
            manifest,
            source,
            enabled: AtomicBool::new(enabled),
            active_sessions: AtomicUsize::new(0),
            metered_override: Mutex::new(None),
            loaded: AtomicBool::new(false),
            last_used_at: Mutex::new(Instant::now()),
            idle_unload_after,
            download_lock: tokio::sync::Mutex::new(()),
            cancel_tx: Mutex::new(cancel_tx),
            status_tx,
            status_state: Mutex::new(initial_status),
            vector_build_lock: Mutex::new(()),
            backend: Mutex::new(None),
            embedder: Mutex::new(BekkoOnnxEmbedder::unverified(embedder_config, None)),
            search_waiters: AtomicUsize::new(0),
        })
    }

    /// Attaches the ONNX inference backend (`ort` + `tokenizers` session) that turns the verified
    /// Bekko artifacts into embeddings. Without one, [`Self::prewarm`] reports `FallbackFtsOnly`
    /// and search runs the Exact + FTS5 lanes only.
    pub fn set_inference_backend(&self, backend: Arc<dyn BekkoInferenceBackend>) {
        *self.backend.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&backend));
        let config = BekkoOnnxConfig {
            model_dir: self.model_dir.clone(),
            expected_sha256: manifest_onnx_sha256(&self.manifest),
            enabled: self.is_enabled(),
            model_id: self.manifest.model_id.clone(),
        };
        let mut guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
        guard.unload();
        *guard = BekkoOnnxEmbedder::unverified(config, Some(backend));
        drop(guard);
        self.loaded.store(false, Ordering::SeqCst);
    }

    /// Returns `true` when an ONNX inference backend has been attached.
    pub fn has_inference_backend(&self) -> bool {
        self.backend
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    /// Runs `f` with the loaded Bekko embedder when semantic search is enabled and warm, or with
    /// `None` (Exact + FTS5 lanes only) otherwise.
    pub fn with_ready_embedder<R>(&self, f: impl FnOnce(Option<&dyn Embedder>) -> R) -> R {
        if !self.is_vector_ready() {
            return f(None);
        }
        // A vector rebuild calls this once per batch: let a waiting search take the lock between
        // batches instead of queueing behind the whole rebuild.
        let yield_until = std::time::Instant::now() + Duration::from_millis(5);
        while self.search_waiters.load(Ordering::SeqCst) > 0
            && std::time::Instant::now() < yield_until
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        let guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
        self.run_with_embedder(guard, f)
    }

    /// Search's form of [`Self::with_ready_embedder`]: waits at most `wait` for the embedder (a
    /// vector rebuild may hold it for a batch) and runs `f` with `None` (Exact + FTS5 lanes) when
    /// it is still busy. `f` also gets the time spent waiting, so the search can shrink its budget.
    pub fn with_ready_embedder_within<R>(
        &self,
        wait: Duration,
        f: impl FnOnce(Option<&dyn Embedder>, Duration) -> R,
    ) -> R {
        if !self.is_vector_ready() {
            return f(None, Duration::ZERO);
        }
        let started = std::time::Instant::now();
        self.search_waiters.fetch_add(1, Ordering::SeqCst);
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let waiting = Waiting(&self.search_waiters);
        let guard = loop {
            match self.embedder.try_lock() {
                Ok(guard) => break Some(guard),
                Err(std::sync::TryLockError::Poisoned(p)) => break Some(p.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) if started.elapsed() >= wait => {
                    break None;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        };
        drop(waiting);
        let waited = started.elapsed();
        match guard {
            Some(guard) => self.run_with_embedder(guard, |emb| f(emb, waited)),
            None => f(None, waited),
        }
    }

    fn run_with_embedder<R>(
        &self,
        guard: std::sync::MutexGuard<'_, BekkoOnnxEmbedder>,
        f: impl FnOnce(Option<&dyn Embedder>) -> R,
    ) -> R {
        let mut guard = guard;
        self.touch_used();
        let out = if guard.is_ready() {
            f(Some(&*guard as &dyn Embedder))
        } else {
            f(None)
        };
        // Stamp the end of the use too, before the lock is released: an embedding longer than
        // the idle timeout is not idle the moment it finishes.
        self.touch_used();
        // The session went away under a loaded model (an embedding worker crashed or timed out):
        // drop to ReadyUnloaded so the next search rewarms it in the background, and search keeps
        // the Exact + FTS5 lanes meanwhile.
        if self.loaded.load(Ordering::SeqCst) && !guard.is_ready() {
            self.loaded.store(false, Ordering::SeqCst);
            guard.unload();
            drop(guard);
            self.mark_unloaded_status();
        }
        out
    }

    fn mark_unloaded_status(&self) {
        let enabled = self.is_enabled();
        let installed = check_manifest_installed_sync(&self.model_dir, &self.manifest);
        self.update_status(|st| {
            st.ram_bytes = 0;
            st.state = if !enabled {
                MemorySemanticState::Disabled
            } else if installed {
                MemorySemanticState::ReadyUnloaded
            } else {
                MemorySemanticState::NotDownloaded
            };
        });
    }

    /// Moves a failed state (`Error` / `FallbackFtsOnly`) back to `ReadyUnloaded` when the attached
    /// backend says its failure may be retried now ([`BekkoInferenceBackend::can_retry_load`]), so the
    /// next search rewarms the model. Returns `true` when it re-armed. The idle reaper calls it.
    pub fn maybe_rearm_after_backend_failure(&self) -> bool {
        if !self.is_enabled() || self.loaded.load(Ordering::SeqCst) {
            return false;
        }
        if !matches!(
            self.status().state,
            MemorySemanticState::Error | MemorySemanticState::FallbackFtsOnly
        ) {
            return false;
        }
        let backend = self
            .backend
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if !backend.is_some_and(|b| b.can_retry_load()) || !self.is_installed_on_disk() {
            return false;
        }
        self.update_status(|st| {
            st.state = MemorySemanticState::ReadyUnloaded;
            st.error = None;
        });
        true
    }

    /// Returns `<data_dir>/models/bekko-embedding-v1-a8m/<rev>/`.
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    /// Returns the configured model manifest.
    pub fn manifest(&self) -> &BekkoModelManifest {
        &self.manifest
    }

    /// Enables or disables local semantic search. Disabling unloads RAM immediately.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.loaded.store(false, Ordering::SeqCst);
            self.embedder
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .unload();
            self.cancel_download();
            self.update_status(|st| {
                st.enabled = false;
                st.state = MemorySemanticState::Disabled;
                st.ram_bytes = 0;
                st.error = None;
            });
        } else {
            let backend = self
                .backend
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            {
                let mut guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
                if !guard.config().enabled {
                    let config = BekkoOnnxConfig {
                        model_dir: self.model_dir.clone(),
                        expected_sha256: manifest_onnx_sha256(&self.manifest),
                        enabled: true,
                        model_id: self.manifest.model_id.clone(),
                    };
                    *guard = BekkoOnnxEmbedder::unverified(config, backend);
                }
            }
            let installed = check_manifest_installed_sync(&self.model_dir, &self.manifest);
            self.update_status(|st| {
                st.enabled = true;
                st.error = None;
                st.state = if installed {
                    MemorySemanticState::ReadyUnloaded
                } else {
                    MemorySemanticState::NotDownloaded
                };
                if installed {
                    st.download_percent = Some(100);
                }
            });
        }
    }

    /// Returns whether semantic search is currently enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Sets whether the host is currently on a metered network (defers background downloads).
    pub fn set_metered_network(&self, metered: bool) {
        *self
            .metered_override
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(metered);
    }

    /// Returns the explicit metered-network override if set (defaults to `false` without probing OS).
    pub fn is_metered_network(&self) -> bool {
        self.metered_override
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .unwrap_or(false)
    }

    /// Evaluates whether the host is currently on a metered network:
    /// 1. Explicit override from [`Self::set_metered_network`] (used by callers and unit tests).
    /// 2. `GOAT2_METERED_NETWORK` environment override (`1`/`true`/`yes` vs `0`/`false`/`no`).
    /// 3. Live OS network probe (Linux NetworkManager `Metered`, macOS `route` + `ifconfig -v`
    ///    `expensive`/`constrained`/`pdp_ip`, Windows `netsh wlan` Cost), bounded by a 2s timeout.
    pub async fn is_metered_network_live(&self) -> bool {
        if let Some(explicit) = *self
            .metered_override
            .lock()
            .unwrap_or_else(|p| p.into_inner())
        {
            return explicit;
        }
        if let Ok(raw) = std::env::var("GOAT2_METERED_NETWORK") {
            match raw.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => return true,
                "0" | "false" | "no" | "off" => return false,
                _ => {}
            }
        }
        if cfg!(test) {
            return false;
        }
        detect_os_metered_network().await
    }

    /// Records that an engine session became active. Sessions do not keep the model loaded: only
    /// embedding use does (the service rewarms the model on a session start).
    pub fn on_session_started(&self) {
        self.active_sessions.fetch_add(1, Ordering::SeqCst);
        self.touch_used();
    }

    /// Records that an engine session ended. Not an embedding use: the idle countdown keeps running.
    pub fn on_session_ended(&self) {
        let _ = self
            .active_sessions
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                Some(cur.saturating_sub(1))
            });
    }

    /// Current active engine session count (status only; it does not hold the model).
    pub fn active_sessions(&self) -> usize {
        self.active_sessions.load(Ordering::SeqCst)
    }

    /// Updates the last-used monotonic timestamp to now.
    pub fn touch_used(&self) {
        *self.last_used_at.lock().unwrap_or_else(|p| p.into_inner()) = Instant::now();
    }

    /// Returns `true` when semantic search is enabled and the model is loaded warm in memory.
    pub fn is_vector_ready(&self) -> bool {
        self.is_enabled() && self.loaded.load(Ordering::SeqCst)
    }

    /// Returns `true` when every manifest artifact is present on disk with its expected byte size.
    pub fn is_installed_on_disk(&self) -> bool {
        check_manifest_installed_sync(&self.model_dir, &self.manifest)
    }

    /// Transitions status to `Downloading` immediately (if enabled and not already installed on
    /// disk) and broadcasts via `status_tx` before a background download starts fetching bytes.
    pub fn mark_download_starting(&self) -> MemorySemanticStatus {
        if !self.is_enabled() || self.is_installed_on_disk() {
            return self.status();
        }
        self.update_status(|st| {
            st.state = MemorySemanticState::Downloading;
            st.download_percent = st.download_percent.filter(|&p| p < 100).or(Some(0));
            st.error = None;
        })
    }

    /// Resets the cancellation watch channel and returns a fresh receiver so background download
    /// launchers can arm cancellation synchronously before spawning the download task.
    pub fn prepare_cancel_receiver(&self) -> watch::Receiver<bool> {
        self.reset_cancel_channel()
    }

    /// Returns the latest status snapshot.
    pub fn status(&self) -> MemorySemanticStatus {
        self.status_state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Subscribes to live status transitions (download progress, warm/unloaded, errors).
    pub fn watch_status(&self) -> watch::Receiver<MemorySemanticStatus> {
        self.status_tx.subscribe()
    }

    /// Updates indexed chunk and stale file counters surfaced in the status snapshot.
    pub fn update_index_counts(&self, indexed_chunks: u32, stale_files: u32) {
        self.update_status(|st| {
            st.indexed_chunks = indexed_chunks;
            st.stale_files = stale_files;
        });
    }

    pub fn update_vector_build(&self, build: goat2_contracts::MemoryVectorBuildStatus) {
        self.update_status(|st| st.vector_build = Some(build));
    }

    /// Increments the stale-file counter when markdown memory files change on disk without a
    /// matching vector index refresh yet.
    pub fn mark_files_stale(&self, delta: u32) {
        if delta == 0 {
            return;
        }
        self.update_status(|st| {
            st.stale_files = st.stale_files.saturating_add(delta);
        });
    }

    /// Records a committed vector index rebuild, subtracting only the `cleared_stale` count that
    /// was snapshotted before the rebuild started so concurrent writes during embedding stay stale.
    pub fn record_vector_rebuild_complete(&self, indexed_chunks: u32, cleared_stale: u32) {
        self.update_status(|st| {
            st.indexed_chunks = indexed_chunks;
            st.stale_files = st.stale_files.saturating_sub(cleared_stale);
        });
    }

    /// Records an inference/indexing failure without publishing a partial vector index. Search
    /// continues through the exact and FTS5 lanes, and the status states that fallback explicitly.
    pub fn record_semantic_failure(&self, err: &MemoryError) {
        self.loaded.store(false, Ordering::SeqCst);
        self.embedder
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .unload();
        self.update_status(|st| {
            st.state = MemorySemanticState::FallbackFtsOnly;
            st.ram_bytes = 0;
            st.error = Some(format!(
                "semantic indexing unavailable; using Exact+FTS5 fallback: {err}"
            ));
        });
    }

    /// Signals cancellation to any in-flight `download()` call (leaving `.part` intact for resume).
    pub fn cancel_download(&self) {
        let tx = self.cancel_tx.lock().unwrap_or_else(|p| p.into_inner());
        let _ = tx.send(true);
    }

    /// Downloads (or resumes) all manifest artifacts, deferring cleanly if on a metered network.
    pub async fn download(&self) -> Result<MemorySemanticStatus, BekkoDownloadError> {
        let rx = self.reset_cancel_channel();
        self.download_with_cancel(rx, false).await
    }

    /// Downloads (or resumes) all manifest artifacts, bypassing metered-network deferral.
    pub async fn download_forced(&self) -> Result<MemorySemanticStatus, BekkoDownloadError> {
        let rx = self.reset_cancel_channel();
        self.download_with_cancel(rx, true).await
    }

    /// Downloads (or resumes) all manifest artifacts with an explicit cancellation channel.
    pub async fn download_with_cancel(
        &self,
        cancel: watch::Receiver<bool>,
        force_on_metered: bool,
    ) -> Result<MemorySemanticStatus, BekkoDownloadError> {
        let outcome = self.ensure_downloaded(cancel, force_on_metered).await?;
        Ok(outcome.status().clone())
    }

    /// Downloads (or resumes) and verifies every manifest artifact, returning whether all files
    /// were already installed or newly downloaded/resumed.
    pub async fn ensure_downloaded(
        &self,
        mut cancel: watch::Receiver<bool>,
        force_on_metered: bool,
    ) -> Result<BekkoInstallOutcome, BekkoDownloadError> {
        if let Err(err) = self.manifest.validate() {
            self.record_error_status(&err);
            return Err(err);
        }

        if *cancel.borrow() {
            self.mark_download_cancelled();
            return Err(BekkoDownloadError::Cancelled);
        }

        let _guard = tokio::select! {
            biased;
            () = wait_true(&mut cancel) => {
                self.mark_download_cancelled();
                return Err(BekkoDownloadError::Cancelled);
            }
            guard = self.download_lock.lock() => guard,
        };

        // Fast path: check if all artifacts are already installed and SHA-256 verified before
        // checking metered network so an already-installed model never fails on metered links.
        if self.verify_all_installed().await {
            // Write local MIT attribution `NOTICE.txt` beside verified artifacts unless the manifest
            // already manages a custom `NOTICE.txt` entry.
            if !self
                .manifest
                .artifacts
                .iter()
                .any(|a| a.filename == "NOTICE.txt")
            {
                write_local_notice_file(&self.model_dir).await?;
            }

            let status = self.mark_download_complete();
            return Ok(BekkoInstallOutcome::AlreadyInstalled {
                model_dir: self.model_dir.clone(),
                status,
            });
        }

        if !force_on_metered && self.is_metered_network_live().await {
            self.update_status(|st| {
                if st.enabled {
                    st.state = MemorySemanticState::FallbackFtsOnly;
                    st.error = Some(BekkoDownloadError::MeteredNetworkDeferred.to_string());
                }
            });
            return Err(BekkoDownloadError::MeteredNetworkDeferred);
        }

        if let Err(err) = tokio::fs::create_dir_all(&self.model_dir).await {
            let dl_err = BekkoDownloadError::Io(err);
            self.record_error_status(&dl_err);
            return Err(dl_err);
        }
        if let Err(err) = reject_if_symlink(&self.model_dir).await {
            self.record_error_status(&err);
            return Err(err);
        }

        let total_manifest_bytes = self.manifest.total_bytes().max(1);
        let mut completed_prefix_bytes: u64 = 0;
        let mut total_resumed_bytes: u64 = 0;
        let mut downloaded_any = false;

        self.update_status(|st| {
            st.state = MemorySemanticState::Downloading;
            st.download_percent = Some(0);
            st.error = None;
        });

        for spec in &self.manifest.artifacts {
            let outcome = self
                .download_single_artifact(
                    spec,
                    completed_prefix_bytes,
                    total_manifest_bytes,
                    &mut cancel,
                )
                .await;

            match outcome {
                Ok(ArtifactResult::AlreadyInstalled) => {
                    completed_prefix_bytes = completed_prefix_bytes.saturating_add(spec.size_bytes);
                    self.set_download_progress(completed_prefix_bytes, total_manifest_bytes);
                }
                Ok(ArtifactResult::Downloaded { resumed_from_bytes }) => {
                    downloaded_any = true;
                    total_resumed_bytes = total_resumed_bytes.saturating_add(resumed_from_bytes);
                    completed_prefix_bytes = completed_prefix_bytes.saturating_add(spec.size_bytes);
                    self.set_download_progress(completed_prefix_bytes, total_manifest_bytes);
                }
                Err(BekkoDownloadError::Cancelled) => {
                    self.mark_download_cancelled();
                    return Err(BekkoDownloadError::Cancelled);
                }
                Err(err) => {
                    self.record_error_status(&err);
                    return Err(err);
                }
            }
        }

        // Write local MIT attribution `NOTICE.txt` beside verified artifacts unless the manifest
        // already manages a custom `NOTICE.txt` entry.
        if !self
            .manifest
            .artifacts
            .iter()
            .any(|a| a.filename == "NOTICE.txt")
        {
            write_local_notice_file(&self.model_dir).await?;
        }

        let status = self.mark_download_complete();
        if downloaded_any {
            Ok(BekkoInstallOutcome::Downloaded {
                model_dir: self.model_dir.clone(),
                resumed_from_bytes: total_resumed_bytes,
                status,
            })
        } else {
            Ok(BekkoInstallOutcome::AlreadyInstalled {
                model_dir: self.model_dir.clone(),
                status,
            })
        }
    }

    /// Marks the model warm in memory if all artifacts are already installed on disk.
    ///
    /// Never blocks on network downloads: if the model is not installed yet, transitions to
    /// `FallbackFtsOnly` (or preserves `Downloading`).
    pub fn prewarm(&self) -> MemorySemanticStatus {
        if !self.is_enabled() {
            return self.status();
        }
        self.touch_used();
        if check_manifest_installed_sync(&self.model_dir, &self.manifest) {
            let loaded = {
                let mut guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
                match guard.prewarm() {
                    Ok(()) => Ok(guard.status_snapshot(0, 0).ram_bytes),
                    Err(err) => Err((guard.semantic_state(), err.to_string())),
                }
            };
            // Parsing tokenizer.json peaks near 400 MB and glibc keeps that heap after the parse.
            goat2_host_kit::heap::release_free_heap();
            return match loaded {
                Ok(ram_bytes) => {
                    self.loaded.store(true, Ordering::SeqCst);
                    self.update_status(|st| {
                        st.state = MemorySemanticState::ReadyWarm;
                        st.download_percent = Some(100);
                        st.ram_bytes = if ram_bytes > 0 {
                            ram_bytes
                        } else {
                            BEKKO_ESTIMATED_RAM_BYTES
                        };
                        st.error = None;
                    })
                }
                Err((embedder_state, err)) => {
                    self.loaded.store(false, Ordering::SeqCst);
                    let next_state = if self.has_inference_backend()
                        && embedder_state == MemorySemanticState::Error
                    {
                        MemorySemanticState::Error
                    } else {
                        MemorySemanticState::FallbackFtsOnly
                    };
                    self.update_status(|st| {
                        st.state = next_state;
                        st.download_percent = Some(100);
                        st.ram_bytes = 0;
                        st.error = Some(err);
                    })
                }
            };
        }

        self.loaded.store(false, Ordering::SeqCst);
        self.update_status(|st| {
            st.ram_bytes = 0;
            if st.state != MemorySemanticState::Downloading {
                st.state = MemorySemanticState::FallbackFtsOnly;
            }
        })
    }

    /// Unloads the model from memory (`ReadyUnloaded`, `ram_bytes = 0`).
    pub fn unload(&self) -> MemorySemanticStatus {
        self.loaded.store(false, Ordering::SeqCst);
        self.embedder
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .unload();
        goat2_host_kit::heap::release_free_heap();
        let enabled = self.is_enabled();
        let installed = check_manifest_installed_sync(&self.model_dir, &self.manifest);
        self.update_status(|st| {
            st.ram_bytes = 0;
            st.state = if !enabled {
                MemorySemanticState::Disabled
            } else if installed {
                MemorySemanticState::ReadyUnloaded
            } else {
                MemorySemanticState::NotDownloaded
            };
        })
    }

    /// Unloads the model ONLY when loaded and `idle_unload_after` has elapsed since the last
    /// embedding use, active engine sessions or not. Returns `true` if the model was unloaded.
    pub fn maybe_unload_if_idle(&self) -> bool {
        if !self.loaded.load(Ordering::SeqCst) {
            return false;
        }
        let elapsed = self
            .last_used_at
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .elapsed();
        if elapsed < self.idle_unload_after {
            return false;
        }
        let _ = self.unload();
        true
    }

    /// Non-blocking variant of [`Self::maybe_unload_if_idle`] used by the async idle reaper task:
    /// if the embedder lock is currently contended (e.g. a vector rebuild is in progress), skips
    /// unloading immediately instead of stalling a Tokio worker thread.
    pub fn maybe_unload_if_idle_nonblocking(&self) -> bool {
        if !self.loaded.load(Ordering::SeqCst) {
            return false;
        }
        let elapsed = self
            .last_used_at
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .elapsed();
        if elapsed < self.idle_unload_after {
            return false;
        }
        let Ok(mut guard) = self.embedder.try_lock() else {
            return false;
        };
        // An embedding may have run and finished between the check above and the lock.
        let elapsed = self
            .last_used_at
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .elapsed();
        if elapsed < self.idle_unload_after {
            return false;
        }
        self.loaded.store(false, Ordering::SeqCst);
        guard.unload();
        drop(guard);
        goat2_host_kit::heap::release_free_heap();
        let enabled = self.is_enabled();
        let installed = check_manifest_installed_sync(&self.model_dir, &self.manifest);
        self.update_status(|st| {
            st.ram_bytes = 0;
            st.state = if !enabled {
                MemorySemanticState::Disabled
            } else if installed {
                MemorySemanticState::ReadyUnloaded
            } else {
                MemorySemanticState::NotDownloaded
            };
        });
        true
    }

    /// Spawns a weak-referenced periodic task that calls [`Self::maybe_unload_if_idle_nonblocking`].
    /// Stops automatically when the owning [`Arc<BekkoModelManager>`] is dropped.
    pub fn start_idle_reaper(
        self: &Arc<Self>,
        check_interval: Duration,
    ) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        let interval = check_interval.max(Duration::from_millis(5));
        let first_tick = Instant::now() + interval;
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval_at(first_tick, interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let Some(mgr) = weak.upgrade() else {
                    break;
                };
                mgr.maybe_unload_if_idle_nonblocking();
                mgr.maybe_rearm_after_backend_failure();
            }
        })
    }

    /// Validated final path for an artifact under `<model_dir>/<filename>`.
    pub fn artifact_final_path(
        &self,
        spec: &BekkoArtifactSpec,
    ) -> Result<PathBuf, BekkoDownloadError> {
        spec.validate()?;
        Ok(self.model_dir.join(&spec.filename))
    }

    /// Validated staging `.part` path scoped by the first 12 hex chars of the expected SHA-256.
    pub fn artifact_part_path(
        &self,
        spec: &BekkoArtifactSpec,
    ) -> Result<PathBuf, BekkoDownloadError> {
        spec.validate()?;
        let sha12 = &spec.sha256[..12];
        Ok(self
            .model_dir
            .join(format!("{}.{sha12}.part", spec.filename)))
    }

    // -----------------------------------------------------------------------
    // Internal download & status helpers
    // -----------------------------------------------------------------------

    fn reset_cancel_channel(&self) -> watch::Receiver<bool> {
        let mut guard = self.cancel_tx.lock().unwrap_or_else(|p| p.into_inner());
        let (tx, rx) = watch::channel(false);
        *guard = tx;
        rx
    }

    async fn verify_all_installed(&self) -> bool {
        if self.manifest.validate().is_err() {
            return false;
        }
        for spec in &self.manifest.artifacts {
            let Ok(final_path) = self.artifact_final_path(spec) else {
                return false;
            };
            if verify_file_sha256(&final_path, &spec.filename, spec.size_bytes, &spec.sha256)
                .await
                .is_err()
            {
                return false;
            }
        }
        true
    }

    async fn download_single_artifact(
        &self,
        spec: &BekkoArtifactSpec,
        completed_prefix_bytes: u64,
        total_manifest_bytes: u64,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<ArtifactResult, BekkoDownloadError> {
        spec.validate()?;
        if *cancel.borrow() {
            return Err(BekkoDownloadError::Cancelled);
        }

        let final_path = self.artifact_final_path(spec)?;
        let part_path = self.artifact_part_path(spec)?;
        reject_if_symlink(&final_path).await?;
        reject_if_symlink(&part_path).await?;

        if tokio::fs::try_exists(&final_path).await?
            && verify_file_sha256(&final_path, &spec.filename, spec.size_bytes, &spec.sha256)
                .await
                .is_ok()
        {
            return Ok(ArtifactResult::AlreadyInstalled);
        }

        let mut range_start: u64 = 0;
        if let Ok(meta) = tokio::fs::symlink_metadata(&part_path).await {
            if meta.file_type().is_symlink() {
                return Err(BekkoDownloadError::InvalidManifest(
                    "symlink path is not allowed".to_owned(),
                ));
            }
            let existing_len = meta.len();
            if existing_len == spec.size_bytes {
                match verify_file_sha256(&part_path, &spec.filename, spec.size_bytes, &spec.sha256)
                    .await
                {
                    Ok(_) => {
                        atomic_promote(&part_path, &final_path).await?;
                        return Ok(ArtifactResult::Downloaded {
                            resumed_from_bytes: existing_len,
                        });
                    }
                    Err(_) => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                    }
                }
            } else if existing_len > 0 && existing_len < spec.size_bytes {
                range_start = existing_len;
            } else {
                let _ = tokio::fs::remove_file(&part_path).await;
            }
        }

        self.set_download_progress(
            completed_prefix_bytes.saturating_add(range_start),
            total_manifest_bytes,
        );

        let mut stream = tokio::select! {
            biased;
            () = wait_true(cancel) => {
                return Err(BekkoDownloadError::Cancelled);
            }
            opened = self.source.open(&spec.url, range_start) => opened?,
        };

        reject_if_symlink(&part_path).await?;
        let (mut file, resumed_from_bytes, mut written_bytes) = if stream.start_offset == 0 {
            let file = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part_path)
                .await?;
            (file, 0u64, 0u64)
        } else if stream.start_offset == range_start {
            let file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&part_path)
                .await?;
            (file, range_start, range_start)
        } else {
            return Err(BekkoDownloadError::OfflineOrNetwork(format!(
                "unexpected stream start offset {} (requested {})",
                stream.start_offset, range_start
            )));
        };

        let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
        loop {
            let read_res = tokio::select! {
                biased;
                () = wait_true(cancel) => {
                    let _ = file.flush().await;
                    return Err(BekkoDownloadError::Cancelled);
                }
                n = stream.reader.read(&mut buf) => n,
            };

            let n = match read_res {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => {
                    // Flush bytes already written so the next call resumes cleanly from `.part`.
                    let _ = file.flush().await;
                    return Err(classify_stream_io_error(err));
                }
            };

            written_bytes = written_bytes.saturating_add(n as u64);
            if written_bytes > spec.size_bytes {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return Err(BekkoDownloadError::SizeMismatch {
                    filename: spec.filename.clone(),
                    expected: spec.size_bytes,
                    actual: written_bytes,
                });
            }

            file.write_all(&buf[..n]).await?;
            self.set_download_progress(
                completed_prefix_bytes.saturating_add(written_bytes),
                total_manifest_bytes,
            );
        }

        file.flush().await?;
        file.sync_all().await?;
        drop(file);

        if written_bytes != spec.size_bytes {
            // Preserve `.part` when the stream ended early so retry resumes from `written_bytes`.
            return Err(BekkoDownloadError::SizeMismatch {
                filename: spec.filename.clone(),
                expected: spec.size_bytes,
                actual: written_bytes,
            });
        }

        if let Err(err) =
            verify_file_sha256(&part_path, &spec.filename, spec.size_bytes, &spec.sha256).await
        {
            // Corrupted payload: delete `.part` immediately and never promote.
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(err);
        }

        atomic_promote(&part_path, &final_path).await?;
        Ok(ArtifactResult::Downloaded { resumed_from_bytes })
    }

    fn set_download_progress(&self, downloaded: u64, total: u64) {
        let pct = ((downloaded.saturating_mul(100)) / total.max(1)).min(100) as u8;
        let mut guard = self.status_state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.download_percent != Some(pct) || guard.state != MemorySemanticState::Downloading {
            guard.state = MemorySemanticState::Downloading;
            guard.download_percent = Some(pct);
            let snapshot = guard.clone();
            drop(guard);
            let _ = self.status_tx.send(snapshot);
        }
    }

    fn mark_download_complete(&self) -> MemorySemanticStatus {
        let loaded = self.loaded.load(Ordering::SeqCst);
        let enabled = self.is_enabled();
        self.update_status(|st| {
            st.download_percent = Some(100);
            st.error = None;
            st.state = if !enabled {
                MemorySemanticState::Disabled
            } else if loaded {
                MemorySemanticState::ReadyWarm
            } else {
                MemorySemanticState::ReadyUnloaded
            };
        })
    }

    fn mark_download_cancelled(&self) {
        let installed = check_manifest_installed_sync(&self.model_dir, &self.manifest);
        let loaded = self.loaded.load(Ordering::SeqCst);
        self.update_status(|st| {
            st.state = if !st.enabled {
                MemorySemanticState::Disabled
            } else if installed {
                if loaded {
                    MemorySemanticState::ReadyWarm
                } else {
                    MemorySemanticState::ReadyUnloaded
                }
            } else {
                MemorySemanticState::FallbackFtsOnly
            };
            st.error = None;
        });
    }

    fn record_error_status(&self, err: &BekkoDownloadError) {
        self.update_status(|st| {
            st.state = MemorySemanticState::Error;
            st.error = Some(err.to_string());
        });
    }

    fn update_status<F>(&self, f: F) -> MemorySemanticStatus
    where
        F: FnOnce(&mut MemorySemanticStatus),
    {
        let mut guard = self.status_state.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut guard);
        let snapshot = guard.clone();
        drop(guard);
        let _ = self.status_tx.send(snapshot.clone());
        snapshot
    }
}

enum ArtifactResult {
    AlreadyInstalled,
    Downloaded { resumed_from_bytes: u64 },
}

/// Computes lowercase hex SHA-256 of an in-memory byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_hex_lower(&digest)
}

/// Computes and verifies exact byte size and constant-time SHA-256 of a file on disk.
pub async fn verify_file_sha256(
    path: &Path,
    filename: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<String, BekkoDownloadError> {
    validate_sha256_hex(expected_sha256)?;
    reject_if_symlink(path).await?;
    let meta = tokio::fs::metadata(path).await?;
    if meta.len() != expected_size {
        return Err(BekkoDownloadError::SizeMismatch {
            filename: filename.to_owned(),
            expected: expected_size,
            actual: meta.len(),
        });
    }

    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_BUFFER_BYTES];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        hasher.update(&buf[..n]);
    }
    if total != expected_size {
        return Err(BekkoDownloadError::SizeMismatch {
            filename: filename.to_owned(),
            expected: expected_size,
            actual: total,
        });
    }

    let actual_hex = encode_hex_lower(&hasher.finalize());
    if !constant_time_eq(actual_hex.as_bytes(), expected_sha256.as_bytes()) {
        return Err(BekkoDownloadError::ChecksumMismatch {
            filename: filename.to_owned(),
            expected: expected_sha256.to_owned(),
            actual: actual_hex,
        });
    }
    Ok(actual_hex)
}

// ---------------------------------------------------------------------------
// Internal validation, I/O & error classification helpers
// ---------------------------------------------------------------------------

fn manifest_onnx_sha256(manifest: &BekkoModelManifest) -> Option<String> {
    manifest
        .artifacts
        .iter()
        .find(|a| a.filename == "model_quantized.onnx")
        .or_else(|| {
            manifest
                .artifacts
                .iter()
                .find(|a| a.filename == "model.onnx")
        })
        .or_else(|| {
            manifest
                .artifacts
                .iter()
                .find(|a| a.filename.ends_with(".onnx"))
        })
        .map(|a| a.sha256.clone())
}

const OS_METERED_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs one OS metered-network probe and returns its stdout, or None when it cannot start, fails, exits
/// unsuccessfully or outlives [OS_METERED_PROBE_TIMEOUT] (then kill_on_drop kills it). It is spawned under
/// the host's spawn lock (goat2_engine_api::spawn_guard): its stdio pipes are made there, so no child
/// spawned meanwhile inherits them. stdout and stderr are piped, as tokio's `output()` set them.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
async fn run_metered_probe(cmd: &mut tokio::process::Command) -> Option<String> {
    finish_metered_probe(spawn_metered_probe(cmd)?).await
}

/// Spawns a metered-network probe under the spawn lock with the stdio `run_metered_probe` describes and
/// kill_on_drop; None when it cannot start.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn spawn_metered_probe(cmd: &mut tokio::process::Command) -> Option<tokio::process::Child> {
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()
}

/// Collects a spawned probe's stdout within [OS_METERED_PROBE_TIMEOUT]; None on a wait error, a timeout
/// (the dropped child is killed) or an unsuccessful exit.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
async fn finish_metered_probe(child: tokio::process::Child) -> Option<String> {
    let out = tokio::time::timeout(OS_METERED_PROBE_TIMEOUT, child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Best-effort OS metered-network probe (bounded to 2s, fails open to `false` when the OS probe
/// utility is unavailable so downloads still work in minimal containers).
async fn detect_os_metered_network() -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut cmd = tokio::process::Command::new("busctl");
        cmd.args([
            "get-property",
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
            "Metered",
        ]);
        let Some(stdout) = run_metered_probe(&mut cmd).await else {
            return false;
        };
        parse_linux_nm_metered_output(&stdout)
    }

    #[cfg(target_os = "macos")]
    {
        let mut route_cmd = tokio::process::Command::new("route");
        route_cmd.args(["-n", "get", "default"]);
        let Some(route_text) = run_metered_probe(&mut route_cmd).await else {
            return false;
        };
        let Some(iface) = parse_macos_default_interface(&route_text) else {
            return false;
        };
        if iface.starts_with("pdp_ip") {
            return true;
        }
        let mut if_cmd = tokio::process::Command::new("ifconfig");
        if_cmd.args(["-v", &iface]);
        let Some(if_text) = run_metered_probe(&mut if_cmd).await else {
            return false;
        };
        parse_macos_ifconfig_metered(&if_text)
    }

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut if_cmd = tokio::process::Command::new("netsh");
        if_cmd
            .args(["wlan", "show", "interfaces"])
            .creation_flags(CREATE_NO_WINDOW);
        let Some(if_text) = run_metered_probe(&mut if_cmd).await else {
            return false;
        };
        let Some(profile) = parse_windows_wlan_profile(&if_text) else {
            return false;
        };
        let mut prof_cmd = tokio::process::Command::new("netsh");
        prof_cmd
            .args(["wlan", "show", "profile", &format!("name={profile}")])
            .creation_flags(CREATE_NO_WINDOW);
        let Some(prof_text) = run_metered_probe(&mut prof_cmd).await else {
            return false;
        };
        parse_windows_netsh_metered(&prof_text)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Parses `busctl get-property ... Metered` output (`u 1` = YES, `u 3` = GUESS_YES).
#[cfg(any(target_os = "linux", test))]
fn parse_linux_nm_metered_output(stdout: &str) -> bool {
    let mut parts = stdout.split_whitespace();
    if parts.next() != Some("u") {
        return false;
    }
    matches!(parts.next(), Some("1" | "3"))
}

/// Parses `route -n get default` output on macOS to extract the default route interface name.
#[cfg(any(target_os = "macos", test))]
fn parse_macos_default_interface(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("interface:") {
            let iface = rest.trim();
            if !iface.is_empty()
                && iface.len() <= 32
                && iface
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            {
                return Some(iface.to_owned());
            }
        }
    }
    None
}

/// Parses `ifconfig -v <iface>` output on macOS for kernel `expensive`/`constrained`/Cellular flags.
#[cfg(any(target_os = "macos", test))]
fn parse_macos_ifconfig_metered(stdout: &str) -> bool {
    for line in stdout.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("type: cellular") {
            return true;
        }
        if lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|tok| matches!(tok, "expensive" | "constrained"))
        {
            return true;
        }
    }
    false
}

/// Extracts the active WLAN profile name from `netsh wlan show interfaces`.
#[cfg(any(target_os = "windows", test))]
fn parse_windows_wlan_profile(stdout: &str) -> Option<String> {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once(':')
            && key.trim().eq_ignore_ascii_case("Profile")
        {
            let name = val.trim();
            if !name.is_empty() && !name.contains(['\r', '\n']) {
                return Some(name.to_owned());
            }
        }
    }
    None
}

/// Parses `netsh wlan show profile name=<profile>` for metered Cost (`Fixed` or `Variable`).
#[cfg(any(target_os = "windows", test))]
fn parse_windows_netsh_metered(stdout: &str) -> bool {
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once(':')
            && key.trim().eq_ignore_ascii_case("Cost")
        {
            let cost = val.trim().to_ascii_lowercase();
            return matches!(cost.as_str(), "fixed" | "variable");
        }
    }
    false
}

fn check_manifest_installed_sync(model_dir: &Path, manifest: &BekkoModelManifest) -> bool {
    if manifest.validate().is_err() {
        return false;
    }
    for spec in &manifest.artifacts {
        let path = model_dir.join(&spec.filename);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != spec.size_bytes {
            return false;
        }
    }
    true
}

async fn wait_true(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|stopped| *stopped).await;
}

async fn reject_if_symlink(path: &Path) -> Result<(), BekkoDownloadError> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(BekkoDownloadError::InvalidManifest(
                    "symlink path is not allowed".to_owned(),
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(BekkoDownloadError::Io(err)),
    }
}

async fn atomic_promote(part_path: &Path, final_path: &Path) -> Result<(), BekkoDownloadError> {
    reject_if_symlink(part_path).await?;
    reject_if_symlink(final_path).await?;
    tokio::fs::rename(part_path, final_path).await?;
    #[cfg(unix)]
    if let Some(parent) = final_path.parent() {
        let parent_owned = parent.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(dir) = std::fs::File::open(&parent_owned) {
                let _ = dir.sync_all();
            }
        })
        .await;
    }
    Ok(())
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn validate_safe_token(value: &str, field: &str, max_len: usize) -> Result<(), BekkoDownloadError> {
    if value.is_empty() || value.len() > max_len {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "{field} must be 1..={max_len} characters"
        )));
    }
    if value == "."
        || value == ".."
        || value.contains("..")
        || value.contains('/')
        || value.contains('\\')
    {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "{field} contains disallowed path segments"
        )));
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "{field} must contain only ASCII [A-Za-z0-9._-]"
        )));
    }
    Ok(())
}

fn validate_safe_filename(filename: &str) -> Result<(), BekkoDownloadError> {
    validate_safe_token(filename, "filename", 255)?;
    if filename.starts_with('.') || filename.ends_with(".part") {
        return Err(BekkoDownloadError::InvalidManifest(
            "filename must not start with '.' or end with '.part'".to_owned(),
        ));
    }
    Ok(())
}

fn validate_sha256_hex(sha256: &str) -> Result<(), BekkoDownloadError> {
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(BekkoDownloadError::InvalidManifest(
            "sha256 must be 64 lowercase hexadecimal characters".to_owned(),
        ));
    }
    if constant_time_eq(sha256.as_bytes(), EMPTY_INPUT_SHA256.as_bytes()) {
        return Err(BekkoDownloadError::InvalidManifest(
            "sha256 must not be the empty-input placeholder digest".to_owned(),
        ));
    }
    Ok(())
}

async fn write_local_notice_file(model_dir: &Path) -> Result<(), BekkoDownloadError> {
    let notice_path = model_dir.join("NOTICE.txt");
    reject_if_symlink(&notice_path).await?;
    let tmp_path = model_dir.join(format!(".NOTICE.{}.tmp", uuid::Uuid::new_v4().simple()));
    reject_if_symlink(&tmp_path).await?;
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp_path)
        .await?;
    file.write_all(BEKKO_NOTICE_TEXT.as_bytes()).await?;
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    if let Err(err) = atomic_promote(&tmp_path, &notice_path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }
    Ok(())
}

fn validate_https_url(raw: &str) -> Result<(), BekkoDownloadError> {
    let parsed = url::Url::parse(raw)
        .map_err(|err| BekkoDownloadError::InvalidManifest(format!("invalid url: {err}")))?;
    if parsed.scheme() != "https" {
        return Err(BekkoDownloadError::InvalidManifest(format!(
            "download URL must use https scheme (got `{}`)",
            parsed.scheme()
        )));
    }
    if parsed.host_str().is_none() {
        return Err(BekkoDownloadError::InvalidManifest(
            "download URL must include a host".to_owned(),
        ));
    }
    Ok(())
}

fn parse_content_range_total(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let raw = headers.get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?;
    let (_, total_str) = raw.rsplit_once('/')?;
    total_str.trim().parse::<u64>().ok()
}

fn classify_reqwest_error(err: reqwest::Error) -> BekkoDownloadError {
    if let Some(status) = err.status() {
        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return BekkoDownloadError::ProxyError(err.to_string());
        }
        return BekkoDownloadError::HttpStatus {
            status: status.as_u16(),
            url: err
                .url()
                .map(|u| u.to_string())
                .unwrap_or_else(|| "<unknown>".to_owned()),
        };
    }

    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("proxy") || lower.contains("tunnel") || lower.contains("407") {
        return BekkoDownloadError::ProxyError(msg);
    }

    BekkoDownloadError::OfflineOrNetwork(msg)
}

fn classify_stream_io_error(err: std::io::Error) -> BekkoDownloadError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("proxy") || lower.contains("407") {
        BekkoDownloadError::ProxyError(msg)
    } else {
        BekkoDownloadError::OfflineOrNetwork(msg)
    }
}

#[cfg(test)]
mod tests;
