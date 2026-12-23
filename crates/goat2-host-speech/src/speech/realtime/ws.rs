//! Authenticated full-duplex WebSocket endpoint for Unified Realtime Live Voice
//! (`/ws/speech/live/{session_id}`).
//!
//! Handles:
//! - Ticket or Bearer authentication with `HttpGuard` origin validation
//! - Binary PCM16 frames fed into host `EnergyVad` (for automatic VAD barge-in)
//!   and into `SpeechBackend` when running in `ComposablePipeline` mode
//! - JSON control frames (`barge_in`, `assistant_state`, `commit_utterance`, `stop`)
//! - Strict monotonic turn-ID gating: drops any stale event whose `turn_id < active_turn_id`
//! - Composable turns commit on `EnergyVad` end of speech (or an explicit `commit_utterance`)
//! - The socket owns its session: when it closes for any reason the session is stopped,
//!   its open STT turn is cancelled and the host audio lock is released

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LIVE_V2_CLIENT_MAX_BYTES, LiveV2Code, LiveV2Op, LiveVoiceBargeInRequest, LiveVoiceServerEvent,
    LiveVoiceSessionState, LiveVoiceTransportKind,
};
use serde::Deserialize;
use tokio::sync::{broadcast, mpsc, watch};

use crate::auth::ws_ticket::WsTicketStore;
use crate::http_guard::constant_time_token_eq;
use crate::speech::endpoint::{LiveTurn, live_vad};
use crate::speech::relay::{
    MAX_WS_FRAME_BYTES, SpeechRouteState, is_bearer_authorized, is_valid_session_id, json_error,
};
use crate::speech::{EnergyVad, SpeechService, SpeechSessionConfig, VadConfig, VadEventKind};

use super::LiveVoiceSession;
use super::auth_guard::CONSUMER_OAUTH_PROXYING_ALLOWED;

const LIVE_WS_SEND_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
pub(crate) struct LiveWsAuthQuery {
    token: Option<String>,
    ticket: Option<String>,
    #[serde(default, rename = "sampleRateHz")]
    sample_rate_hz: Option<u32>,
}

pub(super) fn v2_authorized(
    state: &SpeechRouteState,
    headers: &HeaderMap,
    query: &LiveWsAuthQuery,
) -> bool {
    let origin = state.http_guard.allowed_origin_header(headers);
    if headers.contains_key(axum::http::header::ORIGIN) && origin.is_none() {
        return false;
    }
    if is_bearer_authorized(&state.service, headers) {
        return true;
    }
    // The local v2 route always attaches as the UI. Only a UI ticket may claim it.
    let (Some(tickets), Some(ticket)) = (&state.ws_tickets, query.ticket.as_deref()) else {
        return false;
    };
    v2_ui_ticket(
        tickets,
        ticket,
        origin.as_ref().and_then(|value| value.to_str().ok()),
    )
}

fn v2_ui_ticket(tickets: &WsTicketStore, ticket: &str, origin: Option<&str>) -> bool {
    tickets
        .consume_for_origin(ticket, origin)
        .is_ok_and(|principal| principal.subject == "ui" && principal.scope == "ws")
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum LiveWsClientFrame {
    #[serde(rename_all = "camelCase")]
    BargeIn {
        expected_turn_id: Option<u64>,
        reason: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    AssistantState {
        state: LiveVoiceSessionState,
        turn_id: u64,
    },
    CommitUtterance,
    AppendContext {
        text: String,
    },
    Stop,
}

fn is_ws_authorized(
    state: &SpeechRouteState,
    headers: &HeaderMap,
    query: &LiveWsAuthQuery,
) -> bool {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    if bearer.is_some_and(|t| constant_time_token_eq(t, state.service.ui_token())) {
        return true;
    }
    if let (Some(tickets), Some(ticket)) = (&state.ws_tickets, query.ticket.as_deref()) {
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        if let Ok(principal) = tickets.consume_for_origin(ticket, origin)
            && principal.scope == "ws"
        {
            return true;
        }
    }
    if query
        .token
        .as_deref()
        .is_some_and(|t| constant_time_token_eq(t, state.service.ui_token()))
    {
        return true;
    }
    false
}

pub(crate) async fn upgrade_live_ws(
    State(state): State<SpeechRouteState>,
    Path(session_id): Path<String>,
    Query(query): Query<LiveWsAuthQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.contains_key(axum::http::header::ORIGIN)
        && state.http_guard.allowed_origin_header(&headers).is_none()
    {
        return json_error(
            StatusCode::FORBIDDEN,
            "forbidden_origin",
            "Origin not allowed",
        );
    }
    if !is_ws_authorized(&state, &headers, &query) {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Valid ticket or bearer token is required.",
        );
    }
    if !is_valid_session_id(&session_id) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_session_id",
            "Invalid live voice session_id.",
        );
    }
    let Some(session) = state.service.live_voice().get_session(&session_id) else {
        return json_error(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "Live voice session not found.",
        );
    };
    let service = Arc::clone(&state.service);
    let sample_rate_hz = query
        .sample_rate_hz
        .unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ)
        .clamp(8_000, 48_000);

    ws.max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| run_live_ws(socket, service, session, sample_rate_hz))
}

