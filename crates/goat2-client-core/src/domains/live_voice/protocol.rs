//! Live Voice v2, Voice Dictation (`/api/voice/prewarm`, `/api/voice/transcribe`), and
//! BYOK Pen HTTP request builders and bounded response/frame parsers.
//!
//! Parity references:
//! - `crates/goat2-contracts/src/live_voice_v2.rs`
//! - `apps/mobile/src/features/voice-input/liveV2.ts`
//! - `apps/mobile/src/features/voice-input/mobileSpeechRequest.ts`
//! - `crates/goat2-host-ws/src/ws/phone_voice.rs`
//! - `crates/goat2-host-ws/src/ws/phone_live_voice.rs`

use std::collections::BTreeMap;

use serde::Deserialize;

use super::LiveVoiceDomainError;
use super::byok::{is_safe_model_id, is_safe_voice_id};

pub const LIVE_V2_CAPABILITIES_PATH: &str = "/api/speech/live/v2/capabilities";
pub const LIVE_V2_SESSIONS_PATH: &str = "/api/speech/live/v2/sessions";
pub const LIVE_V2_WS_PATH_PREFIX: &str = "/ws/speech/live/v2/";
pub const LIVE_V2_CAPABILITIES_ALIAS_PATH: &str = "/api/voice/live-v2/capabilities";
pub const LIVE_V2_SESSIONS_ALIAS_PATH: &str = "/api/voice/live-v2/sessions";
pub const VOICE_PREWARM_PATH: &str = "/api/voice/prewarm";
pub const VOICE_TRANSCRIBE_PATH: &str = "/api/voice/transcribe";

pub const MAX_LIVE_V2_SERVER_FRAME_BYTES: usize = 256 * 1024;
pub const MAX_LIVE_V2_CLIENT_FRAME_BYTES: usize = 32 * 1024;
pub const MAX_LIVE_V2_ID_CHARS: usize = 256;
pub const MAX_LIVE_V2_TEXT_CHARS: usize = 8192;
pub const MAX_LIVE_V2_TYPED_INPUT_CHARS: usize = 4000;
pub const MAX_LIVE_V2_SDP_CHARS: usize = 65_536;
pub const MAX_LIVE_V2_CARDS: usize = 64;
pub const MAX_LIVE_V2_SNAPSHOT_ITEMS: usize = 256;
pub const MAX_VOICE_TRANSCRIBE_BODY_BYTES: usize = 22 * 1024 * 1024;
pub const MIN_VOICE_SAMPLE_RATE_HZ: i32 = 8_000;
pub const MAX_VOICE_SAMPLE_RATE_HZ: i32 = 48_000;
pub const MAX_SAFE_WIRE_INT: i64 = 9_007_199_254_740_991;

pub use super::protocol_types::*;
pub use super::voice_http::{
    build_voice_prewarm_request, build_voice_transcribe_request, parse_byok_config_snapshot,
    parse_byok_provider_voices, parse_voice_prewarm_response, parse_voice_transcribe_response,
};

pub(crate) fn is_valid_id(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= MAX_LIVE_V2_ID_CHARS
}

pub(crate) fn is_valid_socket_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_valid_u32_range(value: i64) -> bool {
    (0..=MAX_WIRE_U32).contains(&value)
}

fn is_valid_text(value: &str, max_chars: usize) -> bool {
    value.chars().count() <= max_chars
}

