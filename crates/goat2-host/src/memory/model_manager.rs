//! Local semantic embedding model manager for `hotchpotch/bekko-embedding-v1-a8m` (MIT, ONNX int8).
//!
//! Modeled on [`crate::speech::models`]:
//! - Strict manifest validation (path traversal refusal, HTTPS-only URLs, 64-char hex SHA-256,
//!   non-zero sizes, unique filenames).
//! - Per-artifact resumable `.part` downloads over HTTP `Range`, constant-time SHA-256
//!   verification, symlink rejection, and atomic `sync_all` + rename promotion.
//! - Live status broadcasting (`watch::Receiver<MemorySemanticStatus>`) with aggregate progress
//!   across all manifest artifacts, proxy/offline error classification, metered-network deferral,
//!   and 10-minute idle auto-unload that never unloads while any session is active.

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

/// Manages download, SHA-256 verification, prewarm, status broadcasting, and 10-minute idle
/// auto-unload for `hotchpotch/bekko-embedding-v1-a8m`.
pub struct BekkoModelManager {
    model_dir: PathBuf,
    manifest: BekkoModelManifest,
    source: Arc<dyn BekkoByteSource>,
    enabled: AtomicBool,
    active_sessions: AtomicUsize,
    metered_network: AtomicBool,
    loaded: AtomicBool,
    last_used_at: Mutex<Instant>,
    idle_unload_after: Duration,
    download_lock: tokio::sync::Mutex<()>,
    cancel_tx: Mutex<watch::Sender<bool>>,
    status_tx: watch::Sender<MemorySemanticStatus>,
    status_state: Mutex<MemorySemanticStatus>,
    /// M1 ONNX embedder over `model_dir`; it only reaches `ReadyWarm` once an inference backend
    /// is attached with [`Self::set_inference_backend`] and loads the verified artifacts.
    embedder: Mutex<BekkoOnnxEmbedder>,
}

impl BekkoModelManager {
    /// Creates a new model manager using the default Bekko `a8m` manifest, `reqwest` byte source,
    /// and 10-minute idle auto-unload timeout.
    pub fn new(data_dir: PathBuf, enabled: bool) -> Arc<Self> {
        let manifest = BekkoModelManifest::default_manifest();
        let source: Arc<dyn BekkoByteSource> = match ReqwestBekkoByteSource::new() {
            Ok(src) => Arc::new(src),
            Err(_) => Arc::new(ReqwestBekkoByteSource::with_client(reqwest::Client::new())),
        };
        Self::with_manifest_and_source(
            data_dir,
            enabled,
            manifest,
            source,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        )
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
            ram_bytes: 0,
            error: None,
        };

        let (status_tx, _) = watch::channel(initial_status.clone());
        let (cancel_tx, _) = watch::channel(false);

