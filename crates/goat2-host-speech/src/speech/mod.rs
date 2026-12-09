//! Voice PCM16 WebSocket relay, resumable model download verification, and GPU-to-CPU fallback.

pub mod catalog;
pub mod fallback;
pub mod helper;
pub mod management;
pub mod models;
pub mod relay;
pub mod settings;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

pub use fallback::{
    AccelerationPreference, AccelerationSnapshot, AccelerationStateMachine, ActiveAccelerator,
    CrashKind, FallbackConfig, FallbackDecision,
};
pub use models::{
    DownloadOutcome, InstalledSpeechModel, ModelByteSource, ModelByteStream, ModelDownloadError,
    ModelDownloadManager, SpeechModelEntry, SpeechModelManifest, sha256_hex, verify_file_sha256,
};
pub use relay::{EnqueueOutcome, PcmBackpressureQueue, SpeechServerEvent, is_valid_session_id};
pub use settings::{SpeechAcceleration, SpeechSettings};

/// Hard per-session PCM16 backpressure bound (128 KiB = 131,072 bytes).
pub const SPEECH_PCM_BACKPRESSURE_MAX_BYTES: usize = 128 * 1024;

/// Maximum decoded audio payload accepted by `POST /api/speech/transcribe` (15 MiB).
pub const SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES: usize = 15 * 1024 * 1024;

/// Maximum HTTP request body accepted by `POST /api/speech/transcribe` (22 MiB, fits 15 MiB base64 JSON).
pub const SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES: usize = 22 * 1024 * 1024;

/// Maximum number of concurrent in-flight `POST /api/speech/transcribe` requests.
pub const SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT: usize = 4;

/// Maximum number of concurrent active `/ws/speech/{session_id}` sessions.
pub const SPEECH_WS_MAX_CONCURRENT: usize = 4;

/// Safe relative models directory label returned by HTTP speech endpoints (never leaks host paths).
pub const SPEECH_MODELS_RELATIVE_DIR: &str = "speech/models";

/// Axum 0.8 route path for the authenticated voice PCM16 WebSocket relay.
pub const SPEECH_WS_PATH: &str = "/ws/speech/{session_id}";

/// Authenticated HTTP endpoint returning honest speech engine & installed model capability status.
pub const SPEECH_STATUS_PATH: &str = "/api/speech/status";

/// Authenticated HTTP endpoint returning installed local speech models from [ModelDownloadManager].
pub const SPEECH_MODELS_PATH: &str = "/api/speech/models";

/// Authenticated HTTP endpoint for bounded one-shot speech transcription.
pub const SPEECH_TRANSCRIBE_PATH: &str = "/api/speech/transcribe";

/// Honest availability state reported by `GET /api/speech/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechCapabilityState {
    Ready,
    Unavailable,
}

/// Structured response returned by `GET /api/speech/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechCapabilityStatus {
    pub backend_attached: bool,
    pub state: SpeechCapabilityState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub accelerator: AccelerationSnapshot,
    pub active_sessions: usize,
    pub models_dir: String,
    pub models: Vec<InstalledSpeechModel>,
    pub catalog: bool,
    pub selected_model_id: String,
    pub helper_available: bool,
    pub download: Option<management::DownloadSnapshot>,
}

/// Structured response returned by `GET /api/speech/models`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelsResponse {
    pub models_dir: String,
    pub models: Vec<InstalledSpeechModel>,
}

/// Bounded wait when draining active speech sessions during host shutdown.
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Per-session speech configuration negotiated by the `start` control message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechSessionConfig {
    pub sample_rate_hz: u32,
    pub locale: Option<String>,
}

impl SpeechSessionConfig {
    pub const DEFAULT_SAMPLE_RATE_HZ: u32 = 16_000;
}

impl Default for SpeechSessionConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: Self::DEFAULT_SAMPLE_RATE_HZ,
            locale: None,
        }
    }
}

/// Errors produced by a [SpeechBackend] implementation.
#[derive(Debug, thiserror::Error)]
pub enum SpeechBackendError {
    #[error("speech accelerator crashed: {}", .0.reason_label())]
    Crash(CrashKind),
    #[error("speech transcription failed: {0}")]
    Failed(String),
}

