//! Authenticated WebSocket PCM16 audio relay (`/ws/speech/{session_id}`) with strict 128 KiB
//! per-session backpressure accounting.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::extract::{Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc, watch};

use crate::http_guard::constant_time_token_eq;
use crate::speech::{
    SPEECH_PCM_BACKPRESSURE_MAX_BYTES, SPEECH_WS_PATH, SpeechBackendError, SpeechService,
    SpeechSessionConfig,
};

/// Minimum allowed PCM16 sample rate in Hz.
const MIN_SAMPLE_RATE_HZ: u32 = 8_000;
/// Maximum allowed PCM16 sample rate in Hz.
const MAX_SAMPLE_RATE_HZ: u32 = 48_000;
/// Maximum WebSocket control/audio frame size accepted on the speech socket.
const MAX_WS_FRAME_BYTES: usize = 256 * 1024;

#[derive(Deserialize)]
struct AuthQuery {
    token: Option<String>,
    ticket: Option<String>,
}

#[derive(Clone)]
struct SpeechRouteState {
    service: Arc<SpeechService>,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
}

/// Validates a speech `session_id` path parameter (1..=128 ASCII `[A-Za-z0-9._-]`).
pub fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Builds the Axum router mounting `/ws/speech/{session_id}`.
pub fn router(service: Arc<SpeechService>) -> Router {
    router_inner(service, None)
}

/// Builds the Axum router mounting `/ws/speech/{session_id}` with single-use WebSocket ticket
/// authentication backed by `tickets`.
pub fn router_with_tickets(
    service: Arc<SpeechService>,
    tickets: crate::auth::ws_ticket::WsTicketStore,
) -> Router {
    router_inner(service, Some(tickets))
}

fn router_inner(
    service: Arc<SpeechService>,
    ws_tickets: Option<crate::auth::ws_ticket::WsTicketStore>,
) -> Router {
    Router::new()
        .route(SPEECH_WS_PATH, get(upgrade))
        .with_state(SpeechRouteState {
            service,
            ws_tickets,
        })
}

async fn upgrade(
    State(state): State<SpeechRouteState>,
    Path(session_id): Path<String>,
    Query(auth): Query<AuthQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let service = state.service;
    if let Some(raw_ticket) = auth.ticket.as_deref() {
        let Some(store) = &state.ws_tickets else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        let origin = headers
            .get(axum::http::header::ORIGIN)
            .and_then(|v| v.to_str().ok());
        let Ok(principal) = store.consume_for_origin(raw_ticket, origin) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        if principal.scope != "ws" {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    } else {
        let bearer = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        let expected = service.ui_token();
        let authorized = bearer.is_some_and(|t| constant_time_token_eq(t, expected))
            || auth
                .token
                .as_deref()
                .is_some_and(|t| constant_time_token_eq(t, expected));
        if !authorized {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }

    if !is_valid_session_id(&session_id) {
        return (StatusCode::BAD_REQUEST, "invalid speech session_id").into_response();
    }

    if !service.is_backend_attached() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech transcription backend is not available",
        )
            .into_response();
    }

    if service.is_shutting_down() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech service is shutting down",
        )
            .into_response();
    }

    let Some(session_guard) = service.try_register_session(session_id.clone()) else {
        return (StatusCode::CONFLICT, "speech session_id is already active").into_response();
    };

    ws.max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| run_session(socket, service, session_id, session_guard))
}

/// Client JSON control frames sent over `/ws/speech/{session_id}`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ClientControlFrame {
    Start {
        #[serde(rename = "sampleRateHz")]
        sample_rate_hz: Option<u32>,
        locale: Option<String>,
    },
    Finish,
    Cancel,
}

