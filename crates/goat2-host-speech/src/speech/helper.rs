//! Per-session supervisor for the speech worker (`goat2-host --speech-worker <engine dir>`,
//! [super::worker]), backed by [`WarmWorkerPool`] for low-latency resident reuse across turns.

use super::vad::{VadConfig, trim_silence_pcm16};
use super::warm_pool::{
    WarmPoolConfig, WarmPoolStats, WarmWorker, WarmWorkerPool, WorkerProcessRegistry,
    WorkerRequestError,
};
use super::{
    ActiveAccelerator, BackendOpGuard, SpeechAcceleration, SpeechBackend, SpeechBackendError,
    SpeechService, SpeechSessionConfig,
};
use async_trait::async_trait;
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::Mutex as AsyncMutex;

fn max_audio(rate: u32) -> usize {
    rate as usize * 2 * 60 * 5
}

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_LOAD_TIMEOUT: Duration = Duration::from_secs(15);
type Slot = Arc<AsyncMutex<Option<Session>>>;

pub struct HelperSpeechBackend {
    service: Weak<SpeechService>,
    program: PathBuf,
    args: Vec<OsString>,
    request_timeout: Duration,
    load_timeout: Duration,
    sessions: Mutex<HashMap<String, Slot>>,
    procs: Arc<WorkerProcessRegistry>,
    warm_pool: WarmWorkerPool,
    vad_config: Option<VadConfig>,
}

struct Session {
    worker: WarmWorker,
    streaming: bool,
    audio: Vec<u8>,
    _op_guard: BackendOpGuard,
}

fn failed(message: &str) -> SpeechBackendError {
    SpeechBackendError::Failed(message.to_owned())
}

impl HelperSpeechBackend {
    /// A backend that supervises `program args...` (the worker command plus its engine folder),
    /// retaining one healthy warm worker across dictation turns according to
    /// [`WarmPoolConfig::from_env`].
    pub fn new(service: &Arc<SpeechService>, program: PathBuf, args: Vec<OsString>) -> Self {
        let procs = Arc::new(WorkerProcessRegistry::default());
        let warm_pool = WarmWorkerPool::new(
            WarmPoolConfig::from_env(),
            Arc::clone(&procs),
            Some(service.subscribe_shutdown()),
        );
        Self {
            service: Arc::downgrade(service),
            program,
            args,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            load_timeout: DEFAULT_LOAD_TIMEOUT,
            sessions: Mutex::new(HashMap::new()),
            procs,
            warm_pool,
            vad_config: None,
        }
    }

    /// Replaces the warm worker pool configuration (for example, to customize idle TTL or disable
    /// warm reuse with `Duration::ZERO`).
    #[must_use]
    pub fn with_warm_pool_config(mut self, config: WarmPoolConfig) -> Self {
        let shutdown_rx = self
            .service
            .upgrade()
            .map(|service| service.subscribe_shutdown());
        self.warm_pool = WarmWorkerPool::new(config, Arc::clone(&self.procs), shutdown_rx);
        self
    }

    /// Enables pure-Rust energy/RMS VAD silence trimming on one-shot and non-streaming dictation
    /// buffers before encoding and sending PCM16 to the worker.
    #[must_use]
    pub fn with_vad_config(mut self, config: VadConfig) -> Self {
        self.vad_config = Some(config.normalized());
        self
    }

    /// Returns a reference to the underlying [`WarmWorkerPool`].
    #[must_use]
    pub fn warm_pool(&self) -> &WarmWorkerPool {
        &self.warm_pool
    }

    /// Returns observable warm worker pool statistics.
    #[must_use]
    pub fn warm_pool_stats(&self) -> WarmPoolStats {
        self.warm_pool.stats()
    }

