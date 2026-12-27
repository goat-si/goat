//! `screen_run` cell results and browser engine choice (Part 3, lane P3-S).
//!
//! Source: GOAT v1 `packages/contracts/src/screenCode.ts:391-445,495-527` @ 916b5ccc1b2
//! (`ScreenRunError`, `ScreenSurfaceAvailability`, `ScreenRunResult`). This first cut carries the
//! fields the timeline row and the agent need; v1's receipts journal, images and window lists are
//! added by P3-S as optional fields. Engine choice, attempts and diagnosis are new in GOAT 2 (PRD
//! `part3/engines.md`, contract row).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::RunId;

crate::open_enum! {
    /// v1 `ScreenRunResult.status`.
    pub enum ScreenRunStatus {
    Completed => "completed",
    Failed => "failed",
    Stopped => "stopped",
    Deadline => "deadline",
    ResourceExhausted => "resource_exhausted",
    }
}

crate::open_enum! {
    /// v1 `ScreenSurfaceAvailability.kind`.
    pub enum ScreenSurfaceKind {
    App => "app",
    Tab => "tab",
    }
}

crate::open_enum! {
    /// v1 `ScreenSurfaceAvailability.reason`.
    pub enum ScreenSurfaceUnavailableReason {
    NoLease => "no_lease",
    Paused => "paused",
    Private => "private",
    HelperUnavailable => "helper_unavailable",
    NoHost => "no_host",
    BrowserNotInstalled => "browser_not_installed",
    }
}

/// v1 `ScreenSurfaceAvailability`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenSurfaceAvailability {
    pub kind: ScreenSurfaceKind,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<ScreenSurfaceUnavailableReason>,
}

crate::open_enum! {
    /// v1 `ScreenRunError.code`.
    pub enum ScreenRunErrorCode {
    InvalidArgument => "invalid_argument",
    Unsupported => "unsupported",
    Unavailable => "unavailable",
    TargetMissing => "target_missing",
    TargetAmbiguous => "target_ambiguous",
    StaleReference => "stale_reference",
    PermissionDenied => "permission_denied",
    UserInteracting => "user_interacting",
    ScreenLocked => "screen_locked",
    BlockedUrl => "blocked_url",
    BrowserSurfaceRequired => "browser_surface_required",
    StoppedByPerson => "stopped_by_person",
    UserIntervened => "user_intervened",
    Stopped => "stopped",
    Deadline => "deadline",
    ResourceExhausted => "resource_exhausted",
    RuntimeUnavailable => "runtime_unavailable",
    DownstreamFailure => "downstream_failure",
    UnknownOutcome => "unknown_outcome",
    SourceLimit => "source_limit",
    WallLimit => "wall_limit",
    CallLimit => "call_limit",
    PendingLimit => "pending_limit",
    OutputLimit => "output_limit",
    TextLimit => "text_limit",
    TreeLimit => "tree_limit",
    ImageLimit => "image_limit",
    LiveChildrenLimit => "live_children_limit",
    StaleRun => "stale_run",
    StaleTarget => "stale_target",
    Paused => "paused",
    Private => "private",
    CleanupFailed => "cleanup_failed",
    ContextReset => "context_reset",
    /// An earlier call in the same cell failed, so this one was never dispatched.
    NotRun => "not_run",
    /// Another cell kept the desktop, browser or phone, or every cell slot, for the whole bounded wait.
    ScreenBusy => "screen_busy",
    }
}

/// v1 `ScreenRunError` (subset). `nextStep` tells the agent what to do next; a surface that is
/// not ready answers with it instead of being hidden (PRD `part3/engines.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenRunError {
    pub code: ScreenRunErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    /// Some input of this call may have reached the target.
    pub effect_started: bool,
    pub next_step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub call_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cell_id: Option<String>,
}

crate::open_enum! {
    /// GOAT 2: the browser engine a tab runs in. Order of choice: chrome/aside/ego, builtin;
    /// localhost pages use builtin first (PRD `part3/engines.md`, `part6/chrome-extension-bridge.md`).
    pub enum BrowserEngine => BrowserEngineKnown {
    Aside => "aside",
    Ego => "ego",
    /// The person's signed-in Chrome/Chromium browser connected through the MV3 extension bridge.
    Chrome => "chrome",
    /// GOAT's own browser ("in GOAT browser").
    Builtin => "builtin",
    }
}

crate::open_enum! {
    /// GOAT 2: which browser served a GOAT browser tab.
    pub enum EngineBackend {
    /// The desktop app's own Browser tab, which the person sees.
    Desktop => "desktop",
    /// The headless browser of the host.
    Headless => "headless",
    }
}

/// GOAT 2: one engine tried while choosing, with why it was not used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineAttempt {
    pub engine: BrowserEngine,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// Most attempts one [EngineChoice] records (aside, ego, builtin, plus headroom), checked on write.
pub const SCREEN_ENGINE_MAX_ATTEMPTS: usize = 8;