/// Pluggable speech transcription backend consumed by [SpeechService].
#[async_trait]
pub trait SpeechBackend: Send + Sync {
    fn requires_installed_model(&self) -> bool {
        false
    }
    fn supports_direct_oneshot(&self) -> bool {
        false
    }

    async fn transcribe_oneshot(
        &self,
        _config: &SpeechSessionConfig,
        _pcm16: &[u8],
    ) -> Result<String, SpeechBackendError> {
        Err(SpeechBackendError::Failed(
            "One-shot transcription is unavailable.".into(),
        ))
    }
    async fn transcribe_chunk(
        &self,
        session_id: &str,
        config: &SpeechSessionConfig,
        pcm16: &[u8],
        accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError>;

    async fn finish_session(
        &self,
        session_id: &str,
        config: &SpeechSessionConfig,
        total_bytes: u64,
        accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError>;

    async fn cancel_session(&self, _session_id: &str) {}

    /// Host shutdown, after the session drain timed out: end every engine process (and what it
    /// started) now, so a session stuck in a request cannot keep one alive past the host.
    fn kill_all_sessions(&self) {}
}

/// Opt-in dev/test no-op relay backend (returns empty text) enabled only when
/// `GOAT2_ENABLE_SPEECH_RELAY=1` is set. By default `SpeechService::new` attaches no backend
/// (`backend_attached: false`).
#[derive(Debug, Default)]
pub struct LocalRelaySpeechBackend;

#[async_trait]
impl SpeechBackend for LocalRelaySpeechBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        Ok(None)
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _total_bytes: u64,
        _accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        Ok(String::new())
    }
}

/// Reason a WebSocket speech session registration was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRegisterError {
    ShuttingDown,
    Duplicate,
    Busy,
}

/// RAII guard unregistering a speech WebSocket session on drop and notifying shutdown waiters.
pub struct ActiveSessionGuard {
    service: Arc<SpeechService>,
    session_id: String,
    ws_permit: Option<OwnedSemaphorePermit>,
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        let mut sessions = self
            .service
            .active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        sessions.remove(&self.session_id);
        let empty = sessions.is_empty();
        drop(sessions);
        // Release any WS concurrency permit before waking waiters so capacity is immediately usable.
        let _ = self.ws_permit.take();
        if empty {
            self.service.sessions_empty_notify.notify_waiters();
        }
    }
}

/// Host-managed speech service owning active PCM16 relay sessions, resumable model downloads,
/// GPU-to-CPU fallback state, and clean host shutdown hooks.
pub struct SpeechService {
    data_dir: PathBuf,
    ui_token: String,
    active_sessions: Mutex<HashSet<String>>,
    sessions_empty_notify: Notify,
    models: ModelDownloadManager,
    fallback: AccelerationStateMachine,
    settings: RwLock<SpeechSettings>,
    /// Serializes settings disk persistence without holding `settings` across filesystem I/O.
    settings_io_lock: Mutex<()>,
    download_state: Mutex<management::DownloadState>,
    model_source: RwLock<Arc<dyn ModelByteSource>>,
    backend: RwLock<Option<Arc<dyn SpeechBackend>>>,
    http_transcribe_semaphore: Arc<Semaphore>,
    ws_session_semaphore: Arc<Semaphore>,
    shutdown_tx: watch::Sender<bool>,
    high_water_bytes: AtomicUsize,
}

/// Resolved launch parameters for the Node-hosted `@goat2/speech-helper` child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpeechHelperLaunch {
    pub node: PathBuf,
    pub entry: PathBuf,
    pub run_as_node: bool,
}

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
}

/// Checks that `root/<segments...>` resolves to a regular non-symlink file with no symlinked
/// intermediate directories under `root`.
fn regular_non_symlink_relative(root: &Path, segments: &[&str]) -> Option<PathBuf> {
    let mut cur = root.to_path_buf();
    for (idx, seg) in segments.iter().enumerate() {
        cur.push(seg);
        let meta = std::fs::symlink_metadata(&cur).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        let is_last = idx + 1 == segments.len();
        if is_last {
            if !meta.file_type().is_file() {
                return None;
            }
        } else if !meta.file_type().is_dir() {
            return None;
        }
    }
    Some(cur)
}