    #[cfg(test)]
    pub(crate) fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    fn slot(&self, id: &str) -> Slot {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(id.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(None)))
            .clone()
    }

    fn remove_slot_if_same(&self, id: &str, slot: &Slot) {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if sessions
            .get(id)
            .is_some_and(|existing| Arc::ptr_eq(existing, slot))
        {
            sessions.remove(id);
        }
    }

    fn resolve_target(
        &self,
    ) -> Result<(PathBuf, &'static str, bool, BackendOpGuard), SpeechBackendError> {
        let service = self
            .service
            .upgrade()
            .ok_or_else(|| failed("Speech service stopped."))?;
        let op_guard = service.try_begin_backend_op().map_err(failed)?;
        let settings = service.settings();
        let model = service
            .model(&settings.model_id)
            .ok_or_else(|| failed("No voice model is downloaded yet."))?;
        if !service.model_installed(&model) {
            return Err(failed("No voice model is downloaded yet."));
        }
        let path = std::fs::canonicalize(service.models().models_dir().join(&model.filename))
            .map_err(|_| failed("No voice model is downloaded yet."))?;
        let preference = if settings.acceleration == SpeechAcceleration::Cpu {
            "cpu"
        } else {
            "auto"
        };
        Ok((path, preference, model.supports_streaming, op_guard))
    }

    async fn spawn_with_fallback(
        &self,
        path: &Path,
        preference: &str,
    ) -> Result<WarmWorker, SpeechBackendError> {
        let attempt = WarmWorker::spawn_and_load(
            &self.procs,
            &self.program,
            &self.args,
            path,
            preference,
            preference,
            self.load_timeout,
        )
        .await;
        match attempt {
            Ok(worker) => Ok(worker),
            Err(_) if preference == "auto" => {
                match WarmWorker::spawn_and_load(
                    &self.procs,
                    &self.program,
                    &self.args,
                    path,
                    preference,
                    "cpu",
                    self.load_timeout,
                )
                .await
                {
                    Ok(worker) => Ok(worker),
                    Err(error) => {
                        let _ = self.warm_pool.record_crash();
                        Err(failed(error))
                    }
                }
            }
            Err(error) => {
                let _ = self.warm_pool.record_crash();
                Err(failed(error))
            }
        }
    }

    async fn acquire_worker(
        &self,
        path: &Path,
        preference: &str,
    ) -> Result<(WarmWorker, bool), SpeechBackendError> {
        if let Some(worker) = self.warm_pool.checkout(path, preference).await {
            return Ok((worker, true));
        }
        self.warm_pool.wait_for_respawn_backoff().await;
        let worker = self.spawn_with_fallback(path, preference).await?;
        Ok((worker, false))
    }

    async fn respawn_after_crash(
        &self,
        path: &Path,
        preference: &str,
    ) -> Result<WarmWorker, SpeechBackendError> {
        let backoff = self.warm_pool.record_crash();
        tracing::warn!(
            backoff_ms = backoff.as_millis() as u64,
            "warm speech worker crashed; respawning after bounded backoff"
        );
        self.warm_pool.wait_for_respawn_backoff().await;
        self.spawn_with_fallback(path, preference).await
    }

    async fn start(
        &self,
        config: &SpeechSessionConfig,
        allow_streaming: bool,
    ) -> Result<Session, SpeechBackendError> {
        if !(8_000..=48_000).contains(&config.sample_rate_hz) {
            return Err(failed("Speech sample rate must be between 8 and 48 kHz."));
        }
        let (path, preference, model_supports_streaming, op_guard) = self.resolve_target()?;
        let (mut worker, reused) = self.acquire_worker(&path, preference).await?;
        let mut streaming =
            allow_streaming && model_supports_streaming && worker.supports_streaming();
        if streaming {
            let mut request = json!({"kind": "begin"});
            if let Some(language) = language(config) {
                request["language"] = json!(language);
            }
            match worker.request(request.clone(), self.request_timeout).await {
                Ok(_) => {}
                Err(err) if reused && err.is_transport() => {
                    drop(worker);
                    let mut fresh = self.respawn_after_crash(&path, preference).await?;
                    streaming =
                        allow_streaming && model_supports_streaming && fresh.supports_streaming();
                    if streaming {
                        fresh
                            .request(request, self.request_timeout)
                            .await
                            .map_err(|e| failed(e.message()))?;
                    }
                    worker = fresh;
                }
                Err(err) => return Err(failed(err.message())),
            }
        }
        Ok(Session {
            worker,
            streaming,
            audio: Vec::new(),
            _op_guard: op_guard,
        })
    }

    async fn checkin_if_allowed(&self, worker: WarmWorker) {
        self.warm_pool
            .checkin_if(worker, || {
                self.service.upgrade().is_some_and(|service| {
                    !service.is_removing_model() && !service.is_shutting_down()
                })
            })
            .await;
    }

    fn apply_optional_vad<'a>(&self, sample_rate_hz: u32, pcm16: &'a [u8]) -> Option<&'a [u8]> {
        let Some(cfg) = &self.vad_config else {
            return Some(pcm16);
        };
        let mut adjusted = cfg.clone();
        adjusted.sample_rate_hz = sample_rate_hz;
        let trimmed = trim_silence_pcm16(pcm16, &adjusted);
        trimmed.speech_detected.then_some(trimmed.trimmed)
    }
}