/// Normalizes either canonical host `/api/speech/live/v2/*` routes or mobile `/api/voice/live-v2/*`
/// aliases to the canonical host route path, rejecting path traversal and unknown paths.
pub fn normalize_live_v2_route_path(raw_path: &str) -> Result<String, LiveVoiceDomainError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "path",
            "route path contains empty or control characters",
        ));
    }
    match trimmed {
        LIVE_V2_CAPABILITIES_PATH | LIVE_V2_CAPABILITIES_ALIAS_PATH => {
            Ok(LIVE_V2_CAPABILITIES_PATH.to_owned())
        }
        LIVE_V2_SESSIONS_PATH | LIVE_V2_SESSIONS_ALIAS_PATH => Ok(LIVE_V2_SESSIONS_PATH.to_owned()),
        VOICE_PREWARM_PATH => Ok(VOICE_PREWARM_PATH.to_owned()),
        VOICE_TRANSCRIBE_PATH => Ok(VOICE_TRANSCRIBE_PATH.to_owned()),
        _ => {
            if let Some(session_id) = trimmed
                .strip_prefix(LIVE_V2_WS_PATH_PREFIX)
                .or_else(|| trimmed.strip_prefix("/api/voice/live-v2/ws/"))
            {
                if !is_valid_socket_id(session_id) {
                    return Err(LiveVoiceDomainError::invalid_input(
                        "session_id",
                        "invalid Live v2 socket session identifier",
                    ));
                }
                return Ok(format!("{LIVE_V2_WS_PATH_PREFIX}{session_id}"));
            }
            Err(LiveVoiceDomainError::invalid_input(
                "path",
                "unsupported Live Voice route path",
            ))
        }
    }
}

/// Builds a canonical host target ref (`thread:<id>`, `bot:<id>`, or `bot:<id>:thread:<id>`),
/// matching `apps/mobile/src/features/voice-input/liveV2.ts::liveV2TargetRef`.
pub fn live_v2_target_ref(thread_id: &str, bot_id: Option<&str>) -> Option<String> {
    let valid_part = |v: &str| !v.is_empty() && v.trim() == v && !v.contains(':');
    let built = match bot_id {
        None => {
            if !valid_part(thread_id) {
                return None;
            }
            format!("thread:{thread_id}")
        }
        Some(bot) => {
            if !valid_part(bot) {
                return None;
            }
            if thread_id.is_empty() {
                format!("bot:{bot}")
            } else if valid_part(thread_id) {
                format!("bot:{bot}:thread:{thread_id}")
            } else {
                return None;
            }
        }
    };
    is_valid_id(&built).then_some(built)
}

pub fn build_live_v2_capabilities_request() -> LiveVoiceHttpRequest {
    let mut headers = BTreeMap::new();
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Get,
        path: LIVE_V2_CAPABILITIES_PATH.to_owned(),
        headers,
        body_json: None,
        timeout_ms: 10_000,
    }
}

pub fn parse_live_v2_capabilities(
    status_code: i32,
    body: &str,
) -> Result<LiveV2Capabilities, LiveVoiceDomainError> {
    if !(200..300).contains(&status_code) {
        return Err(LiveVoiceDomainError::protocol_error(
            "http_error",
            extract_error_message(body)
                .unwrap_or_else(|| format!("live-v2 capabilities failed ({status_code})")),
        ));
    }
    if body.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "frame_too_large",
            "capabilities payload exceeds 256 KiB bound",
        ));
    }
    let caps: LiveV2Capabilities = serde_json::from_str(body).map_err(|_| {
        LiveVoiceDomainError::protocol_error("invalid_frame", "invalid live-v2 capabilities JSON")
    })?;
    if caps.transports.len() > 8
        || caps.providers.len() > 8
        || caps.features.work_scopes.len() > 8
        || caps.features.observations.len() > 8
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "live-v2 capabilities list exceeds contract bound",
        ));
    }
    Ok(caps)
}

/// Checks whether a host capabilities response offers a usable Live v2 transport.
pub fn is_live_v2_usable(caps: &LiveV2Capabilities) -> bool {
    caps.unavailable_reason.is_none() && !caps.transports.is_empty()
}

