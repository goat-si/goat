//! Voice PCM16 WebSocket relay, resumable model download verification, and GPU-to-CPU fallback.

pub mod audio_lock;
pub mod catalog;
mod endpoint;
pub mod fallback;
pub mod helper;
pub mod live_action;
pub mod management;
pub mod models;
pub mod realtime;
pub mod relay;
pub mod settings;
mod transcript_guard;
pub mod vad;
pub mod warm_pool;
pub mod worker;

#[cfg(all(test, unix))]
mod test_process;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

pub use audio_lock::{
    AUDIO_CAPTURE_LOCK_RELATIVE_PATH, AudioCaptureKind, AudioCaptureLock, AudioLockError,
    AudioLockOwner,
};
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
pub use vad::{
    EnergyVad, SilenceTrimResult, VadChunkSummary, VadConfig, VadEventKind, VadSessionOptions,
    VadState, frame_rms_f32, frame_rms_i16, frame_rms_pcm16_le, rms_to_dbfs, trim_silence_f32,
    trim_silence_pcm16,
};
pub use warm_pool::{
    DEFAULT_WARM_IDLE_TTL, RespawnBackoff, WarmPoolConfig, WarmPoolStats, WarmWorkerPool, WorkerKey,
};

pub const SPEECH_PCM_BACKPRESSURE_MAX_BYTES: usize = 128 * 1024;

pub const SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES: usize = 15 * 1024 * 1024;

/// Maximum HTTP request body accepted by `POST /api/speech/transcribe` (22 MiB, fits 15 MiB base64 JSON).
pub const SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES: usize = 22 * 1024 * 1024;

pub const SPEECH_HTTP_TRANSCRIBE_MAX_CONCURRENT: usize = 4;

pub const SPEECH_WS_MAX_CONCURRENT: usize = 4;

/// Safe relative models directory label returned by HTTP speech endpoints (never leaks host paths).
pub const SPEECH_MODELS_RELATIVE_DIR: &str = "speech/models";

pub const SPEECH_WS_PATH: &str = "/ws/speech/{session_id}";

pub const SPEECH_STATUS_PATH: &str = "/api/speech/status";

pub const SPEECH_MODELS_PATH: &str = "/api/speech/models";

pub const SPEECH_TRANSCRIBE_PATH: &str = "/api/speech/transcribe";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechCapabilityState {
    Ready,
    Unavailable,
}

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
    /// Thread and bot transports. Consumer OAuth proxying is always disabled.
    pub live_voice: goat2_contracts::LiveVoiceCapabilitiesSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelsResponse {
    pub models_dir: String,
    pub models: Vec<InstalledSpeechModel>,
}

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

#[derive(Debug, thiserror::Error)]
pub enum SpeechBackendError {
    #[error("speech accelerator crashed: {}", .0.reason_label())]
    Crash(CrashKind),
    #[error("speech transcription failed: {0}")]
    Failed(String),
}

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

    /// Drain idle workers before host shutdown or model removal.
    async fn shutdown_idle_workers(&self) {}

    /// Kill engine process trees after drain timeout so stuck requests cannot outlive the host.
    fn kill_all_sessions(&self) {}
}

/// Empty transcription backend for dev and test only (`GOAT2_ENABLE_SPEECH_RELAY=1`).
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
    /// Serializes model removal against session admission, downloads, and standalone backend ops.
    model_removal_active: AtomicBool,
    active_backend_ops: AtomicUsize,
    live_voice: Arc<realtime::LiveVoiceManager>,
    live_action: std::sync::OnceLock<Arc<dyn live_action::LiveActionPort>>,
}

/// How to start a speech worker process: normally `<goat2-host> --speech-worker`, the engine folder appended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

static WORKER_COMMAND: std::sync::OnceLock<WorkerCommand> = std::sync::OnceLock::new();

/// Register this executable as the local engine worker before serving. First call wins.
pub fn install_self_exec_worker() -> bool {
    match std::env::current_exe() {
        Ok(program) => WORKER_COMMAND
            .set(WorkerCommand {
                program,
                args: vec![worker::WORKER_FLAG.into()],
            })
            .is_ok(),
        Err(error) => {
            tracing::warn!(%error, "local speech unavailable: no current executable path");
            false
        }
    }
}