/// Server JSON event frames emitted over `/ws/speech/{session_id}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SpeechServerEvent {
    Ready {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "sampleRateHz")]
        sample_rate_hz: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        locale: Option<String>,
        #[serde(rename = "maxBufferedBytes")]
        max_buffered_bytes: usize,
        accelerator: String,
    },
    Partial {
        #[serde(rename = "sessionId")]
        session_id: String,
        text: String,
        accelerator: String,
    },
    Final {
        #[serde(rename = "sessionId")]
        session_id: String,
        text: String,
        #[serde(rename = "totalBytes")]
        total_bytes: u64,
        accelerator: String,
    },
    Backpressure {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "bufferedBytes")]
        buffered_bytes: usize,
        #[serde(rename = "limitBytes")]
        limit_bytes: usize,
        #[serde(rename = "droppedBytes")]
        dropped_bytes: usize,
    },
    Fallback {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "previousBackend")]
        previous_backend: String,
        #[serde(rename = "activeBackend")]
        active_backend: String,
        reason: String,
    },
    Error {
        code: String,
        message: String,
    },
    Closed {
        #[serde(rename = "sessionId")]
        session_id: String,
        reason: String,
    },
}

/// Result of attempting to push a PCM16 audio chunk into [PcmBackpressureQueue].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Accepted {
        buffered_bytes: usize,
    },
    Backpressure {
        buffered_bytes: usize,
        limit_bytes: usize,
        dropped_bytes: usize,
    },
    SessionEnding,
}

/// Next work item popped by the transcription consumer.
enum QueueWork {
    Chunk {
        data: Vec<u8>,
        guard: InFlightChunkGuard,
    },
    Finish,
    Cancel,
}

struct QueueInner {
    chunks: VecDeque<Vec<u8>>,
    /// Exact total PCM16 bytes currently buffered (queued + currently processing in-flight).
    /// Invariant: `buffered_bytes <= limit_bytes` at all times.
    buffered_bytes: usize,
    high_water_bytes: usize,
    dropped_bytes_total: u64,
    finish_requested: bool,
    cancelled: bool,
}

/// Strictly bounded byte-accounting queue enforcing the 128 KiB PCM16 backpressure invariant.
pub struct PcmBackpressureQueue {
    limit_bytes: usize,
    inner: Mutex<QueueInner>,
    notify: Notify,
}

struct InFlightChunkGuard {
    queue: Arc<PcmBackpressureQueue>,
    len: usize,
}

impl Drop for InFlightChunkGuard {
    fn drop(&mut self) {
        let mut inner = self.queue.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(self.len);
    }
}

impl PcmBackpressureQueue {
    pub fn new(limit_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            limit_bytes,
            inner: Mutex::new(QueueInner {
                chunks: VecDeque::new(),
                buffered_bytes: 0,
                high_water_bytes: 0,
                dropped_bytes_total: 0,
                finish_requested: false,
                cancelled: false,
            }),
            notify: Notify::new(),
        })
    }

    pub fn limit_bytes(&self) -> usize {
        self.limit_bytes
    }

    pub fn buffered_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .buffered_bytes
    }

    pub fn high_water_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .high_water_bytes
    }

    pub fn dropped_bytes_total(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dropped_bytes_total
    }

    /// Attempts to enqueue a PCM16 chunk without ever exceeding `limit_bytes`.
    pub fn try_push(&self, chunk: Vec<u8>) -> EnqueueOutcome {
        let len = chunk.len();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if inner.cancelled || inner.finish_requested {
            return EnqueueOutcome::SessionEnding;
        }
        let next = inner.buffered_bytes.checked_add(len);
        if next.is_none_or(|total| total > self.limit_bytes) {
            inner.dropped_bytes_total = inner.dropped_bytes_total.saturating_add(len as u64);
            return EnqueueOutcome::Backpressure {
                buffered_bytes: inner.buffered_bytes,
                limit_bytes: self.limit_bytes,
                dropped_bytes: len,
            };
        }
        let updated = next.expect("checked above");
        inner.buffered_bytes = updated;
        if updated > inner.high_water_bytes {
            inner.high_water_bytes = updated;
        }
        inner.chunks.push_back(chunk);
        drop(inner);
        self.notify.notify_one();
        EnqueueOutcome::Accepted {
            buffered_bytes: updated,
        }
    }

    /// Signals that no more PCM16 chunks will arrive and queued chunks should be drained to finish.
    pub fn request_finish(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.finish_requested = true;
        drop(inner);
        self.notify.notify_waiters();
    }

    /// Cancels the session immediately, discarding all unread queued chunks.
    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.cancelled = true;
        let queued_bytes: usize = inner.chunks.iter().map(Vec::len).sum();
        inner.chunks.clear();
        inner.buffered_bytes = inner.buffered_bytes.saturating_sub(queued_bytes);
        drop(inner);
        self.notify.notify_waiters();
    }

    async fn next_work(self: &Arc<Self>) -> QueueWork {
        loop {
            let notified = self.notify.notified();
            {
                let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
                if inner.cancelled {
                    return QueueWork::Cancel;
                }
                if let Some(chunk) = inner.chunks.pop_front() {
                    let len = chunk.len();
                    // Keep `len` accounted in `buffered_bytes` until `InFlightChunkGuard` drops
                    // after transcription finishes so queued + in-flight never exceeds limit_bytes.
                    return QueueWork::Chunk {
                        data: chunk,
                        guard: InFlightChunkGuard {
                            queue: self.clone(),
                            len,
                        },
                    };
                }
                if inner.finish_requested {
                    return QueueWork::Finish;
                }
            }
            notified.await;
        }
    }
}

