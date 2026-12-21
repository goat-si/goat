//! Authenticated HTTP speech status, models, catalog and model-action handlers, plus locale
//! validation, PCM16 extraction and bounded request-body reading.

use std::sync::Arc;

use axum::Json;
use axum::body::{Body, BodyDataStream};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Version, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

use crate::speech::{SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES, SpeechService, SpeechSessionConfig};

use super::{
    BODY_RESERVE_CAP_BYTES, MAX_LOCALE_LEN, MAX_SAMPLE_RATE_HZ, MIN_SAMPLE_RATE_HZ,
    REJECTED_BODY_DRAIN_IDLE_TIMEOUT, REJECTED_BODY_DRAIN_MAX_BYTES,
    REJECTED_BODY_DRAIN_TOTAL_TIMEOUT, REJECTED_BODY_PAUSE_LINGER, SpeechRouteState,
    attach_origin_cors, is_bearer_authorized, json_error, preflight_response,
};

pub(super) async fn preflight_get_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "GET, OPTIONS")
}

pub(super) async fn preflight_post_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "POST, OPTIONS")
}

pub(super) async fn status_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        Json(state.service.capability_status()).into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) async fn models_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        Json(state.service.models_snapshot()).into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

fn query_includes_opt_in(raw_query: Option<&str>) -> bool {
    raw_query.is_some_and(|query| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .any(|(key, value)| key == "includeOptIn" && matches!(value, "true" | "1"))
    })
}

pub(super) async fn catalog_http(
    State(state): State<SpeechRouteState>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else if let Ok(catalog) = crate::speech::catalog::catalog() {
        let engine_version = crate::speech::worker::native::ENGINE_VERSION;
        let include_opt_in = query_includes_opt_in(raw_query.as_deref());
        let selected = state.service.settings().model_id;
        let models: Vec<_> = catalog
            .visible_models(engine_version, include_opt_in)
            .into_iter()
            .map(|m| {
                let mut item = serde_json::json!({
                    "id": m.id,
                    "name": m.name,
                    "description": m.description,
                    "size": m.size,
                    "languages": m.languages,
                    "recommended": m.recommended,
                    "supportsStreaming": m.supports_streaming,
                    "installed": state.service.model_installed(m),
                    "selected": m.id == selected,
                    "compatible": m.compatible_with_engine(engine_version),
                });
                if let Some(obj) = item.as_object_mut() {
                    if let Some(min) = &m.min_engine_version {
                        obj.insert("minEngineVersion".into(), serde_json::json!(min));
                    }
                    if m.opt_in {
                        obj.insert("optIn".into(), serde_json::json!(true));
                    }
                }
                item
            })
            .collect();
        let mut payload = serde_json::json!({
            "models": models,
            "selectedModelId": selected,
            "download": state.service.download_snapshot(),
        });
        if include_opt_in && let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "apiModels".into(),
                serde_json::json!(catalog.opt_in_api_models()),
            );
        }
        Json(payload).into_response()
    } else {
        json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "catalog_error",
            "Speech catalog is invalid",
        )
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModelAction {
    model_id: String,
}

