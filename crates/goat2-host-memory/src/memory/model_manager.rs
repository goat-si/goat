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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{MemorySemanticState, MemorySemanticStatus};
use goat2_memory::MemoryError;
use goat2_memory::semantic::{BekkoInferenceBackend, BekkoOnnxConfig, BekkoOnnxEmbedder, Embedder};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use self::download::{check_manifest_installed_sync, manifest_onnx_sha256};
pub use self::download::{sha256_hex, verify_file_sha256};
use self::manifest::validate_safe_token;
pub use self::manifest::{BekkoArtifactSpec, BekkoModelManifest};
use self::metered::detect_os_metered_network;
pub use self::source::{BekkoByteSource, BekkoByteStream, ReqwestBekkoByteSource};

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
    reaper_wake: Arc<Notify>,
    #[cfg(test)]
    reaper_ticks: AtomicUsize,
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
    /// Optional host memory-pressure probe wired from `pressure::Monitor` / `watch::Receiver`.
    memory_pressure_probe: Mutex<Option<Arc<dyn Fn() -> bool + Send + Sync>>>,
    /// Deadline until which background embedder prewarm stays suppressed after a low-memory watchdog
    /// trigger, even before `pressure::Monitor`'s sustain window promotes `Snapshot.level`.
    pressure_suppress_until: Mutex<Option<std::time::Instant>>,
    /// Single-flight guard preventing repeated watchdog triggers from piling up unload threads.
    pressure_unload_in_flight: AtomicBool,
}