async fn send_event(tx: &mpsc::UnboundedSender<SpeechServerEvent>, event: SpeechServerEvent) {
    let _ = tx.send(event);
}

/// Awaits until a watch boolean becomes `true`, dropping the non-`Send` `watch::Ref` guard
/// immediately so callers inside `tokio::select!` stay `Send`.
async fn wait_true(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|v| *v).await;
}

async fn run_session(
    socket: WebSocket,
    service: Arc<SpeechService>,
    session_id: String,
    _session_guard: crate::speech::ActiveSessionGuard,
) {
    let (mut ws_sink, mut ws_stream) = socket.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<SpeechServerEvent>();
    let queue = PcmBackpressureQueue::new(SPEECH_PCM_BACKPRESSURE_MAX_BYTES);
    let config_slot = Arc::new(Mutex::new(SpeechSessionConfig::default()));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let mut shutdown_rx = service.subscribe_shutdown();

    let consumer_task = tokio::spawn(run_consumer(
        service.clone(),
        session_id.clone(),
        queue.clone(),
        config_slot.clone(),
        out_tx.clone(),
        cancel_rx,
    ));

    let mut started = false;
    let mut finish_sent = false;
    let mut close_reason: Option<&'static str> = None;

    loop {
        tokio::select! {
            biased;
            () = wait_true(&mut shutdown_rx) => {
                close_reason = Some("shutdown");
                let _ = cancel_tx.send(true);
                queue.cancel();
                break;
            }
            maybe_event = out_rx.recv() => {
                match maybe_event {
                    Some(event) => {
                        let is_closed = matches!(event, SpeechServerEvent::Closed { .. });
                        if let Ok(text) = serde_json::to_string(&event)
                            && ws_sink.send(Message::Text(text.into())).await.is_err()
                        {
                            let _ = cancel_tx.send(true);
                            queue.cancel();
                            break;
                        }
                        if is_closed {
                            let _ = ws_sink.send(Message::Close(Some(CloseFrame {
                                code: 1000,
                                reason: "session closed".into(),
                            }))).await;
                            break;
                        }
                    }
                    None => break,
                }
            }
            incoming = ws_stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<ClientControlFrame>(&text) {
                            Ok(ClientControlFrame::Start { sample_rate_hz, locale }) => {
                                if started {
                                    send_event(&out_tx, SpeechServerEvent::Error {
                                        code: "already_started".to_owned(),
                                        message: "speech session has already started".to_owned(),
                                    }).await;
                                    continue;
                                }
                                let rate = sample_rate_hz.unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ);
                                if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
                                    send_event(&out_tx, SpeechServerEvent::Error {
                                        code: "invalid_config".to_owned(),
                                        message: format!(
                                            "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
                                        ),
                                    }).await;
                                    continue;
                                }
                                {
                                    let mut cfg = config_slot.lock().unwrap_or_else(|p| p.into_inner());
                                    cfg.sample_rate_hz = rate;
                                    cfg.locale = locale.clone();
                                }
                                started = true;
                                let accel = service.fallback().active_backend().label().to_owned();
                                send_event(&out_tx, SpeechServerEvent::Ready {
                                    session_id: session_id.clone(),
                                    sample_rate_hz: rate,
                                    locale,
                                    max_buffered_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
                                    accelerator: accel,
                                }).await;
                            }
                            Ok(ClientControlFrame::Finish) => {
                                if !finish_sent {
                                    finish_sent = true;
                                    queue.request_finish();
                                }
                            }
                            Ok(ClientControlFrame::Cancel) => {
                                close_reason = Some("cancelled");
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                            Err(_) => {
                                send_event(&out_tx, SpeechServerEvent::Error {
                                    code: "bad_frame".to_owned(),
                                    message: "invalid speech control message".to_owned(),
                                }).await;
                            }
                        }
                    }
                    Some(Ok(Message::Binary(payload))) => {
                        if payload.len() > SPEECH_PCM_BACKPRESSURE_MAX_BYTES {
                            send_event(
                                &out_tx,
                                SpeechServerEvent::Error {
                                    code: "frame_too_large".to_owned(),
                                    message: format!(
                                        "PCM16 audio frame size {} exceeds maximum {} bytes",
                                        payload.len(),
                                        SPEECH_PCM_BACKPRESSURE_MAX_BYTES
                                    ),
                                },
                            )
                            .await;
                            continue;
                        }
                        if payload.is_empty() || payload.len() % 2 != 0 {
                            send_event(&out_tx, SpeechServerEvent::Error {
                                code: "invalid_pcm16".to_owned(),
                                message: "PCM16 audio frames must be non-empty with an even byte length".to_owned(),
                            }).await;
                            continue;
                        }
                        if !started {
                            started = true;
                        }
                        match queue.try_push(payload.to_vec()) {
                            EnqueueOutcome::Accepted { buffered_bytes } => {
                                service.record_high_water(buffered_bytes);
                            }
                            EnqueueOutcome::Backpressure {
                                buffered_bytes,
                                limit_bytes,
                                dropped_bytes,
                            } => {
                                send_event(&out_tx, SpeechServerEvent::Backpressure {
                                    session_id: session_id.clone(),
                                    buffered_bytes,
                                    limit_bytes,
                                    dropped_bytes,
                                }).await;
                            }
                            EnqueueOutcome::SessionEnding => {
                                send_event(&out_tx, SpeechServerEvent::Error {
                                    code: "session_ending".to_owned(),
                                    message: "cannot accept PCM16 audio after finish or cancel".to_owned(),
                                }).await;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        let _ = ws_sink.send(Message::Pong(data)).await;
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        let _ = cancel_tx.send(true);
                        queue.cancel();
                        break;
                    }
                }
            }
        }
    }

    if let Some(reason) = close_reason {
        let closed = SpeechServerEvent::Closed {
            session_id: session_id.clone(),
            reason: reason.to_owned(),
        };
        if let Ok(text) = serde_json::to_string(&closed) {
            let _ = ws_sink.send(Message::Text(text.into())).await;
        }
        let _ = ws_sink
            .send(Message::Close(Some(CloseFrame {
                code: if reason == "shutdown" { 1001 } else { 1000 },
                reason: reason.into(),
            })))
            .await;
    }

    // Ensure consumer task has completely stopped before returning (and dropping session guard).
    let _ = consumer_task.await;
    let _ = ws_sink.close().await;
}