fn language(config: &SpeechSessionConfig) -> Option<&str> {
    config
        .locale
        .as_deref()
        .and_then(|s| s.split('-').next())
        .filter(|s| !s.is_empty())
}

fn parse_transcribe_text(reply: &Value) -> Result<String, SpeechBackendError> {
    reply
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| failed("Invalid speech engine response."))
}

fn build_transcribe_request(config: &SpeechSessionConfig, pcm16: &[u8]) -> Value {
    let mut request = json!({
        "kind": "transcribe",
        "sampleRateHz": config.sample_rate_hz,
        "pcm16": base64::engine::general_purpose::STANDARD.encode(pcm16),
    });
    if let Some(language) = language(config) {
        request["language"] = json!(language);
    }
    request
}

#[async_trait]
impl SpeechBackend for HelperSpeechBackend {
    fn requires_installed_model(&self) -> bool {
        true
    }

    async fn shutdown_idle_workers(&self) {
        let shutting_down = self
            .service
            .upgrade()
            .is_none_or(|service| service.is_shutting_down());
        if shutting_down {
            self.warm_pool.shutdown().await;
        } else {
            self.warm_pool.evict_idle().await;
        }
    }

    fn kill_all_sessions(&self) {
        let killed = self.warm_pool.kill_all();
        if killed > 0 {
            tracing::warn!(
                killed,
                "ended speech engines that outlived the shutdown drain"
            );
        }
    }

    fn supports_direct_oneshot(&self) -> bool {
        true
    }

    async fn transcribe_oneshot(
        &self,
        config: &SpeechSessionConfig,
        pcm16: &[u8],
    ) -> Result<String, SpeechBackendError> {
        if !(8_000..=48_000).contains(&config.sample_rate_hz) {
            return Err(failed("Speech sample rate must be between 8 and 48 kHz."));
        }
        if pcm16.len() > max_audio(config.sample_rate_hz) {
            return Err(failed("Speech audio exceeds five minutes."));
        }
        let Some(effective_pcm) = self.apply_optional_vad(config.sample_rate_hz, pcm16) else {
            return Ok(String::new());
        };
        let (path, preference, _, _op_guard) = self.resolve_target()?;
        let (mut worker, reused) = self.acquire_worker(&path, preference).await?;
        let request = build_transcribe_request(config, effective_pcm);
        let reply = match worker.request(request.clone(), self.request_timeout).await {
            Ok(reply) => reply,
            Err(err) if reused && err.is_transport() => {
                drop(worker);
                let mut fresh = self.respawn_after_crash(&path, preference).await?;
                let reply = fresh
                    .request(request, self.request_timeout)
                    .await
                    .map_err(|e| failed(e.message()))?;
                worker = fresh;
                reply
            }
            Err(err) => {
                if err.is_transport() {
                    let _ = self.warm_pool.record_crash();
                }
                return Err(failed(err.message()));
            }
        };
        let text = parse_transcribe_text(&reply)?;
        self.checkin_if_allowed(worker).await;
        Ok(text)
    }