pub fn installed_worker_command() -> Option<&'static WorkerCommand> {
    WORKER_COMMAND.get()
}

pub const ENGINE_DIR_ENV: &str = "GOAT2_SPEECH_ENGINE_DIR";
pub const ENGINE_DIR_NAME: &str = "speech-engine";

fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
}

/// Require a regular file without symlinks anywhere below `root`.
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

/// [ENGINE_DIR_ENV] overrides bundled and then data-dir discovery. Require regular contract
/// and library files under symlink-free paths. Bundled symlinks on packaged hosts block fallback.
pub(crate) fn resolve_speech_engine_from(
    data_dir: &Path,
    exe_dir: Option<&Path>,
    dir_env: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(dir) = dir_env.filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let engine_in = |root: &Path| -> Option<PathBuf> {
        for file in [worker::native::CONTRACT_FILE, worker::native::LIBRARY_FILE] {
            regular_non_symlink_relative(root, &[ENGINE_DIR_NAME, file])?;
        }
        Some(root.join(ENGINE_DIR_NAME))
    };
    let tools = data_dir.join("tools");
    if let Some(dir) = exe_dir {
        let packaged = is_packaged_host_dir(dir);
        let bundled_symlink = [worker::native::CONTRACT_FILE, worker::native::LIBRARY_FILE]
            .iter()
            .any(|file| has_symlink_along_relative(dir, &[ENGINE_DIR_NAME, file]));
        if packaged && bundled_symlink {
            return None;
        }
        if let Some(found) = engine_in(dir) {
            return Some(found);
        }
    }
    engine_in(&tools)
}

impl SpeechService {
    /// Prefer [`ENGINE_DIR_ENV`], then the opt-in dev relay, then `speech-engine/` beside the host
    /// or under `<data_dir>/tools`. Native speech requires [install_self_exec_worker] and an engine
    /// to attach. Requests without a backend fail with HTTP 503.
    pub fn new(data_dir: PathBuf, ui_token: String) -> Arc<Self> {
        let exe_dir = goat2_engine_api::process::current_exe_dir();
        Self::new_with_env(
            data_dir,
            ui_token,
            exe_dir.as_deref(),
            std::env::var_os("GOAT2_ENABLE_SPEECH_RELAY"),
            std::env::var_os(ENGINE_DIR_ENV),
            installed_worker_command(),
        )
    }