async fn send_event(socket: &mut WebSocket, event: &LiveVoiceServerEvent) -> bool {
    let Ok(payload) = serde_json::to_string(event) else {
        return false;
    };
    matches!(
        tokio::time::timeout(
            LIVE_WS_SEND_TIMEOUT,
            socket.send(Message::Text(payload.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

/// Returns the turn id for assistant-generated outputs that MUST be dropped once
/// a barge-in advances `active_turn_id`. Finalized user transcripts (`TranscriptDone`)
/// are not assistant playback and must still be delivered when advancing to the next turn.
fn assistant_output_turn_id(event: &LiveVoiceServerEvent) -> Option<u64> {
    match event {
        LiveVoiceServerEvent::AssistantTextDelta { turn_id, .. }
        | LiveVoiceServerEvent::AssistantAudioDelta { turn_id, .. }
        | LiveVoiceServerEvent::StateChanged { turn_id, .. } => Some(*turn_id),
        _ => None,
    }
}

fn composable_stt_session(session: &LiveVoiceSession, turn_id: u64) -> String {
    format!("{}-t{turn_id}", session.session_id)
}

/// The one composable STT turn this socket has open on the backend (if any) and its bytes.
/// Exactly one slot is open at a time: a barge-in that moves to a new turn cancels the old
/// slot before the new one opens, so no warm worker is left behind.
#[derive(Default)]
struct ComposableStt {
    open_turn: Option<u64>,
    turn: LiveTurn,
    bytes: u64,
    preview_emitted: bool,
    pcm_buffer: Vec<u8>,
}

impl ComposableStt {
    async fn cancel_open(&mut self, service: &SpeechService, session: &LiveVoiceSession) {
        if let Some(turn) = self.open_turn.take()
            && session.hearing_provider == goat2_contracts::LiveVoiceHearingProvider::Local
            && let Some(backend) = service.current_backend()
        {
            backend
                .cancel_session(&composable_stt_session(session, turn))
                .await;
        }
        *self = Self::default();
    }
}

fn emit_user_preview(session: &LiveVoiceSession, turn_id: u64, delta: String) {
    session.emit_event(LiveVoiceServerEvent::TranscriptDelta {
        session_id: session.session_id.clone(),
        turn_id,
        role: "user".into(),
        delta,
    });
}

/// Finishes the current composable STT turn: a non-empty transcript becomes `TranscriptDone`
/// for the composer and the session moves to the next turn.
async fn commit_composable_turn(
    service: &SpeechService,
    session: &LiveVoiceSession,
    speech_cfg: &SpeechSessionConfig,
    stt: &mut ComposableStt,
) {
    if session.transport != LiveVoiceTransportKind::ComposablePipeline {
        return;
    }
    let Some(turn_id) = stt.open_turn else {
        return;
    };
    let finished_slot = std::mem::take(stt);
    let finished: Result<String, String> =
        if let Some(provider) = super::hearing_to_byok(session.hearing_provider) {
            let slug = super::byok_vault::provider_slug(provider);
            let live_settings = service.settings().live_voice;
            let model_override = live_settings.models.get(slug).map(String::as_str);
            super::modular_stt::transcribe_pcm16(
                provider,
                service.data_dir(),
                &finished_slot.pcm_buffer,
                speech_cfg.sample_rate_hz,
                speech_cfg.locale.as_deref(),
                model_override,
            )
            .await
            .map_err(|err| err.to_string())
        } else {
            let Some(backend) = service.current_backend() else {
                return;
            };
            let accel = service.fallback().snapshot().active_backend;
            let stt_session = composable_stt_session(session, turn_id);
            backend
                .finish_session(&stt_session, speech_cfg, finished_slot.bytes, &accel)
                .await
                .map_err(|err| err.to_string())
        };
    match finished {
        Ok(text) if session.gate.should_accept_output(turn_id) => {
            let Some(text) = finished_slot.turn.finish(&text) else {
                // Composable deltas replace the preview. Clear it before the client
                // can promote a rejected interim transcript on timeout.
                if finished_slot.preview_emitted {
                    emit_user_preview(session, turn_id, String::new());
                }
                return;
            };
            session.emit_event(LiveVoiceServerEvent::TranscriptDone {
                session_id: session.session_id.clone(),
                turn_id,
                role: "user".into(),
                text,
            });
            let next_turn = session
                .gate
                .begin_next_turn(LiveVoiceSessionState::Listening);
            session.emit_event(LiveVoiceServerEvent::TurnStarted {
                session_id: session.session_id.clone(),
                turn_id: next_turn,
            });
        }
        Ok(_) => {}
        Err(err) => session.emit_event(LiveVoiceServerEvent::Error {
            session_id: session.session_id.clone(),
            code: "transcription_failed".into(),
            message: err.to_string(),
        }),
    }
}

async fn run_live_ws(
    socket: WebSocket,
    service: Arc<SpeechService>,
    session: Arc<LiveVoiceSession>,
    sample_rate_hz: u32,
) {
    run_live_ws_with_cancel(socket, service, session, sample_rate_hz, None).await;
}

/// Runs a live voice WebSocket session until close, host shutdown, or external cancellation
/// (such as paired-phone revocation or `PhoneGate` closure).
pub async fn run_live_ws_with_cancel(
    socket: WebSocket,
    service: Arc<SpeechService>,
    session: Arc<LiveVoiceSession>,
    sample_rate_hz: u32,
    cancel_rx: Option<watch::Receiver<bool>>,
) {
    session.mark_attached();
    // The attach reaper may have stopped the session between the upgrade and this point.
    if service
        .live_voice()
        .get_session(&session.session_id)
        .is_none()
    {
        let mut socket = socket;
        let _ = send_event(
            &mut socket,
            &LiveVoiceServerEvent::Closed {
                session_id: session.session_id.clone(),
                reason: "attach_timeout".into(),
            },
        )
        .await;
        let _ = socket.close().await;
        return;
    }
    let mut stt = ComposableStt::default();
    drive_live_ws(
        socket,
        &service,
        &session,
        sample_rate_hz,
        &mut stt,
        cancel_rx,
    )
    .await;
    stt.cancel_open(&service, &session).await;
    // The socket owns the session: a client stop already removed it (NotFound is fine).
    let _ = service
        .live_voice()
        .stop_session(&session.session_id, "client_disconnected")
        .await;
}

async fn wait_for_cancel(cancel_rx: &mut Option<watch::Receiver<bool>>) {
    match cancel_rx {
        Some(rx) => {
            if *rx.borrow() {
                return;
            }
            while rx.changed().await.is_ok() {
                if *rx.borrow() {
                    return;
                }
            }
        }
        None => std::future::pending::<()>().await,
    }
}

fn emit_vad(session: &LiveVoiceSession, summary: &crate::speech::VadChunkSummary) {
    let rms_dbfs = crate::speech::rms_to_dbfs(summary.peak_rms).round() as i32;
    for vad_ev in summary.events.iter().copied() {
        let label = match vad_ev {
            VadEventKind::SpeechStart => "speech_start",
            VadEventKind::EndOfSpeech => "end_of_speech",
        };
        if let Some(barge) = session.gate.evaluate_vad_barge_in(vad_ev) {
            session.emit_event(LiveVoiceServerEvent::BargeInAck {
                session_id: session.session_id.clone(),
                cancelled_turn_id: barge.cancelled_turn_id,
                active_turn_id: barge.active_turn_id,
                reason: barge.reason,
            });
            session.emit_event(LiveVoiceServerEvent::StateChanged {
                session_id: session.session_id.clone(),
                turn_id: barge.active_turn_id,
                state: barge.state,
            });
        }
        session.emit_event(LiveVoiceServerEvent::Vad {
            session_id: session.session_id.clone(),
            turn_id: session.gate.active_turn_id(),
            event: label.into(),
            rms_dbfs,
        });
    }
}

async fn feed_composable(
    service: &SpeechService,
    session: &LiveVoiceSession,
    cfg: &SpeechSessionConfig,
    stt: &mut ComposableStt,
    vad: &mut EnergyVad,
    mut pcm: &[u8],
) {
    while !pcm.is_empty() {
        if stt
            .open_turn
            .is_some_and(|open| open != session.gate.active_turn_id())
        {
            stt.cancel_open(service, session).await;
            vad.reset();
        }
        let mut chunk = stt.turn.push(vad, pcm);
        emit_vad(session, &chunk);
        // A speech onset can itself interrupt playback. Its audio belongs to the new turn.
        let turn_id = session.gate.active_turn_id();
        let changed_turn = stt.open_turn.is_some_and(|open| open != turn_id);
        if changed_turn {
            stt.cancel_open(service, session).await;
            stt.turn.restart_with(vad, &chunk);
        }
        let byok_hearing = super::hearing_to_byok(session.hearing_provider).is_some();
        let backend = if byok_hearing {
            None
        } else {
            let Some(backend) = service.current_backend() else {
                return;
            };
            Some(backend)
        };
        // Only split at an actual end. Incomplete frames are buffered by the VAD,
        // but the backend still needs those bytes exactly once.
        let len = if chunk.end_of_speech {
            chunk.processed_bytes
        } else {
            pcm.len()
        };
        let (audio, tail) = pcm.split_at(len);
        let audio = if changed_turn && chunk.speech_started {
            // The cancelled slot may already have received pre-roll and part of
            // the onset. Replay the VAD's complete frames in the new slot, plus
            // the current partial frame that normal raw feeds won't send again.
            chunk
                .voiced_pcm16
                .extend_from_slice(&audio[chunk.processed_bytes..]);
            chunk.voiced_pcm16.as_slice()
        } else {
            audio
        };
        stt.open_turn = Some(turn_id);
        stt.bytes = stt.bytes.saturating_add(audio.len() as u64);
        if byok_hearing {
            let remaining =
                super::modular_stt::MAX_MODULAR_STT_PCM_BYTES.saturating_sub(stt.pcm_buffer.len());
            if remaining > 0 {
                let take = audio.len().min(remaining) & !1;
                stt.pcm_buffer.extend_from_slice(&audio[..take]);
            }
        } else if let Some(backend) = backend {
            let accel = service.fallback().snapshot().active_backend;
            let slot = composable_stt_session(session, turn_id);
            if let Ok(Some(partial)) = backend.transcribe_chunk(&slot, cfg, audio, &accel).await
                && session.gate.should_accept_output(turn_id)
                && let Some(delta) = stt.turn.preview(&partial)
            {
                emit_user_preview(session, turn_id, delta);
                stt.preview_emitted = true;
            }
        }
        if chunk.end_of_speech {
            commit_composable_turn(service, session, cfg, stt).await;
        }
        pcm = tail;
    }
}

async fn drive_live_ws(
    mut socket: WebSocket,
    service: &Arc<SpeechService>,
    session: &Arc<LiveVoiceSession>,
    sample_rate_hz: u32,
    stt: &mut ComposableStt,
    mut cancel_rx: Option<watch::Receiver<bool>>,
) {
    let ready = LiveVoiceServerEvent::Ready {
        session_id: session.session_id.clone(),
        mode: session.mode,
        transport: session.transport,
        turn_id: session.gate.active_turn_id(),
        state: session.gate.state(),
        consumer_oauth_proxying_allowed: CONSUMER_OAUTH_PROXYING_ALLOWED,
    };
    if !send_event(&mut socket, &ready).await {
        return;
    }

    let mut events_rx = session.subscribe();
    let mut shutdown_rx = service.subscribe_shutdown();

    let speech_cfg = SpeechSessionConfig {
        sample_rate_hz,
        locale: session.locale.clone(),
    };
    let composable = session.transport == LiveVoiceTransportKind::ComposablePipeline;
    let mut vad = if composable {
        live_vad(sample_rate_hz)
    } else {
        EnergyVad::new(VadConfig::for_sample_rate(sample_rate_hz))
    };
    // Composable turns are cut by end of speech, so its VAD always runs.
    let run_vad = session.vad_enabled || composable;

    loop {
        if *shutdown_rx.borrow() || cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            let reason = if *shutdown_rx.borrow() {
                "host_shutdown"
            } else {
                "client_revoked"
            };
            let _ = send_event(
                &mut socket,
                &LiveVoiceServerEvent::Closed {
                    session_id: session.session_id.clone(),
                    reason: reason.into(),
                },
            )
            .await;
            break;
        }

        tokio::select! {
            biased;
            _ = wait_for_cancel(&mut cancel_rx) => {
                let _ = send_event(
                    &mut socket,
                    &LiveVoiceServerEvent::Closed {
                        session_id: session.session_id.clone(),
                        reason: "client_revoked".into(),
                    },
                )
                .await;
                break;
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    let _ = send_event(
                        &mut socket,
                        &LiveVoiceServerEvent::Closed {
                            session_id: session.session_id.clone(),
                            reason: "host_shutdown".into(),
                        },
                    )
                    .await;
                    break;
                }
            }
            ev = events_rx.recv() => {
                match ev {
                    Ok(event) => {
                        // Drop stale assistant outputs whose turn_id has been superseded by barge-in.
                        if let Some(tid) = assistant_output_turn_id(&event)
                            && !session.gate.should_accept_output(tid)
                        {
                            continue;
                        }
                        let is_closed = matches!(event, LiveVoiceServerEvent::Closed { .. });
                        if !send_event(&mut socket, &event).await || is_closed {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(frame) = serde_json::from_str::<LiveWsClientFrame>(&text) else {
                            let _ = send_event(
                                &mut socket,
                                &LiveVoiceServerEvent::Error {
                                    session_id: session.session_id.clone(),
                                    code: "invalid_frame".into(),
                                    message: "Malformed live voice control frame.".into(),
                                },
                            )
                            .await;
                            continue;
                        };
                        match frame {
                            LiveWsClientFrame::BargeIn { expected_turn_id, reason } => {
                                let _ = session.trigger_barge_in(&LiveVoiceBargeInRequest {
                                    expected_turn_id,
                                    reason,
                                });
                            }
                            LiveWsClientFrame::AssistantState { state, turn_id } => {
                                if session.gate.set_state_for_turn(turn_id, state) {
                                    session.emit_event(LiveVoiceServerEvent::StateChanged {
                                        session_id: session.session_id.clone(),
                                        turn_id,
                                        state,
                                    });
                                }
                            }
                            LiveWsClientFrame::CommitUtterance => {
                                if composable {
                                    vad.reset();
                                }
                                tokio::select! {
                                    biased;
                                    _ = wait_for_cancel(&mut cancel_rx) => break,
                                    _ = commit_composable_turn(service, session, &speech_cfg, stt) => {}
                                }
                            }
                            LiveWsClientFrame::AppendContext { text } => {
                                // Soft non-blocking context update: never stalls the select loop
                                // and never emits a fatal session Error when ignored or capped.
                                // Only the Codex bridge takes context.
                                if service.may_voice(
                                    session.thread_id.as_deref(),
                                    session.bot_id.as_deref(),
                                    "codex",
                                ) {
                                    let _ = session.enqueue_context_update(&text);
                                }
                            }
                            LiveWsClientFrame::Stop => {
                                let _ = service.live_voice().stop_session(&session.session_id, "client_stop").await;
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Binary(pcm))) => {
                        if composable {
                            tokio::select! {
                                biased;
                                _ = wait_for_cancel(&mut cancel_rx) => break,
                                _ = feed_composable(service, session, &speech_cfg, stt, &mut vad, &pcm) => {}
                            }
                        } else if run_vad {
                            emit_vad(session, &vad.push_pcm16(&pcm));
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
    let _ = socket.close().await;
}

pub(super) enum LocalEvent {
    Speech(bool),
    Caption {
        item: String,
        op: LiveV2Op,
        text: String,
    },
}

/// The caller owns both bounded queues. Never stall inference on a slow recorder
/// or silently lose a speech boundary and join unrelated utterances.
fn emit_local(events: &mpsc::Sender<LocalEvent>, event: LocalEvent) -> Result<(), LiveV2Code> {
    events.try_send(event).map_err(|error| match error {
        mpsc::error::TrySendError::Full(_) => LiveV2Code::Overloaded,
        mpsc::error::TrySendError::Closed(_) => LiveV2Code::Disconnected,
    })
}

/// One local STT worker per call. Stop drops the in-flight backend future before
/// cancelling its slot, including when the worker is idle waiting for more PCM.
pub(super) async fn local_v2(
    service: Arc<SpeechService>,
    session_id: String,
    config: SpeechSessionConfig,
    mut pcm: mpsc::Receiver<Vec<u8>>,
    events: mpsc::Sender<LocalEvent>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), LiveV2Code> {
    // ':' cannot occur in a caller-selected dictation session ID.
    let key = format!("live-v2:{session_id}");
    let _registration = service
        .try_register_session(key.clone())
        .ok_or(LiveV2Code::TransportUnavailable)?;
    let backend = service
        .current_backend()
        .ok_or(LiveV2Code::TransportUnavailable)?;
    let mut shutdown = service.subscribe_shutdown();
    let mut open = None;
    let run = async {
        let mut vad = live_vad(config.sample_rate_hz);
        let mut endpoint = LiveTurn::default();
        let mut turn = 1_u64;
        let mut bytes = 0_u64;
        while let Some(frame) = pcm.recv().await {
            if frame.len() > LIVE_V2_CLIENT_MAX_BYTES {
                return Err(LiveV2Code::Limit);
            }
            if frame.is_empty() || !frame.len().is_multiple_of(2) {
                return Err(LiveV2Code::InvalidFrame);
            }
            let mut remaining = frame.as_slice();
            while !remaining.is_empty() {
                let chunk = endpoint.push(&mut vad, remaining);
                if chunk.speech_started {
                    emit_local(&events, LocalEvent::Speech(true))?;
                    open = Some(format!("{key}:{turn}"));
                }
                let Some(slot) = open.as_deref() else { break };
                let accel = service.fallback().snapshot().active_backend;
                if !chunk.voiced_pcm16.is_empty() {
                    bytes = bytes.saturating_add(chunk.voiced_pcm16.len() as u64);
                    let preview = backend
                        .transcribe_chunk(slot, &config, &chunk.voiced_pcm16, &accel)
                        .await
                        .map_err(|_| LiveV2Code::ProviderError)?;
                    if let Some(text) = preview.and_then(|text| endpoint.preview(&text)) {
                        emit_local(
                            &events,
                            LocalEvent::Caption {
                                item: format!("local-{turn}"),
                                op: LiveV2Op::Replace,
                                text,
                            },
                        )?;
                    }
                }
                if !chunk.end_of_speech {
                    // VAD retains any partial frame until the next receive.
                    break;
                }
                emit_local(&events, LocalEvent::Speech(false))?;
                let text = backend
                    .finish_session(slot, &config, bytes, &accel)
                    .await
                    .map_err(|_| LiveV2Code::ProviderError)?;
                open = None;
                let (op, text) = match std::mem::take(&mut endpoint).finish(&text) {
                    Some(clean) => (LiveV2Op::Final, clean),
                    None => (LiveV2Op::Discard, String::new()),
                };
                emit_local(
                    &events,
                    LocalEvent::Caption {
                        item: format!("local-{turn}"),
                        op,
                        text,
                    },
                )?;
                turn += 1;
                bytes = 0;
                // An end consumes only the first utterance in a packed frame.
                remaining = &remaining[chunk.processed_bytes..];
            }
        }
        Ok(())
    };
    let result = tokio::select! {
        biased;
        _ = stop.wait_for(|value| *value) => Ok(()),
        _ = shutdown.wait_for(|value| *value) => Err(LiveV2Code::HostOffline),
        _ = events.closed() => Err(LiveV2Code::Disconnected),
        result = run => result,
    };
    if let Some(slot) = open {
        backend.cancel_session(&slot).await;
    }
    result
}

use super::v2::{MEDIA_QUEUE, Timeline, lock};
use goat2_contracts::{
    LIVE_V2_SERVER_MAX_BYTES, LiveV2Id as Id, LiveV2Payload, LiveV2ServerFrame as Frame,
};
use tokio::time::timeout;
type Audio = (Id, Vec<u8>);
pub(super) struct Wire {
    input: futures_util::stream::SplitStream<WebSocket>,
    pub(super) audio: mpsc::Sender<Audio>,
    pub(super) resync: mpsc::Sender<()>,
    writer: tokio::task::JoinHandle<()>,
}
impl Wire {
    pub(super) fn attach(socket: WebSocket, rec: Timeline) -> Self {
        let (sink, input) = socket.split();
        let (audio, pcm) = mpsc::channel(MEDIA_QUEUE);
        let (resync, requests) = mpsc::channel(1);
        let (events, first) = lock(&rec).subscribe();
        let writer = tokio::spawn(write_socket(sink, rec, events, first, pcm, requests));
        Self {
            input,
            audio,
            resync,
            writer,
        }
    }
    pub(super) async fn finish(mut self) {
        if timeout(Duration::from_secs(1), &mut self.writer)
            .await
            .is_err()
        {
            self.writer.abort();
        }
    }
}
impl Drop for Wire {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

async fn write_socket(
    mut sink: futures_util::stream::SplitSink<WebSocket, Message>,
    rec: Timeline,
    mut events: broadcast::Receiver<Frame>,
    first: Frame,
    mut pcm: mpsc::Receiver<Audio>,
    mut resync: mpsc::Receiver<()>,
) {
    let mut initial = Some(first);
    let mut through = None;
    let mut announced = None;
    loop {
        let frame = if let Some(first) = initial.take() {
            Some(first)
        } else {
            tokio::select! {
                biased;
                Some(()) = resync.recv() => Some(lock(&rec).snapshot()),
                event = events.recv() => match event {
                    Ok(frame) if through.is_some_and(|seq| frame.seq <= seq) => continue,
                    Ok(frame) => Some(frame),
                    Err(broadcast::error::RecvError::Lagged(_)) => Some(lock(&rec).snapshot()),
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                Some((generation, data)) = pcm.recv() => {
                    if announced.as_ref() != Some(&generation)
                        || lock(&rec).current_generation() != Some(generation) {
                        continue;
                    }
                    if !send(&mut sink, Message::Binary(data.into())).await {
                        break;
                    }
                    None
                }
            }
        };
        let Some(mut frame) = frame else { continue };
        {
            let recorder = lock(&rec);
            if recorder.stale_frame(frame.scope_revision) {
                frame = recorder.snapshot();
            }
        }
        match &frame.payload {
            LiveV2Payload::Snapshot(s) => {
                through = Some(s.through_seq);
                announced = s
                    .generations
                    .last()
                    .filter(|g| !g.cut)
                    .map(|g| g.output_generation.clone());
            }
            LiveV2Payload::Phase(p) => announced = p.output_generation.clone(),
            _ => {}
        }
        let Ok(json) = serde_json::to_string(&frame) else {
            break;
        };
        if json.len() > LIVE_V2_SERVER_MAX_BYTES
            || !send(&mut sink, Message::Text(json.into())).await
        {
            break;
        }
        if matches!(frame.payload, LiveV2Payload::Closed(_)) {
            break;
        }
    }
    let _ = timeout(Duration::from_secs(1), sink.close()).await;
}

async fn send(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: Message,
) -> bool {
    matches!(
        timeout(LIVE_WS_SEND_TIMEOUT, sink.send(msg)).await,
        Ok(Ok(()))
    )
}

pub(super) async fn client(wire: &mut Option<Wire>) -> Option<Message> {
    let Some(w) = wire else {
        return std::future::pending().await;
    };
    tokio::select! {
        msg = w.input.next() => msg.and_then(Result::ok),
        _ = w.audio.closed() => None,
    }
}

#[cfg(test)]
mod ticket_tests {
    use super::*;
    use crate::auth::ws_ticket::WsTicketPrincipal;
    #[test]
    fn only_single_use_ui_ws_tickets_for_the_presented_origin_are_accepted() {
        let tickets = WsTicketStore::default();
        let origin = "http://localhost:1234";
        for principal in [
            WsTicketPrincipal::new("phone", "ws"),
            WsTicketPrincipal::new("ui", "other"),
            WsTicketPrincipal::ui().with_origin("http://localhost:4321"),
        ] {
            let ticket = tickets.mint(principal).unwrap().ticket;
            assert!(!v2_ui_ticket(&tickets, &ticket, Some(origin)));
        }
        let ticket = tickets
            .mint(WsTicketPrincipal::ui().with_origin(origin))
            .unwrap()
            .ticket;
        assert!(v2_ui_ticket(&tickets, &ticket, Some(origin)));
        assert!(!v2_ui_ticket(&tickets, &ticket, Some(origin)));
    }
}