    async fn transcribe_chunk(
        &self,
        id: &str,
        config: &SpeechSessionConfig,
        pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        let slot = self.slot(id);
        let mut guard = slot.lock().await;
        // Take ownership out of the slot before any fallible/cancellable work so any error,
        // timeout, or future cancellation drops the Session (killing the wedged/desynced child
        // via `WorkerRegistration::drop` + `kill_on_drop`) instead of retaining a broken process.
        let mut session = match guard.take() {
            Some(session) => session,
            None => match self.start(config, true).await {
                Ok(session) => session,
                Err(err) => {
                    self.remove_slot_if_same(id, &slot);
                    return Err(err);
                }
            },
        };
        if !session.streaming {
            if session.audio.len().saturating_add(pcm16.len()) > max_audio(config.sample_rate_hz) {
                drop(session);
                self.remove_slot_if_same(id, &slot);
                return Err(failed("Speech audio exceeds five minutes."));
            }
            session.audio.extend_from_slice(pcm16);
            *guard = Some(session);
            return Ok(None);
        }
        let reply = match session
            .worker
            .request(
                json!({
                    "kind": "feed",
                    "sampleRateHz": config.sample_rate_hz,
                    "pcm16": base64::engine::general_purpose::STANDARD.encode(pcm16),
                }),
                self.request_timeout,
            )
            .await
        {
            Ok(reply) => reply,
            Err(err) => {
                if matches!(err, WorkerRequestError::Transport(_)) {
                    let _ = self.warm_pool.record_crash();
                }
                drop(session);
                self.remove_slot_if_same(id, &slot);
                return Err(failed(err.message()));
            }
        };
        let preview = match reply.get("preview") {
            Some(Value::Null) => Ok(None),
            Some(preview) => {
                let Some(committed) = preview.get("committed").and_then(Value::as_str) else {
                    drop(session);
                    self.remove_slot_if_same(id, &slot);
                    return Err(failed("Invalid speech engine preview."));
                };
                let Some(tentative) = preview.get("tentative").and_then(Value::as_str) else {
                    drop(session);
                    self.remove_slot_if_same(id, &slot);
                    return Err(failed("Invalid speech engine preview."));
                };
                Ok(Some(format!("{committed}{tentative}").trim().to_owned()))
            }
            None => {
                drop(session);
                self.remove_slot_if_same(id, &slot);
                return Err(failed("Invalid speech engine preview."));
            }
        };
        *guard = Some(session);
        preview
    }

    async fn finish_session(
        &self,
        id: &str,
        config: &SpeechSessionConfig,
        _total_bytes: u64,
        _accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        let slot = self
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id)
            .unwrap_or_else(|| Arc::new(AsyncMutex::new(None)));
        let mut guard = slot.lock().await;
        let mut session = match guard.take() {
            Some(session) => session,
            None => self.start(config, true).await?,
        };
        let request = if session.streaming {
            json!({"kind": "finish"})
        } else {
            let Some(effective_pcm) =
                self.apply_optional_vad(config.sample_rate_hz, &session.audio)
            else {
                self.checkin_if_allowed(session.worker).await;
                return Ok(String::new());
            };
            build_transcribe_request(config, effective_pcm)
        };
        let reply = match session.worker.request(request, self.request_timeout).await {
            Ok(reply) => reply,
            Err(err) => {
                if err.is_transport() {
                    let _ = self.warm_pool.record_crash();
                }
                return Err(failed(err.message()));
            }
        };
        let text = parse_transcribe_text(&reply)?;
        self.checkin_if_allowed(session.worker).await;
        Ok(text)
    }

    async fn cancel_session(&self, id: &str) {
        let slot = self
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(id);
        if let Some(slot) = slot {
            *slot.lock().await = None;
        }
    }
}