/// True when any prefix of `root/<segments...>` exists on disk as a symlink.
fn has_symlink_along_relative(root: &Path, segments: &[&str]) -> bool {
    let mut cur = root.to_path_buf();
    for seg in segments {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}

/// True when `exe_dir` belongs to a packaged GOAT 2 desktop app or server core archive.
fn is_packaged_host_dir(exe_dir: &Path) -> bool {
    if is_regular_non_symlink_file(&exe_dir.join("runtime-manifest.json")) {
        return true;
    }
    if exe_dir.file_name() == Some(OsStr::new("bin"))
        && exe_dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "resources" || name == "Resources")
    {
        return true;
    }
    if exe_dir.file_name() == Some(OsStr::new("MacOS"))
        && exe_dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "Contents")
    {
        return true;
    }
    false
}

fn bundled_speech_node_segments() -> &'static [&'static str] {
    if cfg!(windows) {
        &["node", "node.exe"]
    } else {
        &["node", "bin", "node"]
    }
}

/// Resolves the speech helper entrypoint and Node binary following `engine-helper` / `forge-helper`
/// / `browser-helper` discovery rules:
/// 1. Explicit `GOAT2_SPEECH_HELPER_ENTRY` override always wins (preserving `GOAT2_SPEECH_HELPER_NODE`
///    and `GOAT2_SPEECH_HELPER_RUN_AS_NODE`).
/// 2. Otherwise, auto-discovers bundled `<exe_dir>/speech-helper/dist/main.js` beside `goat2-host`,
///    falling back to `<data_dir>/tools/speech-helper/dist/main.js` (Option A capability packs).
/// 3. Auto-discovered helpers use explicit `GOAT2_SPEECH_HELPER_NODE` if set, otherwise the bundled
///    Node beside `goat2-host` (`node/bin/node` or `node/node.exe`), falling back to `"node"` only
///    on unpackaged hosts.
/// 4. Security invariant: auto-discovered entries and bundled Node binaries must be regular
///    non-symlink files under non-symlink relative directories; on packaged hosts, explicit
///    `GOAT2_SPEECH_HELPER_NODE` overrides must also be regular non-symlink files, and symlinked
///    bundled entries fail closed.
pub(crate) fn resolve_speech_helper_from(
    data_dir: &Path,
    exe_dir: Option<&Path>,
    entry_env: Option<OsString>,
    node_env: Option<OsString>,
    run_as_node_env: Option<OsString>,
) -> Option<SpeechHelperLaunch> {
    let run_as_node = run_as_node_env.is_some_and(|value| value == "1");
    let explicit_node = node_env.filter(|value| !value.is_empty());

    if let Some(entry) = entry_env.filter(|value| !value.is_empty()) {
        let node = explicit_node.unwrap_or_else(|| "node".into());
        return Some(SpeechHelperLaunch {
            node: PathBuf::from(node),
            entry: PathBuf::from(entry),
            run_as_node,
        });
    }

    let packaged = exe_dir.is_some_and(is_packaged_host_dir);
    let entry = if let Some(dir) = exe_dir {
        if packaged && has_symlink_along_relative(dir, &["speech-helper", "dist", "main.js"]) {
            return None;
        }
        regular_non_symlink_relative(dir, &["speech-helper", "dist", "main.js"]).or_else(|| {
            regular_non_symlink_relative(data_dir, &["tools", "speech-helper", "dist", "main.js"])
        })?
    } else {
        regular_non_symlink_relative(data_dir, &["tools", "speech-helper", "dist", "main.js"])?
    };

    let node = if let Some(explicit) = explicit_node {
        let explicit_path = PathBuf::from(explicit);
        if packaged && !is_regular_non_symlink_file(&explicit_path) {
            return None;
        }
        explicit_path
    } else if let Some(dir) = exe_dir {
        let node_segments = bundled_speech_node_segments();
        if packaged && has_symlink_along_relative(dir, node_segments) {
            return None;
        }
        if let Some(bundled) = regular_non_symlink_relative(dir, node_segments) {
            bundled
        } else if !packaged {
            PathBuf::from("node")
        } else {
            return None;
        }
    } else if !packaged {
        PathBuf::from("node")
    } else {
        return None;
    };

    Some(SpeechHelperLaunch {
        node,
        entry,
        run_as_node,
    })
}

