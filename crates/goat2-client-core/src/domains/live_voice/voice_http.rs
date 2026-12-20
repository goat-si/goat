//! Voice dictation (`/api/voice/prewarm`, `/api/voice/transcribe`) and BYOK HTTP parsers.

use std::collections::BTreeMap;

use super::LiveVoiceDomainError;
use super::byok::ByokVoiceOption;
use super::protocol::{
    MAX_LIVE_V2_SERVER_FRAME_BYTES, MAX_VOICE_SAMPLE_RATE_HZ, MAX_VOICE_TRANSCRIBE_BODY_BYTES,
    MIN_VOICE_SAMPLE_RATE_HZ, VOICE_PREWARM_PATH, VOICE_TRANSCRIBE_PATH, extract_error_message,
};
use super::protocol_types::{
    LiveVoiceByokConfigSnapshot, LiveVoiceHttpMethod, LiveVoiceHttpRequest, VoicePrewarmRequest,
    VoicePrewarmResponse, VoiceTranscribeRequest, VoiceTranscribeResponse,
};

pub fn build_voice_prewarm_request(
    req: &VoicePrewarmRequest,
) -> Result<LiveVoiceHttpRequest, LiveVoiceDomainError> {
    let body_json = serde_json::to_string(req).map_err(|_| {
        LiveVoiceDomainError::protocol_error("serialize_failed", "failed to encode prewarm request")
    })?;
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    Ok(LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Post,
        path: VOICE_PREWARM_PATH.to_owned(),
        headers,
        body_json: Some(body_json),
        timeout_ms: 10_000,
    })
}

pub fn parse_voice_prewarm_response(
    status_code: i32,
    body: &str,
) -> Result<VoicePrewarmResponse, LiveVoiceDomainError> {
    if body.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "frame_too_large",
            "voice prewarm response exceeds 256 KiB bound",
        ));
    }
    if !(200..300).contains(&status_code) {
        return Err(LiveVoiceDomainError::protocol_error(
            "prewarm_failed",
            extract_error_message(body)
                .unwrap_or_else(|| format!("voice prewarm failed ({status_code})")),
        ));
    }
    serde_json::from_str::<VoicePrewarmResponse>(body).map_err(|_| {
        LiveVoiceDomainError::protocol_error("invalid_frame", "invalid voice prewarm response JSON")
    })
}

fn is_valid_base64_payload(raw: &str) -> bool {
    let mut non_ws = 0usize;
    let mut pad_count = 0usize;
    for b in raw.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad_count += 1;
            if pad_count > 2 {
                return false;
            }
            non_ws += 1;
            continue;
        }
        if pad_count > 0 {
            return false;
        }
        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
            return false;
        }
        non_ws += 1;
    }
    non_ws > pad_count && non_ws.is_multiple_of(4)
}

