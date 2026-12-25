//! Authenticated HTTP handlers for Live Voice BYOK provider configuration, key vault writes,
//! voice catalog listing, and Modular TTS synthesis:
//! - `GET    /api/speech/live/providers`
//! - `PUT    /api/speech/live/settings`
//! - `PUT    /api/speech/live/providers/{provider}/key`
//! - `DELETE /api/speech/live/providers/{provider}/key`
//! - `GET    /api/speech/live/providers/{provider}/voices`
//! - `POST   /api/speech/live/tts`

use std::sync::Arc;

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{StreamExt, stream};
use tokio::sync::watch;

use goat2_contracts::{
    LiveVoiceByokConfigSnapshot, LiveVoiceByokProvider, LiveVoiceHearingProvider,
    LiveVoiceKeySetRequest, LiveVoiceSettings, LiveVoiceSpeakingProvider, LiveVoiceTtsRequest,
};

use crate::speech::SpeechService;
use crate::speech::relay::{
    SpeechRouteState, attach_origin_cors, is_bearer_authorized, json_error, preflight_response,
};

use super::byok_vault::{
    ALL_BYOK_PROVIDERS, build_config_snapshot, delete_byok_api_key, parse_provider_slug,
    provider_slug, resolve_byok_api_key, set_byok_api_key,
};
use super::modular_tts::{
    MAX_TTS_AUDIO_BYTES, ModularTtsError, SpokenSentence, SynthesizedAudio, Synthesizer,
    is_safe_voice, join_wav, list_provider_voices, prefetch_sentences, sentence_ranges,
};
use super::{LiveVoiceError, map_live_error};

pub const LIVE_VOICE_PROVIDERS_PATH: &str = "/api/speech/live/providers";
pub const LIVE_VOICE_SETTINGS_PATH: &str = "/api/speech/live/settings";
pub const LIVE_VOICE_PROVIDER_KEY_PATH: &str = "/api/speech/live/providers/{provider}/key";
pub const LIVE_VOICE_PROVIDER_VOICES_PATH: &str = "/api/speech/live/providers/{provider}/voices";
pub const LIVE_VOICE_TTS_PATH: &str = "/api/speech/live/tts";

const MAX_KEY_BODY_BYTES: usize = 16 * 1024;
const MAX_TTS_BODY_BYTES: usize = 32 * 1024;

pub(crate) async fn preflight_live_put(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
) -> Response {
    preflight_response(&state.http_guard, &headers, "PUT, DELETE, OPTIONS")
}

fn normalize_live_voice_settings(
    settings: LiveVoiceSettings,
) -> Result<LiveVoiceSettings, LiveVoiceError> {
    if settings.voices.len() > 16 || settings.models.len() > 16 {
        return Err(LiveVoiceError::InvalidRequest(
            "Too many provider voice or model entries.".into(),
        ));
    }
    let mut voices = std::collections::BTreeMap::new();
    for (provider_key, voice_id) in settings.voices {
        let Some(provider) = parse_provider_slug(&provider_key) else {
            return Err(LiveVoiceError::InvalidRequest(format!(
                "Unknown Live Voice provider '{provider_key}'."
            )));
        };
        let trimmed = voice_id.trim();
        if !trimmed.is_empty() {
            if !is_safe_voice(trimmed) {
                return Err(LiveVoiceError::InvalidRequest(
                    "Invalid voice identifier.".into(),
                ));
            }
            voices.insert(provider_slug(provider).to_owned(), trimmed.to_owned());
        }
    }
    let mut models = std::collections::BTreeMap::new();
    for (provider_key, model_id) in settings.models {
        let Some(provider) = parse_provider_slug(&provider_key) else {
            return Err(LiveVoiceError::InvalidRequest(format!(
                "Unknown Live Voice provider '{provider_key}'."
            )));
        };
        let m = model_id.trim();
        if !m.is_empty() {
            if m.len() > 128
                || !m
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(LiveVoiceError::InvalidRequest(
                    "Invalid model identifier.".into(),
                ));
            }
            models.insert(provider_slug(provider).to_owned(), m.to_owned());
        }
    }
    Ok(LiveVoiceSettings {
        hearing_provider: settings.hearing_provider,
        speaking_provider: settings.speaking_provider,
        voices,
        models,
    })
}

