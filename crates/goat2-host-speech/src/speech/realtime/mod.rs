//! Unified Realtime Live Voice orchestration (`Thread Live` vs `Bot Live`).
//!
//! Coordinates three clean-room transports under one monotonic turn-ID barge-in
//! engine:
//! 1. `CodexWebrtcV3Byos` — official `codex app-server` WebRTC V3 signaling
//! 2. `ByokRealtime` — the host's explicit `OPENAI_API_KEY` only (server-side WebRTC SDP exchange)
//! 3. `ComposablePipeline` — local STT (`SpeechBackend`) with `EnergyVad` end-of-speech commits
//!
//! Every session is stopped when its WebSocket closes, and reaped when no WebSocket attaches
//! within [`LIVE_VOICE_ATTACH_TIMEOUT`], so a dropped page never keeps the audio lock or a
//! `codex app-server` child alive.
//!
//! Consumer OAuth tokens are NEVER proxied (`CONSUMER_OAUTH_PROXYING_ALLOWED == false`).

pub mod auth_guard;
pub mod byok;
pub mod http;
pub mod turn_gate;
pub mod ws;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    LiveVoiceAuthPolicy, LiveVoiceBargeInRequest, LiveVoiceBargeInResponse, LiveVoiceByokHandshake,
    LiveVoiceByokProvider, LiveVoiceCapabilitiesSnapshot, LiveVoiceMode, LiveVoiceServerEvent,
    LiveVoiceSessionStartRequest, LiveVoiceSessionStartResponse, LiveVoiceSessionState,
    LiveVoiceTransportCapability, LiveVoiceTransportKind,
};
use goat2_engine_codex::realtime::{
    CodexRealtimeBridge, CodexRealtimeError, CodexRealtimeHandshake, CodexRealtimeStartRequest,
    ConversationTextRole, DEFAULT_SDP_HANDSHAKE_TIMEOUT, RealtimeNotification,
    ThreadRealtimeInitialItem, realtime_launch,
};
use tokio::sync::{broadcast, mpsc};

use crate::speech::{AudioCaptureKind, AudioCaptureLock, AudioLockOwner, SpeechService};

use self::auth_guard::CONSUMER_OAUTH_PROXYING_ALLOWED;
use self::byok::{
    ByokRealtimeBroker, ByokRealtimeError, ByokSessionRequest, HttpByokRealtimeBroker,
};
use self::turn_gate::MonotonicTurnGate;

/// Maximum concurrent live voice sessions per host.
pub const LIVE_VOICE_MAX_CONCURRENT_SESSIONS: usize = 4;

/// Route paths mounted by `crates/goat2-host-speech/src/speech/relay/mod.rs`.
pub const LIVE_VOICE_CAPABILITIES_PATH: &str = "/api/speech/live/capabilities";
pub const LIVE_VOICE_SESSIONS_PATH: &str = "/api/speech/live/sessions";
pub const LIVE_VOICE_BARGE_IN_PATH: &str = "/api/speech/live/sessions/{session_id}/barge-in";
pub const LIVE_VOICE_STOP_PATH: &str = "/api/speech/live/sessions/{session_id}/stop";
pub const LIVE_VOICE_WS_PATH: &str = "/ws/speech/live/{session_id}";

/// Default curated voice list shown before a live Codex voice list arrives.
pub const DEFAULT_REALTIME_VOICES: &[&str] = &[
    "marin", "alloy", "ash", "ballad", "cedar", "coral", "echo", "sage", "shimmer", "verse",
];

/// How long a started session may wait for its WebSocket before the host reaps it.
pub const LIVE_VOICE_ATTACH_TIMEOUT: Duration = Duration::from_secs(15);

/// Bounded broadcast capacity for live voice events sent to WS subscribers.
const LIVE_EVENT_CHANNEL_CAPACITY: usize = 128;

/// Result returned by a [`CodexRealtimeStarter`].
pub struct StartedCodexSession {
    pub sdp_answer: String,
    pub realtime_session_id: Option<String>,
    pub voices: Vec<String>,
    pub bridge: Option<CodexRealtimeBridge>,
    pub events: Option<mpsc::Receiver<RealtimeNotification>>,
}

