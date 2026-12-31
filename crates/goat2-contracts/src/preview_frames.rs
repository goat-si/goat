//! Live preview frame and paired-person interactive live-view control wire contracts
//! (desktop computer use and GOAT browser).
//!
//! Ported from GOAT 1 `packages/contracts/src/previewSession.ts:116-186` @ `916b5ccc1b2` and
//! `packages/v1/client-runtime/src/preview/serverBrowserStream.ts:30-130` @ `98ff572b9c2`:
//! desktop CUA frames capped at 480 px wide, browser live view capped at 960 px wide (1920 px for a
//! viewer that sends a [PreviewFrameCap]),
//! 100 ms min browser / 500 ms min desktop interval, and 256 KiB per JPEG frame. Never carries
//! page title or URL.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ThreadId;
use crate::screen_relay::ScreenRelayTabId;

/// Maximum UTF-8 character count of a single `LiveViewInputEvent::Text` payload (matches GOAT 1
/// `ServerBrowser.ts:2210` `10_000` limit).
pub const LIVE_VIEW_INPUT_TEXT_MAX_CHARS: usize = 10_000;

/// Which live surface a `subscribe_preview_frames` or live-view control frame targets.
/// Absent on the wire defaults to `Desktop` for backward compatibility.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFrameSurface {
    #[default]
    Desktop,
    Browser,
}

/// The widest browser live frame (px) of a viewer that sent a [PreviewFrameCap].
pub const PREVIEW_FRAME_CAP_MAX_WIDTH: u32 = 1_920;

/// Device pixels per CSS pixel a viewer's display shows: finite and in 1..=3 (so equality is total).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct PreviewFrameDpr(#[schemars(range(min = 1.0, max = 3.0))] f64);

impl Eq for PreviewFrameDpr {}

impl PreviewFrameDpr {
    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && (1.0..=3.0).contains(&value)).then_some(Self(value))
    }
    pub fn get(self) -> f64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for PreviewFrameDpr {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let fail = || serde::de::Error::custom("dpr must be between 1 and 3");
        let value = f64::deserialize(d).map_err(|_| fail())?;
        Self::new(value).ok_or_else(fail)
    }
}

/// What a viewer of a browser live view can show and take. Sending it lets frames be wider than 960 px, up to
/// [PREVIEW_FRAME_CAP_MAX_WIDTH], within its byte and frame-rate limits (the host clamps every number). An older
/// host ignores it and stays at 960 px.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFrameCap {
    /// Width (CSS px) the viewer draws the page at; multiplied by the dpr.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 16, max = 1920))]
    pub css_width: Option<u32>,
    /// Widest frame (px) wanted.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 16, max = 1920))]
    pub max_width: Option<u32>,
    /// Absent means 1.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "PreviewFrameDpr")]
    pub dpr: Option<PreviewFrameDpr>,
    /// Largest image (bytes) per frame.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 1024, max = 262144))]
    pub max_bytes: Option<u32>,
    /// Most frames per second. A host may send fewer. Above 10 a browser view may follow the page's own screencast, which
    /// can bring WebP.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 1, max = 60))]
    pub max_fps: Option<u32>,
}

/// Why a live preview card currently shows no live picture.
/// Matches v1 `PreviewSessionNoPicture` (`packages/contracts/src/previewSession.ts:132-143`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFrameNoPicture {
    ScreenRecordingNotGranted,
    WindowUnknown,
    WindowGone,
    AppNotApproved,
    Private,
    Paused,
    Stopped,
    Unsupported,
    CaptureFailed,
}

/// Wire MIME type for live preview frames. A browser view that asked for more than 10
/// frames a second can get WebP, every other view gets JPEG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum PreviewFrameMime {
    #[serde(rename = "image/jpeg")]
    ImageJpeg,
    #[serde(rename = "image/webp")]
    ImageWebp,
}

/// Whether the viewer can see the picture now. A hidden viewer needs no frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PreviewVisibility {
    Visible,
    Hidden,
}

/// The viewer has drawn frame seq, so the host may send more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewFrameAck {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub seq: u64,
}

/// Legacy cursor phase paired with a live preview frame (v1 `PreviewSessionLegacyCursor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PreviewFrameCursorPhase {
    Acting,
    Resting,
}

