//! Bidirectional `/ws/speech/live/v2/{session_id}` binary PCM16 + JSON control/barge-in
//! transport session handle built on [`PenTransportManager`] and [`LiveVoiceSession`].

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_client_core::domains::live_voice::{
    LIVE_VOICE_SCHEMA_VERSION, LiveVoiceAction, LiveVoiceEvent, LiveVoiceSession,
    parse_live_v2_started,
};

use super::{FfiLiveVoiceEnvelope, FfiLiveVoiceError, FfiLiveVoiceState, to_json_string};
use crate::pen_transport_ffi::device_stream_binary::validate_live_voice_pcm16;
use crate::pen_transport_ffi::{
    PenCloseEvent, PenListenerError, PenOpenOptions, PenPathKind, PenSocketListener,
    PenTransportManager, is_live_voice_v2_route,
};

const MIN_LIVE_VOICE_SAMPLE_RATE_HZ: i32 = 8_000;
const MAX_LIVE_VOICE_SAMPLE_RATE_HZ: i32 = 48_000;
const MAX_LIVE_VOICE_DOWNLINK_PCM_BYTES: usize = 256 * 1024;
const SAFE_LIVE_VOICE_LISTENER_FAILURE: &str =
    "foreign live voice listener raised an unexpected exception";

/// One validated downlink PCM16 audio chunk delivered from `/ws/speech/live/v2/{session_id}`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveVoiceAudioChunk {
    pub pcm16: Vec<u8>,
    pub sample_rate_hz: i32,
    pub output_generation: Option<String>,
    pub sequence: i64,
}

/// Terminal close notification for [`LiveVoiceV2TransportHandle`] (signed ints only per ABI Diet).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveVoiceTransportClose {
    pub code: i32,
    pub reason: String,
    pub clean: bool,
    pub refusal_reason: Option<String>,
}

/// Live telemetry snapshot for [`LiveVoiceV2TransportHandle`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLiveVoiceTransportStats {
    pub state: FfiLiveVoiceState,
    pub revision: i64,
    pub socket_open: bool,
    pub sample_rate_hz: i32,
    pub uplink_frames_sent: i64,
    pub uplink_bytes_sent: i64,
    pub downlink_frames_received: i64,
    pub downlink_bytes_received: i64,
    pub downlink_frames_dropped_cut: i64,
    pub controls_sent: i64,
    pub barge_in_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiLiveVoiceListenerError {
    #[error("live voice listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiLiveVoiceListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: SAFE_LIVE_VOICE_LISTENER_FAILURE.to_owned(),
        }
    }
}

/// Foreign listener implemented by iOS (`LiveVoiceV2SessionController.swift`) and Android
/// (`GoatBotVoiceControls.kt` / `LiveVoiceV2WireClient.kt`) to receive bidirectional audio and
/// control events from `/ws/speech/live/v2/{session_id}` with zero locks held during callbacks.
#[uniffi::export(foreign)]
pub trait LiveVoiceV2TransportListener: Send + Sync {
    fn on_open(&self, path: PenPathKind) -> Result<(), FfiLiveVoiceListenerError>;

    fn on_audio_downlink(
        &self,
        chunk: FfiLiveVoiceAudioChunk,
    ) -> Result<(), FfiLiveVoiceListenerError>;

    fn on_event(&self, envelope: FfiLiveVoiceEnvelope) -> Result<(), FfiLiveVoiceListenerError>;

    fn on_barge_in_cut(
        &self,
        output_generation: Option<String>,
    ) -> Result<(), FfiLiveVoiceListenerError>;

    fn on_close(&self, event: FfiLiveVoiceTransportClose) -> Result<(), FfiLiveVoiceListenerError>;
}

struct LiveVoiceTransportState {
    session: LiveVoiceSession,
    sample_rate_hz: i32,
    active_socket_id: Option<String>,
    last_socket_id: Option<String>,
    active_generation: u64,
    socket_open: bool,
    uplink_frames_sent: i64,
    uplink_bytes_sent: i64,
    downlink_frames_received: i64,
    downlink_bytes_received: i64,
    downlink_frames_dropped_cut: i64,
    controls_sent: i64,
    barge_in_count: i64,
}