pub fn build_live_v2_start_request(
    req: &LiveV2StartRequest,
) -> Result<LiveVoiceHttpRequest, LiveVoiceDomainError> {
    if !is_valid_id(&req.target_ref) {
        return Err(LiveVoiceDomainError::invalid_input(
            "target_ref",
            "targetRef must be non-empty and within 256 chars",
        ));
    }
    match &req.media {
        LiveV2Offer::CodexWebrtc { offer } | LiveV2Offer::OpenaiWebrtc { offer } => {
            if offer.trim().is_empty() || !is_valid_text(offer, MAX_LIVE_V2_SDP_CHARS) {
                return Err(LiveVoiceDomainError::invalid_input(
                    "media.offer",
                    "WebRTC SDP offer must be 1..=65536 chars",
                ));
            }
        }
        LiveV2Offer::GeminiPcm { sample_rate_hz, .. }
        | LiveV2Offer::XaiPcm { sample_rate_hz, .. }
        | LiveV2Offer::LocalStt { sample_rate_hz, .. } => {
            if !(MIN_VOICE_SAMPLE_RATE_HZ..=MAX_VOICE_SAMPLE_RATE_HZ).contains(sample_rate_hz) {
                return Err(LiveVoiceDomainError::invalid_input(
                    "media.sample_rate_hz",
                    "sampleRateHz must be between 8000 and 48000",
                ));
            }
        }
    }
    if let Some(m) = req.model.as_deref()
        && !is_safe_model_id(m)
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "model",
            "invalid model identifier",
        ));
    }
    if let Some(v) = req.voice.as_deref()
        && !is_safe_voice_id(v)
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "voice",
            "invalid voice identifier",
        ));
    }
    if let Some(l) = req.locale.as_deref()
        && !is_valid_id(l)
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "locale",
            "invalid locale identifier",
        ));
    }
    let body_json = serde_json::to_string(req).map_err(|_| {
        LiveVoiceDomainError::protocol_error("serialize_failed", "failed to encode start request")
    })?;
    if body_json.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::invalid_input(
            "body",
            "start request exceeds size cap",
        ));
    }
    let mut headers = BTreeMap::new();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    Ok(LiveVoiceHttpRequest {
        method: LiveVoiceHttpMethod::Post,
        path: LIVE_V2_SESSIONS_PATH.to_owned(),
        headers,
        body_json: Some(body_json),
        timeout_ms: 20_000,
    })
}

pub fn parse_live_v2_started(
    status_code: i32,
    body: &str,
) -> Result<LiveV2Started, LiveVoiceDomainError> {
    if status_code != 200 && status_code != 201 {
        let cause = parse_live_v2_start_refusal(status_code, body);
        return Err(LiveVoiceDomainError::protocol_error(
            cause,
            extract_error_message(body)
                .unwrap_or_else(|| format!("live-v2 session start refused ({status_code})")),
        ));
    }
    if body.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "frame_too_large",
            "started payload exceeds 256 KiB bound",
        ));
    }
    let started: LiveV2Started = serde_json::from_str(body).map_err(|_| {
        LiveVoiceDomainError::protocol_error("invalid_frame", "invalid live-v2 started JSON")
    })?;
    if !is_valid_socket_id(&started.session_id)
        || !is_valid_id(&started.epoch)
        || !is_valid_u32_range(started.scope_revision)
        || started.expires_at <= 0
        || started.expires_at > MAX_SAFE_WIRE_INT
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "live-v2 started envelope failed contract bounds",
        ));
    }
    match &started.media {
        LiveV2Media::CodexWebrtc { answer } | LiveV2Media::OpenaiWebrtc { answer } => {
            if answer.trim().is_empty() || !is_valid_text(answer, MAX_LIVE_V2_SDP_CHARS) {
                return Err(LiveVoiceDomainError::protocol_error(
                    "invalid_frame",
                    "live-v2 WebRTC SDP answer is empty or oversized",
                ));
            }
        }
        LiveV2Media::GeminiPcm { sample_rate_hz, .. }
        | LiveV2Media::XaiPcm { sample_rate_hz, .. }
        | LiveV2Media::LocalStt { sample_rate_hz, .. } => {
            if !(MIN_VOICE_SAMPLE_RATE_HZ..=MAX_VOICE_SAMPLE_RATE_HZ).contains(sample_rate_hz) {
                return Err(LiveVoiceDomainError::protocol_error(
                    "invalid_frame",
                    "live-v2 PCM sampleRateHz out of range",
                ));
            }
        }
    }
    Ok(started)
}