impl SpeechService {
    /// Creates a new speech service.
    ///
    /// Resolution order:
    /// - If `GOAT2_SPEECH_HELPER_ENTRY` is set, attaches [helper::HelperSpeechBackend] with that
    ///   entry (and `GOAT2_SPEECH_HELPER_NODE` / `GOAT2_SPEECH_HELPER_RUN_AS_NODE`).
    /// - Otherwise, if `GOAT2_ENABLE_SPEECH_RELAY=1`, attaches the dev/test [LocalRelaySpeechBackend].
    /// - Otherwise, auto-discovers bundled `speech-helper/dist/main.js` beside `goat2-host` (or
    ///   `<data_dir>/tools/speech-helper/dist/main.js`) with the bundled Node runtime.
    /// - If none are available, fails closed (`backend_attached: false`, HTTP `503`).
    pub fn new(data_dir: PathBuf, ui_token: String) -> Arc<Self> {
        let exe_dir = goat2_engine_api::process::current_exe_dir();
        Self::new_with_env(
            data_dir,
            ui_token,
            exe_dir.as_deref(),
            std::env::var_os("GOAT2_ENABLE_SPEECH_RELAY"),
            std::env::var_os("GOAT2_SPEECH_HELPER_ENTRY"),
            std::env::var_os("GOAT2_SPEECH_HELPER_NODE"),
            std::env::var_os("GOAT2_SPEECH_HELPER_RUN_AS_NODE"),
        )
    }

    pub(crate) fn new_with_env(
        data_dir: PathBuf,
        ui_token: String,
        exe_dir: Option<&Path>,
        enable_relay_env: Option<OsString>,
        entry_env: Option<OsString>,
        node_env: Option<OsString>,
        run_as_node_env: Option<OsString>,
    ) -> Arc<Self> {
        let explicit_entry_set = entry_env.as_ref().is_some_and(|value| !value.is_empty());
        let relay_backend: Option<Arc<dyn SpeechBackend>> = enable_relay_env
            .filter(|v| v == "1")
            .map(|_| Arc::new(LocalRelaySpeechBackend) as Arc<dyn SpeechBackend>);
        let helper_launch = if explicit_entry_set || relay_backend.is_none() {
            resolve_speech_helper_from(&data_dir, exe_dir, entry_env, node_env, run_as_node_env)
        } else {
            None
        };
        let service = Self::with_optional_backend(
            data_dir,
            ui_token,
            relay_backend,
            AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
        );
        // The saved setting decides the preference; with no GPU backend the active one stays CPU.
        service
            .fallback
            .set_preference(service.settings().acceleration.into());
        if let Some(launch) = helper_launch {
            service.attach_backend(Arc::new(helper::HelperSpeechBackend::new(
                &service,
                launch.node,
                launch.entry,
                launch.run_as_node,
            )));
        }
        service
    }

    /// Creates a speech service with an injectable [SpeechBackend] and [AccelerationStateMachine].
    pub fn with_components(
        data_dir: PathBuf,
        ui_token: String,
        backend: Arc<dyn SpeechBackend>,
        fallback: AccelerationStateMachine,
    ) -> Arc<Self> {
        Self::with_optional_backend(data_dir, ui_token, Some(backend), fallback)
    }