/// Legacy cursor position paired with a live preview frame at `captured_at`
/// (v1 `PreviewSessionLegacyCursor`, `packages/contracts/src/previewSession.ts:20-24`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFrameCursor {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub window_id: u64,
    pub point: crate::AgentCursorPoint,
    pub phase: PreviewFrameCursorPhase,
}

/// One live preview update on a `subscribe_preview_frames` subscription.
/// Matches v1 `PreviewSessionFrameEvent` (`packages/contracts/src/previewSession.ts:159-186`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[allow(clippy::large_enum_variant)] // Frame carries optional AgentCursorSnapshot; keep flat wire/Rust API.
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PreviewFrameEvent {
    #[serde(rename_all = "camelCase")]
    Frame {
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        seq: u64,
        /// More than 960 only for a viewer that sent a [PreviewFrameCap].
        #[schemars(range(min = 1, max = 1920))]
        width: u32,
        #[schemars(range(min = 1, max = 4096))]
        height: u32,
        /// Optional page viewport width in CSS px for accurate pointer mapping on scaled/Retina frames.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "validate_optional_viewport_dim"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 16384))]
        viewport_width: Option<u32>,
        /// Optional page viewport height in CSS px for accurate pointer mapping on scaled/Retina frames.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "validate_optional_viewport_dim"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 1, max = 16384))]
        viewport_height: Option<u32>,
        mime: PreviewFrameMime,
        /// Base64-encoded image bytes (decoded <= 256 KiB).
        #[schemars(length(min = 1, max = 349528))]
        data: String,
        /// Host wall-clock epoch ms when capture began (before pixels were read).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_nonnull"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        captured_at: Option<u64>,
        /// How old the pixels were in ms when the host emitted this frame.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_nonnull"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        age_ms: Option<u64>,
        /// Optional legacy cursor position paired with this frame at `captured_at`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "PreviewFrameCursor")]
        cursor: Option<PreviewFrameCursor>,
        /// Optional full agent cursor snapshot paired with this frame at `captured_at`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "crate::AgentCursorSnapshot")]
        cursor_state: Option<crate::AgentCursorSnapshot>,
        /// Optional captured desktop window identifier for multi-card frame-cursor pairing.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_nonnull"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64", range(max = 9007199254740991u64))]
        window_id: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Unavailable { reason: PreviewFrameNoPicture },
}

/// Who currently owns interactive control of a live-view target from this viewer's perspective.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LiveViewController {
    None,
    Agent,
    You,
    AnotherViewer,
}

/// Mouse pointer transition matching GOAT 1 `PreviewStreamInput["mouse"]` (`serverBrowserStream.ts:94-103`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LiveViewMouseAction {
    Move,
    Down,
    Up,
}

/// Mouse button matching GOAT 1 `PreviewStreamMouseButton` (`serverBrowserStream.ts:28`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LiveViewMouseButton {
    None,
    Left,
    Middle,
    Right,
}

/// Keyboard transition matching GOAT 1 `PreviewStreamInput["key"]` (`serverBrowserStream.ts:113-122`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LiveViewKeyAction {
    Down,
    Up,
}

/// Browser history step direction for paired-person live-view control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LiveViewHistoryDirection {
    Back,
    Forward,
}

/// Redacted text payload for human live-view typing (`1..=10_000` chars; allows `\n`, `\r`, `\t`,
/// forbids other control chars). Custom `Debug` prints only byte length so user keystrokes never
/// appear in logs.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[ts(type = "string")]
pub struct LiveViewInputText(#[schemars(length(min = 1, max = 10000))] String);

impl LiveViewInputText {
    pub fn new(text: impl Into<String>) -> Option<Self> {
        let value = text.into();
        let chars = value.chars().count();
        if chars == 0 || chars > LIVE_VIEW_INPUT_TEXT_MAX_CHARS {
            return None;
        }
        if value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return None;
        }
        Some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for LiveViewInputText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LiveViewInputText(<{} bytes>)", self.0.len())
    }
}

impl<'de> Deserialize<'de> for LiveViewInputText {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        Self::new(value).ok_or_else(|| serde::de::Error::custom("invalid live_view_input text"))
    }
}

fn validate_live_key<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    let chars = value.chars().count();
    if chars == 0 || chars > 64 || value.chars().any(char::is_control) {
        return Err(serde::de::Error::custom("invalid live_view_input key"));
    }
    Ok(value)
}

