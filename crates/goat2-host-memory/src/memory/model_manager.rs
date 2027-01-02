//! Local `hotchpotch/bekko-embedding-v1-a8m` (MIT, ONNX int8), modeled on the speech model
//! manager. Require unique safe paths, HTTPS, 64-digit hex SHA-256 and nonzero sizes. Reject
//! symlinks, resume `.part` files with HTTP Range, verify hashes in constant time and
//! `sync_all` before atomic rename.
//!
//! Status includes aggregate progress, metered deferral and proxy/offline errors. Only
//! embedding activity delays unload, since busy hosts may always have active sessions.

pub use goat2_memory::semantic::BEKKO_MODEL_ID;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{MemorySemanticState, MemorySemanticStatus};
use goat2_memory::MemoryError;
#[cfg(test)]
use goat2_memory::semantic::Embedder;
use goat2_memory::semantic::{BekkoInferenceBackend, BekkoOnnxConfig, BekkoOnnxEmbedder};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use self::download::{check_manifest_installed_sync, manifest_onnx_sha256};
pub use self::download::{sha256_hex, verify_file_sha256};
use self::manifest::validate_safe_token;
pub use self::manifest::{BekkoArtifactSpec, BekkoModelManifest};
use self::metered::detect_os_metered_network;
pub use self::source::{BekkoByteSource, BekkoByteStream, ReqwestBekkoByteSource};
pub use self::types::{
    BEKKO_DEFAULT_REVISION, BEKKO_ESTIMATED_RAM_BYTES, BEKKO_LICENSE, BekkoDownloadError,
    BekkoInstallOutcome, EmbeddingModel,
};
use self::types::{
    BEKKO_MODELS_SUBDIR, BEKKO_NOTICE_TEXT, DUPLEX_BRIDGE_CAPACITY_BYTES, EMPTY_INPUT_SHA256,
    STREAM_BUFFER_BYTES,
};

/// Manages verified Bekko downloads, prewarming, status and idle unload.
pub struct BekkoModelManager {
    model_dir: PathBuf,
    manifest: BekkoModelManifest,
    source: Arc<dyn BekkoByteSource>,
    enabled: AtomicBool,
    /// Held for a whole [Self::set_enabled], so the last of two toggles decides the state too.
    toggle_lock: Mutex<()>,
    active_sessions: AtomicUsize,
    metered_override: Mutex<Option<bool>>,
    /// Whether the embedder holds a loaded model. Changes only under the embedder lock.
    loaded: AtomicBool,
    last_used_at: Mutex<Instant>,
    reaper_wake: Arc<Notify>,
    #[cfg(test)]
    reaper_ticks: AtomicUsize,
    idle_unload_after: Duration,
    download_lock: tokio::sync::Mutex<()>,
    cancel_tx: Mutex<watch::Sender<bool>>,
    /// The status itself: changed and published in one step ([Self::update_status]).
    status_tx: watch::Sender<MemorySemanticStatus>,
    pub vector_build_lock: Mutex<()>,
    /// Attached ONNX inference backend, if configured via [`Self::set_inference_backend`].
    backend: Mutex<Option<Arc<dyn BekkoInferenceBackend>>>,
    /// `ReadyWarm` requires an attached backend and loaded, verified artifacts.
    embedder: Mutex<BekkoOnnxEmbedder>,
    /// Set by [Self::shut_down] and never taken back.
    shutting_down: Arc<AtomicBool>,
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

fn build_embedder(
    model_dir: &Path,
    manifest: &BekkoModelManifest,
    enabled: bool,
    backend: Option<Arc<dyn BekkoInferenceBackend>>,
    shutting_down: &Arc<AtomicBool>,
) -> BekkoOnnxEmbedder {
    let config = BekkoOnnxConfig {
        model_dir: model_dir.to_path_buf(),
        expected_sha256: manifest_onnx_sha256(manifest),
        enabled,
        model_id: manifest.model_id.clone(),
    };
    BekkoOnnxEmbedder::unverified(config, backend).with_shutdown_flag(Arc::clone(shutting_down))
}

impl BekkoModelManager {
    /// Use the default Bekko manifest, reqwest source and embedding idle timeout.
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

        let (status_tx, _) = watch::channel(initial_status);
        let (cancel_tx, _) = watch::channel(false);

        let shutting_down = Arc::new(AtomicBool::new(false));
        let embedder = build_embedder(&model_dir, &manifest, enabled, None, &shutting_down);
        Arc::new(Self {
            model_dir,
            manifest,
            source,
            enabled: AtomicBool::new(enabled),
            toggle_lock: Mutex::new(()),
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
            vector_build_lock: Mutex::new(()),
            backend: Mutex::new(None),
            embedder: Mutex::new(embedder),
            shutting_down,
            search_waiters: AtomicUsize::new(0),
            memory_pressure_probe: Mutex::new(None),
            pressure_suppress_until: Mutex::new(None),
            pressure_unload_in_flight: AtomicBool::new(false),
        })
    }

