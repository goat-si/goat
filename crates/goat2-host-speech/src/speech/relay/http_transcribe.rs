//! Bounded one-shot HTTP transcription endpoint (`/api/speech/transcribe`) with backend fallback.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Version};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

use crate::speech::{
    SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES, SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES,
    SPEECH_PCM_BACKPRESSURE_MAX_BYTES, SpeechBackend, SpeechBackendError, SpeechService,
    SpeechSessionConfig,
};

use super::compressed_audio::{
    self, CompressedAudioError, CompressedKind, MAX_COMPRESSED_AUDIO_BYTES, OUTPUT_RATE_HZ,
};
use super::http::{
    ReadBodyError, extract_pcm16_audio, read_bounded_body, reject_oversized_body, validate_locale,
};
use super::session::ConsumerStop;
use super::{
    HttpTranscribeJsonRequest, HttpTranscribeSuccessBody, SpeechRouteState, TranscribeQuery,
    attach_origin_cors, is_bearer_authorized, json_error, wait_true,
};

pub(super) async fn transcribe_http(
    State(state): State<SpeechRouteState>,
    version: Version,
    query: Result<Query<TranscribeQuery>, axum::extract::rejection::QueryRejection>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = match query {
        Ok(Query(query)) => {
            transcribe_http_inner(
                &state.service,
                &state.rejected_body_drain_semaphore,
                version,
                query,
                &headers,
                body,
            )
            .await
        }
        Err(_) => {
            if !is_bearer_authorized(&state.service, &headers) {
                json_error(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "valid bearer token is required",
                )
            } else {
                json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "invalid transcription query parameters",
                )
            }
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

async fn transcribe_http_inner(
    service: &Arc<SpeechService>,
    drain_sem: &Arc<Semaphore>,
    version: Version,
    query: TranscribeQuery,
    headers: &HeaderMap,
    body: Body,
) -> Response {
    if !is_bearer_authorized(service, headers) {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        );
    }

    if service.is_shutting_down() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is shutting down.",
        );
    }

    let Some(backend) = service.current_backend() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "No local speech transcription engine is attached yet.",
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

    let Some(mut _transcribe_permit) = service.try_acquire_http_transcribe_permit() else {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "speech_busy",
            "too many concurrent transcription requests",
        );
    };

    let declared_len = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if let Some(len) = declared_len
        && len > SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES as u64
    {
        return reject_oversized_body(
            service,
            drain_sem,
            version,
            headers,
            body.into_data_stream(),
            format!(
                "request body exceeds maximum {} bytes",
                SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES
            ),
        );
    }

    let raw_body =
        match read_bounded_body(body, declared_len, SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(ReadBodyError::TooLarge(stream)) => {
                return reject_oversized_body(
                    service,
                    drain_sem,
                    version,
                    headers,
                    stream,
                    format!(
                        "request body exceeds maximum {} bytes",
                        SPEECH_HTTP_TRANSCRIBE_MAX_BODY_BYTES
                    ),
                );
            }
            Err(ReadBodyError::StreamIo) => {
                return json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "failed to read transcription request body",
                );
            }
        };

    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .split(';')
        .next()
        .unwrap_or("application/json")
        .trim()
        .to_ascii_lowercase();

    let (raw_audio, sample_rate_opt, locale_raw, trim_silence) = match (
        CompressedKind::from_content_type(&content_type),
        content_type.as_str(),
    ) {
        (None, "audio/wav" | "audio/x-wav" | "audio/pcm" | "application/octet-stream") => (
            raw_body,
            query.sample_rate_hz,
            query.locale,
            query.trim_silence.unwrap_or(false),
        ),
        (Some(kind), _) => {
            match decode_compressed(service, _transcribe_permit, raw_body, kind).await {
                Ok((permit, pcm)) => {
                    _transcribe_permit = permit;
                    (
                        pcm,
                        // The container names its own rate, so a rate in the query says nothing here.
                        Some(OUTPUT_RATE_HZ),
                        query.locale,
                        query.trim_silence.unwrap_or(false),
                    )
                }
                Err(response) => return response,
            }
        }
        (None, "application/json" | "") => {
            let parsed = match serde_json::from_slice::<HttpTranscribeJsonRequest>(&raw_body) {
                Ok(req) => req,
                Err(_) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_request",
                        "expected JSON body with audioBase64",
                    );
                }
            };
            let decoded = match base64::engine::general_purpose::STANDARD
                .decode(parsed.audio_base64.trim())
            {
                Ok(bytes) => bytes,
                Err(_) => {
                    return json_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_audio",
                        "audioBase64 is not valid base64",
                    );
                }
            };
            (
                axum::body::Bytes::from(decoded),
                parsed.sample_rate_hz,
                parsed.locale,
                parsed.trim_silence.or(query.trim_silence).unwrap_or(false),
            )
        }
        (None, other) => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "unsupported_content_type",
                format!("unsupported content-type: {other}"),
            );
        }
    };

    if raw_audio.len() > SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES {
        return json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "decoded audio exceeds maximum {} bytes",
                SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES
            ),
        );
    }

    let locale = match validate_locale(locale_raw) {
        Ok(val) => val,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_request", msg),
    };

    let (mut pcm16, sample_rate_hz) = match extract_pcm16_audio(&raw_audio, sample_rate_opt) {
        Ok(val) => val,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, "invalid_audio", msg),
    };

    if trim_silence {
        let vad_cfg = crate::speech::VadConfig::for_sample_rate(sample_rate_hz);
        let trimmed = crate::speech::trim_silence_pcm16(pcm16, &vad_cfg);
        if !trimmed.speech_detected {
            return Json(HttpTranscribeSuccessBody {
                ok: true,
                text: String::new(),
                accelerator: service.fallback().active_backend().label().to_owned(),
                fallback_active: service.fallback().snapshot().fallback_active,
                total_bytes: 0,
            })
            .into_response();
        }
        pcm16 = trimmed.trimmed;
    }

    let session_id = format!("http-{}", uuid::Uuid::new_v4());
    let Some(_session_guard) = service.try_register_session(session_id.clone()) else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is shutting down.",
        );
    };

    let cfg = SpeechSessionConfig {
        sample_rate_hz,
        locale,
    };
    let mut shutdown_rx = service.subscribe_shutdown();
    let total_bytes = pcm16.len() as u64;

    if backend.supports_direct_oneshot() {
        let result = tokio::select! {
            () = wait_true(&mut shutdown_rx) => return json_error(StatusCode::SERVICE_UNAVAILABLE, "speech_unavailable", "Speech service is shutting down."),
            result = tokio::time::timeout(Duration::from_secs(120), backend.transcribe_oneshot(&cfg, pcm16)) => result,
        };
        return match result {
            Ok(Ok(text)) => Json(HttpTranscribeSuccessBody {
                ok: true,
                text,
                accelerator: service.fallback().active_backend().label().to_owned(),
                fallback_active: service.fallback().snapshot().fallback_active,
                total_bytes,
            })
            .into_response(),
            Ok(Err(error)) => json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transcription_failed",
                error.to_string(),
            ),
            Err(_) => json_error(
                StatusCode::GATEWAY_TIMEOUT,
                "transcription_failed",
                "Speech transcription timed out.",
            ),
        };
    }

    for chunk in pcm16.chunks(SPEECH_PCM_BACKPRESSURE_MAX_BYTES) {
        match http_transcribe_chunk_with_fallback(
            service,
            backend.as_ref(),
            &session_id,
            &cfg,
            chunk,
            &mut shutdown_rx,
        )
        .await
        {
            Ok(()) => {}
            Err(ConsumerStop::Cancelled) => {
                backend.cancel_session(&session_id).await;
                return json_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "speech_unavailable",
                    "Speech service is shutting down.",
                );
            }
            Err(ConsumerStop::Error(msg)) => {
                backend.cancel_session(&session_id).await;
                return json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "transcription_failed",
                    msg,
                );
            }
        }
    }

    match http_finish_with_fallback(
        service,
        backend.as_ref(),
        &session_id,
        &cfg,
        total_bytes,
        &mut shutdown_rx,
    )
    .await
    {
        Ok((text, accelerator)) => {
            let fallback_active = service.fallback().snapshot().fallback_active;
            Json(HttpTranscribeSuccessBody {
                ok: true,
                text,
                accelerator,
                fallback_active,
                total_bytes,
            })
            .into_response()
        }
        Err(ConsumerStop::Cancelled) => {
            backend.cancel_session(&session_id).await;
            json_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "speech_unavailable",
                "Speech service is shutting down.",
            )
        }
        Err(ConsumerStop::Error(msg)) => {
            backend.cancel_session(&session_id).await;
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "transcription_failed",
                msg,
            )
        }
    }
}