/// The model every vector of this manager comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingModel {
    pub id: String,
    pub sha256: String,
    pub dimension: usize,
    pub provider: String,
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
            reaper_wake: Arc::new(Notify::new()),
            #[cfg(test)]
            reaper_ticks: AtomicUsize::new(0),
            idle_unload_after,
            download_lock: tokio::sync::Mutex::new(()),
            cancel_tx: Mutex::new(cancel_tx),
            status_tx,
            status_state: Mutex::new(initial_status),
            vector_build_lock: Mutex::new(()),
            backend: Mutex::new(None),
            embedder: Mutex::new(BekkoOnnxEmbedder::unverified(embedder_config, None)),
            search_waiters: AtomicUsize::new(0),
            memory_pressure_probe: Mutex::new(None),
            pressure_suppress_until: Mutex::new(None),
            pressure_unload_in_flight: AtomicBool::new(false),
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

    /// The model identity from the pinned manifest. [`Self::prewarm`] refuses a model file with another
    /// hash, so this holds without loading the model or waiting for the embedder.
    pub fn embedding_model(&self) -> Option<EmbeddingModel> {
        let sha256 = manifest_onnx_sha256(&self.manifest)?.to_ascii_lowercase();
        let backend = self.backend.lock().unwrap_or_else(|p| p.into_inner());
        Some(EmbeddingModel {
            id: self.manifest.model_id.clone(),
            sha256,
            dimension: goat2_memory::semantic::BEKKO_EMBEDDING_DIM,
            provider: backend
                .as_ref()
                .and_then(|b| b.execution_provider())
                .unwrap_or("unknown")
                .to_owned(),
        })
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
            goat2_host_kit::heap::release_free_heap();
            self.mark_unloaded_status();
        }
        out
    }

    /// Installs a lock-free/cheap predicate reporting whether host memory pressure is active.
    pub fn set_memory_pressure_probe(&self, probe: Arc<dyn Fn() -> bool + Send + Sync>) {
        *self
            .memory_pressure_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(probe);
    }

    /// Suppresses automatic background prewarm and vector sync for at least `duration`
    /// (called when the H-23 low-memory watchdog triggers).
    pub fn suppress_prewarm_for(&self, duration: Duration) {
        let until = std::time::Instant::now() + duration;
        let mut slot = self
            .pressure_suppress_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if slot.is_none_or(|cur| until > cur) {
            *slot = Some(until);
        }
    }

    /// True when host memory pressure is active or a recent H-23 watchdog suppression window holds.
    pub fn is_memory_pressure_active(&self) -> bool {
        let suppressed = {
            let mut slot = self
                .pressure_suppress_until
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(until) = *slot {
                if std::time::Instant::now() < until {
                    true
                } else {
                    *slot = None;
                    false
                }
            } else {
                false
            }
        };
        if suppressed {
            return true;
        }
        let probe = self
            .memory_pressure_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        probe.is_some_and(|p| p())
    }

    /// Triggers a single-flight, off-thread unload in response to low-memory pressure and
    /// suppresses automatic re-prewarm for `suppress_for`. Safe to invoke from a synchronous
    /// watchdog hook without blocking `pressure::Monitor`.
    pub fn trigger_pressure_unload(self: &Arc<Self>, suppress_for: Duration) {
        self.suppress_prewarm_for(suppress_for);
        if !self.loaded.load(Ordering::SeqCst) {
            return;
        }
        if self
            .pressure_unload_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let mm = Arc::clone(self);
        let run_unload = move || {
            struct ResetGuard<'a>(&'a AtomicBool);
            impl Drop for ResetGuard<'_> {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _guard = ResetGuard(&mm.pressure_unload_in_flight);
            let _ = mm.unload();
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(run_unload);
        } else if std::thread::Builder::new()
            .name("bekko-pressure-unload".to_owned())
            .spawn(run_unload)
            .is_err()
        {
            self.pressure_unload_in_flight
                .store(false, Ordering::SeqCst);
            let _ = self.unload();
        }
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

    /// Records that an engine session became active. Sessions do not keep the model loaded or load it:
    /// only embedding use does.
    pub fn on_session_started(&self) {
        self.active_sessions.fetch_add(1, Ordering::SeqCst);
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
        self.reaper_wake.notify_one();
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

    /// Marks the model warm in memory if all artifacts are already installed on disk.
    ///
    /// Never blocks on network downloads: if the model is not installed yet, transitions to
    /// `FallbackFtsOnly` (or preserves `Downloading`).
    pub fn prewarm(&self) -> MemorySemanticStatus {
        if !self.is_enabled() {
            return self.status();
        }
        if check_manifest_installed_sync(&self.model_dir, &self.manifest) {
            let loaded = {
                let mut guard = self.embedder.lock().unwrap_or_else(|p| p.into_inner());
                // Two callers can find the model cold at once; the second must not load it again.
                let loaded = if guard.is_ready() {
                    Ok(())
                } else {
                    guard.prewarm().inspect(|()| self.touch_used())
                };
                match loaded {
                    Ok(()) => Ok(guard.ram_bytes()),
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

    /// Reaps a loaded model at its idle deadline and retries a failed backend while needed.
    /// Stops when the owning manager is dropped.
    pub fn start_idle_reaper(
        self: &Arc<Self>,
        check_interval: Duration,
    ) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        let wake = Arc::clone(&self.reaper_wake);
        let mut status = self.watch_status();
        let interval = check_interval.max(Duration::from_millis(5));
        tokio::spawn(async move {
            let mut retry_at = None;
            loop {
                let Some(mgr) = weak.upgrade() else { break };
                let loaded = mgr.loaded.load(Ordering::SeqCst);
                let deadline = if loaded {
                    retry_at = None;
                    let last = *mgr.last_used_at.lock().unwrap_or_else(|p| p.into_inner());
                    Some((last + mgr.idle_unload_after).max(Instant::now()))
                } else if mgr.is_enabled()
                    && matches!(
                        mgr.status().state,
                        MemorySemanticState::Error | MemorySemanticState::FallbackFtsOnly
                    )
                {
                    // The backend exposes only a boolean retry predicate, not its next deadline.
                    Some(*retry_at.get_or_insert_with(|| Instant::now() + interval))
                } else {
                    retry_at = None;
                    None
                };
                drop(mgr);
                tokio::select! {
                    changed = status.changed() => {
                        if changed.is_err() { break; }
                        status.borrow_and_update();
                    }
                    _ = wake.notified() => {}
                    _ = async {
                        match deadline {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    } => {
                        retry_at = None;
                        let Some(mgr) = weak.upgrade() else { break };
                        #[cfg(test)]
                        mgr.reaper_ticks.fetch_add(1, Ordering::SeqCst);
                        let unload_due = loaded
                            && mgr
                                .last_used_at
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .elapsed()
                                >= mgr.idle_unload_after;
                        let rearm_due = !loaded
                            && mgr.is_enabled()
                            && matches!(
                                mgr.status().state,
                                MemorySemanticState::Error | MemorySemanticState::FallbackFtsOnly
                            );
                        // Offload unload (`guard.unload()`, `malloc_trim(0)`, disk stat) and
                        // backend rearm off the Tokio async worker thread.
                        let unloaded = if unload_due || rearm_due {
                            let mgr_blocking = Arc::clone(&mgr);
                            match tokio::task::spawn_blocking(move || {
                                let unloaded = mgr_blocking.maybe_unload_if_idle_nonblocking();
                                mgr_blocking.maybe_rearm_after_backend_failure();
                                unloaded
                            })
                            .await
                            {
                                Ok(unloaded) => unloaded,
                                Err(err) => {
                                    tracing::warn!(%err, "bekko idle reaper blocking task failed");
                                    false
                                }
                            }
                        } else {
                            false
                        };
                        // A busy embedder can outlive the deadline; wait before trying again.
                        let still_due = mgr.last_used_at.lock().unwrap_or_else(|p| p.into_inner()).elapsed() >= mgr.idle_unload_after;
                        if loaded && !unloaded && mgr.loaded.load(Ordering::SeqCst) && still_due {
                            drop(mgr);
                            tokio::select! {
                                _ = tokio::time::sleep(interval) => {},
                                _ = wake.notified() => {},
                                changed = status.changed() => if changed.is_err() { break; },
                            }
                        }
                    }
                }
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
}

mod download;
mod manifest;
mod metered;
mod source;

#[cfg(test)]
mod tests;
