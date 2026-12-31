//! Plain data records, errors, and change events for the `live_view` domain store.

use std::fmt;

use crate::contracts::RpcRequestSpec;
use crate::domains::DomainError;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Target surface rendered by a live preview stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewTargetKind {
    BrowserTab,
    DesktopApp,
    PhoneDevice,
}

/// Remote live access ceiling enforced by the host (`off < view_only < control`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewAccessMode {
    Off,
    ViewOnly,
    Control,
}

/// Lifecycle phase of a live preview stream session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewSessionStatus {
    Connecting,
    Streaming,
    Paused,
    Stopped,
    Error,
}

/// Reason a live view privacy curtain is engaged (fail-closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyCurtainReason {
    AwaitingVerification,
    SecureField,
    ScreenLocked,
    PrivateWindow,
    AppNotApproved,
    PermissionMissing,
    AccessOff,
    /// The page asks the person to sign in.
    AuthWall,
    /// The page asks the person to prove that they are human.
    Captcha,
    Unknown,
}

/// Fail-closed privacy curtain state for a live view session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PrivacyCurtainState {
    Clear,
    Engaged { reason: PrivacyCurtainReason },
}

impl PrivacyCurtainState {
    pub const fn is_clear(self) -> bool {
        matches!(self, Self::Clear)
    }
}

/// Current holder of interactive control over a live view target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlLeaseHolder {
    None,
    Agent,
    LocalOperator,
    RemoteViewer,
}

/// Operator control lease metadata with explicit expiry timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLease {
    pub holder: ControlLeaseHolder,
    pub lease_id: Option<String>,
    pub granted_at_ms: u64,
    pub expires_at_ms: u64,
}

impl Default for ControlLease {
    fn default() -> Self {
        Self {
            holder: ControlLeaseHolder::None,
            lease_id: None,
            granted_at_ms: 0,
            expires_at_ms: 0,
        }
    }
}

/// Frame-rate and resolution telemetry for a live stream session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveViewTelemetry {
    pub frame_width: u32,
    pub frame_height: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub last_frame_seq: u64,
    pub frames_received: u64,
    pub frames_dropped: u64,
    /// Estimated frame rate in fixed-point tenths of FPS (e.g. `125` == `12.5 fps`).
    pub estimated_fps_x10: u32,
    pub last_frame_age_ms: u64,
    pub last_frame_at_ms: u64,
    /// True whenever the latest visible frame must stay hidden behind the privacy curtain.
    pub frame_redacted: bool,
}

/// Telemetry metadata accompanying an incoming live preview frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveViewFrameTelemetryInput {
    pub seq: u64,
    pub frame_width: u32,
    pub frame_height: u32,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub captured_at_ms: u64,
    pub age_ms: u64,
    /// Explicit privacy signal from the host (`Some(false)` = verified clear; `None` or `Some(true)` fails closed!).
    pub curtain_engaged: Option<bool>,
    pub curtain_reason: Option<PrivacyCurtainReason>,
}

/// Pointer button identifier for live-view input events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewPointerButton {
    None,
    Left,
    Middle,
    Right,
}

/// Interactive input action targeting a live-view surface.
///
/// Custom [`fmt::Debug`] redacts `TextInput` content to byte length so user keystrokes never leak into logs.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveViewInputAction {
    Tap {
        x: f64,
        y: f64,
    },
    PointerMove {
        x: f64,
        y: f64,
    },
    PointerDown {
        x: f64,
        y: f64,
        button: LiveViewPointerButton,
    },
    PointerUp {
        x: f64,
        y: f64,
        button: LiveViewPointerButton,
    },
    Scroll {
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    },
    Swipe {
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        duration_ms: u32,
    },
    TextInput {
        text: String,
    },
    KeyPress {
        key: String,
        down: bool,
    },
    HistoryNavigate {
        back: bool,
    },
}

impl fmt::Debug for LiveViewInputAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tap { x, y } => f.debug_struct("Tap").field("x", x).field("y", y).finish(),
            Self::PointerMove { x, y } => f
                .debug_struct("PointerMove")
                .field("x", x)
                .field("y", y)
                .finish(),
            Self::PointerDown { x, y, button } => f
                .debug_struct("PointerDown")
                .field("x", x)
                .field("y", y)
                .field("button", button)
                .finish(),
            Self::PointerUp { x, y, button } => f
                .debug_struct("PointerUp")
                .field("x", x)
                .field("y", y)
                .field("button", button)
                .finish(),
            Self::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => f
                .debug_struct("Scroll")
                .field("x", x)
                .field("y", y)
                .field("delta_x", delta_x)
                .field("delta_y", delta_y)
                .finish(),
            Self::Swipe {
                start_x,
                start_y,
                end_x,
                end_y,
                duration_ms,
            } => f
                .debug_struct("Swipe")
                .field("start_x", start_x)
                .field("start_y", start_y)
                .field("end_x", end_x)
                .field("end_y", end_y)
                .field("duration_ms", duration_ms)
                .finish(),
            Self::TextInput { text } => {
                write!(f, "TextInput {{ text: <{} bytes> }}", text.len())
            }
            Self::KeyPress { down, .. } => f
                .debug_struct("KeyPress")
                .field("key", &"<redacted>")
                .field("down", down)
                .finish(),
            Self::HistoryNavigate { back } => f
                .debug_struct("HistoryNavigate")
                .field("back", back)
                .finish(),
        }
    }
}