    pub(crate) fn new_with_env(
        data_dir: PathBuf,
        ui_token: String,
        exe_dir: Option<&Path>,
        enable_relay_env: Option<OsString>,
        engine_dir_env: Option<OsString>,
        worker: Option<&WorkerCommand>,
    ) -> Arc<Self> {
        let explicit_dir_set = engine_dir_env
            .as_ref()
            .is_some_and(|value| !value.is_empty());
        let relay_backend: Option<Arc<dyn SpeechBackend>> = enable_relay_env
            .filter(|v| v == "1")
            .map(|_| Arc::new(LocalRelaySpeechBackend) as Arc<dyn SpeechBackend>);
        let engine_dir = if explicit_dir_set || relay_backend.is_none() {
            resolve_speech_engine_from(&data_dir, exe_dir, engine_dir_env)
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
        if let (Some(worker), Some(dir)) = (worker, engine_dir) {
            let mut args = worker.args.clone();
            args.push(dir.into_os_string());
            service.attach_backend(Arc::new(helper::HelperSpeechBackend::new(
                &service,
                worker.program.clone(),
                args,
            )));
        }
        service
    }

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
        let live_voice = Arc::new(realtime::LiveVoiceManager::new(data_dir.clone()));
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
            model_removal_active: AtomicBool::new(false),
            active_backend_ops: AtomicUsize::new(0),
            live_voice,
            live_action: std::sync::OnceLock::new(),
        })
    }

    /// Replace the transcription backend for both HTTP and WebSocket requests.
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

    /// Return readiness and reason without recursing into `capability_status()`.
    pub fn local_stt_readiness(&self) -> (bool, Option<String>) {
        if self.is_shutting_down() {
            return (false, Some("Speech service is shutting down.".to_owned()));
        }
        if !self.is_backend_attached() {
            return (false, Some("This build has no speech engine.".to_owned()));
        }
        let selected_model_id = self.settings().model_id;
        let installed = self
            .model(&selected_model_id)
            .is_some_and(|m| self.model_installed(&m));
        if !installed {
            return (false, Some("No voice model is downloaded yet.".to_owned()));
        }
        (true, None)
    }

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
        let live_voice = self.live_voice.capabilities_with_composable(
            backend_attached && state == SpeechCapabilityState::Ready,
            reason.clone(),
        );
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
            live_voice,
        }
    }

    pub fn models_snapshot(&self) -> SpeechModelsResponse {
        SpeechModelsResponse {
            models_dir: SPEECH_MODELS_RELATIVE_DIR.to_owned(),
            models: self.models.list_installed_models(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn audio_capture_lock_path(&self) -> PathBuf {
        audio_lock::default_lock_path(&self.data_dir)
    }

    pub fn try_acquire_audio_capture_lock(
        &self,
        owner: AudioLockOwner,
    ) -> Result<AudioCaptureLock, AudioLockError> {
        AudioCaptureLock::try_acquire_in_data_dir(&self.data_dir, owner)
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

    pub fn live_voice(&self) -> &Arc<realtime::LiveVoiceManager> {
        &self.live_voice
    }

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

    pub(crate) fn is_removing_model(&self) -> bool {
        self.model_removal_active.load(Ordering::SeqCst)
    }

    /// Block model removal through backend check-in, even for calls without a session guard.
    pub(crate) fn try_begin_backend_op(self: &Arc<Self>) -> Result<BackendOpGuard, &'static str> {
        let _sessions = self
            .active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if self.is_removing_model() {
            return Err("Speech model is currently being removed.");
        }
        self.active_backend_ops.fetch_add(1, Ordering::SeqCst);
        Ok(BackendOpGuard {
            service: Arc::clone(self),
        })
    }

    /// Require no sessions, operations or downloads, then block admissions and check-ins until drop.
    pub(crate) fn try_begin_model_removal(
        self: &Arc<Self>,
    ) -> Result<ModelRemovalGuard, &'static str> {
        let sessions = self
            .active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let downloads = self
            .download_state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !sessions.is_empty()
            || self.active_backend_ops.load(Ordering::SeqCst) > 0
            || downloads.cancel.is_some()
            || self.model_removal_active.swap(true, Ordering::SeqCst)
        {
            return Err("speech_busy");
        }
        Ok(ModelRemovalGuard {
            service: Arc::clone(self),
        })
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
        if self.is_shutting_down()
            || self.is_removing_model()
            || !sessions.insert(session_id.clone())
        {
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
        if self.is_removing_model() {
            return Err(SessionRegisterError::Busy);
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

    /// Cancel sessions and downloads and wait up to the drain timeout.
    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        self.live_voice.shutdown().await;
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
            // Kill engines to unblock reads that cannot observe shutdown.
            if let Some(backend) = self.current_backend() {
                backend.kill_all_sessions();
            }
        }
        if let Some(backend) = self.current_backend() {
            backend.shutdown_idle_workers().await;
        }
    }
}

/// Counts a backend operation until worker check-in or retirement completes.
pub(crate) struct BackendOpGuard {
    service: Arc<SpeechService>,
}

impl Drop for BackendOpGuard {
    fn drop(&mut self) {
        let _sessions = self
            .service
            .active_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.service
            .active_backend_ops
            .fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) struct ModelRemovalGuard {
    service: Arc<SpeechService>,
}

impl Drop for ModelRemovalGuard {
    fn drop(&mut self) {
        self.service
            .model_removal_active
            .store(false, Ordering::SeqCst);
    }
}

pub fn router(service: Arc<SpeechService>) -> Router {
    relay::router(service)
}

/// Accept origin-bound single-use tickets, Bearer auth and legacy `?token=` credentials.
pub fn router_with_tickets(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    relay::router_with_tickets(service, tickets)
}

/// Serve speech HTTP and WebSocket routes with ticket and CORS origin validation.
pub fn router_with_tickets_and_guard(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    relay::router_with_tickets_and_guard(service, tickets, http_guard)
}