impl LiveVoiceTransportState {
    fn envelope(&self, payload_json: String) -> FfiLiveVoiceEnvelope {
        FfiLiveVoiceEnvelope {
            schema_version: LIVE_VOICE_SCHEMA_VERSION,
            revision: self.session.revision(),
            state: self.session.state().into(),
            payload_json,
        }
    }

    fn stats(&self) -> FfiLiveVoiceTransportStats {
        FfiLiveVoiceTransportStats {
            state: self.session.state().into(),
            revision: self.session.revision(),
            socket_open: self.socket_open,
            sample_rate_hz: self.sample_rate_hz,
            uplink_frames_sent: self.uplink_frames_sent,
            uplink_bytes_sent: self.uplink_bytes_sent,
            downlink_frames_received: self.downlink_frames_received,
            downlink_bytes_received: self.downlink_bytes_received,
            downlink_frames_dropped_cut: self.downlink_frames_dropped_cut,
            controls_sent: self.controls_sent,
            barge_in_count: self.barge_in_count,
        }
    }

    fn ingest_downlink_pcm16(
        &mut self,
        pcm16: Vec<u8>,
    ) -> Result<Option<FfiLiveVoiceAudioChunk>, FfiLiveVoiceError> {
        if pcm16.is_empty()
            || pcm16.len() > MAX_LIVE_VOICE_DOWNLINK_PCM_BYTES
            || !pcm16.len().is_multiple_of(2)
        {
            return Err(FfiLiveVoiceError::ProtocolError {
                code: "invalid_pcm_frame".to_owned(),
                reason: "downlink PCM16 frame must be non-empty, even-byte, and <= 256 KiB"
                    .to_owned(),
            });
        }
        let snap = self.session.snapshot();
        if snap.cut_active || !snap.state.is_live_audio() {
            self.downlink_frames_dropped_cut = self.downlink_frames_dropped_cut.saturating_add(1);
            return Ok(None);
        }
        self.downlink_frames_received = self.downlink_frames_received.saturating_add(1);
        self.downlink_bytes_received = self
            .downlink_bytes_received
            .saturating_add(pcm16.len() as i64);
        Ok(Some(FfiLiveVoiceAudioChunk {
            pcm16,
            sample_rate_hz: self.sample_rate_hz,
            output_generation: snap.active_output_generation,
            sequence: self.downlink_frames_received,
        }))
    }
}

struct LiveVoiceV2SocketAdapter {
    transport: Arc<PenTransportManager>,
    inner: Arc<Mutex<LiveVoiceTransportState>>,
    listener: Arc<dyn LiveVoiceV2TransportListener>,
}

fn invoke_voice_listener(
    f: impl FnOnce() -> Result<(), FfiLiveVoiceListenerError>,
) -> Result<(), PenListenerError> {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(PenListenerError::Failed {
            reason: err.to_string(),
        }),
        Err(_) => Err(PenListenerError::Failed {
            reason: SAFE_LIVE_VOICE_LISTENER_FAILURE.to_owned(),
        }),
    }
}

fn run_live_voice_contained<T>(
    f: impl FnOnce() -> Result<T, FfiLiveVoiceError>,
) -> Result<T, FfiLiveVoiceError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).map_err(|_| FfiLiveVoiceError::ProtocolError {
        code: "internal_panic".to_owned(),
        reason: "live voice transport operation panicked".to_owned(),
    })?
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