/// Longest reason (the choice's or an attempt's) a screen cell row stores, in characters.
pub const SCREEN_ENGINE_MAX_REASON_CHARS: usize = 512;

/// Whether an engine reason may be stored on a screen cell row: short and never URL-shaped (the
/// row is privacy-narrow: no page address).
pub fn is_storable_engine_reason(reason: &str) -> bool {
    reason.chars().count() <= SCREEN_ENGINE_MAX_REASON_CHARS && !reason.contains("://")
}

/// GOAT 2: the engine picked for a cell and every attempt before it. Shown on the control pill
/// and the work row; the host never switches engines without recording it here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineChoice {
    /// The machine the engine runs on.
    pub device: String,
    pub engine: BrowserEngine,
    /// Which browser served it, for the `builtin` engine. Absent for other engines and on older rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub backend: Option<EngineBackend>,
    pub reason: String,
    pub attempts: Vec<EngineAttempt>,
}

crate::open_enum! {
    /// GOAT 2: per-device engine readiness, checked the first time a device uses a browser.
    pub enum EngineDiagnosisState {
    Ready => "ready",
    NotInstalled => "not_installed",
    NotRunning => "not_running",
    NotSignedIn => "not_signed_in",
    Busy => "busy",
    /// Chrome Native Messaging host is installed, but no MV3 extension profile is currently connected.
    ExtensionNotConnected => "extension_not_connected",
    /// Multiple Chrome profiles are connected and no default or explicit `profile` was provided.
    ProfileSelectionRequired => "profile_selection_required",
    /// Chrome extension and host bridge protocol major versions do not match.
    VersionMismatch => "version_mismatch",
    }
}

/// GOAT 2: one engine's readiness on one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EngineDiagnosis {
    pub device: String,
    pub engine: BrowserEngine,
    pub state: EngineDiagnosisState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_step: Option<String>,
    /// When the check ran (ISO 8601).
    pub checked_at: String,
}

crate::open_enum! {
    /// Parts of a screen cell result that were truncated or reset.
    pub enum ScreenRunTruncation {
    Value => "value",
    Console => "console",
    ContextReset => "context_reset",
    }
}

/// v1 `ScreenRunResult` (subset) plus the GOAT 2 engine choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenRunResult {
    pub run_id: RunId,
    pub turn_id: String,
    pub cell_id: String,
    pub status: ScreenRunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<ScreenRunError>,
    /// The cell's return value. Absent when the cell returned nothing; an explicit `null` stays.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_value",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub value: Option<serde_json::Value>,
    pub console: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ScreenRunTruncation>")]
    pub truncated: Option<Vec<ScreenRunTruncation>>,
    pub availability: Vec<ScreenSurfaceAvailability>,
    /// Set when the cell used a browser tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub engine: Option<EngineChoice>,
    /// The cell API version (v1 `SCREEN_TARGET_CONTRACT_VERSION`), so a stale copy is noticed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub contract_version: Option<String>,
}

crate::open_enum! {
    /// What a recorded `screen_run` cell did, from a fixed vocabulary (no free-form title, so no
    /// typed value, URL or window title reaches the log). `mixed`: more than one of the others.
    pub enum ScreenCellActionKind {
    Open => "open",
    Observe => "observe",
    Input => "input",
    Launch => "launch",
    Mixed => "mixed",
    }
}

crate::open_enum! {
    /// Image type of a stored screen-cell thumbnail.
    pub enum ScreenCellImageMime {
    Png => "image/png",
    Jpeg => "image/jpeg",
    }
}

/// Most thumbnails one screen-cell item keeps in the log.
pub const SCREEN_CELL_MAX_IMAGES: usize = 4;
/// Longest stored image attachment id.
pub const SCREEN_CELL_ATTACHMENT_ID_MAX: usize = 128;

/// A thumbnail of a screen cell, kept in the thread's attachment store (redacted before storage,
/// never captured while secure input is focused); `attachmentId` is the id
/// `create_asset_url {threadId, attachmentId}` takes. No bytes in the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCellImageRef {
    /// 1 to 128 characters of `[A-Za-z0-9._-]`.
    #[serde(
        deserialize_with = "attachment_id",
        serialize_with = "write_attachment_id"
    )]
    #[schemars(length(min = 1, max = 128), regex(pattern = r"^[A-Za-z0-9._-]+$"))]
    pub attachment_id: String,
    pub mime_type: ScreenCellImageMime,
    #[ts(as = "u32")]
    pub width: std::num::NonZeroU32,
    #[ts(as = "u32")]
    pub height: std::num::NonZeroU32,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub byte_len: u64,
}

/// The attachment-id rule, checked on read and on write.
pub fn is_valid_screen_cell_attachment_id(value: &str) -> bool {
    (1..=SCREEN_CELL_ATTACHMENT_ID_MAX).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

const ATTACHMENT_ID_RULE: &str = "attachmentId must be 1 to 128 characters of [A-Za-z0-9._-]";

fn attachment_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if is_valid_screen_cell_attachment_id(&value) {
        Ok(value)
    } else {
        Err(serde::de::Error::custom(ATTACHMENT_ID_RULE))
    }
}