async fn run_consumer(
    service: Arc<SpeechService>,
    session_id: String,
    queue: Arc<PcmBackpressureQueue>,
    config_slot: Arc<Mutex<SpeechSessionConfig>>,
    out_tx: mpsc::UnboundedSender<SpeechServerEvent>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut total_bytes: u64 = 0;

    loop {
        let work = tokio::select! {
            biased;
            () = wait_true(&mut cancel_rx) => QueueWork::Cancel,
            w = queue.next_work() => w,
        };

        match work {
            QueueWork::Chunk { data, guard } => {
                let cfg = config_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                let chunk_len = data.len() as u64;
                let res = transcribe_with_fallback(
                    &service,
                    &session_id,
                    &cfg,
                    &data,
                    &out_tx,
                    &mut cancel_rx,
                )
                .await;
                drop(guard);

                match res {
                    Ok(Some((partial, accel))) => {
                        total_bytes = total_bytes.saturating_add(chunk_len);
                        send_event(
                            &out_tx,
                            SpeechServerEvent::Partial {
                                session_id: session_id.clone(),
                                text: partial,
                                accelerator: accel,
                            },
                        )
                        .await;
                    }
                    Ok(None) => {
                        total_bytes = total_bytes.saturating_add(chunk_len);
                    }
                    Err(ConsumerStop::Cancelled) => {
                        service.backend().cancel_session(&session_id).await;
                        return;
                    }
                    Err(ConsumerStop::Error(msg)) => {
                        send_event(
                            &out_tx,
                            SpeechServerEvent::Error {
                                code: "transcription_failed".to_owned(),
                                message: msg,
                            },
                        )
                        .await;
                    }
                }
            }
            QueueWork::Finish => {
                let cfg = config_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                match finish_with_fallback(
                    &service,
                    &session_id,
                    &cfg,
                    total_bytes,
                    &out_tx,
                    &mut cancel_rx,
                )
                .await
                {
                    Ok((text, accel)) => {
                        send_event(
                            &out_tx,
                            SpeechServerEvent::Final {
                                session_id: session_id.clone(),
                                text,
                                total_bytes,
                                accelerator: accel,
                            },
                        )
                        .await;
                        send_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "finished".to_owned(),
                            },
                        )
                        .await;
                    }
                    Err(ConsumerStop::Cancelled) => {
                        service.backend().cancel_session(&session_id).await;
                    }
                    Err(ConsumerStop::Error(msg)) => {
                        send_event(
                            &out_tx,
                            SpeechServerEvent::Error {
                                code: "transcription_failed".to_owned(),
                                message: msg,
                            },
                        )
                        .await;
                        send_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "error".to_owned(),
                            },
                        )
                        .await;
                    }
                }
                return;
            }
            QueueWork::Cancel => {
                service.backend().cancel_session(&session_id).await;
                return;
            }
        }
    }
}

