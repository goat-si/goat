//! Wire types of `goat2-android-bridge/v1`: what this host and the GOAT Android companion app say to
//! each other. The phone opens the stream; then the host sends requests, and the phone sends
//! responses and events. One JSON object per WebSocket text frame, or per line on a raw stream.
//!
//! Fields that decide safety (`secureScreen`, `passwordField`) are required: a phone that leaves one
//! out is refused instead of being read as safe. Keys this host does not know are ignored.

use std::fmt;

use goat2_phone::DisconnectCause;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol name and version both sides speak.
pub const ANDROID_BRIDGE_PROTOCOL: &str = "goat2-android-bridge/v1";

/// Longest side of a phone's screen that is believed.
const MAX_SCREEN_PX: u32 = 16_384;
/// Most screen nodes read from one observation.
pub const MAX_NODES: usize = 5_000;
/// Most notifications read from one listing.
pub const MAX_NOTIFICATIONS: usize = 200;
/// Longest text taken from one node, title or notification, in characters.
pub const MAX_LABEL_CHARS: usize = 4_096;
/// Longest text sent in one `type` or `notification_reply`, in characters.
pub const MAX_TYPE_CHARS: usize = 8_192;

/// Text on its way to the phone. It may be a password: `Debug` never shows it, and the buffer is
/// cleared when it is dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct BridgeText(Vec<u8>);

impl BridgeText {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into().into_bytes())
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }
}

impl Drop for BridgeText {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(self.0.as_slice());
    }
}

impl fmt::Debug for BridgeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{} characters]", self.as_str().chars().count())
    }
}

impl Serialize for BridgeText {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for BridgeText {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAction {
    Pause,
    Resume,
    RevokeAll,
}

/// One operation and its parameters: `{"op": ..., "params": {...}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    content = "params",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BridgeCommand {
    Health {},
    Observe {},
    Screenshot {},
    Tap {
        x: f64,
        y: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_id: Option<String>,
    },
    Swipe {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        duration_ms: u64,
        /// How long the finger stays at the start before it moves, so that the app picks the element up.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold_ms: Option<u64>,
    },
    Pinch {
        center_x: f64,
        center_y: f64,
        scale: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span_pt: Option<f64>,
        duration_ms: u64,
    },
    Rotate {
        center_x: f64,
        center_y: f64,
        angle_radians: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius_pt: Option<f64>,
        duration_ms: u64,
    },
    Type {
        text: BridgeText,
        #[serde(default)]
        vault_secret: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_id: Option<String>,
        #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
        ref_id: Option<String>,
    },
    Press {
        key: String,
    },
    OpenApp {
        package_name: String,
        /// A web address to open in exactly that app.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// Names the app that opens a web address. Nothing opens.
    ResolveUrl {
        url: String,
    },
    NotificationsList {},
    NotificationReply {
        key: String,
        identity_hash: String,
        text: BridgeText,
        operation_id: String,
    },
    /// The files the person shared with this computer.
    FileList {},
    FileRead {
        id: String,
        offset: u64,
    },
    FileRemove {
        id: String,
    },
    /// One part of a file for the phone. The first part describes the whole file.
    FilePut {
        transfer_id: String,
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
        data_base64: String,
    },
    ControlState {
        action: ControlAction,
    },
}

impl BridgeCommand {
    /// Whether the operation acts on the phone, so a pause or a lost lease must stop it.
    pub fn is_control(&self) -> bool {
        matches!(
            self,
            Self::Tap { .. }
                | Self::Swipe { .. }
                | Self::Pinch { .. }
                | Self::Rotate { .. }
                | Self::Type { .. }
                | Self::Press { .. }
                | Self::OpenApp { .. }
                | Self::NotificationReply { .. }
                | Self::FileRemove { .. }
                | Self::FilePut { .. }
        )
    }
}

/// Host to phone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeRequest {
    pub id: String,
    #[serde(flatten)]
    pub command: BridgeCommand,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    /// The phone's pause epoch that this was admitted under. The phone refuses it after another pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_epoch: Option<u64>,
}

/// The phone's refusal. `message` is never shown or logged: it could repeat typed text.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeWireError {
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    /// Why the service this needs is away, in the words of [HealthResult].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnect_reason: Option<String>,
}

impl BridgeWireError {
    pub fn missing_service(&self) -> Option<DisconnectCause> {
        self.disconnect_reason
            .as_deref()
            .map(DisconnectCause::from_phone)
    }
}