fn write_attachment_id<S: serde::Serializer>(value: &str, s: S) -> Result<S::Ok, S::Error> {
    if !is_valid_screen_cell_attachment_id(value) {
        return Err(serde::ser::Error::custom(ATTACHMENT_ID_RULE));
    }
    s.serialize_str(value)
}

/// At most [SCREEN_CELL_MAX_IMAGES] images, checked on write.
pub(crate) fn write_screen_cell_images<S: serde::Serializer>(
    images: &[ScreenCellImageRef],
    s: S,
) -> Result<S::Ok, S::Error> {
    if images.len() > SCREEN_CELL_MAX_IMAGES {
        return Err(serde::ser::Error::custom(
            "a screen cell keeps at most 4 images",
        ));
    }
    serde::Serialize::serialize(images, s)
}

/// At most [SCREEN_CELL_MAX_IMAGES] images.
pub(crate) fn screen_cell_images<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<ScreenCellImageRef>, D::Error> {
    let images = Vec::<ScreenCellImageRef>::deserialize(d)?;
    if images.len() > SCREEN_CELL_MAX_IMAGES {
        return Err(serde::de::Error::custom(
            "a screen cell keeps at most 4 images",
        ));
    }
    Ok(images)
}

crate::open_enum! {
    /// Semantic action cue rendered beside a cross-OS host cursor frame.
    pub enum HostCursorCue {
    Idle => "idle",
    Look => "look",
    Click => "click",
    Type => "type",
    Scroll => "scroll",
    Drag => "drag",
    Wait => "wait",
    }
}

crate::open_enum! {
    /// Visual emphasis tone for a cross-OS host cursor frame.
    pub enum HostCursorTone {
    Accent => "accent",
    NeedsYou => "needs_you",
    Muted => "muted",
    }
}

/// Logical screen rectangle highlighting the active target control or window for a
/// cross-OS [HostCursorFrame].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostCursorTargetBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl HostCursorTargetBounds {
    /// True when every coordinate is finite and both width and height are strictly positive.
    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.0
            && self.height > 0.0
    }
}

/// Cross-OS monotonic host-driven cursor frame wire contract with optional display metadata
/// (`label`, `cue`, `target_bounds`, `tone`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostCursorFrame {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub epoch: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub generation: u64,
    pub key: String,
    pub x: f64,
    pub y: f64,
    pub visible: bool,
    pub pressed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cue: Option<HostCursorCue>,
    #[serde(
        default,
        alias = "target_bounds",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    pub target_bounds: Option<HostCursorTargetBounds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tone: Option<HostCursorTone>,
}

impl HostCursorFrame {
    /// True when the key is non-empty, coordinates are finite, and any optional target bounds
    /// are finite with positive dimensions.
    pub fn is_valid(&self) -> bool {
        !self.key.trim().is_empty()
            && self.x.is_finite()
            && self.y.is_finite()
            && self
                .target_bounds
                .as_ref()
                .is_none_or(HostCursorTargetBounds::is_valid)
    }
}

#[cfg(test)]
mod host_cursor_frame_tests {
    use super::*;

    #[test]
    fn host_cursor_frame_omits_optional_metadata_and_roundtrips_when_present() {
        let minimal = HostCursorFrame {
            epoch: 1,
            generation: 2,
            key: "t1:win:7".into(),
            x: 120.0,
            y: 240.0,
            visible: true,
            pressed: false,
            label: None,
            cue: None,
            target_bounds: None,
            tone: None,
        };
        assert!(minimal.is_valid());
        let json = serde_json::to_value(&minimal).unwrap();
        assert!(json.get("label").is_none());
        assert!(json.get("cue").is_none());
        assert!(json.get("targetBounds").is_none());
        assert!(json.get("tone").is_none());
        let decoded: HostCursorFrame = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, minimal);

        let rich = HostCursorFrame {
            label: Some("GOAT".into()),
            cue: Some(HostCursorCue::Click),
            target_bounds: Some(HostCursorTargetBounds {
                x: 100.0,
                y: 200.0,
                width: 80.0,
                height: 32.0,
            }),
            tone: Some(HostCursorTone::Accent),
            ..minimal
        };
        assert!(rich.is_valid());
        let rich_json = serde_json::to_value(&rich).unwrap();
        assert_eq!(rich_json["label"], "GOAT");
        assert_eq!(rich_json["cue"], "click");
        assert_eq!(rich_json["targetBounds"]["width"], 80.0);
        assert_eq!(rich_json["tone"], "accent");
        let rich_decoded: HostCursorFrame = serde_json::from_value(rich_json).unwrap();
        assert_eq!(rich_decoded, rich);

        let bad_bounds = HostCursorFrame {
            target_bounds: Some(HostCursorTargetBounds {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 10.0,
            }),
            ..rich
        };
        assert!(!bad_bounds.is_valid());
    }
}