enum ConsumerStop {
    Cancelled,
    Error(String),
}

async fn transcribe_with_fallback(
    service: &SpeechService,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    pcm16: &[u8],
    out_tx: &mpsc::UnboundedSender<SpeechServerEvent>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Option<(String, String)>, ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = service
            .backend()
            .transcribe_chunk(session_id, cfg, pcm16, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(opt_text) => {
                return Ok(opt_text.map(|t| (t, accel.label().to_owned())));
            }
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
                    send_event(
                        out_tx,
                        SpeechServerEvent::Fallback {
                            session_id: session_id.to_owned(),
                            previous_backend: accel.label().to_owned(),
                            active_backend: decision.active_backend.label().to_owned(),
                            reason: decision.reason.unwrap_or(fallback_label),
                        },
                    )
                    .await;
                    accel = decision.active_backend;
                    continue;
                }
                return Err(ConsumerStop::Error(
                    decision.reason.unwrap_or(fallback_label),
                ));
            }
            Err(err) => return Err(ConsumerStop::Error(err.to_string())),
        }
    }
    Err(ConsumerStop::Error(
        "speech transcription failed".to_owned(),
    ))
}

async fn finish_with_fallback(
    service: &SpeechService,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    total_bytes: u64,
    out_tx: &mpsc::UnboundedSender<SpeechServerEvent>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, String), ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = service
            .backend()
            .finish_session(session_id, cfg, total_bytes, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(text) => return Ok((text, accel.label().to_owned())),
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
                    send_event(
                        out_tx,
                        SpeechServerEvent::Fallback {
                            session_id: session_id.to_owned(),
                            previous_backend: accel.label().to_owned(),
                            active_backend: decision.active_backend.label().to_owned(),
                            reason: decision.reason.unwrap_or(fallback_label),
                        },
                    )
                    .await;
                    accel = decision.active_backend;
                    continue;
                }
                return Err(ConsumerStop::Error(
                    decision.reason.unwrap_or(fallback_label),
                ));
            }
            Err(err) => return Err(ConsumerStop::Error(err.to_string())),
        }
    }
    Err(ConsumerStop::Error("speech finish failed".to_owned()))
}
