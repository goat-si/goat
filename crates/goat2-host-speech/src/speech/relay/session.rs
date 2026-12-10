//! WebSocket upgrade and the live PCM16 relay session: reader loop, transcription consumer
//! and backend fallback.

use std::sync::{Arc, Mutex};

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::extract::{Path, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, watch};

use crate::http_guard::constant_time_token_eq;
use crate::speech::{
    AudioCaptureKind, AudioCaptureLock, AudioLockError, AudioLockOwner, EnergyVad,
    SPEECH_PCM_BACKPRESSURE_MAX_BYTES, SessionRegisterError, SpeechBackend, SpeechBackendError,
    SpeechService, SpeechSessionConfig, VadSessionOptions,
};

use super::http::validate_locale;
use super::queue::{EnqueueOutcome, PcmBackpressureQueue, QueueWork};
use super::{
    AuthQuery, ClientControlFrame, MAX_SAMPLE_RATE_HZ, MAX_WS_FRAME_BYTES, MIN_SAMPLE_RATE_HZ,
    OutEventOutcome, SPEECH_SERVER_EVENT_CHANNEL_CAPACITY, SpeechRouteState, SpeechServerEvent,
    WS_CLOSE_SEND_TIMEOUT, WS_SEND_TIMEOUT, is_valid_session_id, json_error, send_critical_event,
    try_enqueue_server_event, try_send_partial_event, wait_opt_true, wait_true,
};

pub(super) async fn upgrade(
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

    let Some(backend) = service.current_backend() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "speech transcription backend is not available",
        );
    };
    if backend.requires_installed_model()
        && !service
            .model(&service.settings().model_id)
            .is_some_and(|m| service.model_installed(&m))
    {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "No voice model is downloaded yet.",
        );
    }

    if service.is_shutting_down() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "speech service is shutting down",
        );
    }

    let session_guard = match service.try_register_ws_session(session_id.clone()) {
        Ok(guard) => guard,
        Err(SessionRegisterError::ShuttingDown) => {
            return json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "speech_unavailable",
                "speech service is shutting down",
            );
        }
        Err(SessionRegisterError::Duplicate) => {
            return (StatusCode::CONFLICT, "speech session_id is already active").into_response();
        }
        Err(SessionRegisterError::Busy) => {
            return json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "speech_busy",
                "too many concurrent speech sessions",
            );
        }
    };

    let default_acquire_audio_lock = !auth.remote_audio;
    ws.max_message_size(MAX_WS_FRAME_BYTES)
        .max_frame_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| {
            run_session(
                socket,
                service,
                backend,
                session_id,
                session_guard,
                default_acquire_audio_lock,
            )
        })
}

async fn run_session(
    socket: WebSocket,
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    session_guard: crate::speech::ActiveSessionGuard,
    default_acquire_audio_lock: bool,
) {
    run_session_inner(
        socket,
        service,
        backend,
        session_id,
        session_guard,
        None,
        default_acquire_audio_lock,
    )
    .await;
}

/// Runs a speech relay session with an external cancellation channel (used by paired-phone remote
/// audio proxies, which capture on the remote device and therefore do not acquire the host's local
/// microphone lock unless explicitly requested on `start`).
pub async fn run_session_with_cancel(
    socket: WebSocket,
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    session_guard: crate::speech::ActiveSessionGuard,
    extra_cancel: Option<watch::Receiver<bool>>,
) {
    run_session_inner(
        socket,
        service,
        backend,
        session_id,
        session_guard,
        extra_cancel,
        false,
    )
    .await;
}