impl PenSocketListener for LiveVoiceV2SocketAdapter {
    fn on_open(
        &self,
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        let (matched, envelope) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_socket_id.as_deref() == Some(socket_id.as_str())
                && guard.active_generation == generation
            {
                guard.socket_open = true;
                let env = guard
                    .session
                    .apply(LiveVoiceEvent::MediaConnected)
                    .ok()
                    .and_then(|tr| to_json_string(&tr).ok())
                    .map(|json| guard.envelope(json));
                (true, env)
            } else {
                (false, None)
            }
        };
        if !matched {
            return Ok(());
        }
        invoke_voice_listener(|| self.listener.on_open(path))?;
        if let Some(env) = envelope {
            invoke_voice_listener(|| self.listener.on_event(env))?;
        }
        Ok(())
    }

    fn on_text_frame(
        &self,
        socket_id: String,
        generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        let (envelope, outbound_controls, cut_gens, should_close) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_socket_id.as_deref() != Some(socket_id.as_str())
                || guard.active_generation != generation
            {
                return Ok(());
            }
            let Ok(transition) = guard.session.apply(LiveVoiceEvent::IngestServerFrame {
                raw_json: text,
                now_ms: current_unix_ms(),
            }) else {
                return Ok(());
            };
            let mut controls = Vec::new();
            let mut cuts = Vec::new();
            let mut close_now = false;
            for action in &transition.actions {
                match action {
                    LiveVoiceAction::SendControlFrame { raw_json } => {
                        controls.push(raw_json.clone());
                    }
                    LiveVoiceAction::CutLocalAudio { output_generation } => {
                        cuts.push(output_generation.clone());
                    }
                    LiveVoiceAction::CloseTransport => {
                        close_now = true;
                    }
                    _ => {}
                }
            }
            if close_now {
                guard.socket_open = false;
                guard.active_socket_id = None;
            }
            let envelope = to_json_string(&transition)
                .ok()
                .map(|payload_json| guard.envelope(payload_json));
            (envelope, controls, cuts, close_now)
        };
        for raw in outbound_controls {
            if self
                .transport
                .send_live_voice_control(socket_id.clone(), raw)
                .is_ok()
            {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.controls_sent = guard.controls_sent.saturating_add(1);
            }
        }
        if should_close {
            let _ = self
                .transport
                .close_socket(socket_id, 1000, "session_ended".to_owned());
        }
        for cut_gen in cut_gens {
            invoke_voice_listener(|| self.listener.on_barge_in_cut(cut_gen))?;
        }
        if let Some(envelope) = envelope {
            invoke_voice_listener(|| self.listener.on_event(envelope))?;
        }
        Ok(())
    }

    fn on_binary_frame(
        &self,
        socket_id: String,
        generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        let result = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_socket_id.as_deref() != Some(socket_id.as_str())
                || guard.active_generation != generation
            {
                return Ok(());
            }
            guard.ingest_downlink_pcm16(data)
        };
        match result {
            Ok(Some(audio)) => invoke_voice_listener(|| self.listener.on_audio_downlink(audio)),
            Ok(None) => Ok(()),
            Err(err) => Err(PenListenerError::Failed {
                reason: err.to_string(),
            }),
        }
    }

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        let should_notify = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let is_current = guard.active_socket_id.as_deref() == Some(event.socket_id.as_str())
                && guard.active_generation == event.generation;
            if is_current {
                guard.socket_open = false;
                guard.active_socket_id = None;
                guard.last_socket_id = None;
                if guard.session.state().is_active() {
                    let _ = if event.clean {
                        guard.session.apply(LiveVoiceEvent::EndSession {
                            reason: Some("transport_closed".to_owned()),
                        })
                    } else {
                        guard.session.apply(LiveVoiceEvent::TransportDropped {
                            recoverable: false,
                            retry_after_ms: None,
                            reason: if event.reason.is_empty() {
                                None
                            } else {
                                Some(event.reason.clone())
                            },
                        })
                    };
                }
                true
            } else if guard.active_socket_id.is_none()
                && guard.last_socket_id.as_deref() == Some(event.socket_id.as_str())
                && guard.active_generation == event.generation
            {
                guard.last_socket_id = None;
                true
            } else {
                false
            }
        };
        if !should_notify {
            return Ok(());
        }
        let close_ev = FfiLiveVoiceTransportClose {
            code: i32::from(event.code),
            reason: event.reason,
            clean: event.clean,
            refusal_reason: event.refusal_reason,
        };
        invoke_voice_listener(|| self.listener.on_close(close_ev))
    }
}

/// Sync-only UniFFI session handle combining [`LiveVoiceSession`] with [`PenTransportManager`]
/// for bidirectional `/ws/speech/live/v2/{session_id}` binary PCM16 uplink/downlink + JSON
/// control and barge-in events.
#[derive(uniffi::Object)]
pub struct LiveVoiceV2TransportHandle {
    transport: Option<Arc<PenTransportManager>>,
    inner: Arc<Mutex<LiveVoiceTransportState>>,
}

