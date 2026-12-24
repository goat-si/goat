//! Wire DTOs for Live Voice v2, Voice Dictation HTTP, and BYOK config snapshots.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::byok::{ByokProvider, ByokVoiceOption};

pub const MAX_WIRE_U32: i64 = 0xFFFF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LiveVoiceHttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceHttpRequest {
    pub method: LiveVoiceHttpMethod,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_json: Option<String>,
    pub timeout_ms: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceHearingProvider {
    #[default]
    Local,
    Elevenlabs,
    Openai,
    Gemini,
    Xai,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceByokKeySource {
    #[default]
    None,
    Vault,
    Env,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceSettingsPayload {
    #[serde(default)]
    pub hearing_provider: LiveVoiceHearingProvider,
    #[serde(default)]
    pub speaking_provider: LiveVoiceSpeakingProvider,
    #[serde(default)]
    pub voices: BTreeMap<String, String>,
    #[serde(default)]
    pub models: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceByokProviderStatus {
    pub provider: ByokProvider,
    pub label: String,
    pub has_stored_key: bool,
    pub key_source: LiveVoiceByokKeySource,
    pub ready: bool,
    pub supports_realtime: bool,
    pub supports_stt: bool,
    pub supports_tts: bool,
    pub default_voice: String,
    #[serde(default)]
    pub voices: Vec<ByokVoiceOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceByokConfigSnapshot {
    pub consumer_oauth_proxying_allowed: bool,
    pub providers: Vec<LiveVoiceByokProviderStatus>,
    pub settings: LiveVoiceSettingsPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Transport {
    CodexWebrtc,
    OpenaiWebrtc,
    GeminiPcm,
    XaiPcm,
    LocalStt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Provider {
    Codex,
    Openai,
    Gemini,
    Xai,
    Elevenlabs,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Scope {
    Thread,
    Bot,
    Project,
    Host,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Observation {
    Screen,
    Browser,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Format {
    Pcm16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Code {
    MicDenied,
    MicBusy,
    HostOffline,
    TransportUnavailable,
    Revoked,
    Limit,
    UserEnd,
    Disconnected,
    StartFailed,
    HostOutdated,
    NotAllowed,
    ProviderError,
    InvalidFrame,
    ScopeChanged,
    Overloaded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2AcceptedFeatures {
    pub can_type: bool,
    pub can_save_summary: bool,
    pub work_scopes: Vec<LiveV2Scope>,
    pub playback_feedback: bool,
    pub observations: Vec<LiveV2Observation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Capabilities {
    #[serde(flatten)]
    pub features: LiveV2AcceptedFeatures,
    pub transports: Vec<LiveV2Transport>,
    pub providers: Vec<LiveV2Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<LiveV2Code>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LiveV2Offer {
    CodexWebrtc {
        offer: String,
    },
    OpenaiWebrtc {
        offer: String,
    },
    GeminiPcm {
        format: LiveV2Format,
        sample_rate_hz: i32,
    },
    XaiPcm {
        format: LiveV2Format,
        sample_rate_hz: i32,
    },
    LocalStt {
        format: LiveV2Format,
        sample_rate_hz: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LiveV2Media {
    CodexWebrtc {
        answer: String,
    },
    OpenaiWebrtc {
        answer: String,
    },
    GeminiPcm {
        format: LiveV2Format,
        sample_rate_hz: i32,
    },
    XaiPcm {
        format: LiveV2Format,
        sample_rate_hz: i32,
    },
    LocalStt {
        format: LiveV2Format,
        sample_rate_hz: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2StartRequest {
    pub target_ref: String,
    pub media: LiveV2Offer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Started {
    pub session_id: String,
    pub epoch: String,
    pub scope_revision: i64,
    pub accepted_features: LiveV2AcceptedFeatures,
    pub media: LiveV2Media,
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveV2SessionBinding {
    pub session_id: String,
    pub epoch: String,
    pub scope_revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2CaptionOp {
    Append,
    Replace,
    Final,
    Interrupt,
    Discard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2InputPhase {
    Listening,
    Speech,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2OutputPhase {
    Idle,
    Thinking,
    Playing,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Caption {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_generation: Option<String>,
    pub role: LiveV2Role,
    pub segment_id: String,
    pub utterance_id: String,
    pub rev: i64,
    pub op: LiveV2CaptionOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_chars: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_event_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Phase {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_generation: Option<String>,
    pub input: LiveV2InputPhase,
    pub output: LiveV2OutputPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2WorkState {
    Proposed,
    NeedsConfirmation,
    Accepted,
    Running,
    NeedsInput,
    Succeeded,
    Failed,
    Declined,
    Expired,
    Cancelled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2WorkLink {
    pub kind: String,
    pub target_ref: String,
    pub label: String,
}

/// The exact payload an approval of a job runs, and the digest a decision names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Approval {
    pub action: String,
    pub text: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Work {
    pub job_id: String,
    pub revision: i64,
    pub state: LiveV2WorkState,
    pub target_ref: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub links: Vec<LiveV2WorkLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<LiveV2Approval>,
    #[serde(default)]
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Generation {
    pub turn_id: String,
    pub output_generation: String,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Notice {
    pub notice_id: String,
    pub job_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2SnapshotSegment {
    pub first_seq: i64,
    pub caption: LiveV2Caption,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Snapshot {
    pub through_seq: i64,
    #[serde(default)]
    pub active_segments: Vec<LiveV2SnapshotSegment>,
    #[serde(default)]
    pub recent_finals: Vec<LiveV2SnapshotSegment>,
    #[serde(default)]
    pub generations: Vec<LiveV2Generation>,
    #[serde(default)]
    pub jobs: Vec<LiveV2Work>,
    #[serde(default)]
    pub notices: Vec<LiveV2Notice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Status {
    pub code: LiveV2Code,
    pub recoverable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LiveV2Payload {
    Caption(LiveV2Caption),
    Phase(LiveV2Phase),
    Work(LiveV2Work),
    Snapshot(LiveV2Snapshot),
    Error(LiveV2Status),
    Closed(LiveV2Status),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2ServerFrame {
    pub v: i32,
    pub session_id: String,
    pub epoch: String,
    pub seq: i64,
    pub scope_revision: i64,
    pub payload: LiveV2Payload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "args",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LiveV2ControlKind {
    TypedInput {
        text: String,
    },
    SaveSummary {
        target_ref: String,
        summary: String,
    },
    Interrupt {
        output_generation: String,
    },
    SelectScope {
        target_ref: String,
    },
    Propose {
        target_ref: String,
        goal: String,
    },
    Decide {
        request_id: String,
        approve: bool,
    },
    CancelJob {
        job_id: String,
    },
    Playback {
        output_generation: String,
        heard_ms: i64,
    },
    Resync {
        after_seq: i64,
    },
    Stop {},
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePrewarmRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePrewarmResponse {
    pub ok: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTranscribeRequest {
    pub audio_base64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate_hz: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceTranscribeResponse {
    pub text: String,
}
