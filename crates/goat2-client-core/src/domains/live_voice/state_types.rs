//! Public state, event, action, transcript, and snapshot types for `LiveVoiceSession`.

use serde::{Deserialize, Serialize};

use super::byok::ByokProvider;
use super::protocol::{LiveV2Role, LiveV2SessionBinding, LiveV2Started};

/// Bounded transcript turn retention to prevent unbounded mobile memory growth.
pub const MAX_TRANSCRIPT_TURNS: usize = 256;
/// Default maximum automatic reconnect attempts for recoverable transport drops.
pub const DEFAULT_MAX_RECONNECT_ATTEMPTS: i32 = 3;

/// Explicit deterministic lifecycle states for a full-duplex Live Voice v2 session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveVoiceState {
    Idle,
    Connecting,
    Listening,
    Thinking,
    Speaking,
    Interrupted,
    Reconnecting,
    Ended,
    Failed,
}

impl LiveVoiceState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Listening => "listening",
            Self::Thinking => "thinking",
            Self::Speaking => "speaking",
            Self::Interrupted => "interrupted",
            Self::Reconnecting => "reconnecting",
            Self::Ended => "ended",
            Self::Failed => "failed",
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Connecting
                | Self::Listening
                | Self::Thinking
                | Self::Speaking
                | Self::Interrupted
                | Self::Reconnecting
        )
    }

    pub const fn is_live_audio(self) -> bool {
        matches!(
            self,
            Self::Listening | Self::Thinking | Self::Speaking | Self::Interrupted
        )
    }
}

/// One accumulated user or assistant transcript turn/segment in the live timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceTranscriptTurn {
    pub turn_id: String,
    pub segment_id: String,
    pub utterance_id: String,
    pub role: LiveV2Role,
    pub text: String,
    pub rev: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_generation: Option<String>,
    pub finalized: bool,
    pub interrupted: bool,
    pub updated_at_ms: i64,
}

/// Deterministic side-effect command emitted by the state machine for iOS/Android hosts to execute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LiveVoiceAction {
    OpenTransport {
        ws_path: String,
    },
    CloseTransport,
    StartMicrophone,
    TeardownMicrophone {
        reason: String,
    },
    SetMicrophoneMuted {
        muted: bool,
    },
    CutLocalAudio {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_generation: Option<String>,
    },
    LiftAudioCut {
        output_generation: String,
    },
    StopLocalAudio,
    SendControlFrame {
        raw_json: String,
    },
    ScheduleReconnect {
        attempt: i32,
        delay_ms: i64,
    },
}

/// Input events driving [`LiveVoiceSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LiveVoiceEvent {
    BeginConnect {
        target_ref: String,
        #[serde(default)]
        provider: Option<ByokProvider>,
        #[serde(default)]
        voice: Option<String>,
        #[serde(default)]
        model: Option<String>,
    },
    SessionStarted {
        started: LiveV2Started,
    },
    MediaConnected,
    IngestServerFrame {
        raw_json: String,
        #[serde(default)]
        now_ms: i64,
    },
    TriggerBargeIn {
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        expected_output_generation: Option<String>,
        #[serde(default)]
        expected_turn_id: Option<i64>,
    },
    SettleInterrupted,
    SetMuted {
        muted: bool,
    },
    TypedInput {
        text: String,
    },
    DecideApproval {
        request_id: String,
        approve: bool,
    },
    CancelJob {
        job_id: String,
    },
    AppBackgrounded,
    AppInactive,
    AudioSessionInterrupted,
    TransportDropped {
        recoverable: bool,
        #[serde(default)]
        retry_after_ms: Option<i64>,
        #[serde(default)]
        reason: Option<String>,
    },
    ReconnectSucceeded {
        started: LiveV2Started,
    },
    AppendTranscript {
        turn_id: String,
        segment_id: String,
        role: LiveV2Role,
        text: String,
        is_final: bool,
        #[serde(default)]
        now_ms: i64,
    },
    EndSession {
        #[serde(default)]
        reason: Option<String>,
    },
    FailSession {
        code: String,
        reason: String,
    },
    Reset,
}

/// Result returned from each state-machine transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceTransitionResult {
    pub schema_version: i32,
    pub revision: i64,
    pub previous_state: LiveVoiceState,
    pub state: LiveVoiceState,
    pub accepted: bool,
    pub mic_active: bool,
    pub muted: bool,
    pub audio_playback_active: bool,
    pub active_turn_id: i64,
    pub actions: Vec<LiveVoiceAction>,
}

/// Serializable, zero-secret snapshot of [`LiveVoiceSession`] state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveVoiceSessionSnapshot {
    pub schema_version: i32,
    pub environment_id: String,
    pub revision: i64,
    pub state: LiveVoiceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_provider: Option<ByokProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<LiveV2SessionBinding>,
    pub can_type: bool,
    pub mic_active: bool,
    pub muted: bool,
    pub audio_playback_active: bool,
    pub cut_active: bool,
    pub active_turn_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_output_generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_generation: Option<String>,
    pub last_seq: i64,
    pub needs_resync: bool,
    pub reconnect_attempt: i32,
    pub max_reconnect_attempts: i32,
    pub barge_in_count: i64,
    pub open_approval_ids: Vec<String>,
    pub transcript_turns: Vec<LiveVoiceTranscriptTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub consumer_oauth_proxying_allowed: bool,
}