impl LiveVoiceV2TransportHandle {
    fn build(
        transport: Option<Arc<PenTransportManager>>,
        environment_id: String,
        sample_rate_hz: i32,
    ) -> Result<Arc<Self>, FfiLiveVoiceError> {
        if !(MIN_LIVE_VOICE_SAMPLE_RATE_HZ..=MAX_LIVE_VOICE_SAMPLE_RATE_HZ)
            .contains(&sample_rate_hz)
        {
            return Err(FfiLiveVoiceError::InvalidInput {
                field: "sample_rate_hz".to_owned(),
                reason: format!(
                    "sample_rate_hz must be {MIN_LIVE_VOICE_SAMPLE_RATE_HZ}..={MAX_LIVE_VOICE_SAMPLE_RATE_HZ}"
                ),
            });
        }
        Ok(Arc::new(Self {
            transport,
            inner: Arc::new(Mutex::new(LiveVoiceTransportState {
                session: LiveVoiceSession::new(environment_id),
                sample_rate_hz,
                active_socket_id: None,
                last_socket_id: None,
                active_generation: 0,
                socket_open: false,
                uplink_frames_sent: 0,
                uplink_bytes_sent: 0,
                downlink_frames_received: 0,
                downlink_bytes_received: 0,
                downlink_frames_dropped_cut: 0,
                controls_sent: 0,
                barge_in_count: 0,
            })),
        }))
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, LiveVoiceTransportState>, FfiLiveVoiceError> {
        self.inner.lock().map_err(|_| FfiLiveVoiceError::Poisoned)
    }

    fn dispatch_and_flush(
        &self,
        event: LiveVoiceEvent,
        close_reason: Option<&str>,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        let is_barge_in = matches!(event, LiveVoiceEvent::TriggerBargeIn { .. });
        let (envelope, socket_id, was_open, controls, should_close) = {
            let mut guard = self.lock_state()?;
            let transition = guard.session.apply(event)?;
            if is_barge_in && transition.accepted {
                guard.barge_in_count = guard.barge_in_count.saturating_add(1);
            }
            let mut controls = Vec::new();
            let mut close_now = close_reason.is_some();
            for action in &transition.actions {
                match action {
                    LiveVoiceAction::SendControlFrame { raw_json } => {
                        controls.push(raw_json.clone());
                    }
                    LiveVoiceAction::CloseTransport => close_now = true,
                    _ => {}
                }
            }
            let payload_json = to_json_string(&transition)?;
            let sid = guard.active_socket_id.clone();
            let open_before = guard.socket_open;
            let env = guard.envelope(payload_json);
            if close_now {
                guard.socket_open = false;
                guard.active_socket_id = None;
            }
            (env, sid, open_before, controls, close_now)
        };
        if let (Some(transport), Some(sid)) = (&self.transport, socket_id) {
            if should_close {
                // Best-effort teardown control frames ONLY when socket was open; never abort
                // before `close_socket` so pending or backpressured sockets can never leak.
                if was_open {
                    for raw in controls {
                        if transport.send_live_voice_control(sid.clone(), raw).is_ok() {
                            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                            guard.controls_sent = guard.controls_sent.saturating_add(1);
                        }
                    }
                }
                let _ = transport.close_socket(
                    sid,
                    1000,
                    close_reason.unwrap_or("session_ended").to_owned(),
                );
            } else {
                for raw in controls {
                    transport
                        .send_live_voice_control(sid.clone(), raw)
                        .map_err(|e| FfiLiveVoiceError::ProtocolError {
                            code: "control_send_failed".to_owned(),
                            reason: e.to_string(),
                        })?;
                    let mut guard = self.lock_state()?;
                    guard.controls_sent = guard.controls_sent.saturating_add(1);
                }
            }
        }
        Ok(envelope)
    }
}

#[uniffi::export]
impl LiveVoiceV2TransportHandle {
    #[uniffi::constructor]
    pub fn new(
        transport: Arc<PenTransportManager>,
        environment_id: String,
        sample_rate_hz: i32,
    ) -> Result<Arc<Self>, FfiLiveVoiceError> {
        run_live_voice_contained(|| Self::build(Some(transport), environment_id, sample_rate_hz))
    }