/// Maps a wire `LiveV2Code` into the canonical mobile error cause (`None` for clean `user_end`),
/// matching `apps/mobile/src/features/voice-input/liveV2.ts::liveV2Cause`.
pub fn live_v2_error_cause(code: LiveV2Code) -> Option<&'static str> {
    match code {
        LiveV2Code::UserEnd => None,
        LiveV2Code::MicDenied => Some("mic_denied"),
        LiveV2Code::MicBusy => Some("mic_busy"),
        LiveV2Code::HostOffline => Some("host_offline"),
        LiveV2Code::Disconnected | LiveV2Code::ScopeChanged => Some("disconnected"),
        LiveV2Code::Limit => Some("limit"),
        LiveV2Code::HostOutdated => Some("host_outdated"),
        LiveV2Code::NotAllowed | LiveV2Code::Revoked => Some("not_allowed"),
        LiveV2Code::TransportUnavailable
        | LiveV2Code::StartFailed
        | LiveV2Code::ProviderError
        | LiveV2Code::InvalidFrame
        | LiveV2Code::Overloaded => Some("start_failed"),
    }
}

pub fn parse_live_v2_start_refusal(status_code: i32, body: &str) -> &'static str {
    #[derive(Deserialize)]
    struct CodedError {
        code: Option<LiveV2Code>,
    }
    if let Ok(parsed) = serde_json::from_str::<CodedError>(body)
        && let Some(code) = parsed.code
        && code != LiveV2Code::ScopeChanged
    {
        return live_v2_error_cause(code).unwrap_or("start_failed");
    }
    match status_code {
        401 | 403 => "not_allowed",
        404 | 410 | 501 => "host_outdated",
        409 | 429 => "limit",
        502..=504 => "host_offline",
        _ => "start_failed",
    }
}

fn validate_control_kind(control: &LiveV2ControlKind) -> Result<(), LiveVoiceDomainError> {
    let bad = |field: &str, reason: &str| Err(LiveVoiceDomainError::invalid_input(field, reason));
    match control {
        LiveV2ControlKind::TypedInput { text } => {
            if text.trim().is_empty() || !is_valid_text(text, MAX_LIVE_V2_TEXT_CHARS) {
                return bad("text", "typed_input text must be 1..=8192 chars");
            }
        }
        LiveV2ControlKind::SaveSummary {
            target_ref,
            summary,
        } => {
            if !is_valid_id(target_ref)
                || summary.trim().is_empty()
                || !is_valid_text(summary, MAX_LIVE_V2_TEXT_CHARS)
            {
                return bad("save_summary", "invalid targetRef or summary");
            }
        }
        LiveV2ControlKind::Interrupt { output_generation } => {
            if !is_valid_id(output_generation) {
                return bad("output_generation", "invalid outputGeneration");
            }
        }
        LiveV2ControlKind::SelectScope { target_ref } => {
            if !is_valid_id(target_ref) {
                return bad("target_ref", "invalid targetRef");
            }
        }
        LiveV2ControlKind::Propose { target_ref, goal } => {
            if !is_valid_id(target_ref)
                || goal.trim().is_empty()
                || !is_valid_text(goal, MAX_LIVE_V2_TEXT_CHARS)
            {
                return bad("propose", "invalid targetRef or goal");
            }
        }
        LiveV2ControlKind::Decide { request_id, .. } => {
            if !is_valid_id(request_id) {
                return bad("request_id", "invalid requestId");
            }
        }
        LiveV2ControlKind::CancelJob { job_id } => {
            if !is_valid_id(job_id) {
                return bad("job_id", "invalid jobId");
            }
        }
        LiveV2ControlKind::Playback {
            output_generation,
            heard_ms,
        } => {
            if !is_valid_id(output_generation) || !is_valid_u32_range(*heard_ms) {
                return bad("playback", "invalid outputGeneration or heardMs");
            }
        }
        LiveV2ControlKind::Resync { after_seq } => {
            if !is_valid_u32_range(*after_seq) {
                return bad("after_seq", "afterSeq out of u32 range");
            }
        }
        LiveV2ControlKind::Stop {} => {}
    }
    Ok(())
}