fn validate_live_code<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if value.chars().count() > 64 || value.chars().any(char::is_control) {
        return Err(serde::de::Error::custom("invalid live_view_input code"));
    }
    Ok(value)
}

fn validate_modifiers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let value = u8::deserialize(d)?;
    if value > 15 {
        return Err(serde::de::Error::custom("modifiers must be in 0..=15"));
    }
    Ok(value)
}

fn validate_coord<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    let value = i32::deserialize(d)?;
    if !(0..=16_384).contains(&value) {
        return Err(serde::de::Error::custom("coordinate must be in 0..=16384"));
    }
    Ok(value)
}

fn validate_wheel_delta<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    let value = i32::deserialize(d)?;
    if !(-32_768..=32_768).contains(&value) {
        return Err(serde::de::Error::custom(
            "wheel delta must be in -32768..=32768",
        ));
    }
    Ok(value)
}

fn validate_mouse_buttons<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let value = u8::deserialize(d)?;
    if value > 7 {
        return Err(serde::de::Error::custom(
            "mouse buttons bitmask must be <= 7",
        ));
    }
    Ok(value)
}

fn validate_click_count<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let value = u8::deserialize(d)?;
    if value > 10 {
        return Err(serde::de::Error::custom("clickCount must be <= 10"));
    }
    Ok(value)
}

fn validate_optional_key_code<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<u32>, D::Error> {
    let value = u32::deserialize(d)?;
    if value > 65_535 {
        return Err(serde::de::Error::custom("keyCode must be in 0..=65535"));
    }
    Ok(Some(value))
}

fn validate_optional_viewport_dim<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<u32>, D::Error> {
    let value = u32::deserialize(d)?;
    if !(1..=16_384).contains(&value) {
        return Err(serde::de::Error::custom(
            "viewport dimension must be in 1..=16384",
        ));
    }
    Ok(Some(value))
}

/// One paired-person interactive input event dispatched while holding an active live-view takeover
/// lease. Ported from GOAT 1 `PreviewStreamInput` (`serverBrowserStream.ts:88-129`) minus URL
/// navigation (Rule 6 keeps URL/title off phone browser live view).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum LiveViewInputEvent {
    #[serde(rename_all = "camelCase")]
    Mouse {
        action: LiveViewMouseAction,
        #[serde(deserialize_with = "validate_coord")]
        #[schemars(range(min = 0, max = 16384))]
        x: i32,
        #[serde(deserialize_with = "validate_coord")]
        #[schemars(range(min = 0, max = 16384))]
        y: i32,
        button: LiveViewMouseButton,
        #[serde(deserialize_with = "validate_mouse_buttons")]
        #[schemars(range(max = 7))]
        buttons: u8,
        #[serde(deserialize_with = "validate_click_count")]
        #[schemars(range(max = 10))]
        click_count: u8,
        #[serde(deserialize_with = "validate_modifiers")]
        #[schemars(range(max = 15))]
        modifiers: u8,
    },
    #[serde(rename_all = "camelCase")]
    Wheel {
        #[serde(deserialize_with = "validate_coord")]
        #[schemars(range(min = 0, max = 16384))]
        x: i32,
        #[serde(deserialize_with = "validate_coord")]
        #[schemars(range(min = 0, max = 16384))]
        y: i32,
        #[serde(deserialize_with = "validate_wheel_delta")]
        #[schemars(range(min = -32768, max = 32768))]
        delta_x: i32,
        #[serde(deserialize_with = "validate_wheel_delta")]
        #[schemars(range(min = -32768, max = 32768))]
        delta_y: i32,
        #[serde(deserialize_with = "validate_modifiers")]
        #[schemars(range(max = 15))]
        modifiers: u8,
    },
    #[serde(rename_all = "camelCase")]
    Key {
        action: LiveViewKeyAction,
        #[serde(deserialize_with = "validate_live_key")]
        #[schemars(length(min = 1, max = 64))]
        key: String,
        #[serde(deserialize_with = "validate_live_code")]
        #[schemars(length(max = 64))]
        code: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "validate_optional_key_code"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(max = 65535))]
        key_code: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "LiveViewInputText")]
        text: Option<LiveViewInputText>,
        #[serde(deserialize_with = "validate_modifiers")]
        #[schemars(range(max = 15))]
        modifiers: u8,
    },
    #[serde(rename_all = "camelCase")]
    Text { text: LiveViewInputText },
    /// Editable-element hit-test at CSS coordinates `(x, y)` so iOS/Android raise the soft keyboard
    /// only when tapping an editable field (GOAT 1 `ServerBrowserViewerInput.ts:10-25`).
    #[serde(rename_all = "camelCase")]
    Probe {
        #[serde(deserialize_with = "validate_coord")]
        #[schemars(range(min = 0, max = 16384))]
        x: i32,
        #[serde(deserialize_with = "validate_coord")]
        #[schemars(range(min = 0, max = 16384))]
        y: i32,
    },
    #[serde(rename_all = "camelCase")]
    History { direction: LiveViewHistoryDirection },
    #[serde(rename_all = "camelCase")]
    Reload {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        ignore_cache: Option<bool>,
    },
}