    #[uniffi::constructor]
    pub fn new_standalone(
        environment_id: String,
        sample_rate_hz: i32,
    ) -> Result<Arc<Self>, FfiLiveVoiceError> {
        run_live_voice_contained(|| Self::build(None, environment_id, sample_rate_hz))
    }

    /// Validates `/ws/speech/live/v2/{session_id}` against `started_json`, primes the
    /// `LiveVoiceSession` binding, and opens the bidirectional Pen WebSocket.
    pub fn open_session(
        &self,
        options: PenOpenOptions,
        target_ref: String,
        started_json: String,
        listener: Arc<dyn LiveVoiceV2TransportListener>,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            let transport =
                self.transport
                    .as_ref()
                    .ok_or_else(|| FfiLiveVoiceError::InvalidInput {
                        field: "transport".to_owned(),
                        reason: "standalone live voice handle has no PenTransportManager"
                            .to_owned(),
                    })?;
            if !is_live_voice_v2_route(&options.ws_path) {
                return Err(FfiLiveVoiceError::InvalidInput {
                    field: "ws_path".to_owned(),
                    reason: "ws_path must target /ws/speech/live/v2/<session_id>".to_owned(),
                });
            }
            let started = parse_live_v2_started(200, &started_json)?;
            let expected_path = format!("/ws/speech/live/v2/{}", started.session_id);
            if options.ws_path != expected_path {
                return Err(FfiLiveVoiceError::InvalidInput {
                    field: "ws_path".to_owned(),
                    reason: "ws_path session_id does not match started_json sessionId".to_owned(),
                });
            }
            let socket_id = options.socket_id.clone();
            let generation = options.generation;
            let envelope = {
                let mut guard = self.lock_state()?;
                if guard.active_socket_id.is_some() {
                    return Err(FfiLiveVoiceError::InvalidTransition {
                        from: guard.session.state().as_str().to_owned(),
                        event: "open_session".to_owned(),
                        reason: "a live voice transport socket is already open".to_owned(),
                    });
                }
                guard.session.apply(LiveVoiceEvent::BeginConnect {
                    target_ref,
                    provider: None,
                    voice: None,
                    model: None,
                })?;
                let tr = guard
                    .session
                    .apply(LiveVoiceEvent::SessionStarted { started })?;
                guard.active_socket_id = Some(socket_id.clone());
                guard.last_socket_id = Some(socket_id.clone());
                guard.active_generation = generation;
                guard.socket_open = false;
                let payload_json = to_json_string(&tr)?;
                guard.envelope(payload_json)
            };
            let adapter = Arc::new(LiveVoiceV2SocketAdapter {
                transport: Arc::clone(transport),
                inner: Arc::clone(&self.inner),
                listener,
            });
            if let Err(err) = transport.open_socket(options, adapter) {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if guard.active_socket_id.as_deref() == Some(socket_id.as_str())
                    && guard.active_generation == generation
                {
                    guard.active_socket_id = None;
                    guard.last_socket_id = None;
                    guard.socket_open = false;
                    let _ = guard.session.apply(LiveVoiceEvent::FailSession {
                        code: "open_failed".to_owned(),
                        reason: err.to_string(),
                    });
                }
                return Err(FfiLiveVoiceError::ProtocolError {
                    code: "open_failed".to_owned(),
                    reason: err.to_string(),
                });
            }
            Ok(envelope)
        })
    }

    /// Sends validated PCM16 audio uplink frames (`<= 64 KiB`, chunked at 16 KiB) on the open
    /// `/ws/speech/live/v2/` socket. Returns `0` silently when muted.
    pub fn send_pcm16_uplink(&self, pcm16: Vec<u8>) -> Result<i32, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            let _ =
                validate_live_voice_pcm16(&pcm16).map_err(|e| FfiLiveVoiceError::InvalidInput {
                    field: "pcm16".to_owned(),
                    reason: e.to_string(),
                })?;
            let socket_id = {
                let guard = self.lock_state()?;
                let snap = guard.session.snapshot();
                if snap.muted {
                    return Ok(0);
                }
                if !guard.socket_open || !snap.state.is_live_audio() || !snap.mic_active {
                    return Err(FfiLiveVoiceError::InvalidTransition {
                        from: snap.state.as_str().to_owned(),
                        event: "send_pcm16_uplink".to_owned(),
                        reason: "live voice audio uplink requires an open active session"
                            .to_owned(),
                    });
                }
                guard.active_socket_id.clone().ok_or_else(|| {
                    FfiLiveVoiceError::InvalidTransition {
                        from: snap.state.as_str().to_owned(),
                        event: "send_pcm16_uplink".to_owned(),
                        reason: "no active live voice socket".to_owned(),
                    }
                })?
            };
            let transport =
                self.transport
                    .as_ref()
                    .ok_or_else(|| FfiLiveVoiceError::InvalidInput {
                        field: "transport".to_owned(),
                        reason: "standalone live voice handle has no PenTransportManager"
                            .to_owned(),
                    })?;
            let byte_len = pcm16.len() as i64;
            let frames = transport
                .send_live_voice_pcm16(socket_id, pcm16)
                .map_err(|e| FfiLiveVoiceError::ProtocolError {
                    code: "pcm_send_failed".to_owned(),
                    reason: e.to_string(),
                })?;
            let mut guard = self.lock_state()?;
            guard.uplink_frames_sent = guard.uplink_frames_sent.saturating_add(i64::from(frames));
            guard.uplink_bytes_sent = guard.uplink_bytes_sent.saturating_add(byte_len);
            Ok(frames as i32)
        })
    }

    pub fn trigger_barge_in(
        &self,
        reason: Option<String>,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(
                LiveVoiceEvent::TriggerBargeIn {
                    reason,
                    expected_output_generation: None,
                    expected_turn_id: None,
                },
                None,
            )
        })
    }

    pub fn send_typed_input(
        &self,
        text: String,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(LiveVoiceEvent::TypedInput { text }, None)
        })
    }

    pub fn decide_approval(
        &self,
        request_id: String,
        approve: bool,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(
                LiveVoiceEvent::DecideApproval {
                    request_id,
                    approve,
                },
                None,
            )
        })
    }

    pub fn cancel_job(&self, job_id: String) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(LiveVoiceEvent::CancelJob { job_id }, None)
        })
    }

    pub fn send_control_json(&self, control_json: String) -> Result<(), FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            let socket_id = {
                let guard = self.lock_state()?;
                if !guard.socket_open {
                    return Err(FfiLiveVoiceError::InvalidTransition {
                        from: guard.session.state().as_str().to_owned(),
                        event: "send_control_json".to_owned(),
                        reason: "live voice socket is not open".to_owned(),
                    });
                }
                guard.active_socket_id.clone().ok_or_else(|| {
                    FfiLiveVoiceError::InvalidTransition {
                        from: guard.session.state().as_str().to_owned(),
                        event: "send_control_json".to_owned(),
                        reason: "no active live voice socket".to_owned(),
                    }
                })?
            };
            let transport =
                self.transport
                    .as_ref()
                    .ok_or_else(|| FfiLiveVoiceError::InvalidInput {
                        field: "transport".to_owned(),
                        reason: "standalone live voice handle has no PenTransportManager"
                            .to_owned(),
                    })?;
            transport
                .send_live_voice_control(socket_id, control_json)
                .map_err(|e| FfiLiveVoiceError::ProtocolError {
                    code: "control_send_failed".to_owned(),
                    reason: e.to_string(),
                })?;
            let mut guard = self.lock_state()?;
            guard.controls_sent = guard.controls_sent.saturating_add(1);
            Ok(())
        })
    }

    pub fn set_muted(&self, muted: bool) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(LiveVoiceEvent::SetMuted { muted }, None)
        })
    }

    pub fn on_app_backgrounded(&self) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(LiveVoiceEvent::AppBackgrounded, Some("background"))
        })
    }

    pub fn end_session(
        &self,
        reason: Option<String>,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            let close_reason = reason.clone().unwrap_or_else(|| "user_end".to_owned());
            self.dispatch_and_flush(LiveVoiceEvent::EndSession { reason }, Some(&close_reason))
        })
    }

    /// Validates and gates one downlink PCM16 frame (automatically dropping stale frames while a
    /// barge-in audio cut is active).
    pub fn ingest_downlink_pcm16(
        &self,
        pcm16: Vec<u8>,
    ) -> Result<Option<FfiLiveVoiceAudioChunk>, FfiLiveVoiceError> {
        run_live_voice_contained(|| self.lock_state()?.ingest_downlink_pcm16(pcm16))
    }

    /// Ingests one Live v2 server JSON frame and flushes any generated control frames (e.g. resync).
    pub fn ingest_server_frame(
        &self,
        raw_json: String,
        now_ms: i64,
    ) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            self.dispatch_and_flush(LiveVoiceEvent::IngestServerFrame { raw_json, now_ms }, None)
        })
    }

    pub fn snapshot_json(&self) -> Result<FfiLiveVoiceEnvelope, FfiLiveVoiceError> {
        run_live_voice_contained(|| {
            let guard = self.lock_state()?;
            let snap = guard.session.snapshot();
            let payload_json = to_json_string(&snap)?;
            Ok(guard.envelope(payload_json))
        })
    }

    pub fn stats(&self) -> Result<FfiLiveVoiceTransportStats, FfiLiveVoiceError> {
        run_live_voice_contained(|| Ok(self.lock_state()?.stats()))
    }
}