/// Core logic shared by loopback HTTP and paired-phone routes.
pub fn providers_snapshot(service: &SpeechService) -> LiveVoiceByokConfigSnapshot {
    let settings = service.settings().live_voice;
    build_config_snapshot(service.data_dir(), &settings)
}

pub fn update_live_settings(
    service: &SpeechService,
    next: LiveVoiceSettings,
) -> Result<LiveVoiceByokConfigSnapshot, LiveVoiceError> {
    let normalized = normalize_live_voice_settings(next)?;
    let mut full = service.settings();
    full.live_voice = normalized;
    service
        .save_settings(full)
        .map_err(|_| LiveVoiceError::Unavailable("Failed to persist speech settings.".into()))?;
    Ok(providers_snapshot(service))
}

pub fn set_provider_key(
    service: &SpeechService,
    provider_raw: &str,
    raw_api_key: &str,
) -> Result<LiveVoiceByokConfigSnapshot, LiveVoiceError> {
    let provider = parse_provider_slug(provider_raw).ok_or_else(|| {
        LiveVoiceError::InvalidRequest(format!("Unknown Live Voice provider '{provider_raw}'."))
    })?;
    set_byok_api_key(service.data_dir(), provider, raw_api_key)?;
    // If the host has no local STT attached and hearing is still set to Local, auto-select
    // the newly configured BYOK provider for Modular hearing & speaking so tapping Live works
    // immediately without extra clicks (Issue #6614).
    let mut full = service.settings();
    if !service.local_stt_readiness().0
        && full.live_voice.hearing_provider == LiveVoiceHearingProvider::Local
    {
        full.live_voice.hearing_provider = match provider {
            LiveVoiceByokProvider::Elevenlabs => LiveVoiceHearingProvider::Elevenlabs,
            LiveVoiceByokProvider::Openai => LiveVoiceHearingProvider::Openai,
            LiveVoiceByokProvider::Gemini => LiveVoiceHearingProvider::Gemini,
            LiveVoiceByokProvider::Xai => LiveVoiceHearingProvider::Xai,
        };
        if full.live_voice.speaking_provider == LiveVoiceSpeakingProvider::Auto {
            full.live_voice.speaking_provider = match provider {
                LiveVoiceByokProvider::Elevenlabs => LiveVoiceSpeakingProvider::Elevenlabs,
                LiveVoiceByokProvider::Openai => LiveVoiceSpeakingProvider::Openai,
                LiveVoiceByokProvider::Gemini => LiveVoiceSpeakingProvider::Gemini,
                LiveVoiceByokProvider::Xai => LiveVoiceSpeakingProvider::Xai,
            };
        }
        let _ = service.save_settings(full);
    }
    Ok(providers_snapshot(service))
}

pub fn delete_provider_key(
    service: &SpeechService,
    provider_raw: &str,
) -> Result<LiveVoiceByokConfigSnapshot, LiveVoiceError> {
    let provider = parse_provider_slug(provider_raw).ok_or_else(|| {
        LiveVoiceError::InvalidRequest(format!("Unknown Live Voice provider '{provider_raw}'."))
    })?;
    delete_byok_api_key(service.data_dir(), provider)?;
    // If no env fallback remains for the removed provider, reset stale Modular selections.
    if resolve_byok_api_key(service.data_dir(), provider).is_err() {
        let mut full = service.settings();
        let mut changed = false;
        if super::hearing_to_byok(full.live_voice.hearing_provider) == Some(provider) {
            full.live_voice.hearing_provider = LiveVoiceHearingProvider::Local;
            changed = true;
        }
        let speaking_matches = matches!(
            (full.live_voice.speaking_provider, provider),
            (
                LiveVoiceSpeakingProvider::Elevenlabs,
                LiveVoiceByokProvider::Elevenlabs
            ) | (
                LiveVoiceSpeakingProvider::Openai,
                LiveVoiceByokProvider::Openai
            ) | (
                LiveVoiceSpeakingProvider::Gemini,
                LiveVoiceByokProvider::Gemini
            ) | (LiveVoiceSpeakingProvider::Xai, LiveVoiceByokProvider::Xai)
        );
        if speaking_matches {
            full.live_voice.speaking_provider = LiveVoiceSpeakingProvider::Auto;
            changed = true;
        }
        if changed {
            let _ = service.save_settings(full);
        }
    }
    Ok(providers_snapshot(service))
}

