//! Live v2 is negotiated separately. IDs are opaque, counters are scoped to an epoch.
//! Transport owners must cap encoded frames before deserializing (including snapshots).
use schemars::JsonSchema;
use serde::ser::Error as _;
use serde::{Deserialize, Serialize, de::Error};
use std::num::NonZeroU32;
use ts_rs::TS;

pub const LIVE_V2_CLIENT_MAX_BYTES: usize = 32 * 1024;
pub const LIVE_V2_SERVER_MAX_BYTES: usize = 256 * 1024;

macro_rules! bounded_string {
    ($name:ident, $min:literal, $max:literal) => {
        #[derive(Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
        #[serde(transparent)]
        pub struct $name(#[schemars(length(min=$min,max=$max))] String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Option<Self> {
                let value = value.into();
                (($min..=$max).contains(&value.chars().count())
                    && ($min == 0 || !value.trim().is_empty()))
                .then_some(Self(value))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "(redacted)"))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Self::new(String::deserialize(d)?)
                    .ok_or_else(|| D::Error::custom(concat!("invalid ", stringify!($name))))
            }
        }
    };
}
bounded_string!(LiveV2Id, 1, 256);
bounded_string!(LiveV2Text, 0, 8192);
bounded_string!(LiveV2Input, 1, 8192);
bounded_string!(LiveV2Sdp, 1, 65536);

fn write_version<S: serde::Serializer>(version: &u8, s: S) -> Result<S::Ok, S::Error> {
    if *version != 2 {
        return Err(S::Error::custom("expected Live v2"));
    }
    s.serialize_u8(*version)
}
fn write_expiry<S: serde::Serializer>(expiry: &u64, s: S) -> Result<S::Ok, S::Error> {
    if *expiry > crate::limits::MAX_SAFE_WIRE_INTEGER {
        return Err(S::Error::custom("unsafe expiry"));
    }
    s.serialize_u64(*expiry)
}