impl std::fmt::Debug for LiveViewInputEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mouse {
                action,
                x,
                y,
                button,
                buttons,
                click_count,
                modifiers,
            } => f
                .debug_struct("Mouse")
                .field("action", action)
                .field("x", x)
                .field("y", y)
                .field("button", button)
                .field("buttons", buttons)
                .field("click_count", click_count)
                .field("modifiers", modifiers)
                .finish(),
            Self::Wheel {
                x,
                y,
                delta_x,
                delta_y,
                modifiers,
            } => f
                .debug_struct("Wheel")
                .field("x", x)
                .field("y", y)
                .field("delta_x", delta_x)
                .field("delta_y", delta_y)
                .field("modifiers", modifiers)
                .finish(),
            Self::Key {
                action,
                text,
                modifiers,
                ..
            } => f
                .debug_struct("Key")
                .field("action", action)
                .field("key", &"<redacted>")
                .field("code", &"<redacted>")
                .field("text", text)
                .field("modifiers", modifiers)
                .finish(),
            Self::Text { text } => f.debug_struct("Text").field("text", text).finish(),
            Self::Probe { x, y } => f.debug_struct("Probe").field("x", x).field("y", y).finish(),
            Self::History { direction } => f
                .debug_struct("History")
                .field("direction", direction)
                .finish(),
            Self::Reload { ignore_cache } => f
                .debug_struct("Reload")
                .field("ignore_cache", ignore_cache)
                .finish(),
        }
    }
}

/// Authoritative live-view control state returned on take/release and pushed on external revocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveViewControlState {
    pub thread_id: ThreadId,
    pub surface: PreviewFrameSurface,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayTabId")]
    pub tab_id: Option<ScreenRelayTabId>,
    pub controller: LiveViewController,
    pub can_operate: bool,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub generation: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "validate_optional_viewport_dim"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 1, max = 16384))]
    pub viewport_width: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "validate_optional_viewport_dim"
    )]
    #[ts(optional)]
    #[schemars(with = "u32", range(min = 1, max = 16384))]
    pub viewport_height: Option<u32>,
}

/// Who holds a remote live-view control session on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewRemoteViewer {
    /// A paired phone.
    Phone,
    /// Another machine in the mesh.
    Machine,
}

/// One live-view surface on this machine that a remote viewer controls right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveViewRemoteSession {
    pub thread_id: ThreadId,
    pub surface: PreviewFrameSurface,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayTabId")]
    pub tab_id: Option<ScreenRelayTabId>,
    pub viewer: LiveViewRemoteViewer,
}

/// Remote viewers' live-view control on this machine (`live_view_remote_guard`,
/// `live_view_remote_changed`). `paused` refuses their input until resumed; it clears itself
/// when no remote session is left.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveViewRemoteState {
    pub sessions: Vec<LiveViewRemoteSession>,
    pub paused: bool,
}

/// What `live_view_remote_guard` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveViewRemoteGuardAction {
    /// Read the current state.
    Status,
    /// Refuse remote viewers' input and new takeovers until `resume`; their sessions stay.
    Pause,
    Resume,
    /// End every remote viewer's control session here; they keep watching.
    Cut,
}

/// Result of `live_view_input` (carries `editable` for `Probe` events).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiveViewInputAck {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub editable: Option<bool>,
}
