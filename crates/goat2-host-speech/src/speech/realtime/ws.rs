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
    LiveVoiceBargeInRequest, LiveVoiceServerEvent, LiveVoiceSessionState, LiveVoiceTransportKind,
};
use serde::Deserialize;
use tokio::sync::{broadcast, watch};

use crate::http_guard::constant_time_token_eq;
use crate::speech::relay::{MAX_WS_FRAME_BYTES, SpeechRouteState, is_valid_session_id, json_error};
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
    bytes: u64,
}

impl ComposableStt {
    async fn cancel_open(&mut self, service: &SpeechService, session: &LiveVoiceSession) {
        if let Some(turn) = self.open_turn.take()
            && let Some(backend) = service.current_backend()
        {
            backend
                .cancel_session(&composable_stt_session(session, turn))
                .await;
        }
        self.bytes = 0;
    }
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
    let Some(backend) = service.current_backend() else {
        return;
    };
    let accel = service.fallback().snapshot().active_backend;
    let stt_session = composable_stt_session(session, turn_id);
    let finished = backend
        .finish_session(&stt_session, speech_cfg, stt.bytes, &accel)
        .await;
    stt.open_turn = None;
    stt.bytes = 0;
    match finished {
        Ok(text) if !text.trim().is_empty() && session.gate.should_accept_output(turn_id) => {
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
    let mut vad = EnergyVad::new(VadConfig::for_sample_rate(sample_rate_hz));
    let speech_cfg = SpeechSessionConfig {
        sample_rate_hz,
        locale: session.locale.clone(),
    };
    let composable = session.transport == LiveVoiceTransportKind::ComposablePipeline;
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
                                tokio::select! {
                                    biased;
                                    _ = wait_for_cancel(&mut cancel_rx) => break,
                                    _ = commit_composable_turn(service, session, &speech_cfg, stt) => {}
                                }
                            }
                            LiveWsClientFrame::AppendContext { text } => {
                                // Soft non-blocking context update: never stalls the select loop
                                // and never emits a fatal session Error when ignored or capped.
                                let _ = session.enqueue_context_update(&text);
                            }
                            LiveWsClientFrame::Stop => {
                                let _ = service.live_voice().stop_session(&session.session_id, "client_stop").await;
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Binary(pcm))) => {
                        let mut end_of_speech = false;
                        if run_vad {
                            let summary = vad.push_pcm16(&pcm);
                            let rms_dbfs = crate::speech::rms_to_dbfs(summary.peak_rms).round() as i32;
                            for vad_ev in summary.events {
                                let label = match vad_ev {
                                    VadEventKind::SpeechStart => "speech_start",
                                    VadEventKind::EndOfSpeech => {
                                        end_of_speech = true;
                                        "end_of_speech"
                                    }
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
                        // STT runs after the VAD (speech that barges in belongs to the new turn)
                        // and before the commit (the committed turn holds this frame's audio).
                        if composable
                            && let Some(backend) = service.current_backend()
                        {
                            let turn_id = session.gate.active_turn_id();
                            if stt.open_turn.is_some_and(|open| open != turn_id) {
                                // A barge-in moved to a new turn: drop the old STT slot first.
                                stt.cancel_open(service, session).await;
                            }
                            stt.open_turn = Some(turn_id);
                            stt.bytes = stt.bytes.saturating_add(pcm.len() as u64);
                            let accel = service.fallback().snapshot().active_backend;
                            let stt_session = composable_stt_session(session, turn_id);
                            let transcribe = tokio::select! {
                                biased;
                                _ = wait_for_cancel(&mut cancel_rx) => break,
                                res = backend.transcribe_chunk(&stt_session, &speech_cfg, &pcm, &accel) => res,
                            };
                            if let Ok(Some(partial)) = transcribe
                                && session.gate.should_accept_output(turn_id)
                            {
                                session.emit_event(LiveVoiceServerEvent::TranscriptDelta {
                                    session_id: session.session_id.clone(),
                                    turn_id,
                                    role: "user".into(),
                                    delta: partial,
                                });
                            }
                        }
                        if composable && end_of_speech {
                            tokio::select! {
                                biased;
                                _ = wait_for_cancel(&mut cancel_rx) => break,
                                _ = commit_composable_turn(service, session, &speech_cfg, stt) => {}
                            }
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