pub fn build_live_v2_control_frame(
    binding: &LiveV2SessionBinding,
    client_event_id: &str,
    control: &LiveV2ControlKind,
) -> Result<String, LiveVoiceDomainError> {
    if !is_valid_socket_id(&binding.session_id)
        || !is_valid_id(&binding.epoch)
        || !is_valid_u32_range(binding.scope_revision)
        || !is_valid_id(client_event_id)
    {
        return Err(LiveVoiceDomainError::invalid_input(
            "binding",
            "invalid session binding or clientEventId",
        ));
    }
    validate_control_kind(control)?;
    let mut obj = match serde_json::to_value(control) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => {
            return Err(LiveVoiceDomainError::protocol_error(
                "serialize_failed",
                "failed to encode live-v2 control",
            ));
        }
    };
    obj.insert(
        "sessionId".to_owned(),
        serde_json::Value::String(binding.session_id.clone()),
    );
    obj.insert(
        "epoch".to_owned(),
        serde_json::Value::String(binding.epoch.clone()),
    );
    obj.insert(
        "scopeRevision".to_owned(),
        serde_json::Value::Number(binding.scope_revision.into()),
    );
    obj.insert(
        "clientEventId".to_owned(),
        serde_json::Value::String(client_event_id.to_owned()),
    );
    let encoded = serde_json::to_string(&serde_json::Value::Object(obj)).map_err(|_| {
        LiveVoiceDomainError::protocol_error("serialize_failed", "failed to serialize control")
    })?;
    if encoded.len() > MAX_LIVE_V2_CLIENT_FRAME_BYTES {
        return Err(LiveVoiceDomainError::invalid_input(
            "control",
            "live-v2 control frame exceeds 32 KiB cap",
        ));
    }
    Ok(encoded)
}

fn validate_caption(caption: &LiveV2Caption, complete: bool) -> Result<(), LiveVoiceDomainError> {
    if !is_valid_id(&caption.turn_id)
        || !is_valid_id(&caption.segment_id)
        || !is_valid_id(&caption.utterance_id)
        || !is_valid_u32_range(caption.rev)
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "caption identifiers or rev out of bounds",
        ));
    }
    if caption.op == LiveV2CaptionOp::Interrupt && caption.role != LiveV2Role::Assistant {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "only assistant captions may be interrupted",
        ));
    }
    let needs_text = complete
        || matches!(
            caption.op,
            LiveV2CaptionOp::Append | LiveV2CaptionOp::Replace
        );
    if needs_text && caption.text.is_none() {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "missing required caption text",
        ));
    }
    if let Some(t) = caption.text.as_deref()
        && !is_valid_text(t, MAX_LIVE_V2_TEXT_CHARS)
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "caption text exceeds 8192 char cap",
        ));
    }
    if let Some(g) = caption.output_generation.as_deref()
        && !is_valid_id(g)
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "invalid caption outputGeneration",
        ));
    }
    if caption.heard_ms.is_some_and(|v| !is_valid_u32_range(v))
        || caption.heard_chars.is_some_and(|v| !is_valid_u32_range(v))
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "caption heard counters out of range",
        ));
    }
    Ok(())
}