    fn with_optional_backend(
        data_dir: PathBuf,
        ui_token: String,
        backend: Option<Arc<dyn SpeechBackend>>,
        fallback: AccelerationStateMachine,
    ) -> Arc<Self> {
        let models = ModelDownloadManager::new(&data_dir);
        let settings = SpeechSettings::load(&data_dir).unwrap_or_else(|error| {
            tracing::warn!(%error, "failed to read speech settings; using defaults");
            SpeechSettings::default()
        });
        let (shutdown_tx, _shutdown_rx) = watch::channel(false);
        Arc::new(Self {
            data_dir,
            ui_token,
            active_sessions: Mutex::new(HashSet::new()),
            sessions_empty_notify: Notify::new(),
            models,
            settings: RwLock::new(settings),
            settings_io_lock: Mutex::new(()),
            download_state: Mutex::new(management::DownloadState::default()),
            model_source: RwLock::new(Arc::new(management::HttpsSource)),
            fallback,
            backend: RwLock::new(backend),
            http_transcribe_semaphore: Arc::new(Semaphore::new(
                SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT,
            )),
            ws_session_semaphore: Arc::new(Semaphore::new(SPEECH_WS_MAX_CONCURRENT)),
            shutdown_tx,
            high_water_bytes: AtomicUsize::new(0),
        })
    }

    /// Dynamically attaches (or replaces) the live [SpeechBackend] used for WebSocket and HTTP
    /// transcription requests.
    pub fn attach_backend(&self, backend: Arc<dyn SpeechBackend>) {
        let mut slot = self.backend.write().unwrap_or_else(|p| p.into_inner());
        *slot = Some(backend);
    }

    /// Detaches any active [SpeechBackend], causing new requests to fail closed with `503`.
    pub fn detach_backend(&self) {
        let mut slot = self.backend.write().unwrap_or_else(|p| p.into_inner());
        *slot = None;
    }

    pub fn is_backend_attached(&self) -> bool {
        self.backend
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
    }