async fn run_session_inner(
    socket: WebSocket,
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    _session_guard: crate::speech::ActiveSessionGuard,
    mut extra_cancel: Option<watch::Receiver<bool>>,
    default_acquire_audio_lock: bool,
) {
    let (mut ws_sink, mut ws_stream) = socket.split();
    let (out_tx, mut out_rx) =
        mpsc::channel::<SpeechServerEvent>(SPEECH_SERVER_EVENT_CHANNEL_CAPACITY);
    let queue = PcmBackpressureQueue::new(SPEECH_PCM_BACKPRESSURE_MAX_BYTES);
    let config_slot = Arc::new(Mutex::new(SpeechSessionConfig::default()));
    let vad_slot: Arc<Mutex<Option<VadSessionOptions>>> = Arc::new(Mutex::new(None));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let mut shutdown_rx = service.subscribe_shutdown();
    let mut _audio_lock: Option<AudioCaptureLock> = None;

    let consumer_task = tokio::spawn(run_consumer(
        service.clone(),
        backend,
        session_id.clone(),
        queue.clone(),
        config_slot.clone(),
        vad_slot.clone(),
        out_tx.clone(),
        cancel_rx,
    ));

    let mut started = false;
    let mut finish_sent = false;
    let mut close_reason: Option<&'static str> = None;
    let mut consecutive_overflow_drops: usize = 0;

    loop {
        tokio::select! {
            biased;
            () = wait_true(&mut shutdown_rx) => {
                close_reason = Some("shutdown");
                let _ = cancel_tx.send(true);
                queue.cancel();
                break;
            }
            () = wait_opt_true(&mut extra_cancel) => {
                close_reason = Some("revoked");
                let _ = cancel_tx.send(true);
                queue.cancel();
                break;
            }
            maybe_event = out_rx.recv() => {
                match maybe_event {
                    Some(event) => {
                        consecutive_overflow_drops = 0;
                        let is_closed = matches!(event, SpeechServerEvent::Closed { .. });
                        if let Ok(text) = serde_json::to_string(&event) {
                            let send_res = tokio::select! {
                                biased;
                                () = wait_true(&mut shutdown_rx) => {
                                    close_reason = Some("shutdown");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                                () = wait_opt_true(&mut extra_cancel) => {
                                    close_reason = Some("revoked");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                                res = tokio::time::timeout(
                                    WS_SEND_TIMEOUT,
                                    ws_sink.send(Message::Text(text.into())),
                                ) => res,
                            };
                            if !matches!(send_res, Ok(Ok(()))) {
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                        }
                        if is_closed {
                            let _ = tokio::time::timeout(
                                WS_CLOSE_SEND_TIMEOUT,
                                ws_sink.send(Message::Close(Some(CloseFrame {
                                    code: 1000,
                                    reason: "session closed".into(),
                                }))),
                            )
                            .await;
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
                            Ok(ClientControlFrame::Start {
                                sample_rate_hz,
                                locale,
                                vad,
                                acquire_audio_lock,
                                capture_kind,
                            }) => {
                                if started {
                                    if matches!(
                                        try_enqueue_server_event(
                                            &out_tx,
                                            SpeechServerEvent::Error {
                                                code: "already_started".to_owned(),
                                                message: "speech session has already started".to_owned(),
                                            },
                                            &mut consecutive_overflow_drops,
                                        ),
                                        OutEventOutcome::Overflow | OutEventOutcome::Closed
                                    ) {
                                        close_reason = Some("slow_consumer");
                                        let _ = cancel_tx.send(true);
                                        queue.cancel();
                                        break;
                                    }
                                    continue;
                                }
                                let rate = sample_rate_hz.unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ);
                                if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
                                    if matches!(
                                        try_enqueue_server_event(
                                            &out_tx,
                                            SpeechServerEvent::Error {
                                                code: "invalid_config".to_owned(),
                                                message: format!(
                                                    "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
                                                ),
                                            },
                                            &mut consecutive_overflow_drops,
                                        ),
                                        OutEventOutcome::Overflow | OutEventOutcome::Closed
                                    ) {
                                        close_reason = Some("slow_consumer");
                                        let _ = cancel_tx.send(true);
                                        queue.cancel();
                                        break;
                                    }
                                    continue;
                                }
                                let locale = match validate_locale(locale) {
                                    Ok(val) => val,
                                    Err(msg) => {
                                        if matches!(
                                            try_enqueue_server_event(
                                                &out_tx,
                                                SpeechServerEvent::Error {
                                                    code: "invalid_config".to_owned(),
                                                    message: msg.to_owned(),
                                                },
                                                &mut consecutive_overflow_drops,
                                            ),
                                            OutEventOutcome::Overflow | OutEventOutcome::Closed
                                        ) {
                                            close_reason = Some("slow_consumer");
                                            let _ = cancel_tx.send(true);
                                            queue.cancel();
                                            break;
                                        }
                                        continue;
                                    }
                                };
                                if (default_acquire_audio_lock || acquire_audio_lock == Some(true))
                                    && let Err(code) = try_acquire_ws_audio_lock(
                                        &service,
                                        &session_id,
                                        capture_kind.unwrap_or(AudioCaptureKind::Dictation),
                                        &mut _audio_lock,
                                        &mut ws_sink,
                                    )
                                    .await
                                {
                                    close_reason = Some(code);
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                                {
                                    let mut cfg = config_slot.lock().unwrap_or_else(|p| p.into_inner());
                                    cfg.sample_rate_hz = rate;
                                    cfg.locale = locale.clone();
                                }
                                if let Some(vad_opts) = vad
                                    && vad_opts.enabled
                                {
                                    *vad_slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(vad_opts);
                                }
                                started = true;
                                let accel = service.fallback().active_backend().label().to_owned();
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Ready {
                                            session_id: session_id.clone(),
                                            sample_rate_hz: rate,
                                            locale,
                                            max_buffered_bytes: SPEECH_PCM_BACKPRESSURE_MAX_BYTES,
                                            accelerator: accel,
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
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
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Error {
                                            code: "bad_frame".to_owned(),
                                            message: "invalid speech control message".to_owned(),
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Binary(payload))) => {
                        if payload.len() > SPEECH_PCM_BACKPRESSURE_MAX_BYTES {
                            if matches!(
                                try_enqueue_server_event(
                                    &out_tx,
                                    SpeechServerEvent::Error {
                                        code: "frame_too_large".to_owned(),
                                        message: format!(
                                            "PCM16 audio frame size {} exceeds maximum {} bytes",
                                            payload.len(),
                                            SPEECH_PCM_BACKPRESSURE_MAX_BYTES
                                        ),
                                    },
                                    &mut consecutive_overflow_drops,
                                ),
                                OutEventOutcome::Overflow | OutEventOutcome::Closed
                            ) {
                                close_reason = Some("slow_consumer");
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                            continue;
                        }
                        if payload.is_empty() || payload.len() % 2 != 0 {
                            if matches!(
                                try_enqueue_server_event(
                                    &out_tx,
                                    SpeechServerEvent::Error {
                                        code: "invalid_pcm16".to_owned(),
                                        message: "PCM16 audio frames must be non-empty with an even byte length".to_owned(),
                                    },
                                    &mut consecutive_overflow_drops,
                                ),
                                OutEventOutcome::Overflow | OutEventOutcome::Closed
                            ) {
                                close_reason = Some("slow_consumer");
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
                            continue;
                        }
                        if !started {
                            if default_acquire_audio_lock
                                && _audio_lock.is_none()
                                && let Err(code) = try_acquire_ws_audio_lock(
                                    &service,
                                    &session_id,
                                    AudioCaptureKind::Dictation,
                                    &mut _audio_lock,
                                    &mut ws_sink,
                                )
                                .await
                            {
                                close_reason = Some(code);
                                let _ = cancel_tx.send(true);
                                queue.cancel();
                                break;
                            }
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
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Backpressure {
                                            session_id: session_id.clone(),
                                            buffered_bytes,
                                            limit_bytes,
                                            dropped_bytes,
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                            EnqueueOutcome::SessionEnding => {
                                if matches!(
                                    try_enqueue_server_event(
                                        &out_tx,
                                        SpeechServerEvent::Error {
                                            code: "session_ending".to_owned(),
                                            message: "cannot accept PCM16 audio after finish or cancel".to_owned(),
                                        },
                                        &mut consecutive_overflow_drops,
                                    ),
                                    OutEventOutcome::Overflow | OutEventOutcome::Closed
                                ) {
                                    close_reason = Some("slow_consumer");
                                    let _ = cancel_tx.send(true);
                                    queue.cancel();
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        let _ = tokio::time::timeout(
                            WS_CLOSE_SEND_TIMEOUT,
                            ws_sink.send(Message::Pong(data)),
                        )
                        .await;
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

    // Drop `out_rx` before awaiting `consumer_task` so any bounded `out_tx.send().await` in the
    // consumer immediately unblocks instead of deadlocking teardown.
    drop(out_rx);

    if let Some(reason) = close_reason {
        let closed = SpeechServerEvent::Closed {
            session_id: session_id.clone(),
            reason: reason.to_owned(),
        };
        if let Ok(text) = serde_json::to_string(&closed) {
            let _ = tokio::time::timeout(
                WS_CLOSE_SEND_TIMEOUT,
                ws_sink.send(Message::Text(text.into())),
            )
            .await;
        }
        let _ = tokio::time::timeout(
            WS_CLOSE_SEND_TIMEOUT,
            ws_sink.send(Message::Close(Some(CloseFrame {
                code: if reason == "shutdown" { 1001 } else { 1000 },
                reason: reason.into(),
            }))),
        )
        .await;
    }

    // Ensure consumer task has completely stopped before returning (and dropping session guard).
    let _ = consumer_task.await;
    let _ = tokio::time::timeout(WS_CLOSE_SEND_TIMEOUT, ws_sink.close()).await;
}

async fn try_acquire_ws_audio_lock(
    service: &SpeechService,
    session_id: &str,
    kind: AudioCaptureKind,
    slot: &mut Option<AudioCaptureLock>,
    ws_sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
) -> Result<(), &'static str> {
    let owner = AudioLockOwner::current_process(session_id.to_owned(), kind);
    match service.try_acquire_audio_capture_lock(owner) {
        Ok(lock) => {
            *slot = Some(lock);
            Ok(())
        }
        Err(err) => {
            let code = match err {
                AudioLockError::Busy { .. } => "audio_capture_busy",
                AudioLockError::InvalidPath { .. } | AudioLockError::Io { .. } => {
                    "audio_lock_error"
                }
            };
            let error_event = SpeechServerEvent::Error {
                code: code.to_owned(),
                message: err.to_string(),
            };
            if let Ok(text) = serde_json::to_string(&error_event) {
                let _ = tokio::time::timeout(
                    WS_CLOSE_SEND_TIMEOUT,
                    ws_sink.send(Message::Text(text.into())),
                )
                .await;
            }
            Err(code)
        }
    }
}

#[allow(clippy::too_many_arguments)] // -- internal consumer task wiring shared session channels
async fn run_consumer(
    service: Arc<SpeechService>,
    backend: Arc<dyn SpeechBackend>,
    session_id: String,
    queue: Arc<PcmBackpressureQueue>,
    config_slot: Arc<Mutex<SpeechSessionConfig>>,
    vad_slot: Arc<Mutex<Option<VadSessionOptions>>>,
    out_tx: mpsc::Sender<SpeechServerEvent>,
    mut cancel_rx: watch::Receiver<bool>,
) {
    let mut total_bytes: u64 = 0;
    let mut vad_runtime: Option<(EnergyVad, VadSessionOptions)> = None;
    let mut vad_initialized = false;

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
                if !vad_initialized {
                    vad_initialized = true;
                    if let Some(opts) = vad_slot.lock().unwrap_or_else(|p| p.into_inner()).clone() {
                        let vad_cfg = opts.to_vad_config(cfg.sample_rate_hz);
                        vad_runtime = Some((EnergyVad::new(vad_cfg), opts));
                    }
                }

                let mut trimmed_payload: Option<Vec<u8>> = None;
                let mut raw_cutoff: Option<usize> = None;
                let mut auto_finish = false;
                if let Some((vad, opts)) = vad_runtime.as_mut() {
                    let summary =
                        vad.push_pcm16_with_options(&data, opts.auto_finish_on_end_of_speech);
                    let rms_dbfs = summary.peak_dbfs().round() as i32;
                    for event in summary.events {
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Vad {
                                session_id: session_id.clone(),
                                event,
                                rms_dbfs,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                    }
                    if summary.end_of_speech && opts.auto_finish_on_end_of_speech {
                        auto_finish = true;
                        raw_cutoff = Some(summary.processed_bytes.min(data.len()));
                    }
                    if opts.trim_silence {
                        trimmed_payload = Some(summary.voiced_pcm16);
                    }
                }

                let effective_chunk: &[u8] = match trimmed_payload.as_deref() {
                    Some(voiced) => voiced,
                    None => match raw_cutoff {
                        Some(end) => &data[..end],
                        None => &data,
                    },
                };
                if effective_chunk.is_empty() {
                    drop(guard);
                    if auto_finish {
                        queue.request_finish_now();
                    }
                    continue;
                }

                let chunk_len = effective_chunk.len() as u64;
                let res = transcribe_with_fallback(
                    &service,
                    backend.as_ref(),
                    &session_id,
                    &cfg,
                    effective_chunk,
                    Some(&out_tx),
                    &mut cancel_rx,
                )
                .await;
                drop(guard);

                match res {
                    Ok(Some((partial, accel))) => {
                        total_bytes = total_bytes.saturating_add(chunk_len);
                        if !try_send_partial_event(
                            &out_tx,
                            SpeechServerEvent::Partial {
                                session_id: session_id.clone(),
                                text: partial,
                                accelerator: accel,
                            },
                        ) {
                            backend.cancel_session(&session_id).await;
                            return;
                        }
                    }
                    Ok(None) => {
                        total_bytes = total_bytes.saturating_add(chunk_len);
                    }
                    Err(ConsumerStop::Cancelled) => {
                        backend.cancel_session(&session_id).await;
                        return;
                    }
                    Err(ConsumerStop::Error(msg)) => {
                        queue.cancel();
                        backend.cancel_session(&session_id).await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Error {
                                code: "transcription_failed".to_owned(),
                                message: msg,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "error".to_owned(),
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        return;
                    }
                }
                if auto_finish {
                    queue.request_finish_now();
                }
            }
            QueueWork::Finish => {
                let cfg = config_slot
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone();
                if let Some((vad, opts)) = vad_runtime.as_mut()
                    && opts.trim_silence
                {
                    let tail = vad.flush_remainder();
                    if !tail.is_empty() {
                        let tail_len = tail.len() as u64;
                        match transcribe_with_fallback(
                            &service,
                            backend.as_ref(),
                            &session_id,
                            &cfg,
                            &tail,
                            Some(&out_tx),
                            &mut cancel_rx,
                        )
                        .await
                        {
                            Ok(_) => {
                                total_bytes = total_bytes.saturating_add(tail_len);
                            }
                            Err(ConsumerStop::Cancelled) => {
                                backend.cancel_session(&session_id).await;
                                return;
                            }
                            Err(ConsumerStop::Error(msg)) => {
                                backend.cancel_session(&session_id).await;
                                let _ = send_critical_event(
                                    &out_tx,
                                    SpeechServerEvent::Error {
                                        code: "transcription_failed".to_owned(),
                                        message: msg,
                                    },
                                    &mut cancel_rx,
                                )
                                .await;
                                let _ = send_critical_event(
                                    &out_tx,
                                    SpeechServerEvent::Closed {
                                        session_id: session_id.clone(),
                                        reason: "error".to_owned(),
                                    },
                                    &mut cancel_rx,
                                )
                                .await;
                                return;
                            }
                        }
                    }
                }
                match finish_with_fallback(
                    &service,
                    backend.as_ref(),
                    &session_id,
                    &cfg,
                    total_bytes,
                    Some(&out_tx),
                    &mut cancel_rx,
                )
                .await
                {
                    Ok((text, accel)) => {
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Final {
                                session_id: session_id.clone(),
                                text,
                                total_bytes,
                                accelerator: accel,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "finished".to_owned(),
                            },
                            &mut cancel_rx,
                        )
                        .await;
                    }
                    Err(ConsumerStop::Cancelled) => {
                        backend.cancel_session(&session_id).await;
                    }
                    Err(ConsumerStop::Error(msg)) => {
                        backend.cancel_session(&session_id).await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Error {
                                code: "transcription_failed".to_owned(),
                                message: msg,
                            },
                            &mut cancel_rx,
                        )
                        .await;
                        let _ = send_critical_event(
                            &out_tx,
                            SpeechServerEvent::Closed {
                                session_id: session_id.clone(),
                                reason: "error".to_owned(),
                            },
                            &mut cancel_rx,
                        )
                        .await;
                    }
                }
                return;
            }
            QueueWork::Cancel => {
                backend.cancel_session(&session_id).await;
                return;
            }
        }
    }
}

pub(super) enum ConsumerStop {
    Cancelled,
    Error(String),
}

pub(super) async fn transcribe_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    pcm16: &[u8],
    out_tx: Option<&mpsc::Sender<SpeechServerEvent>>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Option<(String, String)>, ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.transcribe_chunk(session_id, cfg, pcm16, &accel);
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
                    if let Some(tx) = out_tx {
                        let _ = send_critical_event(
                            tx,
                            SpeechServerEvent::Fallback {
                                session_id: session_id.to_owned(),
                                previous_backend: accel.label().to_owned(),
                                active_backend: decision.active_backend.label().to_owned(),
                                reason: decision.reason.unwrap_or(fallback_label),
                            },
                            cancel_rx,
                        )
                        .await;
                    }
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

pub(super) async fn finish_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    total_bytes: u64,
    out_tx: Option<&mpsc::Sender<SpeechServerEvent>>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, String), ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.finish_session(session_id, cfg, total_bytes, &accel);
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
                    if let Some(tx) = out_tx {
                        let _ = send_critical_event(
                            tx,
                            SpeechServerEvent::Fallback {
                                session_id: session_id.to_owned(),
                                previous_backend: accel.label().to_owned(),
                                active_backend: decision.active_backend.label().to_owned(),
                                reason: decision.reason.unwrap_or(fallback_label),
                            },
                            cancel_rx,
                        )
                        .await;
                    }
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