fn validate_work(work: &LiveV2Work) -> Result<(), LiveVoiceDomainError> {
    if !is_valid_id(&work.job_id)
        || !is_valid_u32_range(work.revision)
        || !is_valid_id(&work.target_ref)
        || work.title.trim().is_empty()
        || !is_valid_text(&work.title, MAX_LIVE_V2_TEXT_CHARS)
        || work.links.len() > MAX_LIVE_V2_CARDS
        || work.actions.len() > MAX_LIVE_V2_CARDS
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "work payload failed bounds check",
        ));
    }
    if let Some(req) = work.request_id.as_deref()
        && !is_valid_id(req)
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "invalid work requestId",
        ));
    }
    if let Some(approval) = work.approval.as_ref()
        && (!is_valid_id(&approval.action)
            || !is_valid_id(&approval.digest)
            || approval.text.trim().is_empty()
            || !is_valid_text(&approval.text, MAX_LIVE_V2_TEXT_CHARS))
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "invalid work approval",
        ));
    }
    Ok(())
}

/// Bounded decode of one Live v2 server frame matching `liveV2.ts::decodeLiveV2Frame`.
pub fn parse_live_v2_server_frame(
    raw: &str,
    binding: &LiveV2SessionBinding,
) -> Result<LiveV2ServerFrame, LiveVoiceDomainError> {
    if raw.len() > MAX_LIVE_V2_SERVER_FRAME_BYTES {
        return Err(LiveVoiceDomainError::protocol_error(
            "limit",
            "server frame exceeds 256 KiB cap",
        ));
    }
    let frame: LiveV2ServerFrame = serde_json::from_str(raw).map_err(|_| {
        LiveVoiceDomainError::protocol_error("invalid_frame", "malformed live-v2 server frame")
    })?;
    if frame.v != 2
        || frame.session_id != binding.session_id
        || frame.epoch != binding.epoch
        || !is_valid_u32_range(frame.seq)
        || !is_valid_u32_range(frame.scope_revision)
    {
        return Err(LiveVoiceDomainError::protocol_error(
            "invalid_frame",
            "server frame version, session, epoch, or sequence mismatch",
        ));
    }
    match &frame.payload {
        LiveV2Payload::Caption(c) => validate_caption(c, false)?,
        LiveV2Payload::Phase(p) => {
            if !is_valid_id(&p.turn_id)
                || p.output_generation
                    .as_deref()
                    .is_some_and(|g| !is_valid_id(g))
            {
                return Err(LiveVoiceDomainError::protocol_error(
                    "invalid_frame",
                    "invalid phase identifiers",
                ));
            }
        }
        LiveV2Payload::Work(w) => validate_work(w)?,
        LiveV2Payload::Snapshot(s) => {
            if !is_valid_u32_range(s.through_seq)
                || s.active_segments.len() > MAX_LIVE_V2_SNAPSHOT_ITEMS
                || s.recent_finals.len() > MAX_LIVE_V2_SNAPSHOT_ITEMS
                || s.generations.len() > MAX_LIVE_V2_SNAPSHOT_ITEMS
                || s.jobs.len() > MAX_LIVE_V2_SNAPSHOT_ITEMS
                || s.notices.len() > MAX_LIVE_V2_SNAPSHOT_ITEMS
            {
                return Err(LiveVoiceDomainError::protocol_error(
                    "invalid_frame",
                    "snapshot exceeds contract bounds",
                ));
            }
            for seg in s.active_segments.iter().chain(&s.recent_finals) {
                if !is_valid_u32_range(seg.first_seq) {
                    return Err(LiveVoiceDomainError::protocol_error(
                        "invalid_frame",
                        "snapshot segment firstSeq out of range",
                    ));
                }
                validate_caption(&seg.caption, true)?;
            }
            for job in &s.jobs {
                validate_work(job)?;
            }
        }
        LiveV2Payload::Error(st) | LiveV2Payload::Closed(st) => {
            if st.retry_after_ms.is_some_and(|v| !is_valid_u32_range(v)) {
                return Err(LiveVoiceDomainError::protocol_error(
                    "invalid_frame",
                    "retryAfterMs out of range",
                ));
            }
        }
    }
    Ok(frame)
}

pub(crate) fn extract_error_message(body: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Msg {
        message: Option<String>,
    }
    serde_json::from_str::<Msg>(body)
        .ok()
        .and_then(|m| m.message)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}