/// Validated, coordinate-clamped live-view input paired with its host RPC request.
///
/// Custom [`fmt::Debug`] redacts `request.params_json` to byte length so typed text and key names
/// never leak through nested RPC payloads.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedLiveViewInput {
    pub session_id: String,
    pub clamped_action: LiveViewInputAction,
    pub was_clamped: bool,
    pub request: RpcRequestSpec,
}

impl fmt::Debug for ValidatedLiveViewInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedLiveViewInput")
            .field("session_id", &self.session_id)
            .field("clamped_action", &self.clamped_action)
            .field("was_clamped", &self.was_clamped)
            .field("request_environment_id", &self.request.environment_id)
            .field("request_method", &self.request.method)
            .field(
                "request_params_json",
                &format!("<{} bytes>", self.request.params_json.len()),
            )
            .finish()
    }
}

/// Full deterministic state of one live stream session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveViewSession {
    pub session_id: String,
    pub environment_id: String,
    pub target_kind: LiveViewTargetKind,
    pub target_id: String,
    pub access_mode: LiveViewAccessMode,
    pub status: LiveViewSessionStatus,
    pub privacy_curtain: PrivacyCurtainState,
    pub control_lease: ControlLease,
    pub telemetry: LiveViewTelemetry,
}

/// Typed error surface for `M1-H2` Live View domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LiveViewDomainError {
    #[error("live view session `{session_id}` is not active")]
    SessionInactive { session_id: String },
    #[error("live view session `{session_id}` was not found")]
    SessionNotFound { session_id: String },
    #[error("live view session `{session_id}` blocked by privacy curtain ({reason:?})")]
    PrivacyCurtainActive {
        session_id: String,
        reason: PrivacyCurtainReason,
    },
    #[error(
        "live view session `{session_id}` requires local operator control lease (held by {holder:?})"
    )]
    ControlLeaseRequired {
        session_id: String,
        holder: ControlLeaseHolder,
    },
    #[error("live view session `{session_id}` control lease expired")]
    LeaseExpired { session_id: String },
    #[error("live view session `{session_id}` access mode `{mode:?}` denies this operation")]
    AccessModeDenied {
        session_id: String,
        mode: LiveViewAccessMode,
    },
    #[error("invalid live view input action: {reason}")]
    InvalidInputAction { reason: String },
    #[error("invalid live view frame metadata: {reason}")]
    InvalidFrameMetadata { reason: String },
    #[error(transparent)]
    Domain(#[from] DomainError),
}

/// Revisioned change emitted by [`crate::domains::live_view::LiveViewStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveViewChange {
    SessionOpened {
        session_id: String,
        target_kind: LiveViewTargetKind,
    },
    SessionStatusChanged {
        session_id: String,
        status: LiveViewSessionStatus,
    },
    AccessModeChanged {
        session_id: String,
        mode: LiveViewAccessMode,
    },
    PrivacyCurtainChanged {
        session_id: String,
        curtain: PrivacyCurtainState,
    },
    ControlLeaseChanged {
        session_id: String,
        holder: ControlLeaseHolder,
        expires_at_ms: u64,
    },
    TelemetryUpdated {
        session_id: String,
        last_frame_seq: u64,
        estimated_fps_x10: u32,
        frame_redacted: bool,
    },
    SessionClosed {
        session_id: String,
    },
}

impl LiveViewChange {
    /// Approximate budget cost in bytes for bounded 64 KiB draining.
    pub fn byte_cost(&self) -> u64 {
        const BASE_OVERHEAD: u64 = 64;
        let id_len = match self {
            Self::SessionOpened { session_id, .. }
            | Self::SessionStatusChanged { session_id, .. }
            | Self::AccessModeChanged { session_id, .. }
            | Self::PrivacyCurtainChanged { session_id, .. }
            | Self::ControlLeaseChanged { session_id, .. }
            | Self::TelemetryUpdated { session_id, .. }
            | Self::SessionClosed { session_id } => session_id.len() as u64,
        };
        BASE_OVERHEAD.saturating_add(id_len)
    }
}

/// Bounded batch of drained `live_view` changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveViewChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<LiveViewChange>,
    pub has_more: bool,
}