#[cfg(test)]
impl LiveVoiceV2TransportHandle {
    pub(crate) fn attach_test_open_session(
        &self,
        socket_id: &str,
        target_ref: &str,
        started_json: &str,
    ) -> Result<(), FfiLiveVoiceError> {
        let started = parse_live_v2_started(200, started_json)?;
        let mut guard = self.lock_state()?;
        guard.session.apply(LiveVoiceEvent::BeginConnect {
            target_ref: target_ref.to_owned(),
            provider: None,
            voice: None,
            model: None,
        })?;
        guard
            .session
            .apply(LiveVoiceEvent::SessionStarted { started })?;
        guard.session.apply(LiveVoiceEvent::MediaConnected)?;
        guard.active_socket_id = Some(socket_id.to_owned());
        guard.last_socket_id = Some(socket_id.to_owned());
        guard.active_generation = 1;
        guard.socket_open = true;
        Ok(())
    }

    pub(crate) fn attach_test_open_session_gen(
        &self,
        socket_id: &str,
        generation: u64,
        target_ref: &str,
        started_json: &str,
    ) -> Result<(), FfiLiveVoiceError> {
        let started = parse_live_v2_started(200, started_json)?;
        let mut guard = self.lock_state()?;
        guard.session.apply(LiveVoiceEvent::BeginConnect {
            target_ref: target_ref.to_owned(),
            provider: None,
            voice: None,
            model: None,
        })?;
        guard
            .session
            .apply(LiveVoiceEvent::SessionStarted { started })?;
        guard.session.apply(LiveVoiceEvent::MediaConnected)?;
        guard.active_socket_id = Some(socket_id.to_owned());
        guard.last_socket_id = Some(socket_id.to_owned());
        guard.active_generation = generation;
        guard.socket_open = true;
        Ok(())
    }

    pub(crate) fn attach_test_pending_session(
        &self,
        socket_id: &str,
        generation: u64,
        target_ref: &str,
        started_json: &str,
    ) -> Result<(), FfiLiveVoiceError> {
        let started = parse_live_v2_started(200, started_json)?;
        let mut guard = self.lock_state()?;
        guard.session.apply(LiveVoiceEvent::BeginConnect {
            target_ref: target_ref.to_owned(),
            provider: None,
            voice: None,
            model: None,
        })?;
        guard
            .session
            .apply(LiveVoiceEvent::SessionStarted { started })?;
        guard.active_socket_id = Some(socket_id.to_owned());
        guard.last_socket_id = Some(socket_id.to_owned());
        guard.active_generation = generation;
        guard.socket_open = false;
        Ok(())
    }

    pub(crate) fn test_adapter(
        &self,
        listener: Arc<dyn LiveVoiceV2TransportListener>,
    ) -> Arc<dyn PenSocketListener> {
        Arc::new(LiveVoiceV2SocketAdapter {
            transport: Arc::clone(self.transport.as_ref().expect("transport")),
            inner: Arc::clone(&self.inner),
            listener,
        })
    }
}
