use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::turns::DelegatedTurn;
use crate::protocol::methods;
use crate::protocol::server::Notification;

/// Maximum initial context items accepted by Codex realtime V3 (`ThreadRealtimeStartParams.json`).
pub const MAX_REALTIME_INITIAL_ITEMS: usize = 128;

/// Maximum estimated text tokens across `initialItems` in Codex realtime V3.
pub const MAX_REALTIME_INITIAL_ESTIMATED_TOKENS: usize = 8_192;

/// Default bounded wait for `thread/realtime/sdp` after calling `thread/realtime/start`.
pub const DEFAULT_SDP_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(25);

/// Realtime conversation protocol version (`RealtimeConversationVersion`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RealtimeConversationVersion {
    V1,
    V2,
    V3,
}

/// Output modality for a realtime session (`RealtimeOutputModality`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RealtimeOutputModality {
    Text,
    Audio,
}

/// Role for role-bearing realtime text items (`ConversationTextRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversationTextRole {
    User,
    Developer,
    Assistant,
}

/// Role-bearing text item included when starting a realtime V3 session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeInitialItem {
    pub role: ConversationTextRole,
    pub text: String,
}

/// Transport selected in `thread/realtime/start` (`ThreadRealtimeStartTransport`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ThreadRealtimeStartTransport {
    Websocket,
    Webrtc {
        sdp: String,
    },
    #[serde(rename_all = "camelCase")]
    ExistingCall {
        call_id: String,
    },
}

/// `thread/realtime/start` params (`ThreadRealtimeStartParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeStartParams {
    pub thread_id: String,
    pub output_modality: RealtimeOutputModality,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<RealtimeConversationVersion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<ThreadRealtimeStartTransport>,
    /// Retained for Codex 0.167.0 compatibility; Codex 0.179.0 removed `voice` from
    /// `ThreadRealtimeStartParams` in favor of account-level `account/voiceSettings/write` and
    /// ignores unknown fields on `thread/realtime/start`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub realtime_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initial_items: Option<Vec<ThreadRealtimeInitialItem>>,
    /// Non-nullable boolean in the pinned Codex schema: omit when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_reasoning_status: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_startup_context: Option<bool>,
}

/// `thread/realtime/stop` params (`ThreadRealtimeStopParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeStopParams {
    pub thread_id: String,
}

/// `thread/realtime/appendText` params (`ThreadRealtimeAppendTextParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeAppendTextParams {
    pub thread_id: String,
    pub role: ConversationTextRole,
    pub text: String,
}

/// Audio chunk for `thread/realtime/appendAudio` and `thread/realtime/outputAudio/delta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeAudioChunk {
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub num_channels: u16,
    pub sample_rate: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples_per_channel: Option<u32>,
}

/// `thread/realtime/appendAudio` params (`ThreadRealtimeAppendAudioParams.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeAppendAudioParams {
    pub thread_id: String,
    pub audio: ThreadRealtimeAudioChunk,
}

/// Empty object `{}` required by `thread/realtime/listVoices` (`ClientRequest.json`).
/// Never pass `Value::Null`: `protocol::with_params` omits `"params"` on null.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ThreadRealtimeListVoicesParams {}

/// Supported voice catalog returned by `thread/realtime/listVoices`.
/// Voice names are kept as open `String`s so newer Codex releases decode cleanly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeVoicesList {
    #[serde(default)]
    pub default_v1: Option<String>,
    #[serde(default)]
    pub default_v2: Option<String>,
    #[serde(default)]
    pub v1: Vec<String>,
    #[serde(default)]
    pub v2: Vec<String>,
    #[serde(default)]
    pub v3: Vec<String>,
}

/// `thread/realtime/listVoices` response (`ThreadRealtimeListVoicesResponse.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRealtimeListVoicesResponse {
    pub voices: RealtimeVoicesList,
}