pub fn build_voice_transcribe_request(
    req: &VoiceTranscribeRequest,
) -> Result<LiveVoiceHttpRequest, LiveVoiceDomainError> {
    if !is_valid_base64_payload(&req.audio_base64) {
        return Err(LiveVoiceDomainError::invalid_input(
            "audio_base64",
            "audioBase64 must be non-empty valid standard base64",
        ));
    }
    if let Some(mime) = req.mime_type.as_deref() {
        let base = mime.split(';').next().unwrap_or("").trim();
        if !base.eq_ignore_ascii_case("audio/wav")
            && !base.eq_ignore_ascii_case("audio/x-wav")
            && !base.eq_ignore_ascii_case("audio/wave")
        {
            return Err(LiveVoiceDomainError::invalid_input(
                "mime_type",
                "voice transcription only accepts audio/wav payloads",
            ));
        }
    }
    if let Some(rate) = req.sample_rate_hz
        && !(MIN_VOICE_SAMPLE_RATE_HZ..=MAX_VOICE_SAMPLE_RATE_HZ).contains(&rate)
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "sample_rate_hz",
            "sampleRateHz must be between 8000 and 48000 Hz",
        ));
    }
    if let Some(dur) = req.duration_ms
        && (!dur.is_finite() || dur <= 0.0)
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "duration_ms",
            "durationMs must be a positive finite number",
        ));
    }
    if let Some(locale) = req.locale.as_deref() {
        let trimmed = locale.trim();
        if trimmed.is_empty() || trimmed.len() > 64 {
            return Err(LiveVoiceDomainError::invalid_input(
                "locale",
                "locale must be between 1 and 64 characters",
            ));
        }
    }
    let body_json = serde_json::to_string(req).map_err(|_| {
        LiveVoiceDomainError::protocol_error(
            "serialize_failed",
            "failed to encode transcribe request",
        )
    })?;
    if body_json.len() > MAX_VOICE_TRANSCRIBE_BODY_BYTES {
        return Err(LiveVoiceDomainError::invalid_input(
            "body",
            "voice transcription payload exceeds 22 MiB limit",
        ));
    }
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    Ok(LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Post,
        path: VOICE_TRANSCRIBE_PATH.to_owned(),
        headers,
        body_json: Some(body_json),
        timeout_ms: 120_000,
    })
}

pub fn parse_voice_transcribe_response(
    status_code: i32,
    body: &str,
) -> Result<VoiceTranscribeResponse, LiveVoiceDomainError> {
    if body.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "frame_too_large",
            "voice transcribe response exceeds 256 KiB bound",
        ));
    }
    if !(200..300).contains(&status_code) {
        return Err(LiveVoiceDomainError::protocol_error(
            "transcription_failed",
            extract_error_message(body)
                .unwrap_or_else(|| format!("voice transcription failed ({status_code})")),
        ));
    }
    let mut parsed: VoiceTranscribeResponse = serde_json::from_str(body).map_err(|_| {
        LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "voice transcription returned an invalid JSON response",
        )
    })?;
    parsed.text = parsed.text.trim().to_owned();
    Ok(parsed)
}

/// Parses `GET /api/speech/live/providers` (or PUT/DELETE key/settings snapshot),
/// strictly enforcing `consumerOauthProxyingAllowed == false`.
pub fn parse_byok_config_snapshot(
    status_code: i32,
    body: &str,
) -> Result<LiveVoiceByokConfigSnapshot, LiveVoiceDomainError> {
    if body.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "frame_too_large",
            "BYOK config snapshot exceeds 256 KiB bound",
        ));
    }
    if !(200..300).contains(&status_code) {
        return Err(LiveVoiceDomainError::protocol_error(
            "byok_http_error",
            extract_error_message(body)
                .unwrap_or_else(|| format!("BYOK config request failed ({status_code})")),
        ));
    }
    let snapshot: LiveVoiceByokConfigSnapshot = serde_json::from_str(body).map_err(|_| {
        LiveVoiceDomainError::protocol_error("invalid_frame", "invalid BYOK config snapshot JSON")
    })?;
    if snapshot.consumer_oauth_proxying_allowed {
        return Err(LiveVoiceDomainError::auth_rejected(
            "consumer_oauth_forbidden",
            "host snapshot violated consumerOauthProxyingAllowed == false invariant",
        ));
    }
    Ok(snapshot)
}

pub fn parse_byok_provider_voices(
    status_code: i32,
    body: &str,
) -> Result<Vec<ByokVoiceOption>, LiveVoiceDomainError> {
    if body.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "frame_too_large",
            "provider voices response exceeds 256 KiB bound",
        ));
    }
    if !(200..300).contains(&status_code) {
        return Err(LiveVoiceDomainError::protocol_error(
            "byok_http_error",
            extract_error_message(body)
                .unwrap_or_else(|| format!("provider voices request failed ({status_code})")),
        ));
    }
    serde_json::from_str::<Vec<ByokVoiceOption>>(body).map_err(|_| {
        LiveVoiceDomainError::protocol_error("invalid_frame", "invalid provider voices JSON")
    })
}