pub async fn fetch_provider_voices(
    service: &SpeechService,
    provider_raw: &str,
) -> Result<Vec<goat2_contracts::LiveVoiceVoiceOption>, LiveVoiceError> {
    let provider = parse_provider_slug(provider_raw).ok_or_else(|| {
        LiveVoiceError::InvalidRequest(format!("Unknown Live Voice provider '{provider_raw}'."))
    })?;
    Ok(list_provider_voices(provider, service.data_dir()).await)
}

fn resolve_tts_provider(
    service: &SpeechService,
    explicit: Option<LiveVoiceByokProvider>,
) -> Option<LiveVoiceByokProvider> {
    if let Some(p) = explicit {
        return Some(p);
    }
    let settings = service.settings().live_voice;
    match settings.speaking_provider {
        LiveVoiceSpeakingProvider::Elevenlabs => Some(LiveVoiceByokProvider::Elevenlabs),
        LiveVoiceSpeakingProvider::Openai => Some(LiveVoiceByokProvider::Openai),
        LiveVoiceSpeakingProvider::Gemini => Some(LiveVoiceByokProvider::Gemini),
        LiveVoiceSpeakingProvider::Xai => Some(LiveVoiceByokProvider::Xai),
        LiveVoiceSpeakingProvider::Device => None,
        LiveVoiceSpeakingProvider::Auto => {
            // If hearing is a BYOK provider with a valid key, prefer the same provider for speaking.
            let hearing_match = match settings.hearing_provider {
                LiveVoiceHearingProvider::Elevenlabs => Some(LiveVoiceByokProvider::Elevenlabs),
                LiveVoiceHearingProvider::Openai => Some(LiveVoiceByokProvider::Openai),
                LiveVoiceHearingProvider::Gemini => Some(LiveVoiceByokProvider::Gemini),
                LiveVoiceHearingProvider::Xai => Some(LiveVoiceByokProvider::Xai),
                LiveVoiceHearingProvider::Local => None,
            };
            if let Some(p) = hearing_match
                && resolve_byok_api_key(service.data_dir(), p).is_ok()
            {
                return Some(p);
            }
            ALL_BYOK_PROVIDERS
                .into_iter()
                .find(|&p| resolve_byok_api_key(service.data_dir(), p).is_ok())
        }
    }
}

pub async fn run_tts(service: &SpeechService, req: LiveVoiceTtsRequest) -> Response {
    let Some(provider) = resolve_tts_provider(service, req.provider) else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "tts_unavailable",
            "No BYOK speaking provider is configured on this host.",
        );
    };
    let settings = service.settings().live_voice;
    let slug = provider_slug(provider);
    // The text is what a chat answered: the named one, or those with a live call.
    let receiver = format!("live-voice:{slug}");
    let allowed = match req.thread_id.as_deref() {
        Some(thread) => service.may_voice(Some(thread), None, &receiver),
        None => service.may_voice_all(service.live_voice().live_targets(), &receiver),
    };
    if !allowed {
        return json_error(
            StatusCode::FORBIDDEN,
            goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            "This chat holds Google Workspace data that this voice provider may not receive.",
        );
    }
    let voice = req
        .voice
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| settings.voices.get(slug).map(String::as_str));
    let model = req
        .model
        .as_deref()
        .filter(|m| !m.trim().is_empty())
        .or_else(|| settings.models.get(slug).map(String::as_str));

    // Speech inside a call belongs to the turn it answers. A turn that is over, or a call that is, needs
    // no audio.
    let (generation, turns) = match req.session_id.as_deref() {
        None => (0, None),
        Some(id) => {
            let Some(session) = service.live_voice().get_session(id) else {
                return tts_cancelled();
            };
            let turns = session.gate.subscribe_turn();
            let current = session.gate.active_turn_id();
            if req.turn_id.is_some_and(|turn| turn != current) {
                return tts_cancelled();
            }
            (current, Some(turns))
        }
    };
    let synthesizer = match Synthesizer::new(provider, service.data_dir(), &req.text, voice, model)
    {
        Ok(synthesizer) => synthesizer,
        Err(err) => return tts_error(err),
    };
    let sentences = sentence_ranges(&req.text)
        .into_iter()
        .map(|range| req.text[range].to_owned())
        .collect();
    speak_sentences(generation, turns, sentences, move |sentence| {
        let synthesizer = Arc::clone(&synthesizer);
        async move { synthesizer.speak(&sentence).await }
    })
    .await
}