/// Pluggable Codex WebRTC V3 starter (real `codex app-server` or deterministic fake in tests).
#[async_trait]
pub trait CodexRealtimeStarter: Send + Sync {
    fn is_available(&self) -> bool;
    async fn start(
        &self,
        request: CodexRealtimeStartRequest,
    ) -> Result<StartedCodexSession, CodexRealtimeError>;
}

/// Production Codex starter resolving `codex` from the host PATH (never untrusted client paths).
#[derive(Debug, Default)]
pub struct DefaultCodexRealtimeStarter;

fn find_codex_binary() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in goat2_engine_api::path_env::split_paths(&path_var) {
        let candidate = dir.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[async_trait]
impl CodexRealtimeStarter for DefaultCodexRealtimeStarter {
    fn is_available(&self) -> bool {
        find_codex_binary().is_some()
    }

    async fn start(
        &self,
        request: CodexRealtimeStartRequest,
    ) -> Result<StartedCodexSession, CodexRealtimeError> {
        let Some(program) = find_codex_binary() else {
            return Err(CodexRealtimeError::Spawn(
                "codex CLI is not installed on this host PATH".into(),
            ));
        };
        let launch = realtime_launch(program);
        let CodexRealtimeHandshake {
            bridge,
            realtime_session_id,
            sdp_answer,
            voices,
            events,
            ..
        } = CodexRealtimeBridge::spawn_and_start(launch, request).await?;
        Ok(StartedCodexSession {
            sdp_answer,
            realtime_session_id,
            voices,
            bridge: Some(bridge),
            events: Some(events),
        })
    }
}

/// Errors produced by [`LiveVoiceManager`].
#[derive(Debug, thiserror::Error)]
pub enum LiveVoiceError {
    #[error("{0}")]
    InvalidRequest(String),
    #[error("speech service is shutting down")]
    ShuttingDown,
    #[error("live voice session capacity reached")]
    CapacityReached,
    #[error("audio capture is busy: {0}")]
    AudioBusy(String),
    #[error("live voice session not found")]
    NotFound,
    #[error("consumer OAuth token proxying is forbidden: {0}")]
    AuthForbidden(String),
    #[error("transport unavailable: {0}")]
    Unavailable(String),
    #[error("upstream live voice error: {0}")]
    Upstream(String),
}

/// Active live voice session tracked by [`LiveVoiceManager`].
pub struct LiveVoiceSession {
    pub session_id: String,
    pub mode: LiveVoiceMode,
    pub transport: LiveVoiceTransportKind,
    pub thread_id: Option<String>,
    pub bot_id: Option<String>,
    pub locale: Option<String>,
    pub vad_enabled: bool,
    pub gate: Arc<MonotonicTurnGate>,
    pub events_tx: broadcast::Sender<LiveVoiceServerEvent>,
    audio_lock: Mutex<Option<AudioCaptureLock>>,
    attached: AtomicBool,
    codex_bridge: Mutex<Option<CodexRealtimeBridge>>,
    forwarder: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl LiveVoiceSession {
    pub fn emit_event(&self, event: LiveVoiceServerEvent) {
        let _ = self.events_tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<LiveVoiceServerEvent> {
        self.events_tx.subscribe()
    }

    /// Records that a WebSocket took ownership of this session (it now stops the session when
    /// it closes, so the attach reaper leaves it alone).
    pub(crate) fn mark_attached(&self) {
        self.attached.store(true, Ordering::SeqCst);
    }

    pub fn trigger_barge_in(&self, req: &LiveVoiceBargeInRequest) -> LiveVoiceBargeInResponse {
        let reason = req
            .reason
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("user_barge_in");
        let transition = self.gate.trigger_barge_in(req.expected_turn_id, reason);
        if transition.accepted {
            self.emit_event(LiveVoiceServerEvent::BargeInAck {
                session_id: self.session_id.clone(),
                cancelled_turn_id: transition.cancelled_turn_id,
                active_turn_id: transition.active_turn_id,
                reason: transition.reason.clone(),
            });
            self.emit_event(LiveVoiceServerEvent::StateChanged {
                session_id: self.session_id.clone(),
                turn_id: transition.active_turn_id,
                state: transition.state,
            });
        }
        LiveVoiceBargeInResponse {
            session_id: self.session_id.clone(),
            accepted: transition.accepted,
            cancelled_turn_id: transition.cancelled_turn_id,
            active_turn_id: transition.active_turn_id,
            state: transition.state,
        }
    }

    pub async fn stop(&self, reason: &str) {
        if let Some(handle) = self
            .forwarder
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            handle.abort();
        }
        let bridge = self
            .codex_bridge
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(bridge) = bridge {
            bridge.stop().await;
        }
        // Release the host audio lock before announcing Closed, so the next dictation or Live
        // start never races a session that is already gone.
        drop(
            self.audio_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take(),
        );
        let turn_id = self.gate.active_turn_id();
        self.gate
            .set_state_for_turn(turn_id, LiveVoiceSessionState::Closed);
        self.emit_event(LiveVoiceServerEvent::Closed {
            session_id: self.session_id.clone(),
            reason: reason.to_owned(),
        });
    }
}

/// Host manager for Unified Realtime Live Voice sessions.
pub struct LiveVoiceManager {
    data_dir: PathBuf,
    sessions: Arc<Mutex<HashMap<String, Arc<LiveVoiceSession>>>>,
    attach_timeout: Mutex<Duration>,
    codex_starter: RwLock<Arc<dyn CodexRealtimeStarter>>,
    byok_broker: RwLock<Arc<dyn ByokRealtimeBroker>>,
}

impl LiveVoiceManager {
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            attach_timeout: Mutex::new(LIVE_VOICE_ATTACH_TIMEOUT),
            codex_starter: RwLock::new(Arc::new(DefaultCodexRealtimeStarter)),
            byok_broker: RwLock::new(Arc::new(HttpByokRealtimeBroker::default())),
        }
    }

    /// Replaces the Codex V3 starter (used by tests to inject deterministic mock handshakes).
    pub fn set_codex_starter(&self, starter: Arc<dyn CodexRealtimeStarter>) {
        *self
            .codex_starter
            .write()
            .unwrap_or_else(|p| p.into_inner()) = starter;
    }

    /// Shortens the attach window (tests only need milliseconds).
    pub fn set_attach_timeout(&self, timeout: Duration) {
        *self
            .attach_timeout
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = timeout;
    }

    /// Replaces the BYOK broker (used by tests to inject deterministic mock handshakes).
    pub fn set_byok_broker(&self, broker: Arc<dyn ByokRealtimeBroker>) {
        *self.byok_broker.write().unwrap_or_else(|p| p.into_inner()) = broker;
    }

    pub fn active_session_count(&self) -> usize {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .len()
    }

    pub fn get_session(&self, session_id: &str) -> Option<Arc<LiveVoiceSession>> {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(session_id)
            .cloned()
    }

    /// Builds an honest capabilities snapshot covering all three transports.
    pub fn capabilities(&self, speech: &SpeechService) -> LiveVoiceCapabilitiesSnapshot {
        let (composable_available, composable_reason) = speech.local_stt_readiness();
        self.capabilities_with_composable(composable_available, composable_reason)
    }

    /// Builds a capabilities snapshot given whether local STT is ready for Composable Voice.
    pub(crate) fn capabilities_with_composable(
        &self,
        composable_available: bool,
        composable_reason: Option<String>,
    ) -> LiveVoiceCapabilitiesSnapshot {
        let codex_available = self
            .codex_starter
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .is_available();
        let byok_providers = self
            .byok_broker
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .configured_providers();
        let voices: Vec<String> = DEFAULT_REALTIME_VOICES
            .iter()
            .map(|v| (*v).to_owned())
            .collect();

        LiveVoiceCapabilitiesSnapshot {
            consumer_oauth_proxying_allowed: CONSUMER_OAUTH_PROXYING_ALLOWED,
            modes: vec![LiveVoiceMode::ThreadLive, LiveVoiceMode::BotLive],
            transports: vec![
                LiveVoiceTransportCapability {
                    transport: LiveVoiceTransportKind::CodexWebrtcV3Byos,
                    available: codex_available,
                    auth_policy: LiveVoiceAuthPolicy::OfficialAppServerOnly,
                    reason: (!codex_available)
                        .then(|| "Codex CLI is not installed on this host PATH.".into()),
                    byok_providers: Vec::new(),
                    voices: voices.clone(),
                },
                LiveVoiceTransportCapability {
                    transport: LiveVoiceTransportKind::ByokRealtime,
                    available: !byok_providers.is_empty(),
                    auth_policy: LiveVoiceAuthPolicy::ExplicitApiKeyOnly,
                    reason: byok_providers.is_empty().then(|| {
                        "Set OPENAI_API_KEY on this host (explicit API keys only; consumer OAuth tokens are never proxied).".into()
                    }),
                    byok_providers,
                    voices: voices.clone(),
                },
                LiveVoiceTransportCapability {
                    transport: LiveVoiceTransportKind::ComposablePipeline,
                    available: composable_available,
                    auth_policy: LiveVoiceAuthPolicy::LocalOnly,
                    reason: (!composable_available).then(|| {
                        composable_reason
                            .unwrap_or_else(|| "Local speech backend is not ready.".into())
                    }),
                    byok_providers: Vec::new(),
                    voices,
                },
            ],
            active_session_count: u32::try_from(self.active_session_count()).unwrap_or(u32::MAX),
            max_concurrent_sessions: u32::try_from(LIVE_VOICE_MAX_CONCURRENT_SESSIONS)
                .unwrap_or(4),
        }
    }

    /// Starts a new `ThreadLive` or `BotLive` session across the requested transport.
    pub async fn start_session(
        &self,
        speech: &SpeechService,
        req: LiveVoiceSessionStartRequest,
    ) -> Result<LiveVoiceSessionStartResponse, LiveVoiceError> {
        if speech.is_shutting_down() {
            return Err(LiveVoiceError::ShuttingDown);
        }

        // Strict mode separation validation: ThreadLive requires threadId; BotLive requires botId.
        match req.mode {
            LiveVoiceMode::ThreadLive => {
                if req
                    .thread_id
                    .as_deref()
                    .is_none_or(|id| id.trim().is_empty())
                {
                    return Err(LiveVoiceError::InvalidRequest(
                        "thread_live mode requires a non-empty threadId".into(),
                    ));
                }
            }
            LiveVoiceMode::BotLive => {
                if req.bot_id.as_deref().is_none_or(|id| id.trim().is_empty()) {
                    return Err(LiveVoiceError::InvalidRequest(
                        "bot_live mode requires a non-empty botId".into(),
                    ));
                }
            }
        }

        if self.active_session_count() >= LIVE_VOICE_MAX_CONCURRENT_SESSIONS {
            return Err(LiveVoiceError::CapacityReached);
        }

        let session_id = format!("live-{}", uuid::Uuid::new_v4().simple());
        let remote_audio = req.remote_audio.unwrap_or(false);
        let audio_lock = if remote_audio {
            None
        } else {
            let owner = AudioLockOwner::current_process(&session_id, AudioCaptureKind::LiveVoice);
            let lock = AudioCaptureLock::try_acquire_in_data_dir(&self.data_dir, owner)
                .map_err(|err| LiveVoiceError::AudioBusy(err.to_string()))?;
            Some(lock)
        };

        let mut sdp_answer: Option<String> = None;
        let mut byok_handshake: Option<LiveVoiceByokHandshake> = None;
        let mut realtime_session_id: Option<String> = None;
        let mut voices: Vec<String> = DEFAULT_REALTIME_VOICES
            .iter()
            .map(|v| (*v).to_owned())
            .collect();
        let mut codex_bridge: Option<CodexRealtimeBridge> = None;
        let mut codex_events: Option<mpsc::Receiver<RealtimeNotification>> = None;

        let auth_policy = match req.transport {
            LiveVoiceTransportKind::CodexWebrtcV3Byos => {
                let sdp_offer = req
                    .sdp_offer
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        LiveVoiceError::InvalidRequest(
                            "codex_webrtc_v3_byos requires a non-empty sdpOffer".into(),
                        )
                    })?;
                let starter = self
                    .codex_starter
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let initial_items = req
                    .initial_items
                    .unwrap_or_default()
                    .into_iter()
                    .map(|item| ThreadRealtimeInitialItem {
                        role: match item.role.as_str() {
                            "assistant" => ConversationTextRole::Assistant,
                            "developer" => ConversationTextRole::Developer,
                            _ => ConversationTextRole::User,
                        },
                        text: item.text,
                    })
                    .collect();
                let started = starter
                    .start(CodexRealtimeStartRequest {
                        sdp_offer,
                        voice: req.voice.clone(),
                        model: req.model.clone(),
                        prompt: None,
                        voice_session_id: session_id.clone(),
                        initial_items,
                        client_version: env!("CARGO_PKG_VERSION").to_owned(),
                        sdp_timeout: DEFAULT_SDP_HANDSHAKE_TIMEOUT,
                    })
                    .await
                    .map_err(|err| match err {
                        CodexRealtimeError::Spawn(msg) => LiveVoiceError::Unavailable(msg),
                        other => LiveVoiceError::Upstream(other.to_string()),
                    })?;
                sdp_answer = Some(started.sdp_answer);
                realtime_session_id = started.realtime_session_id;
                if !started.voices.is_empty() {
                    voices = started.voices;
                }
                codex_bridge = started.bridge;
                codex_events = started.events;
                LiveVoiceAuthPolicy::OfficialAppServerOnly
            }
            LiveVoiceTransportKind::ByokRealtime => {
                let provider = req.byok_provider.unwrap_or(LiveVoiceByokProvider::Openai);
                let broker = self
                    .byok_broker
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let handshake = broker
                    .negotiate(ByokSessionRequest {
                        provider,
                        model: req.model.clone(),
                        voice: req.voice.clone(),
                        sdp_offer: req.sdp_offer.clone(),
                    })
                    .await
                    .map_err(|err| match err {
                        ByokRealtimeError::Auth(
                            auth_guard::AuthGuardError::ConsumerOAuthForbidden(reason),
                        ) => LiveVoiceError::AuthForbidden(reason.to_owned()),
                        ByokRealtimeError::Auth(auth_err) => {
                            LiveVoiceError::Unavailable(auth_err.to_string())
                        }
                        ByokRealtimeError::MissingSdpOffer
                        | ByokRealtimeError::InvalidModel
                        | ByokRealtimeError::InvalidVoice => {
                            LiveVoiceError::InvalidRequest(err.to_string())
                        }
                        other => LiveVoiceError::Upstream(other.to_string()),
                    })?;
                let LiveVoiceByokHandshake::WebrtcSdp {
                    sdp_answer: ref answer,
                } = handshake;
                sdp_answer = Some(answer.clone());
                byok_handshake = Some(handshake);
                LiveVoiceAuthPolicy::ExplicitApiKeyOnly
            }
            LiveVoiceTransportKind::ComposablePipeline => {
                if !speech.is_backend_attached() {
                    return Err(LiveVoiceError::Unavailable(
                        "Local speech transcription backend is not attached.".into(),
                    ));
                }
                LiveVoiceAuthPolicy::LocalOnly
            }
        };

        let gate = Arc::new(MonotonicTurnGate::new(LiveVoiceSessionState::Listening));
        let (events_tx, _) = broadcast::channel(LIVE_EVENT_CHANNEL_CAPACITY);
        let turn_id = gate.active_turn_id();

        let forwarder = codex_events.map(|mut rx| {
            let sid = session_id.clone();
            let tx = events_tx.clone();
            let gate = Arc::clone(&gate);
            tokio::spawn(async move {
                while let Some(notif) = rx.recv().await {
                    let current_turn = gate.active_turn_id();
                    let event = match notif {
                        RealtimeNotification::TranscriptDelta { role, delta, .. } => {
                            LiveVoiceServerEvent::TranscriptDelta {
                                session_id: sid.clone(),
                                turn_id: current_turn,
                                role,
                                delta,
                            }
                        }
                        RealtimeNotification::TranscriptDone { role, text, .. } => {
                            LiveVoiceServerEvent::TranscriptDone {
                                session_id: sid.clone(),
                                turn_id: current_turn,
                                role,
                                text,
                            }
                        }
                        RealtimeNotification::OutputAudioDelta { audio, .. } => {
                            if !gate.should_accept_output(current_turn) {
                                continue;
                            }
                            LiveVoiceServerEvent::AssistantAudioDelta {
                                session_id: sid.clone(),
                                turn_id: current_turn,
                                audio_base64: audio.data,
                                sample_rate_hz: audio.sample_rate,
                            }
                        }
                        RealtimeNotification::Error { message, .. } => {
                            LiveVoiceServerEvent::Error {
                                session_id: sid.clone(),
                                code: "codex_realtime_error".into(),
                                message,
                            }
                        }
                        RealtimeNotification::Closed { reason, .. } => {
                            LiveVoiceServerEvent::Closed {
                                session_id: sid.clone(),
                                reason: reason.unwrap_or_else(|| "codex_closed".into()),
                            }
                        }
                        RealtimeNotification::Sdp { sdp, .. } => LiveVoiceServerEvent::SdpAnswer {
                            session_id: sid.clone(),
                            turn_id: current_turn,
                            sdp,
                        },
                        RealtimeNotification::Started { .. } => continue,
                    };
                    let _ = tx.send(event);
                }
            })
        });

        let session = Arc::new(LiveVoiceSession {
            session_id: session_id.clone(),
            mode: req.mode,
            transport: req.transport,
            thread_id: req.thread_id,
            bot_id: req.bot_id,
            locale: req.locale,
            vad_enabled: req.vad_enabled.unwrap_or(true),
            gate,
            events_tx,
            audio_lock: Mutex::new(audio_lock),
            attached: AtomicBool::new(false),
            codex_bridge: Mutex::new(codex_bridge),
            forwarder: Mutex::new(forwarder),
        });

        let inserted = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            if sessions.len() >= LIVE_VOICE_MAX_CONCURRENT_SESSIONS {
                false
            } else {
                sessions.insert(session_id.clone(), Arc::clone(&session));
                true
            }
        };
        if !inserted {
            session.stop("capacity_reached").await;
            return Err(LiveVoiceError::CapacityReached);
        }
        self.spawn_attach_reaper(&session);

        Ok(LiveVoiceSessionStartResponse {
            session_id,
            mode: req.mode,
            transport: req.transport,
            state: LiveVoiceSessionState::Listening,
            turn_id,
            sdp_answer,
            byok_handshake,
            realtime_session_id,
            voices,
            auth_policy,
            consumer_oauth_proxying_allowed: CONSUMER_OAUTH_PROXYING_ALLOWED,
        })
    }

    /// Stops the session if no WebSocket attached within the attach window: a page that
    /// started a session and then went away (reload, cancel, crash) must not keep the
    /// audio lock or a Codex child alive until host restart.
    fn spawn_attach_reaper(&self, session: &Arc<LiveVoiceSession>) {
        let timeout = *self
            .attach_timeout
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let sessions = Arc::clone(&self.sessions);
        let weak: Weak<LiveVoiceSession> = Arc::downgrade(session);
        let session_id = session.session_id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            let Some(session) = weak.upgrade() else {
                return;
            };
            if session.attached.load(Ordering::SeqCst) {
                return;
            }
            let removed = sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&session_id);
            if removed.is_some() {
                session.stop("attach_timeout").await;
            }
        });
    }

    pub fn barge_in(
        &self,
        session_id: &str,
        req: &LiveVoiceBargeInRequest,
    ) -> Result<LiveVoiceBargeInResponse, LiveVoiceError> {
        let Some(session) = self.get_session(session_id) else {
            return Err(LiveVoiceError::NotFound);
        };
        Ok(session.trigger_barge_in(req))
    }

    pub async fn stop_session(&self, session_id: &str, reason: &str) -> Result<(), LiveVoiceError> {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(session_id);
        let Some(session) = session else {
            return Err(LiveVoiceError::NotFound);
        };
        session.stop(reason).await;
        Ok(())
    }

    /// Drains and stops every active live voice session during host shutdown.
    pub async fn shutdown(&self) {
        let active: Vec<Arc<LiveVoiceSession>> = {
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            sessions.drain().map(|(_, s)| s).collect()
        };
        for session in active {
            session.stop("host_shutdown").await;
        }
    }
}

#[cfg(test)]
mod tests;