    /// Attach the ONNX backend. Without it, [`Self::prewarm`] reports `FallbackFtsOnly` and
    /// search uses Exact and FTS5.
    pub fn set_inference_backend(&self, backend: Arc<dyn BekkoInferenceBackend>) {
        *self.backend.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&backend));
        let embedder = self.build_embedder(self.is_enabled(), Some(backend));
        let mut guard = self.lock_embedder();
        if self.loaded.load(Ordering::SeqCst) {
            self.unload_locked(&mut guard);
        }
        *guard = embedder;
    }

    fn build_embedder(
        &self,
        enabled: bool,
        backend: Option<Arc<dyn BekkoInferenceBackend>>,
    ) -> BekkoOnnxEmbedder {
        build_embedder(
            &self.model_dir,
            &self.manifest,
            enabled,
            backend,
            &self.shutting_down,
        )
    }

    fn lock_embedder(&self) -> std::sync::MutexGuard<'_, BekkoOnnxEmbedder> {
        self.embedder.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Hold the embedder lock through publication so a load cannot intervene.
    fn unload_locked(&self, embedder: &mut BekkoOnnxEmbedder) -> MemorySemanticStatus {
        self.loaded.store(false, Ordering::SeqCst);
        embedder.unload();
        let installed = self.is_installed_on_disk();
        self.update_status(|st| {
            st.ram_bytes = 0;
            st.state = self.state_from_flags(installed, MemorySemanticState::NotDownloaded);
        })
    }

    /// Flags change before publication. Without the embedder lock, compute state inside
    /// [Self::update_status] so the last writer publishes current flags.
    fn state_from_flags(
        &self,
        installed: bool,
        not_installed: MemorySemanticState,
    ) -> MemorySemanticState {
        if !self.is_enabled() {
            MemorySemanticState::Disabled
        } else if !installed {
            not_installed
        } else if self.loaded.load(Ordering::SeqCst) {
            MemorySemanticState::ReadyWarm
        } else {
            MemorySemanticState::ReadyUnloaded
        }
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

    /// Returns `<data_dir>/models/bekko-embedding-v1-a8m/<rev>/`.
    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn manifest(&self) -> &BekkoModelManifest {
        &self.manifest
    }

    /// Enables or disables local semantic search. Disabling stops a download and unloads the model; a
    /// load in progress is unloaded when it ends.
    pub fn set_enabled(&self, enabled: bool) {
        let _toggle = self.toggle_lock.lock().unwrap_or_else(|p| p.into_inner());
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.cancel_download();
            let mut embedder = self.lock_embedder();
            self.loaded.store(false, Ordering::SeqCst);
            embedder.unload();
            self.update_status(|st| {
                st.enabled = false;
                st.state = MemorySemanticState::Disabled;
                st.ram_bytes = 0;
                st.error = None;
            });
            return;
        }
        let backend = self
            .backend
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let mut embedder = self.lock_embedder();
        if !embedder.config().enabled {
            *embedder = self.build_embedder(true, backend);
        }
        let installed = self.is_installed_on_disk();
        self.update_status(|st| {
            st.enabled = true;
            st.error = None;
            st.state = self.state_from_flags(installed, MemorySemanticState::NotDownloaded);
            if installed {
                st.download_percent = Some(100);
            }
        });
    }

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

    /// Track active sessions. Only embedding use keeps the model loaded.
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

    /// Publish `Downloading` before fetching bytes if enabled and missing on disk.
    pub fn mark_download_starting(&self) -> MemorySemanticStatus {
        if self.is_installed_on_disk() {
            return self.status();
        }
        self.update_status(|st| {
            if self.is_enabled() {
                st.state = MemorySemanticState::Downloading;
                st.download_percent = st.download_percent.filter(|&p| p < 100).or(Some(0));
                st.error = None;
            }
        })
    }

    /// Reset cancellation and arm the receiver before spawning the download task.
    pub fn prepare_cancel_receiver(&self) -> watch::Receiver<bool> {
        self.reset_cancel_channel()
    }

    /// Returns the latest status snapshot.
    pub fn status(&self) -> MemorySemanticStatus {
        self.status_tx.borrow().clone()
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

    /// Count Markdown files awaiting vector refresh.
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
        let mut embedder = self.lock_embedder();
        self.loaded.store(false, Ordering::SeqCst);
        embedder.unload();
        self.update_status(|st| {
            st.ram_bytes = 0;
            if self.is_enabled() {
                st.state = MemorySemanticState::FallbackFtsOnly;
                st.error = Some(format!(
                    "semantic indexing unavailable; using Exact+FTS5 fallback: {err}"
                ));
            }
        });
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
mod lifecycle;
mod manifest;
mod metered;
mod source;
mod types;

#[cfg(test)]
mod state_order_tests;
#[cfg(test)]
mod tests;