/// Typed `thread/realtime/*` server notifications from `codex app-server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeNotification {
    Started {
        thread_id: String,
        realtime_session_id: Option<String>,
        version: RealtimeConversationVersion,
    },
    Sdp {
        thread_id: String,
        sdp: String,
    },
    TranscriptDelta {
        thread_id: String,
        role: String,
        delta: String,
    },
    TranscriptDone {
        thread_id: String,
        role: String,
        text: String,
    },
    /// Text is an increment until `done`, when it is the complete item text.
    ItemTranscript {
        thread_id: String,
        item_id: String,
        role: String,
        text: String,
        done: bool,
    },
    OutputAudioDelta {
        thread_id: String,
        audio: ThreadRealtimeAudioChunk,
    },
    Error {
        thread_id: String,
        message: String,
    },
    /// The turn the voice handed work to is in trouble, or out of it again.
    Turn {
        thread_id: String,
        turn_id: String,
        state: DelegatedTurn,
    },
    Closed {
        thread_id: String,
        reason: Option<String>,
    },
}

impl RealtimeNotification {
    pub fn thread_id(&self) -> &str {
        match self {
            Self::Started { thread_id, .. }
            | Self::Sdp { thread_id, .. }
            | Self::TranscriptDelta { thread_id, .. }
            | Self::TranscriptDone { thread_id, .. }
            | Self::ItemTranscript { thread_id, .. }
            | Self::OutputAudioDelta { thread_id, .. }
            | Self::Error { thread_id, .. }
            | Self::Turn { thread_id, .. }
            | Self::Closed { thread_id, .. } => thread_id,
        }
    }
}

/// Decodes `thread/realtime/*` server notifications into `Notification::Realtime(...)`.
/// Returns `None` for non-realtime methods.
pub(crate) fn parse_realtime_notification(method: &str, params: Value) -> Option<Notification> {
    fn decode<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, String> {
        serde_json::from_value(params).map_err(|error| error.to_string())
    }
    let result = match method {
        methods::THREAD_REALTIME_STARTED => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Started {
                thread_id: String,
                #[serde(default)]
                realtime_session_id: Option<String>,
                version: RealtimeConversationVersion,
            }
            decode::<Started>(params).map(|s| RealtimeNotification::Started {
                thread_id: s.thread_id,
                realtime_session_id: s.realtime_session_id,
                version: s.version,
            })
        }
        methods::THREAD_REALTIME_SDP => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Sdp {
                thread_id: String,
                sdp: String,
            }
            decode::<Sdp>(params).map(|s| RealtimeNotification::Sdp {
                thread_id: s.thread_id,
                sdp: s.sdp,
            })
        }
        methods::THREAD_REALTIME_TRANSCRIPT_DELTA => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TranscriptDelta {
                thread_id: String,
                role: String,
                delta: String,
            }
            decode::<TranscriptDelta>(params).map(|d| RealtimeNotification::TranscriptDelta {
                thread_id: d.thread_id,
                role: d.role,
                delta: d.delta,
            })
        }
        methods::THREAD_REALTIME_TRANSCRIPT_DONE => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct TranscriptDone {
                thread_id: String,
                role: String,
                text: String,
            }
            decode::<TranscriptDone>(params).map(|d| RealtimeNotification::TranscriptDone {
                thread_id: d.thread_id,
                role: d.role,
                text: d.text,
            })
        }
        methods::THREAD_REALTIME_OUTPUT_AUDIO_DELTA => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct OutputAudio {
                thread_id: String,
                audio: ThreadRealtimeAudioChunk,
            }
            decode::<OutputAudio>(params).map(|o| RealtimeNotification::OutputAudioDelta {
                thread_id: o.thread_id,
                audio: o.audio,
            })
        }
        methods::THREAD_REALTIME_ERROR => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct ErrNotif {
                thread_id: String,
                message: String,
            }
            decode::<ErrNotif>(params).map(|e| RealtimeNotification::Error {
                thread_id: e.thread_id,
                message: e.message,
            })
        }
        methods::THREAD_REALTIME_CLOSED => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Closed {
                thread_id: String,
                #[serde(default)]
                reason: Option<String>,
            }
            decode::<Closed>(params).map(|c| RealtimeNotification::Closed {
                thread_id: c.thread_id,
                reason: c.reason,
            })
        }
        _ => return None,
    };
    Some(match result {
        Ok(rt) => Notification::Realtime(rt),
        Err(error) => Notification::Malformed {
            method: method.to_owned(),
            error,
        },
    })
}