pub(super) async fn model_action_http(
    State(state): State<SpeechRouteState>,
    Path(action): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let result = async {
        if !is_bearer_authorized(&state.service, &headers) {
            return json_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "valid bearer token is required",
            );
        }
        let Ok(bytes) = axum::body::to_bytes(body, 4096).await else {
            return json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "body_too_large",
                "Request body is too large",
            );
        };
        let Ok(request) = serde_json::from_slice::<ModelAction>(&bytes) else {
            return json_error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Expected modelId",
            );
        };
        let Some(model) = state.service.model(&request.model_id) else {
            return json_error(
                StatusCode::NOT_FOUND,
                "unknown_model",
                "Unknown speech model",
            );
        };
        let service = &state.service;
        let result = match action.as_str() {
            "download" => service.start_download(
                &request.model_id,
                service
                    .model_source
                    .read()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ),
            "cancel" => service.cancel_download(&request.model_id),
            "select" => {
                if !model.compatible_with_engine(crate::speech::worker::native::ENGINE_VERSION) {
                    Err("engine_upgrade_required")
                } else if !service.model_installed(&model) {
                    Err("not_installed")
                } else {
                    let mut settings = service.settings();
                    settings.model_id = model.id;
                    service.save_settings(settings).map_err(|_| "storage_error")
                }
            }
            "remove" => match service.try_begin_model_removal() {
                Err(code) => Err(code),
                Ok(_removal_guard) => {
                    // Drain any idle or retiring resident workers while the removal gate blocks
                    // new session admissions, downloads, and warm-pool check-ins so model files
                    // cannot be held open (critical on Windows).
                    if let Some(backend) = service.current_backend() {
                        backend.shutdown_idle_workers().await;
                    }
                    let entry = model.download_entry();
                    let paths = service.models().final_path(&entry).and_then(|final_path| {
                        service
                            .models()
                            .part_path(&entry)
                            .map(|part_path| [final_path, part_path])
                    });
                    paths.map_err(|_| "storage_error").and_then(|paths| {
                        for path in paths {
                            match std::fs::remove_file(path) {
                                Ok(()) => (),
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                                Err(_) => return Err("storage_error"),
                            }
                        }
                        Ok(())
                    })
                }
            },
            _ => return json_error(StatusCode::NOT_FOUND, "not_found", "Unknown action"),
        };
        match result {
            Ok(()) => (
                if action == "download" {
                    StatusCode::ACCEPTED
                } else {
                    StatusCode::OK
                },
                Json(serde_json::json!({"ok":true})),
            )
                .into_response(),
            Err(code) => json_error(
                if code == "unknown_model" {
                    StatusCode::NOT_FOUND
                } else if code == "storage_error" {
                    StatusCode::INTERNAL_SERVER_ERROR
                } else {
                    StatusCode::CONFLICT
                },
                code,
                code,
            ),
        }
    }
    .await;
    let mut response = result;
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(super) fn validate_locale(locale: Option<String>) -> Result<Option<String>, &'static str> {
    match locale {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > MAX_LOCALE_LEN
                || !trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err("locale must be a valid BCP-47 tag up to 64 characters");
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

/// Extracts a borrowed PCM16 byte slice and sample rate from either a RIFF/WAVE container or raw
/// PCM16 bytes without copying the underlying audio buffer.
pub(super) fn extract_pcm16_audio<'a>(
    raw: &'a [u8],
    requested_sample_rate: Option<u32>,
) -> Result<(&'a [u8], u32), String> {
    if raw.is_empty() {
        return Err("audio payload must not be empty".to_owned());
    }
    if raw.len() > SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES {
        return Err(format!(
            "decoded audio exceeds maximum {} bytes",
            SPEECH_HTTP_TRANSCRIBE_MAX_AUDIO_BYTES
        ));
    }

    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WAVE" {
        let mut offset = 12usize;
        let mut wav_sample_rate: Option<u32> = None;
        let mut pcm_data: Option<&'a [u8]> = None;

        while offset + 8 <= raw.len() {
            let chunk_id = &raw[offset..offset + 4];
            let chunk_size = u32::from_le_bytes([
                raw[offset + 4],
                raw[offset + 5],
                raw[offset + 6],
                raw[offset + 7],
            ]) as usize;
            let data_start = offset + 8;
            let Some(data_end) = data_start.checked_add(chunk_size) else {
                return Err("invalid WAV chunk length".to_owned());
            };
            if data_end > raw.len() {
                return Err("truncated WAV chunk payload".to_owned());
            }
            if chunk_id == b"fmt " {
                if chunk_size < 16 {
                    return Err("WAV fmt chunk is too short".to_owned());
                }
                let audio_format = u16::from_le_bytes([raw[data_start], raw[data_start + 1]]);
                let channels = u16::from_le_bytes([raw[data_start + 2], raw[data_start + 3]]);
                let sample_rate = u32::from_le_bytes([
                    raw[data_start + 4],
                    raw[data_start + 5],
                    raw[data_start + 6],
                    raw[data_start + 7],
                ]);
                let bits_per_sample =
                    u16::from_le_bytes([raw[data_start + 14], raw[data_start + 15]]);
                if audio_format != 1 || bits_per_sample != 16 {
                    return Err("WAV audio must be uncompressed 16-bit PCM".to_owned());
                }
                if channels != 1 {
                    return Err("WAV audio must be mono (1-channel) 16-bit PCM".to_owned());
                }
                wav_sample_rate = Some(sample_rate);
            } else if chunk_id == b"data" {
                pcm_data = Some(&raw[data_start..data_end]);
            }
            // RIFF chunks are word-aligned (pad byte when chunk_size is odd).
            offset = data_end.saturating_add(chunk_size & 1);
        }

        let Some(rate) = wav_sample_rate else {
            return Err("WAV payload is missing fmt chunk".to_owned());
        };
        if let Some(requested) = requested_sample_rate
            && requested != rate
        {
            return Err(
                "sampleRateHz query parameter does not match WAV header sample rate".to_owned(),
            );
        }
        if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
            return Err(format!(
                "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
            ));
        }
        let Some(data) = pcm_data else {
            return Err("WAV payload is missing data chunk".to_owned());
        };
        if data.is_empty() || !data.len().is_multiple_of(2) {
            return Err(
                "WAV PCM16 data chunk must be non-empty with an even byte length".to_owned(),
            );
        }
        return Ok((data, rate));
    }

    let rate = requested_sample_rate.unwrap_or(SpeechSessionConfig::DEFAULT_SAMPLE_RATE_HZ);
    if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate) {
        return Err(format!(
            "sampleRateHz must be between {MIN_SAMPLE_RATE_HZ} and {MAX_SAMPLE_RATE_HZ}"
        ));
    }
    if !raw.len().is_multiple_of(2) {
        return Err("PCM16 audio payload must have an even byte length".to_owned());
    }
    Ok((raw, rate))
}