impl fmt::Debug for BridgeWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeWireError")
            .field("code", &safe_code(&self.code).0)
            .field("retryable", &self.retryable)
            .finish_non_exhaustive()
    }
}

/// Phone to host, answering the request `id`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct BridgeResponse {
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<BridgeWireError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeEventKind {
    NotificationPosted,
    NotificationRemoved,
    Paused,
    Revoked,
    NetworkChanged,
    ServiceState,
    /// An event of a newer app. Ignored.
    #[serde(other)]
    Unknown,
}

/// Phone to host, unasked.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeEvent {
    pub event: BridgeEventKind,
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(default)]
    pub payload: Value,
}

/// Any frame the phone may send.
#[derive(Clone, PartialEq)]
pub enum BridgeInbound {
    Response(BridgeResponse),
    Event(BridgeEvent),
}

impl BridgeInbound {
    /// `None` when the frame is neither: not JSON, or without the fields of its kind.
    pub fn parse(frame: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(frame).ok()?;
        if let Some(kind) = value.get("event") {
            // Only the kind has to be right: a pause counts whatever else the frame says.
            Some(Self::Event(BridgeEvent {
                event: serde_json::from_value(kind.clone()).ok()?,
                ts_ms: value.get("tsMs").and_then(Value::as_u64).unwrap_or(0),
                payload: value.get("payload").cloned().unwrap_or_default(),
            }))
        } else {
            serde_json::from_value(value).ok().map(Self::Response)
        }
    }
}

/// The phone's refusals after which nothing happened there.
const REFUSED_CODES: &[&str] = &[
    "invalid_request",
    "invalid_params",
    "unknown_op",
    "paused",
    "revoked",
    "busy",
    "deadline_exceeded",
    "accessibility_unavailable",
    "notification_access_unavailable",
    "notification_listener_unbound",
    "stale_snapshot",
    "element_not_found",
    "password_field_protected",
    "sensitive_app_blocked",
    "secure_screen",
    "device_locked",
    "app_not_found",
    "conversation_changed",
    "notification_not_found",
    "reply_unavailable",
    "screenshot_unsupported",
    "screen_covered",
    "file_not_found",
    "file_rejected",
];
/// The phone's refusals that can follow a partly performed action.
const FAILED_CODES: &[&str] = &[
    "gesture_failed",
    "input_failed",
    "screenshot_failed",
    "reply_failed",
    "file_save_failed",
    "internal",
];

