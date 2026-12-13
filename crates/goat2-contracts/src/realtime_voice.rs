//! Contracts for Unified Realtime Live Voice (`Thread Live` vs `Bot Live`),
//! WebRTC V3 BYOS, BYOK Realtime, Composable Voice pipeline, monotonic turn-ID
//! barge-in cancellation, and macOS pasteboard stealth dictation handoff.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Explicit separation between workspace coding threads (`ThreadLive`) and
/// conversational bot sessions (`BotLive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceMode {
    /// Bound to a coding thread (`thread_id`); spoken directives route into the
    /// thread's workspace-scoped composer/turn lifecycle.
    ThreadLive,
    /// Bound to a GOAT Bot (`bot_id`); full-duplex conversational voice with
    /// immediate turn-taking and barge-in cancellation.
    BotLive,
}

/// Supported realtime live voice transport pipelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceTransportKind {
    /// Official `codex app-server` WebRTC V3 BYOS signaling (`thread/realtime/start`
    /// with `version: "v3"` and `transport: { type: "webrtc", sdp }`). Never proxies
    /// consumer OAuth tokens.
    CodexWebrtcV3Byos,
    /// Direct BYOK realtime session using an explicit user-supplied API key only
    /// (OpenAI Realtime WebRTC SDP or Gemini Live ephemeral WebSocket auth token).
    /// Consumer OAuth tokens are strictly rejected.
    ByokRealtime,
    /// Composable local-first voice pipeline: Local STT (`EnergyVad` + `SpeechBackend`)
    /// -> LLM turn -> TTS output with monotonic turn-ID barge-in cancellation.
    ComposablePipeline,
}

/// Supported BYOK realtime voice providers (explicit API keys only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceByokProvider {
    Openai,
    Gemini,
}

/// Non-negotiable authentication boundary enforced per transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceAuthPolicy {
    /// Delegated exclusively to official `codex app-server` JSON-RPC; GOAT never reads,
    /// forwards, or proxies consumer OAuth tokens.
    OfficialAppServerOnly,
    /// Uses only an explicit provider API key (`sk-...` / `AIza...`); consumer OAuth
    /// tokens and session cookies are rejected fail-closed.
    ExplicitApiKeyOnly,
    /// Runs locally on the connected host without upstream OAuth tokens.
    LocalOnly,
}

/// Lifecycle state of an active realtime live voice session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceSessionState {
    Idle,
    Connecting,
    Listening,
    Thinking,
    Speaking,
    Interrupted,
    Closed,
    Error,
}

/// Role-bearing initial context item passed into a realtime V3 session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceInitialItem {
    pub role: String,
    pub text: String,
}

/// Provider-specific BYOK realtime handshake returned when starting a BYOK session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveVoiceByokHandshake {
    /// OpenAI Realtime direct WebRTC SDP answer returned from the official `/v1/realtime/calls`
    /// endpoint.
    #[serde(rename_all = "camelCase")]
    WebrtcSdp { sdp_answer: String },
    /// Gemini Live `BidiGenerateContent` ephemeral token minted via `v1alpha/auth_tokens`
    /// using the `x-goog-api-key` header (never query-string API keys).
    #[serde(rename_all = "camelCase")]
    WebsocketEphemeral {
        websocket_url: String,
        ephemeral_token: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_opt"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "Option<u64>")]
        expires_at_ms: Option<u64>,
    },
}

/// Request payload for `POST /api/speech/live/sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceSessionStartRequest {
    pub mode: LiveVoiceMode,
    pub transport: LiveVoiceTransportKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdp_offer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byok_provider: Option<LiveVoiceByokProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vad_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_items: Option<Vec<LiveVoiceInitialItem>>,
}

/// Response payload for `POST /api/speech/live/sessions`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceSessionStartResponse {
    pub session_id: String,
    pub mode: LiveVoiceMode,
    pub transport: LiveVoiceTransportKind,
    pub state: LiveVoiceSessionState,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub turn_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdp_answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byok_handshake: Option<LiveVoiceByokHandshake>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realtime_session_id: Option<String>,
    #[serde(default)]
    pub voices: Vec<String>,
    pub auth_policy: LiveVoiceAuthPolicy,
    /// Structural invariant: always `false`. Consumer OAuth token proxying is forbidden.
    pub consumer_oauth_proxying_allowed: bool,
}

/// Request payload for `POST /api/speech/live/sessions/{session_id}/barge-in`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceBargeInRequest {
    /// Optional client-observed turn id. When supplied, stale barge-ins for already
    /// superseded turns are idempotently ignored.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub expected_turn_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Response payload for monotonic turn-ID barge-in cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceBargeInResponse {
    pub session_id: String,
    pub accepted: bool,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub cancelled_turn_id: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub active_turn_id: u64,
    pub state: LiveVoiceSessionState,
}