    pub fn current_backend(&self) -> Option<Arc<dyn SpeechBackend>> {
        self.backend
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn try_acquire_http_transcribe_permit(&self) -> Option<OwnedSemaphorePermit> {
        self.http_transcribe_semaphore
            .clone()
            .try_acquire_owned()
            .ok()
    }

    /// Builds an honest capability and installed-model status snapshot for `GET /api/speech/status`.
    pub fn capability_status(&self) -> SpeechCapabilityStatus {
        let backend_attached = self.is_backend_attached();
        let selected_model_id = self.settings().model_id;
        let installed = self
            .model(&selected_model_id)
            .is_some_and(|m| self.model_installed(&m));
        let shutting_down = self.is_shutting_down();
        let (state, reason) = if shutting_down {
            (
                SpeechCapabilityState::Unavailable,
                Some("Speech service is shutting down.".to_owned()),
            )
        } else if !backend_attached {
            (
                SpeechCapabilityState::Unavailable,
                Some("This build has no speech engine.".to_owned()),
            )
        } else if !installed {
            (
                SpeechCapabilityState::Unavailable,
                Some("No voice model is downloaded yet.".to_owned()),
            )
        } else {
            (SpeechCapabilityState::Ready, None)
        };
        SpeechCapabilityStatus {
            backend_attached,
            state,
            reason,
            accelerator: self.fallback.snapshot(),
            active_sessions: self.active_session_count(),
            models_dir: SPEECH_MODELS_RELATIVE_DIR.to_owned(),
            models: self.models.list_installed_models(),
            catalog: true,
            selected_model_id,
            helper_available: backend_attached,
            download: self.download_snapshot(),
        }
    }

    /// Returns installed models snapshot for `GET /api/speech/models`.
    pub fn models_snapshot(&self) -> SpeechModelsResponse {
        SpeechModelsResponse {
            models_dir: SPEECH_MODELS_RELATIVE_DIR.to_owned(),
            models: self.models.list_installed_models(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn ui_token(&self) -> &str {
        &self.ui_token
    }

    pub fn models(&self) -> &ModelDownloadManager {
        &self.models
    }

    pub fn settings(&self) -> SpeechSettings {
        self.settings
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn save_settings(&self, settings: SpeechSettings) -> std::io::Result<()> {
        let _io_guard = self
            .settings_io_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        settings.save(&self.data_dir)?;
        let acceleration = settings.acceleration;
        let previous = {
            let mut current = self.settings.write().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *current, settings).acceleration
        };
        // Only a changed preference resets the fallback state: a model change keeps its history.
        if acceleration != previous {
            self.fallback.set_preference(acceleration.into());
        }
        Ok(())
    }

    pub fn fallback(&self) -> &AccelerationStateMachine {
        &self.fallback
    }

    /// Returns the number of currently active `/ws/speech/{session_id}` sessions.
    pub fn active_session_count(&self) -> usize {
        self.active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    /// Returns the peak buffered PCM16 bytes observed across sessions of this service.
    pub fn high_water_buffered_bytes(&self) -> usize {
        self.high_water_bytes.load(Ordering::SeqCst)
    }

    pub fn record_high_water(&self, buffered: usize) {
        self.high_water_bytes.fetch_max(buffered, Ordering::SeqCst);
    }

    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    /// Returns a watch receiver notified when host shutdown begins (used for sessions & downloads).
    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub fn try_register_session(
        self: &Arc<Self>,
        session_id: String,
    ) -> Option<ActiveSessionGuard> {
        let mut sessions = self
            .active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if self.is_shutting_down() || !sessions.insert(session_id.clone()) {
            return None;
        }
        Some(ActiveSessionGuard {
            service: self.clone(),
            session_id,
            ws_permit: None,
        })
    }

    /// Registers a `/ws/speech/{session_id}` session bounded by [SPEECH_WS_MAX_CONCURRENT].
    pub fn try_register_ws_session(
        self: &Arc<Self>,
        session_id: String,
    ) -> Result<ActiveSessionGuard, SessionRegisterError> {
        let mut sessions = self
            .active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if self.is_shutting_down() {
            return Err(SessionRegisterError::ShuttingDown);
        }
        if sessions.contains(&session_id) {
            return Err(SessionRegisterError::Duplicate);
        }
        let permit = self
            .ws_session_semaphore
            .clone()
            .try_acquire_owned()
            .map_err(|_| SessionRegisterError::Busy)?;
        sessions.insert(session_id.clone());
        Ok(ActiveSessionGuard {
            service: self.clone(),
            session_id,
            ws_permit: Some(permit),
        })
    }

    /// Downloads (or resumes) a model bound to this service's shutdown cancellation channel.
    pub async fn download_model(
        &self,
        entry: &SpeechModelEntry,
        source: &dyn ModelByteSource,
    ) -> Result<DownloadOutcome, ModelDownloadError> {
        self.models
            .download_with_cancel(entry, source, self.subscribe_shutdown())
            .await
    }

    /// Signals all active WebSocket relay sessions and in-flight downloads to stop and awaits a
    /// bounded drain so no orphaned speech tasks remain when host shutdown completes.
    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        let drain = async {
            loop {
                let notified = self.sessions_empty_notify.notified();
                if self.active_session_count() == 0 {
                    break;
                }
                notified.await;
            }
        };
        if tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, drain)
            .await
            .is_err()
        {
            tracing::warn!(
                remaining = self.active_session_count(),
                "timed out waiting for speech sessions to drain during shutdown; ending their engines"
            );
            // A session stuck in an engine request never sees the shutdown signal: end the
            // engines so the stuck reads fail and the sessions unwind (#4771).
            let backend = self
                .backend
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(backend) = backend {
                backend.kill_all_sessions();
            }
        }
    }
}

/// Builds the Axum router serving `/ws/speech/{session_id}` for `service`.
pub fn router(service: Arc<SpeechService>) -> Router {
    relay::router(service)
}

/// Builds the Axum router serving `/ws/speech/{session_id}` for `service`, authenticating
/// single-use `?ticket=` upgrade tokens against `tickets` (with origin binding) alongside
/// `Authorization: Bearer` and legacy `?token=` credentials.
pub fn router_with_tickets(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    relay::router_with_tickets(service, tickets)
}

/// Builds the Axum router serving `/ws/speech/{session_id}` and `/api/speech/*` for `service`,
/// authenticating WebSocket tickets via `tickets` and validating CORS `Origin` headers against
/// `http_guard`.
pub fn router_with_tickets_and_guard(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    relay::router_with_tickets_and_guard(service, tickets, http_guard)
}