/// The phone's refusal code, and whether the phone may have acted all the same. A code outside the
/// protocol says nothing about what happened and could repeat typed text, so it is not passed on.
pub fn safe_code(code: &str) -> (&'static str, bool) {
    let known = |codes: &[&'static str]| codes.iter().find(|c| **c == code).copied();
    if let Some(code) = known(REFUSED_CODES) {
        (code, false)
    } else {
        (known(FAILED_CODES).unwrap_or("phone_refused"), true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResult {
    pub protocol: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub os_version: String,
    #[serde(default)]
    pub sdk_int: u32,
    #[serde(default)]
    pub app_version: String,
    /// The phone's count of its pauses. Every input names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_epoch: Option<u64>,
    pub paused: bool,
    pub revoked: bool,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessibility_disconnect_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_disconnect_reason: Option<String>,
    /// None from a companion app that does not say. Then a picture is asked for as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_supported: Option<bool>,
    #[serde(default)]
    pub screen_covered: bool,
    /// Why the phone could not read its screen, although it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_error: Option<String>,
}

/// The services the phone misses: screen control, then notifications. None while one is there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MissingServices {
    pub accessibility: Option<DisconnectCause>,
    pub notifications: Option<DisconnectCause>,
    /// The code of a screen that could not be read.
    pub screen: Option<&'static str>,
}

impl HealthResult {
    /// A reason outside the protocol reads as `other`, so no text of the phone is passed on.
    pub fn missing_services(&self) -> MissingServices {
        let cause = |reason: &Option<String>| reason.as_deref().map(DisconnectCause::from_phone);
        MissingServices {
            accessibility: cause(&self.accessibility_disconnect_reason),
            notifications: cause(&self.notification_disconnect_reason),
            screen: self.screen_error.as_deref().map(|code| safe_code(code).0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BridgeBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl BridgeBounds {
    fn is_finite(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
    }

    /// Whether the straight line between two points touches this element.
    pub fn crossed_by(&self, from: (f64, f64), to: (f64, f64)) -> bool {
        if self.width <= 0.0 || self.height <= 0.0 {
            return false;
        }
        // The part of the line (0 to 1) that is inside, one axis after the other.
        let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
        for (start, end, low, size) in [
            (from.0, to.0, self.x, self.width),
            (from.1, to.1, self.y, self.height),
        ] {
            let (delta, high) = (end - start, low + size);
            if delta == 0.0 {
                if start < low || start > high {
                    return false;
                }
                continue;
            }
            let (a, b) = ((low - start) / delta, (high - start) / delta);
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
        }
        enter <= leave
    }
}

/// One element on the phone's screen. `Debug` leaves its text out.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeNode {
    #[serde(rename = "ref")]
    pub ref_id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_desc: Option<String>,
    pub bounds: BridgeBounds,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub focused: bool,
    pub password_field: bool,
}

impl fmt::Debug for BridgeNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeNode")
            .field("ref", &self.ref_id)
            .field("role", &self.role)
            .field("password_field", &self.password_field)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObserveResult {
    pub snapshot_id: String,
    #[serde(default)]
    pub package_name: Option<String>,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub orientation: Option<String>,
    #[serde(default)]
    pub locked: Option<bool>,
    pub secure_screen: bool,
    pub nodes: Vec<BridgeNode>,
}

fn clip(text: &mut String) {
    if let Some((at, _)) = text.char_indices().nth(MAX_LABEL_CHARS) {
        text.truncate(at);
    }
}

fn clip_opt(text: &mut Option<String>) {
    if let Some(text) = text {
        clip(text);
    }
}

impl ObserveResult {
    /// Checks the reply and removes what must not go further: the text of password fields, and every
    /// node of a secure screen or an unnamed app. `None` when the reply cannot be used safely.
    pub fn sanitized(mut self) -> Option<Self> {
        let valid_ref = |r: &str| {
            r.strip_prefix("@e").is_some_and(|d| {
                (1..=9).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit())
            })
        };
        if self.snapshot_id.is_empty()
            || self.snapshot_id.len() > 128
            || self.nodes.len() > MAX_NODES
            || self.width > MAX_SCREEN_PX
            || self.height > MAX_SCREEN_PX
            || !self
                .nodes
                .iter()
                .all(|n| valid_ref(&n.ref_id) && n.bounds.is_finite())
        {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        if !self.nodes.iter().all(|n| seen.insert(n.ref_id.as_str())) {
            return None;
        }
        self.package_name = self
            .package_name
            .take()
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty() && p.len() <= 255);
        if self.secure_screen || self.package_name.is_none() {
            self.nodes.clear();
        }
        for node in &mut self.nodes {
            if node.password_field {
                node.text = None;
            }
            clip(&mut node.role);
            clip_opt(&mut node.text);
            clip_opt(&mut node.content_desc);
        }
        Some(self)
    }

    pub fn node(&self, ref_id: &str) -> Option<&BridgeNode> {
        self.nodes.iter().find(|n| n.ref_id == ref_id)
    }
}

/// `Debug` leaves the picture out.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotResult {
    pub secure_screen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveUrlResult {
    pub package_name: String,
}

/// A notification of the phone. `Debug` leaves its text out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeNotification {
    pub key: String,
    pub identity_hash: String,
    pub package_name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_title: Option<String>,
    #[serde(default)]
    pub posted_at_ms: u64,
    #[serde(default)]
    pub can_reply: bool,
}

impl fmt::Debug for BridgeNotification {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BridgeNotification")
            .field("package_name", &self.package_name)
            .field("can_reply", &self.can_reply)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationsResult {
    pub notifications: Vec<BridgeNotification>,
}

impl NotificationsResult {
    /// Bounds the list and its texts, and drops entries without a usable identity.
    pub fn sanitized(mut self) -> Self {
        let usable = |s: &str| !s.is_empty() && s.len() <= 1_024;
        self.notifications.retain(|n| {
            usable(&n.key) && usable(&n.identity_hash) && !n.package_name.trim().is_empty()
        });
        self.notifications.truncate(MAX_NOTIFICATIONS);
        for n in &mut self.notifications {
            clip_opt(&mut n.title);
            clip_opt(&mut n.text);
            clip_opt(&mut n.conversation_title);
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyStatus {
    Sent,
    /// The phone already sent this `operationId` and did not send it again.
    DuplicateSuppressed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationReplyResult {
    pub status: ReplyStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlStateResult {
    pub paused: bool,
    pub revoked: bool,
}