pub(super) enum ReadBodyError {
    TooLarge(BodyDataStream),
    StreamIo,
}

fn has_expect_100_continue(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::EXPECT)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| v.trim().eq_ignore_ascii_case("100-continue"))
}

async fn drain_rejected_body(
    mut stream: BodyDataStream,
    mut shutdown_rx: watch::Receiver<bool>,
    _permit: OwnedSemaphorePermit,
) {
    let deadline = tokio::time::Instant::now() + REJECTED_BODY_DRAIN_TOTAL_TIMEOUT;
    let mut drained: usize = 0;

    loop {
        if *shutdown_rx.borrow() {
            return;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::select! {
            biased;
            _ = shutdown_rx.changed() => return,
            next = tokio::time::timeout(
                remaining.min(REJECTED_BODY_DRAIN_IDLE_TIMEOUT),
                stream.next(),
            ) => {
                match next {
                    Ok(Some(Ok(chunk))) => {
                        drained = drained.saturating_add(chunk.len());
                        if drained >= REJECTED_BODY_DRAIN_MAX_BYTES {
                            break;
                        }
                    }
                    Ok(None) | Ok(Some(Err(_))) | Err(_) => return,
                }
            }
        }
    }

    if drained >= REJECTED_BODY_DRAIN_MAX_BYTES {
        let linger = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .min(REJECTED_BODY_PAUSE_LINGER);
        if !linger.is_zero() {
            tokio::select! {
                biased;
                _ = shutdown_rx.changed() => {}
                _ = tokio::time::sleep(linger) => {}
            }
        }
    }
}

pub(super) fn reject_oversized_body(
    service: &Arc<SpeechService>,
    drain_sem: &Arc<Semaphore>,
    version: Version,
    headers: &HeaderMap,
    stream: BodyDataStream,
    message: String,
) -> Response {
    let mut resp = json_error(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", message);
    if version != Version::HTTP_2 {
        resp.headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    if version != Version::HTTP_2
        && !has_expect_100_continue(headers)
        && let Ok(permit) = drain_sem.clone().try_acquire_owned()
    {
        tokio::spawn(drain_rejected_body(
            stream,
            service.subscribe_shutdown(),
            permit,
        ));
    }
    resp
}

pub(super) async fn read_bounded_body(
    body: Body,
    declared_len: Option<u64>,
    max_bytes: usize,
) -> Result<axum::body::Bytes, ReadBodyError> {
    let mut stream = body.into_data_stream();
    let reserve = declared_len
        .map_or(0, |n| usize::try_from(n).unwrap_or(BODY_RESERVE_CAP_BYTES))
        .min(BODY_RESERVE_CAP_BYTES);
    let mut buf = Vec::with_capacity(reserve);
    while let Some(item) = stream.next().await {
        match item {
            Ok(chunk) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    drop(buf);
                    return Err(ReadBodyError::TooLarge(stream));
                }
                buf.extend_from_slice(&chunk);
            }
            Err(_) => return Err(ReadBodyError::StreamIo),
        }
    }
    Ok(axum::body::Bytes::from(buf))
}
