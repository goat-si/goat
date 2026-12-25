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
    /// (OpenAI Realtime WebRTC SDP negotiated by the host with the host's own key).
    /// Consumer OAuth tokens are strictly rejected.
    ByokRealtime,
    /// Composable local-first hands-free voice input: host STT (`SpeechBackend`) with
    /// `EnergyVad` end-of-speech commits; each finished utterance becomes a transcript for
    /// the composer that opened the session. No upstream model or credential is involved.
    ComposablePipeline,
}

/// Supported BYOK voice providers (explicit API keys only).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceByokProvider {
    Openai,
    Elevenlabs,
    Gemini,
    Xai,
}

/// Hearing (STT) provider choice for Modular / Composable Live Voice.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceHearingProvider {
    #[default]
    Local,
    Elevenlabs,
    Openai,
    Gemini,
    Xai,
}

/// Speaking (TTS) provider choice for Modular / Composable Live Voice.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceSpeakingProvider {
    #[default]
    Auto,
    Device,
    Elevenlabs,
    Openai,
    Gemini,
    Xai,
}

/// Where a provider's explicit BYOK API key is sourced from (never exposes plaintext).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceKeySource {
    #[default]
    None,
    Vault,
    Env,
}

/// Voice option selectable for a Live Voice provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceVoiceOption {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub category: Option<String>,
}

/// Masked status & capabilities for one BYOK Live Voice provider (zero plaintext key data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceProviderStatus {
    pub provider: LiveVoiceByokProvider,
    pub label: String,
    pub has_stored_key: bool,
    pub key_source: LiveVoiceKeySource,
    pub ready: bool,
    pub supports_realtime: bool,
    pub supports_stt: bool,
    pub supports_tts: bool,
    pub default_voice: String,
    #[serde(default)]
    pub voices: Vec<LiveVoiceVoiceOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// Non-secret host Live Voice settings persisted in `speech/settings.json` (`0600`).
/// API keys are NEVER stored here; they live exclusively in GOAT's encrypted secrets vault.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceSettings {
    #[serde(default)]
    pub hearing_provider: LiveVoiceHearingProvider,
    #[serde(default)]
    pub speaking_provider: LiveVoiceSpeakingProvider,
    #[serde(default)]
    pub voices: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub models: std::collections::BTreeMap<String, String>,
}

/// Snapshot returned by `GET /api/speech/live/providers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceByokConfigSnapshot {
    /// Structural invariant: always `false`. Consumer OAuth token proxying is forbidden.
    pub consumer_oauth_proxying_allowed: bool,
    pub providers: Vec<LiveVoiceProviderStatus>,
    pub settings: LiveVoiceSettings,
}

/// Write-only request body for `PUT /api/speech/live/providers/{provider}/key`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceKeySetRequest {
    pub api_key: String,
}

impl std::fmt::Debug for LiveVoiceKeySetRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveVoiceKeySetRequest")
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// Request payload for `POST /api/speech/live/tts` (Modular BYOK speaking).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceTtsRequest {
    pub text: String,
    /// The chat whose answer is read out, so the host can check whether its Google Workspace data
    /// may go to the voice provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider: Option<LiveVoiceByokProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// The Live Voice session this is spoken in. Its barge-in stops the synthesis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<String>,
    /// The turn the text answers. Text of a turn that is over is not spoken.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, as = "Option<u64>")]
    #[schemars(with = "Option<u64>")]
    pub turn_id: Option<u64>,
}

/// Non-negotiable authentication boundary enforced per transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceAuthPolicy {
    /// Delegated exclusively to official `codex app-server` JSON-RPC; GOAT never reads,
    /// forwards, or proxies consumer OAuth tokens.
    OfficialAppServerOnly,
    /// Uses only an explicit provider API key (`sk-...`); consumer OAuth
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
    /// True when a person allowed every Google Workspace app for the voice vendor of this call, so the
    /// page may quote chats of linked machines, whose contents this host cannot check. Left out
    /// otherwise. The call ends when that is withdrawn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub linked_chats_allowed: bool,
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

/// Result of copying dictated text to the macOS clipboard with the nspasteboard.org
/// markers, which clipboard history managers skip (`org.nspasteboard.TransientType`, `ConcealedType`, `AutoGeneratedType`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DictationStealthHandoffResult {
    pub written: bool,
    pub markers_applied: Vec<String>,
    pub stealth_supported: bool,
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
    fn byok_handshake_is_tagged_webrtc_sdp() {
        let openai = LiveVoiceByokHandshake::WebrtcSdp {
            sdp_answer: "v=0\r\n".into(),
        };
        let openai_json = serde_json::to_value(&openai).expect("serialize");
        assert_eq!(openai_json["kind"], "webrtc_sdp");
        assert_eq!(openai_json["sdpAnswer"], "v=0\r\n");
    }

    #[test]
    fn byok_providers_and_key_request_redaction() {
        let providers = [
            (LiveVoiceByokProvider::Openai, "\"openai\""),
            (LiveVoiceByokProvider::Elevenlabs, "\"elevenlabs\""),
            (LiveVoiceByokProvider::Gemini, "\"gemini\""),
            (LiveVoiceByokProvider::Xai, "\"xai\""),
        ];
        for (provider, expected) in providers {
            assert_eq!(serde_json::to_string(&provider).expect("ser"), expected);
        }
        let req = LiveVoiceKeySetRequest {
            api_key: "sk_secret_1234567890abcdef".into(),
        };
        let dbg = format!("{req:?}");
        assert!(!dbg.contains("sk_secret_"));
        assert!(dbg.contains("<redacted>"));
    }
}