fn version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    match u8::deserialize(d)? {
        2 => Ok(2),
        _ => Err(D::Error::custom("expected Live v2")),
    }
}
fn expiry<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    match u64::deserialize(d)? {
        n @ 0..=crate::limits::MAX_SAFE_WIRE_INTEGER => Ok(n),
        _ => Err(D::Error::custom("unsafe expiry")),
    }
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Transport {
    CodexWebrtc,
    OpenaiWebrtc,
    GeminiPcm,
    XaiPcm,
    LocalStt,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Provider {
    Codex,
    Openai,
    Gemini,
    Xai,
    Elevenlabs,
    Local,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Scope {
    Thread,
    Bot,
    Project,
    Host,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Observation {
    Screen,
    Browser,
    Thread,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Format {
    Pcm16,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Features {
    pub can_type: bool,
    pub can_save_summary: bool,
    pub work_scopes: Vec<LiveV2Scope>,
    pub playback_feedback: bool,
    pub observations: Vec<LiveV2Observation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Capabilities {
    #[serde(flatten)]
    pub features: LiveV2Features,
    pub transports: Vec<LiveV2Transport>,
    pub providers: Vec<LiveV2Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<LiveV2Code>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LiveV2Offer {
    CodexWebrtc {
        offer: LiveV2Sdp,
    },
    OpenaiWebrtc {
        offer: LiveV2Sdp,
    },
    GeminiPcm {
        format: LiveV2Format,
        sample_rate_hz: NonZeroU32,
    },
    XaiPcm {
        format: LiveV2Format,
        sample_rate_hz: NonZeroU32,
    },
    LocalStt {
        format: LiveV2Format,
        sample_rate_hz: NonZeroU32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LiveV2Media {
    CodexWebrtc {
        answer: LiveV2Sdp,
    },
    OpenaiWebrtc {
        answer: LiveV2Sdp,
    },
    GeminiPcm {
        format: LiveV2Format,
        sample_rate_hz: NonZeroU32,
    },
    XaiPcm {
        format: LiveV2Format,
        sample_rate_hz: NonZeroU32,
    },
    LocalStt {
        format: LiveV2Format,
        sample_rate_hz: NonZeroU32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Start {
    pub target_ref: LiveV2Id,
    pub media: LiveV2Offer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<LiveV2Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub voice: Option<LiveV2Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub locale: Option<LiveV2Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Started {
    pub session_id: LiveV2Id,
    pub epoch: LiveV2Id,
    pub scope_revision: u32,
    pub accepted_features: LiveV2Features,
    pub media: LiveV2Media,
    #[serde(deserialize_with = "expiry", serialize_with = "write_expiry")]
    pub expires_at: u64,
    /// As in [crate::LiveVoiceSessionStartResponse]. Only a page on this machine gets it: phones
    /// refuse a field they do not know, and quote no chats.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub linked_chats_allowed: bool,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Op {
    Append,
    Replace,
    Final,
    Interrupt,
    Discard,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2InputPhase {
    Listening,
    Speech,
    Muted,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2OutputPhase {
    Idle,
    Thinking,
    Playing,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("allOf" = [{
    "if": {"properties": {"op": {"enum": ["append", "replace"]}}},
    "then": {"required": ["text"], "properties": {"text": {"type": "string"}}}
}, {
    "if": {"properties": {"op": {"const": "interrupt"}}},
    "then": {"properties": {"role": {"const": "assistant"}}}
}]))]
pub struct LiveV2Caption {
    pub turn_id: LiveV2Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_generation: Option<LiveV2Id>,
    pub role: LiveV2Role,
    pub segment_id: LiveV2Id,
    pub utterance_id: LiveV2Id,
    pub rev: u32,
    pub op: LiveV2Op,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<LiveV2Text>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<LiveV2Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub heard_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub heard_chars: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub client_event_id: Option<LiveV2Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Phase {
    pub turn_id: LiveV2Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_generation: Option<LiveV2Id>,
    pub input: LiveV2InputPhase,
    pub output: LiveV2OutputPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<LiveV2Id>,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Activity {
    ThreadSearch,
    ThreadRead,
    ThreadSend,
    ThreadDispatch,
    McpCall,
    ComputerUse,
    Browser,
    Memory,
    Notice,
    Tool,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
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

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2Action {
    Approve,
    Decline,
    Open,
    Preview,
    Cancel,
    Reply,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveV2LinkKind {
    Thread,
    Job,
    Preview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Link {
    pub kind: LiveV2LinkKind,
    pub target_ref: LiveV2Id,
    pub label: LiveV2Input,
}

/// What an approval of this job runs, complete and unchangeable. The digest binds the request, its
/// target, the action and the text: a decision names the digest it was shown, and the host refuses
/// any other. Sent only to a socket that asked for it, because older clients refuse unknown fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Approval {
    pub action: LiveV2Id,
    pub text: LiveV2Input,
    pub digest: LiveV2Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Work {
    pub job_id: LiveV2Id,
    pub revision: u32,
    pub state: LiveV2WorkState,
    pub target_ref: LiveV2Id,
    pub title: LiveV2Input,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub activity: Option<LiveV2Activity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<LiveV2Text>,
    pub links: Vec<LiveV2Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_id: Option<LiveV2Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approval: Option<Box<LiveV2Approval>>,
    pub actions: Vec<LiveV2Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notice_id: Option<LiveV2Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub result_code: Option<LiveV2Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Generation {
    pub turn_id: LiveV2Id,
    pub output_generation: LiveV2Id,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Notice {
    pub notice_id: LiveV2Id,
    pub job_id: LiveV2Id,
    pub text: LiveV2Input,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
/// Snapshots contain complete segment text. For an interrupted segment send
/// the raw text with an aligned heardChars offset, or the frozen visible prefix
/// when alignment is absent. An already cut generation cannot become final.
#[schemars(extend("allOf" = [{"properties":{"caption":{"required":["text"],"properties":{"text":{"type":"string"}}}}}]))]
pub struct LiveV2Segment {
    pub first_seq: u32,
    pub caption: LiveV2Caption,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Snapshot {
    pub through_seq: u32,
    pub active_segments: Vec<LiveV2Segment>,
    pub recent_finals: Vec<LiveV2Segment>,
    pub generations: Vec<LiveV2Generation>,
    pub jobs: Vec<LiveV2Work>,
    pub notices: Vec<LiveV2Notice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Status {
    pub code: LiveV2Code,
    pub recoverable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry_after_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2ServerFrame {
    #[serde(deserialize_with = "version", serialize_with = "write_version")]
    #[ts(type = "2")]
    #[schemars(extend("const"=2))]
    pub v: u8,
    pub session_id: LiveV2Id,
    pub epoch: LiveV2Id,
    pub seq: u32,
    pub scope_revision: u32,
    #[serde(deserialize_with = "read_payload", serialize_with = "write_payload")]
    pub payload: LiveV2Payload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LiveV2ProviderEvent {
    SpeechStart {
        item_id: LiveV2Id,
    },
    SpeechEnd {
        item_id: LiveV2Id,
    },
    Delta {
        item_id: LiveV2Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        response_id: Option<LiveV2Id>,
        role: LiveV2Role,
        delta: LiveV2Text,
    },
    Final {
        item_id: LiveV2Id,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        response_id: Option<LiveV2Id>,
        role: LiveV2Role,
        text: LiveV2Text,
    },
    ToolProposal {
        call_id: LiveV2Id,
        target_ref: LiveV2Id,
        goal: LiveV2Input,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2TypedInput {
    pub text: LiveV2Input,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2SaveSummary {
    pub target_ref: LiveV2Id,
    pub summary: LiveV2Input,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Interrupt {
    pub output_generation: LiveV2Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2SelectScope {
    pub target_ref: LiveV2Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Propose {
    pub target_ref: LiveV2Id,
    pub goal: LiveV2Input,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Decide {
    pub request_id: LiveV2Id,
    pub approve: bool,
    /// The digest of the approval payload the person saw. An approval without it is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approval_digest: Option<LiveV2Id>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2CancelJob {
    pub job_id: LiveV2Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Playback {
    pub output_generation: LiveV2Id,
    pub heard_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Resync {
    pub after_seq: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveV2Stop {}

// Keep the envelope flat and close each variant independently. Serde flatten would
// otherwise accept extra fields on controls, including data purporting to grant access.
macro_rules! client_controls {
    ($($kind:ident($args:ty)),+ $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
        #[serde(tag="kind",rename_all="snake_case",rename_all_fields="camelCase",deny_unknown_fields)]
        pub enum LiveV2ClientFrame {
            $($kind { session_id: LiveV2Id, epoch: LiveV2Id, scope_revision:u32, client_event_id:LiveV2Id, args:$args },)+
        }
    };
}

client_controls! {
    TypedInput(LiveV2TypedInput),
    SaveSummary(LiveV2SaveSummary),
    Interrupt(LiveV2Interrupt),
    SelectScope(LiveV2SelectScope),
    Propose(LiveV2Propose),
    Decide(LiveV2Decide),
    CancelJob(LiveV2CancelJob),
    Playback(LiveV2Playback),
    Resync(LiveV2Resync),
    Stop(LiveV2Stop),
    ProviderEvent(LiveV2ProviderEvent),
}

fn decode_frame<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    limit: usize,
) -> Result<T, LiveV2Code> {
    if bytes.len() > limit {
        return Err(LiveV2Code::Limit);
    }
    serde_json::from_slice(bytes).map_err(|_| LiveV2Code::InvalidFrame)
}

impl LiveV2ClientFrame {
    /// Decode after the transport caps message assembly. Never echo invalid data.
    pub fn decode(bytes: &[u8]) -> Result<Self, LiveV2Code> {
        decode_frame(bytes, LIVE_V2_CLIENT_MAX_BYTES)
    }
}
impl LiveV2ServerFrame {
    pub fn decode(bytes: &[u8]) -> Result<Self, LiveV2Code> {
        decode_frame(bytes, LIVE_V2_SERVER_MAX_BYTES)
    }
}

fn validate_payload(payload: &LiveV2Payload) -> Result<(), &'static str> {
    fn check_caption(c: &LiveV2Caption, snapshot: bool) -> Result<(), &'static str> {
        if c.op == LiveV2Op::Interrupt && c.role != LiveV2Role::Assistant {
            return Err("only assistant output can be interrupted");
        }
        if (snapshot || matches!(c.op, LiveV2Op::Append | LiveV2Op::Replace)) && c.text.is_none() {
            return Err("missing Live segment text");
        }
        Ok(())
    }
    match payload {
        LiveV2Payload::Caption(c) => check_caption(c, false),
        LiveV2Payload::Snapshot(s) => s
            .recent_finals
            .iter()
            .chain(&s.active_segments)
            .try_for_each(|seg| check_caption(&seg.caption, true)),
        _ => Ok(()),
    }
}

fn read_payload<'de, D: serde::Deserializer<'de>>(d: D) -> Result<LiveV2Payload, D::Error> {
    let payload = LiveV2Payload::deserialize(d)?;
    validate_payload(&payload).map_err(D::Error::custom)?;
    Ok(payload)
}

fn write_payload<S: serde::Serializer>(payload: &LiveV2Payload, s: S) -> Result<S::Ok, S::Error> {
    validate_payload(payload).map_err(S::Error::custom)?;
    payload.serialize(s)
}