/// Per-transport availability reported by `GET /api/speech/live/capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceTransportCapability {
    pub transport: LiveVoiceTransportKind,
    pub available: bool,
    pub auth_policy: LiveVoiceAuthPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub byok_providers: Vec<LiveVoiceByokProvider>,
    #[serde(default)]
    pub voices: Vec<String>,
}

/// Honest host capabilities snapshot returned by `GET /api/speech/live/capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceCapabilitiesSnapshot {
    /// Structural invariant: always `false`. Consumer OAuth token proxying is forbidden.
    pub consumer_oauth_proxying_allowed: bool,
    pub modes: Vec<LiveVoiceMode>,
    pub transports: Vec<LiveVoiceTransportCapability>,
    pub active_session_count: u32,
    pub max_concurrent_sessions: u32,
}

/// Server event frames emitted over `/ws/speech/live/{session_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveVoiceServerEvent {
    #[serde(rename_all = "camelCase")]
    Ready {
        session_id: String,
        mode: LiveVoiceMode,
        transport: LiveVoiceTransportKind,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        state: LiveVoiceSessionState,
        consumer_oauth_proxying_allowed: bool,
    },
    #[serde(rename_all = "camelCase")]
    SdpAnswer {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        sdp: String,
    },
    #[serde(rename_all = "camelCase")]
    TranscriptDelta {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        role: String,
        delta: String,
    },
    #[serde(rename_all = "camelCase")]
    TranscriptDone {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        role: String,
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    AssistantTextDelta {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        delta: String,
    },
    #[serde(rename_all = "camelCase")]
    AssistantAudioDelta {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        audio_base64: String,
        sample_rate_hz: u32,
    },
    #[serde(rename_all = "camelCase")]
    TurnStarted {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
    },
    #[serde(rename_all = "camelCase")]
    BargeInAck {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        cancelled_turn_id: u64,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        active_turn_id: u64,
        reason: String,
    },
    #[serde(rename_all = "camelCase")]
    Vad {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        event: String,
        rms_dbfs: i32,
    },
    #[serde(rename_all = "camelCase")]
    StateChanged {
        session_id: String,
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        turn_id: u64,
        state: LiveVoiceSessionState,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        session_id: String,
        code: String,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Closed { session_id: String, reason: String },
}

/// Result of writing dictation text to the desktop clipboard with macOS `NSPasteboard`
/// stealth markers (`org.nspasteboard.TransientType`, `ConcealedType`, `AutoGeneratedType`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DictationStealthHandoffResult {
    pub written: bool,
    pub markers_applied: Vec<String>,
    pub stealth_supported: bool,
    pub restored_previous_clipboard: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_voice_modes_serialize_distinctly() {
        let thread = serde_json::to_string(&LiveVoiceMode::ThreadLive).expect("serialize");
        let bot = serde_json::to_string(&LiveVoiceMode::BotLive).expect("serialize");
        assert_eq!(thread, "\"thread_live\"");
        assert_eq!(bot, "\"bot_live\"");
        assert_ne!(thread, bot);
    }

    #[test]
    fn barge_in_response_round_trips_monotonic_turn_ids() {
        let resp = LiveVoiceBargeInResponse {
            session_id: "lv-1".into(),
            accepted: true,
            cancelled_turn_id: 3,
            active_turn_id: 4,
            state: LiveVoiceSessionState::Interrupted,
        };
        let encoded = serde_json::to_string(&resp).expect("serialize");
        let decoded: LiveVoiceBargeInResponse = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, resp);
        assert!(decoded.active_turn_id > decoded.cancelled_turn_id);
    }

    #[test]
    fn byok_handshake_distinguishes_openai_sdp_and_gemini_ephemeral_ws() {
        let openai = LiveVoiceByokHandshake::WebrtcSdp {
            sdp_answer: "v=0\r\n".into(),
        };
        let gemini = LiveVoiceByokHandshake::WebsocketEphemeral {
            websocket_url: "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained".into(),
            ephemeral_token: "auth_tokens/ephemeral-123".into(),
            expires_at_ms: Some(1_700_000_000_000),
        };
        let openai_json = serde_json::to_value(&openai).expect("serialize");
        let gemini_json = serde_json::to_value(&gemini).expect("serialize");
        assert_eq!(openai_json["kind"], "webrtc_sdp");
        assert_eq!(gemini_json["kind"], "websocket_ephemeral");
    }
}