fn tts_cancelled() -> Response {
    json_error(
        StatusCode::CONFLICT,
        "tts_cancelled",
        "The turn this speech belongs to is over.",
    )
}

/// The first sentence decides the status. The others follow in the same body as they are ready, and a
/// body that cannot be completed ends with an error, so half a reply is never taken for a whole one.
async fn speak_sentences<F, Fut>(
    generation: u64,
    turns: Option<watch::Receiver<u64>>,
    sentences: Vec<String>,
    synthesize: F,
) -> Response
where
    F: Fn(String) -> Fut + Send + 'static,
    Fut: Future<Output = Result<SynthesizedAudio, ModularTtsError>> + Send + 'static,
{
    let mut left = sentences.len();
    let mut spoken = prefetch_sentences(generation, turns, sentences, synthesize);
    let first = match SpokenSentence::next(&mut spoken, generation).await {
        None => return tts_cancelled(),
        Some(Err(err)) => return tts_error(err),
        Some(Ok(audio)) => audio,
    };
    left -= 1;
    let content_type = first.content_type;
    let body = if left == 0 {
        Body::from(first.bytes)
    } else if content_type == "audio/wav" {
        // A WAV file states its length first, so it is complete before it is sent.
        let mut size = first.bytes.len();
        let mut pieces = vec![first.bytes];
        while let Some(audio) = SpokenSentence::next(&mut spoken, generation).await {
            match audio {
                Ok(audio) => {
                    size = size.saturating_add(audio.bytes.len());
                    if size > MAX_TTS_AUDIO_BYTES {
                        return tts_error(ModularTtsError::InvalidResponse);
                    }
                    pieces.push(audio.bytes);
                    left -= 1;
                }
                Err(err) => return tts_error(err),
            }
        }
        if left > 0 {
            return tts_cancelled();
        }
        match join_wav(&pieces) {
            Ok(wav) => Body::from(wav),
            Err(err) => return tts_error(err),
        }
    } else {
        // MP3 frames stand on their own, so the pieces of a reply can follow each other.
        let start = (first.bytes.len(), left, spoken);
        let rest = stream::unfold(Some(start), move |state| async move {
            let (sent, left, mut spoken) = state?;
            if left == 0 {
                return None;
            }
            let piece = SpokenSentence::next(&mut spoken, generation).await;
            match piece {
                Some(Ok(audio))
                    if sent.saturating_add(audio.bytes.len()) <= MAX_TTS_AUDIO_BYTES =>
                {
                    let sent = sent + audio.bytes.len();
                    Some((Ok(Bytes::from(audio.bytes)), Some((sent, left - 1, spoken))))
                }
                _ => Some((Err(std::io::Error::other("speech was cut short")), None)),
            }
        });
        Body::from_stream(stream::iter([Ok(Bytes::from(first.bytes))]).chain(rest))
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

fn tts_error(err: ModularTtsError) -> Response {
    match err {
        ModularTtsError::Auth(err) => json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "tts_auth_unavailable",
            err.to_string(),
        ),
        ModularTtsError::InvalidText
        | ModularTtsError::InvalidVoice
        | ModularTtsError::InvalidModel => json_error(
            StatusCode::BAD_REQUEST,
            "invalid_tts_request",
            "Invalid TTS request parameters.",
        ),
        ModularTtsError::UpstreamStatus { status } => json_error(
            StatusCode::BAD_GATEWAY,
            "tts_upstream_error",
            format!("Speech synthesis provider returned HTTP {status}."),
        ),
        ModularTtsError::Transport { .. } | ModularTtsError::InvalidResponse => json_error(
            StatusCode::BAD_GATEWAY,
            "tts_upstream_error",
            "Speech synthesis provider failed to return audio.",
        ),
    }
}

// --- Loopback HTTP handlers ---

pub(crate) async fn get_providers_http(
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
        Json(providers_snapshot(&state.service)).into_response()
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn put_settings_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        match axum::body::to_bytes(body, MAX_KEY_BODY_BYTES).await {
            Err(_) => json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Settings payload exceeds size limit.",
            ),
            Ok(bytes) => match serde_json::from_slice::<LiveVoiceSettings>(&bytes) {
                Err(err) => json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    format!("Invalid Live Voice settings payload: {err}"),
                ),
                Ok(next) => match update_live_settings(&state.service, next) {
                    Ok(snap) => Json(snap).into_response(),
                    Err(err) => map_live_error(err),
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn put_provider_key_http(
    State(state): State<SpeechRouteState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        match axum::body::to_bytes(body, MAX_KEY_BODY_BYTES).await {
            Err(_) => json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "API key payload exceeds size limit.",
            ),
            Ok(bytes) => match serde_json::from_slice::<LiveVoiceKeySetRequest>(&bytes) {
                Err(_) => json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "Invalid API key request payload.",
                ),
                Ok(req) => match set_provider_key(&state.service, &provider, &req.api_key) {
                    Ok(snap) => Json(snap).into_response(),
                    Err(err) => map_live_error(err),
                },
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn delete_provider_key_http(
    State(state): State<SpeechRouteState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        match delete_provider_key(&state.service, &provider) {
            Ok(snap) => Json(snap).into_response(),
            Err(err) => map_live_error(err),
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn get_provider_voices_http(
    State(state): State<SpeechRouteState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        match fetch_provider_voices(&state.service, &provider).await {
            Ok(voices) => Json(voices).into_response(),
            Err(err) => map_live_error(err),
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

pub(crate) async fn post_tts_http(
    State(state): State<SpeechRouteState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let mut response = if !is_bearer_authorized(&state.service, &headers) {
        json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "valid bearer token is required",
        )
    } else {
        match axum::body::to_bytes(body, MAX_TTS_BODY_BYTES).await {
            Err(_) => json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "TTS payload exceeds 32 KiB limit.",
            ),
            Ok(bytes) => match serde_json::from_slice::<LiveVoiceTtsRequest>(&bytes) {
                Err(_) => json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "Invalid TTS request payload.",
                ),
                Ok(req) => run_tts(&state.service, req).await,
            },
        }
    };
    attach_origin_cors(&state.http_guard, &headers, &mut response);
    response
}

#[cfg(test)]
mod tts_tests {
    use super::*;
    use axum::body::to_bytes;

    fn audio(
        content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<SynthesizedAudio, ModularTtsError> {
        Ok(SynthesizedAudio {
            content_type,
            bytes,
        })
    }
    fn many(count: usize) -> Vec<String> {
        (0..count).map(|n| n.to_string()).collect()
    }

    #[tokio::test]
    async fn a_reply_is_one_body_in_order() {
        let mp3 = speak_sentences(0, None, many(5), |text| async move {
            audio("audio/mpeg", text.into_bytes())
        })
        .await;
        assert_eq!(mp3.status(), StatusCode::OK);
        assert_eq!(mp3.headers()[header::CONTENT_TYPE], "audio/mpeg");
        assert_eq!(to_bytes(mp3.into_body(), 100).await.unwrap(), "01234");
        let wav = |bytes: &[u8]| {
            crate::speech::realtime::modular_stt::encode_pcm16_wav(bytes, 24_000).unwrap()
        };
        let response = speak_sentences(0, None, many(2), move |text| {
            let piece = wav(text.repeat(2).as_bytes());
            async move { audio("audio/wav", piece) }
        })
        .await;
        assert_eq!(
            to_bytes(response.into_body(), 100).await.unwrap(),
            wav(b"0011")
        );
    }

    #[tokio::test]
    async fn a_failure_or_a_barge_in_is_never_a_complete_reply() {
        let failed = speak_sentences(0, None, many(2), |_| async {
            Err(ModularTtsError::UpstreamStatus { status: 401 })
        })
        .await;
        assert_eq!(failed.status(), StatusCode::BAD_GATEWAY);
        for content_type in ["audio/mpeg", "audio/wav"] {
            let (turn, turns) = watch::channel(1);
            let reply = tokio::spawn(speak_sentences(
                1,
                Some(turns),
                many(3),
                move |text| async move {
                    if text != "0" {
                        std::future::pending::<()>().await;
                    }
                    audio(content_type, text.into_bytes())
                },
            ));
            if content_type == "audio/wav" {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                turn.send_replace(2);
                assert_eq!(reply.await.unwrap().status(), StatusCode::CONFLICT);
            } else {
                let response = reply.await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                turn.send_replace(2);
                assert!(to_bytes(response.into_body(), 100).await.is_err());
            }
        }
    }
}