/// Decodes on a blocking thread. The permit goes along, so a request that is gone still counts until its
/// thread has stopped, which the dropped guard asks for at once.
async fn decode_compressed(
    service: &SpeechService,
    permit: OwnedSemaphorePermit,
    raw: axum::body::Bytes,
    kind: CompressedKind,
) -> Result<(OwnedSemaphorePermit, axum::body::Bytes), Response> {
    struct CancelOnDrop(Arc<AtomicBool>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let guard = CancelOnDrop(Arc::default());
    let cancel = guard.0.clone();
    let mut shutdown = service.subscribe_shutdown();
    let work = tokio::task::spawn_blocking(move || {
        let decoded = compressed_audio::decode(raw.into(), kind, &cancel);
        (permit, decoded)
    });
    let shutting_down = || {
        json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "speech_unavailable",
            "Speech service is shutting down.",
        )
    };
    let finished = tokio::select! {
        biased;
        () = wait_true(&mut shutdown) => return Err(shutting_down()),
        finished = work => finished,
    };
    let invalid = |message: &str| json_error(StatusCode::BAD_REQUEST, "invalid_audio", message);
    match finished {
        Ok((permit, Ok(pcm))) => Ok((permit, pcm.into())),
        Ok((_, Err(CompressedAudioError::Invalid(message)))) => Err(invalid(message)),
        Ok((_, Err(CompressedAudioError::TooLong))) => Err(json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "audio_too_long",
            "The recording is longer than 5 minutes.",
        )),
        Ok((_, Err(CompressedAudioError::TooLarge))) => Err(json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!("compressed audio exceeds maximum {MAX_COMPRESSED_AUDIO_BYTES} bytes"),
        )),
        Ok((_, Err(CompressedAudioError::Cancelled))) => Err(shutting_down()),
        // A decoder that panicked on damaged input took nothing else down.
        Err(_) => Err(invalid("the audio could not be decoded")),
    }
}

async fn http_transcribe_chunk_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    pcm16: &[u8],
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(), ConsumerStop> {
    let mut accel = service.fallback().active_backend();
    for attempt in 0..2 {
        let fut = backend.transcribe_chunk(session_id, cfg, pcm16, &accel);
        let outcome = tokio::select! {
            biased;
            () = wait_true(cancel_rx) => return Err(ConsumerStop::Cancelled),
            res = fut => res,
        };
        match outcome {
            Ok(_) => return Ok(()),
            Err(SpeechBackendError::Crash(kind)) if attempt == 0 && accel.is_gpu() => {
                let fallback_label = kind.reason_label();
                let decision = service.fallback().record_crash(kind);
                if decision.fallback_triggered || decision.active_backend.is_cpu() {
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

async fn http_finish_with_fallback(
    service: &SpeechService,
    backend: &dyn SpeechBackend,
    session_id: &str,
    cfg: &SpeechSessionConfig,
    total_bytes: u64,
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