        let model_dir_for_embedder = model_dir.clone();
        Arc::new(Self {
            model_dir,
            manifest,
            source,
            enabled: AtomicBool::new(enabled),
            active_sessions: AtomicUsize::new(0),
            metered_network: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            last_used_at: Mutex::new(Instant::now()),
            idle_unload_after,
            download_lock: tokio::sync::Mutex::new(()),
            cancel_tx: Mutex::new(cancel_tx),
            status_tx,
            status_state: Mutex::new(initial_status),
            embedder: Mutex::new(BekkoOnnxEmbedder::new(BekkoOnnxConfig::new(
                model_dir_for_embedder,
            ))),
        })
    }

    /// Attaches the ONNX inference backend (`ort` + `tokenizers` session) that turns the verified
    /// Bekko artifacts into embeddings. Without one, [`Self::prewarm`] reports `FallbackFtsOnly`
    /// and search runs the Exact + FTS5 lanes only.
    pub fn set_inference_backend(&self, backend: Arc<dyn BekkoInferenceBackend>) {
        let mut guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
        guard.unload();
        *guard =
            BekkoOnnxEmbedder::with_backend(BekkoOnnxConfig::new(self.model_dir.clone()), backend);
        drop(guard);
        self.loaded.store(false, Ordering::SeqCst);
    }

    /// Runs `f` with the loaded Bekko embedder when semantic search is enabled and warm, or with
    /// `None` (Exact + FTS5 lanes only) otherwise.
    pub fn with_ready_embedder<R>(&self, f: impl FnOnce(Option<&dyn Embedder>) -> R) -> R {
        if !self.is_vector_ready() {
            return f(None);
        }
        self.touch_used();
        let guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_ready() {
            f(Some(&*guard as &dyn Embedder))
        } else {
            f(None)
        }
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
        self.metered_network.store(metered, Ordering::SeqCst);
    }

    /// Returns whether metered-network deferral is active.
    pub fn is_metered_network(&self) -> bool {
        self.metered_network.load(Ordering::SeqCst)
    }

    /// Records that an engine session became active, preventing idle unload while active.
    pub fn on_session_started(&self) {
        self.active_sessions.fetch_add(1, Ordering::SeqCst);
        self.touch_used();
    }

    /// Records that an engine session ended; starts the idle countdown once count reaches 0.
    pub fn on_session_ended(&self) {
        let _ = self
            .active_sessions
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                Some(cur.saturating_sub(1))
            });
        self.touch_used();
    }

    /// Current active session count preventing idle unload.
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
            return Err(BekkoDownloadError::Cancelled);
        }

        let _guard = tokio::select! {
            biased;
            () = wait_true(&mut cancel) => {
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

        if self.is_metered_network() && !force_on_metered {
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
                    self.update_status(|st| {
                        st.state = if st.enabled {
                            MemorySemanticState::FallbackFtsOnly
                        } else {
                            MemorySemanticState::Disabled
                        };
                        st.error = None;
                    });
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
                guard.refresh_status();
                guard
                    .prewarm()
                    .map(|()| guard.status_snapshot(0, 0).ram_bytes)
                    .map_err(|err| err.to_string())
            };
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
                Err(err) => {
                    self.loaded.store(false, Ordering::SeqCst);
                    self.update_status(|st| {
                        st.state = MemorySemanticState::FallbackFtsOnly;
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

    /// Unloads the model ONLY when loaded, `active_sessions == 0`, and `idle_unload_after` has
    /// elapsed since the last use. Returns `true` if the model was unloaded.
    pub fn maybe_unload_if_idle(&self) -> bool {
        if !self.loaded.load(Ordering::SeqCst) {
            return false;
        }
        if self.active_sessions.load(Ordering::SeqCst) > 0 {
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

    /// Spawns a weak-referenced periodic task that calls [`Self::maybe_unload_if_idle`].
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
                mgr.maybe_unload_if_idle();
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
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    use tempfile::tempdir;

    use super::*;

    struct MockArtifactData {
        bytes: Vec<u8>,
        /// If set on the first open call, truncate stream after this many bytes to simulate a drop.
        fail_after_first_open: Option<usize>,
    }

    struct MockByteSource {
        files: HashMap<String, MockArtifactData>,
        open_calls: AtomicUsize,
        requested_ranges: Mutex<Vec<(String, u64)>>,
        forced_error: Mutex<Option<fn() -> BekkoDownloadError>>,
    }

    impl MockByteSource {
        fn new(files: HashMap<String, MockArtifactData>) -> Self {
            Self {
                files,
                open_calls: AtomicUsize::new(0),
                requested_ranges: Mutex::new(Vec::new()),
                forced_error: Mutex::new(None),
            }
        }

        fn failing(err_fn: fn() -> BekkoDownloadError) -> Self {
            Self {
                files: HashMap::new(),
                open_calls: AtomicUsize::new(0),
                requested_ranges: Mutex::new(Vec::new()),
                forced_error: Mutex::new(Some(err_fn)),
            }
        }

        fn calls(&self) -> usize {
            self.open_calls.load(AtomicOrdering::SeqCst)
        }

        fn ranges(&self) -> Vec<(String, u64)> {
            self.requested_ranges
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        }
    }

    #[async_trait]
    impl BekkoByteSource for MockByteSource {
        async fn open(
            &self,
            url: &str,
            range_start: u64,
        ) -> Result<BekkoByteStream, BekkoDownloadError> {
            let call_num = self.open_calls.fetch_add(1, AtomicOrdering::SeqCst);
            self.requested_ranges
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((url.to_owned(), range_start));

            if let Some(err_fn) = *self.forced_error.lock().unwrap_or_else(|p| p.into_inner()) {
                return Err(err_fn());
            }

            let Some(data) = self.files.get(url) else {
                return Err(BekkoDownloadError::HttpStatus {
                    status: 404,
                    url: url.to_owned(),
                });
            };

            let start = (range_start as usize).min(data.bytes.len());
            let slice = if call_num == 0
                && let Some(limit) = data.fail_after_first_open
            {
                let end = (start + limit).min(data.bytes.len());
                data.bytes[start..end].to_vec()
            } else {
                data.bytes[start..].to_vec()
            };

            Ok(BekkoByteStream {
                start_offset: start as u64,
                total_bytes: Some(data.bytes.len() as u64),
                reader: Box::pin(std::io::Cursor::new(slice)),
            })
        }
    }

    /// Deterministic in-process stand-in for the `ort` session: loads instantly and reports the
    /// estimated Bekko RAM footprint.
    #[derive(Default)]
    struct FakeInferenceBackend {
        loaded: AtomicBool,
    }

    impl BekkoInferenceBackend for FakeInferenceBackend {
        fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, goat2_memory::MemoryError> {
            self.loaded.store(true, AtomicOrdering::SeqCst);
            Ok(BEKKO_ESTIMATED_RAM_BYTES)
        }
        fn unload(&self) {
            self.loaded.store(false, AtomicOrdering::SeqCst);
        }
        fn is_loaded(&self) -> bool {
            self.loaded.load(AtomicOrdering::SeqCst)
        }
        fn embed_batch(
            &self,
            texts: &[String],
        ) -> Result<Vec<Vec<f32>>, goat2_memory::MemoryError> {
            Ok(texts
                .iter()
                .map(|_| vec![0.0; goat2_memory::semantic::BEKKO_EMBEDDING_DIM])
                .collect())
        }
    }

    fn build_test_manifest(
        model_bytes: &[u8],
        tok_bytes: &[u8],
        notice_bytes: &[u8],
    ) -> BekkoModelManifest {
        BekkoModelManifest {
            model_id: BEKKO_MODEL_ID.to_owned(),
            revision: BEKKO_DEFAULT_REVISION.to_owned(),
            license: BEKKO_LICENSE.to_owned(),
            artifacts: vec![
                BekkoArtifactSpec {
                    filename: "model_quantized.onnx".to_owned(),
                    url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
                    sha256: sha256_hex(model_bytes),
                    size_bytes: model_bytes.len() as u64,
                },
                BekkoArtifactSpec {
                    filename: "tokenizer.json".to_owned(),
                    url: "https://example.test/bekko/tokenizer.json".to_owned(),
                    sha256: sha256_hex(tok_bytes),
                    size_bytes: tok_bytes.len() as u64,
                },
                BekkoArtifactSpec {
                    filename: "NOTICE.txt".to_owned(),
                    url: "https://example.test/bekko/NOTICE.txt".to_owned(),
                    sha256: sha256_hex(notice_bytes),
                    size_bytes: notice_bytes.len() as u64,
                },
            ],
        }
    }

    #[test]
    fn manifest_validation_rejects_traversal_bad_hash_non_https_zero_size_and_duplicates() {
        assert!(BekkoModelManifest::default_manifest().validate().is_ok());

        let base = build_test_manifest(b"onnx", b"tok", b"mit");
        assert!(base.validate().is_ok());

        // Path traversal filename
        let mut bad_path = base.clone();
        bad_path.artifacts[0].filename = "../escape.onnx".to_owned();
        assert!(matches!(
            bad_path.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));

        // Path traversal revision
        let mut bad_rev = base.clone();
        bad_rev.revision = "../bad".to_owned();
        assert!(matches!(
            bad_rev.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));

        // Non-64-hex sha256
        let mut bad_sha = base.clone();
        bad_sha.artifacts[0].sha256 = "not-a-sha256".to_owned();
        assert!(matches!(
            bad_sha.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));

        // Non-HTTPS URL
        let mut bad_url = base.clone();
        bad_url.artifacts[0].url = "http://example.test/model.onnx".to_owned();
        assert!(matches!(
            bad_url.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));

        // Zero size
        let mut bad_size = base.clone();
        bad_size.artifacts[0].size_bytes = 0;
        assert!(matches!(
            bad_size.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));

        // Duplicate filename
        let mut dup = base;
        dup.artifacts[1].filename = dup.artifacts[0].filename.clone();
        assert!(matches!(
            dup.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));
    }

    #[tokio::test]
    async fn full_download_verifies_sha256_and_second_call_is_already_installed_idempotent() {
        let dir = tempdir().unwrap();
        let model_bytes = vec![0x42u8; 32 * 1024];
        let tok_bytes = b"{\"version\":\"1.0\"}".to_vec();
        let notice_bytes = b"MIT License".to_vec();
        let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

        let mut files = HashMap::new();
        files.insert(
            manifest.artifacts[0].url.clone(),
            MockArtifactData {
                bytes: model_bytes.clone(),
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[1].url.clone(),
            MockArtifactData {
                bytes: tok_bytes.clone(),
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[2].url.clone(),
            MockArtifactData {
                bytes: notice_bytes.clone(),
                fail_after_first_open: None,
            },
        );

        let source = Arc::new(MockByteSource::new(files));
        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest.clone(),
            source.clone(),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );

        assert_eq!(
            mgr.model_dir(),
            dir.path()
                .join("models")
                .join("bekko-embedding-v1-a8m")
                .join(BEKKO_DEFAULT_REVISION)
        );
        assert_eq!(mgr.status().state, MemorySemanticState::NotDownloaded);

        let (_tx, rx1) = watch::channel(false);
        let first = mgr.ensure_downloaded(rx1, false).await.unwrap();
        assert!(matches!(
            first,
            BekkoInstallOutcome::Downloaded {
                resumed_from_bytes: 0,
                ..
            }
        ));
        assert_eq!(source.calls(), 3);
        assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);
        assert_eq!(mgr.status().download_percent, Some(100));

        // Second call must hit AlreadyInstalled with zero additional HTTP calls.
        let (_tx2, rx2) = watch::channel(false);
        let second = mgr.ensure_downloaded(rx2, false).await.unwrap();
        assert!(matches!(
            second,
            BekkoInstallOutcome::AlreadyInstalled { .. }
        ));
        assert_eq!(source.calls(), 3);

        // Without an ONNX inference backend, verified artifacts alone never claim ReadyWarm:
        // prewarm reports the Exact + FTS5 fallback with an explicit reason.
        let cold = mgr.prewarm();
        assert_eq!(cold.state, MemorySemanticState::FallbackFtsOnly);
        assert_eq!(cold.ram_bytes, 0);
        assert!(cold.error.as_deref().is_some_and(|e| e.contains("backend")));
        assert!(!mgr.is_vector_ready());
        assert!(mgr.with_ready_embedder(|e| e.is_none()));

        // With a backend attached, prewarm loads the verified artifacts and turns ReadyWarm.
        mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
        let warm = mgr.prewarm();
        assert_eq!(warm.state, MemorySemanticState::ReadyWarm);
        assert_eq!(warm.ram_bytes, BEKKO_ESTIMATED_RAM_BYTES);
        assert!(mgr.is_vector_ready());
        assert!(mgr.with_ready_embedder(|e| e.is_some_and(|e| e.is_ready())));
    }

    #[tokio::test]
    async fn interrupted_download_preserves_part_and_resumes_over_http_range() {
        let dir = tempdir().unwrap();
        let model_bytes: Vec<u8> = (0..(40 * 1024)).map(|i| (i % 251) as u8).collect();
        let tok_bytes = b"{\"tok\":true}".to_vec();
        let notice_bytes = b"MIT".to_vec();
        let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

        let mut files = HashMap::new();
        files.insert(
            manifest.artifacts[0].url.clone(),
            MockArtifactData {
                bytes: model_bytes.clone(),
                fail_after_first_open: Some(12 * 1024),
            },
        );
        files.insert(
            manifest.artifacts[1].url.clone(),
            MockArtifactData {
                bytes: tok_bytes,
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[2].url.clone(),
            MockArtifactData {
                bytes: notice_bytes,
                fail_after_first_open: None,
            },
        );

        let source = Arc::new(MockByteSource::new(files));
        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest.clone(),
            source.clone(),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );

        // First attempt drops after 12 KiB -> SizeMismatch, `.part` preserved.
        let err = mgr.download().await.unwrap_err();
        assert!(matches!(
            err,
            BekkoDownloadError::SizeMismatch { actual: 12288, .. }
        ));
        let part_path = mgr.artifact_part_path(&manifest.artifacts[0]).unwrap();
        assert!(part_path.exists());
        assert_eq!(std::fs::metadata(&part_path).unwrap().len(), 12 * 1024);

        // Second attempt resumes from byte 12288 via Range and completes cleanly.
        let (_tx, rx) = watch::channel(false);
        let resumed = mgr.ensure_downloaded(rx, false).await.unwrap();
        assert!(matches!(
            resumed,
            BekkoInstallOutcome::Downloaded {
                resumed_from_bytes: 12288,
                ..
            }
        ));
        let ranges = source.ranges();
        assert!(
            ranges
                .iter()
                .any(|(url, start)| url == &manifest.artifacts[0].url && *start == 12 * 1024),
            "expected resume Range request at 12288, got {ranges:?}"
        );
        assert!(!part_path.exists(), ".part must be promoted on completion");
        assert_eq!(
            std::fs::read(mgr.artifact_final_path(&manifest.artifacts[0]).unwrap()).unwrap(),
            model_bytes
        );
    }

    #[tokio::test]
    async fn corrupted_checksum_deletes_part_and_never_promotes() {
        let dir = tempdir().unwrap();
        let good_bytes = b"expected-onnx-payload".to_vec();
        let corrupt_bytes = b"CORRUPTED-onnx-payloa".to_vec();
        assert_eq!(good_bytes.len(), corrupt_bytes.len());

        let manifest = BekkoModelManifest {
            model_id: BEKKO_MODEL_ID.to_owned(),
            revision: BEKKO_DEFAULT_REVISION.to_owned(),
            license: BEKKO_LICENSE.to_owned(),
            artifacts: vec![BekkoArtifactSpec {
                filename: "model_quantized.onnx".to_owned(),
                url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
                sha256: sha256_hex(&good_bytes),
                size_bytes: good_bytes.len() as u64,
            }],
        };

        let mut files = HashMap::new();
        files.insert(
            manifest.artifacts[0].url.clone(),
            MockArtifactData {
                bytes: corrupt_bytes,
                fail_after_first_open: None,
            },
        );
        let source = Arc::new(MockByteSource::new(files));
        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest.clone(),
            source,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );

        let err = mgr.download().await.unwrap_err();
        assert!(matches!(err, BekkoDownloadError::ChecksumMismatch { .. }));
        assert_eq!(mgr.status().state, MemorySemanticState::Error);
        assert!(
            !mgr.artifact_part_path(&manifest.artifacts[0])
                .unwrap()
                .exists()
        );
        assert!(
            !mgr.artifact_final_path(&manifest.artifacts[0])
                .unwrap()
                .exists()
        );
    }

    #[tokio::test]
    async fn proxy_offline_and_metered_errors_surface_cleanly() {
        let dir = tempdir().unwrap();
        let manifest = build_test_manifest(b"a", b"b", b"c");

        // Proxy error surfaces Error state with clear message.
        let proxy_source = Arc::new(MockByteSource::failing(|| {
            BekkoDownloadError::ProxyError("HTTP 407 Proxy Authentication Required".to_owned())
        }));
        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest.clone(),
            proxy_source,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        let err = mgr.download().await.unwrap_err();
        assert!(matches!(err, BekkoDownloadError::ProxyError(_)));
        let st = mgr.status();
        assert_eq!(st.state, MemorySemanticState::Error);
        assert!(st.error.as_deref().unwrap_or("").contains("407"));

        // Offline error surfaces Error state.
        let offline_source = Arc::new(MockByteSource::failing(|| {
            BekkoDownloadError::OfflineOrNetwork("DNS lookup failed".to_owned())
        }));
        let mgr_offline = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest.clone(),
            offline_source,
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        let err = mgr_offline.download().await.unwrap_err();
        assert!(matches!(err, BekkoDownloadError::OfflineOrNetwork(_)));
        assert_eq!(mgr_offline.status().state, MemorySemanticState::Error);

        // Metered network defers cleanly to FallbackFtsOnly without hitting source.
        let metered_source = Arc::new(MockByteSource::new(HashMap::new()));
        let mgr_metered = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            metered_source.clone(),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        mgr_metered.set_metered_network(true);
        let err = mgr_metered.download().await.unwrap_err();
        assert!(matches!(err, BekkoDownloadError::MeteredNetworkDeferred));
        assert_eq!(
            mgr_metered.status().state,
            MemorySemanticState::FallbackFtsOnly
        );
        assert_eq!(metered_source.calls(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn ten_minute_idle_auto_unload_respects_active_sessions() {
        let dir = tempdir().unwrap();
        let model_bytes = b"onnx-weights".to_vec();
        let tok_bytes = b"tokenizer".to_vec();
        let notice_bytes = b"MIT".to_vec();
        let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

        let mut files = HashMap::new();
        files.insert(
            manifest.artifacts[0].url.clone(),
            MockArtifactData {
                bytes: model_bytes,
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[1].url.clone(),
            MockArtifactData {
                bytes: tok_bytes,
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[2].url.clone(),
            MockArtifactData {
                bytes: notice_bytes,
                fail_after_first_open: None,
            },
        );

        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            Arc::new(MockByteSource::new(files)),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        mgr.download().await.unwrap();
        mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
        mgr.prewarm();
        assert!(mgr.is_vector_ready());
        assert_eq!(mgr.status().ram_bytes, BEKKO_ESTIMATED_RAM_BYTES);

        // Start a session and advance past 10 minutes: MUST NOT unload while active_sessions > 0.
        mgr.on_session_started();
        tokio::time::advance(Duration::from_secs(
            goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS + 120,
        ))
        .await;
        assert!(!mgr.maybe_unload_if_idle());
        assert!(mgr.is_vector_ready());
        assert_eq!(mgr.status().state, MemorySemanticState::ReadyWarm);

        // End session: countdown starts fresh, so before 10 min it MUST stay warm.
        mgr.on_session_ended();
        tokio::time::advance(Duration::from_secs(
            goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS - 1,
        ))
        .await;
        assert!(!mgr.maybe_unload_if_idle());
        assert!(mgr.is_vector_ready());

        // Advance past 10 min with 0 active sessions: MUST unload to ReadyUnloaded, 0 RAM.
        tokio::time::advance(Duration::from_secs(2)).await;
        assert!(mgr.maybe_unload_if_idle());
        assert!(!mgr.is_vector_ready());
        assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);
        assert_eq!(mgr.status().ram_bytes, 0);

        // Calling again when already unloaded returns false.
        assert!(!mgr.maybe_unload_if_idle());
    }

    #[tokio::test(start_paused = true)]
    async fn idle_reaper_unloads_after_idle_and_exits_when_manager_dropped() {
        let dir = tempdir().unwrap();
        let model_bytes = b"onnx-weights".to_vec();
        let tok_bytes = b"tokenizer".to_vec();
        let notice_bytes = b"MIT".to_vec();
        let manifest = build_test_manifest(&model_bytes, &tok_bytes, &notice_bytes);

        let mut files = HashMap::new();
        files.insert(
            manifest.artifacts[0].url.clone(),
            MockArtifactData {
                bytes: model_bytes,
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[1].url.clone(),
            MockArtifactData {
                bytes: tok_bytes,
                fail_after_first_open: None,
            },
        );
        files.insert(
            manifest.artifacts[2].url.clone(),
            MockArtifactData {
                bytes: notice_bytes,
                fail_after_first_open: None,
            },
        );

        let mgr = BekkoModelManager::with_manifest_and_source(
            dir.path().to_path_buf(),
            true,
            manifest,
            Arc::new(MockByteSource::new(files)),
            Duration::from_secs(goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS),
        );
        mgr.download().await.unwrap();
        mgr.set_inference_backend(Arc::new(FakeInferenceBackend::default()));
        mgr.prewarm();
        assert!(mgr.is_vector_ready());

        let reaper = mgr.start_idle_reaper(Duration::from_secs(30));
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(
            goat2_contracts::limits::MEMORY_SEMANTIC_IDLE_UNLOAD_SECS + 35,
        ))
        .await;
        tokio::task::yield_now().await;

        assert!(!mgr.is_vector_ready());
        assert_eq!(mgr.status().state, MemorySemanticState::ReadyUnloaded);

        // Dropping the last Arc stops the weak-referenced reaper cleanly on the next tick.
        drop(mgr);
        tokio::time::advance(Duration::from_secs(35)).await;
        reaper.await.unwrap();
    }

    #[test]
    fn default_manifest_pins_real_revision_and_refuses_empty_input_sha256() {
        let manifest = BekkoModelManifest::default_manifest();
        manifest
            .validate()
            .expect("default Bekko manifest must pass strict validation");
        assert_eq!(manifest.revision, BEKKO_DEFAULT_REVISION);
        assert_eq!(manifest.artifacts.len(), 2);
        for art in &manifest.artifacts {
            assert!(
                art.url
                    .contains(&format!("/resolve/{BEKKO_DEFAULT_REVISION}/")),
                "artifact URL must pin commit revision: {}",
                art.url
            );
            assert!(
                !art.url.contains("/resolve/main/"),
                "artifact URL must never point to mutable /resolve/main/: {}",
                art.url
            );
            assert_ne!(
                art.sha256, EMPTY_INPUT_SHA256,
                "artifact hash must never be the empty-input placeholder"
            );
        }

        // Validation MUST reject any manifest carrying the empty-input SHA-256 placeholder.
        let mut bad = manifest.clone();
        bad.artifacts[0].sha256 = EMPTY_INPUT_SHA256.to_owned();
        assert!(matches!(
            bad.validate(),
            Err(BekkoDownloadError::InvalidManifest(_))
        ));
    }
}
