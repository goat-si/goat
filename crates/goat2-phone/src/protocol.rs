//! Pure serde wire protocol types and driver trait matching the standalone `agent-iphone`
//! UDS JSON-RPC / WebSocket contract with zero private Rust dependencies.

use serde::{Deserialize, Serialize};

#[path = "protocol_driver.rs"]
mod driver;
#[path = "protocol_scroll.rs"]
mod scroll;
#[path = "protocol_types.rs"]
mod types;

pub use driver::{
    CommandTarget, DeviceCapabilities, DeviceDescriptor, DriverCommand, LockStateReport,
    PhoneDriver, PhoneError, PolicyContext, PolicyDecision, PolicyGuard, SecretAccessScope,
    SecretAliasMeta, SecretHandle, SecretProvider, SecretValue,
};
pub use scroll::{
    DEFAULT_SCROLL_MAX_SWIPES, DEFAULT_SCROLL_MIN_VISIBLE_RATIO, DEFAULT_SCROLL_SPINNER_GRACE_MS,
    DEFAULT_SCROLL_STEP_RATIO, ForegroundProbe, KEYBOARD_OCCLUDES_TARGET_CODE, KeyboardSummary,
    MAX_SCROLL_SWIPES, ScrollDirection, ScrollMovement, ScrollUntilVisibleOptions,
};
pub use types::{
    ActionEffect, ActionReceipt, BoundingBox, ClipboardAction, ClipboardCapabilityScope,
    DigitizerEdge, ElementRef, ExecutionJournal, FillSecretMode, LiveInputEvent,
    MAX_CLIPBOARD_BYTES, Observation, ObservationMedia, ObserveCapture, ObservedElement,
    Orientation, Platform, SnapshotId, SwipeMotion, redact_secure_element_values,
};
pub(crate) use types::{is_default_digitizer_edge, is_default_swipe_motion, sha256_hex};

fn default_swipe_duration_ms() -> u64 {
    250
}

fn default_wait_timeout_ms() -> u64 {
    5_000
}

fn default_stable_ms() -> u64 {
    250
}

fn default_stop_on_failure() -> bool {
    true
}

/// Unified Command IR shared between GOAT 2 and the standalone `agent-iphone` sidecar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PhoneCommand {
    Observe,
    Tap {
        #[serde(rename = "refId", alias = "ref_id", alias = "ref")]
        ref_id: String,
        #[serde(default, rename = "snapshotId", alias = "snapshot_id")]
        #[serde(skip_serializing_if = "Option::is_none")]
        snapshot_id: Option<SnapshotId>,
    },
    Swipe {
        #[serde(rename = "startX", alias = "start_x")]
        start_x: i32,
        #[serde(rename = "startY", alias = "start_y")]
        start_y: i32,
        #[serde(rename = "endX", alias = "end_x")]
        end_x: i32,
        #[serde(rename = "endY", alias = "end_y")]
        end_y: i32,
        #[serde(
            default = "default_swipe_duration_ms",
            rename = "durationMs",
            alias = "duration_ms"
        )]
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "is_default_swipe_motion")]
        motion: SwipeMotion,
        #[serde(default, skip_serializing_if = "is_default_digitizer_edge")]
        edge: DigitizerEdge,
    },
    /// First-class 2-finger pinch gesture (`scale > 1.0` zooms in, `0 < scale < 1.0` zooms out).
    Pinch {
        #[serde(rename = "centerX", alias = "center_x")]
        center_x: f64,
        #[serde(rename = "centerY", alias = "center_y")]
        center_y: f64,
        scale: f64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "spanPt",
            alias = "span_pt"
        )]
        span_pt: Option<f64>,
        #[serde(
            default = "default_swipe_duration_ms",
            rename = "durationMs",
            alias = "duration_ms"
        )]
        duration_ms: u64,
    },
    /// First-class 2-finger rotation gesture (`angle_radians` clockwise in screen space).
    Rotate {
        #[serde(rename = "centerX", alias = "center_x")]
        center_x: f64,
        #[serde(rename = "centerY", alias = "center_y")]
        center_y: f64,
        #[serde(rename = "angleRadians", alias = "angle_radians", alias = "radians")]
        angle_radians: f64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "radiusPt",
            alias = "radius_pt"
        )]
        radius_pt: Option<f64>,
        #[serde(
            default = "default_swipe_duration_ms",
            rename = "durationMs",
            alias = "duration_ms"
        )]
        duration_ms: u64,
    },
    /// Bounded multi-step scroll search until the target becomes visible.
    ScrollUntilVisible {
        #[serde(flatten)]
        options: ScrollUntilVisibleOptions,
    },
    Fill {
        #[serde(rename = "refId", alias = "ref_id", alias = "ref")]
        ref_id: String,
        text: String,
        #[serde(default, rename = "snapshotId", alias = "snapshot_id")]
        #[serde(skip_serializing_if = "Option::is_none")]
        snapshot_id: Option<SnapshotId>,
    },
    FillSecret {
        handle: SecretHandle,
        #[serde(default)]
        mode: FillSecretMode,
        #[serde(default, rename = "snapshotId", alias = "snapshot_id")]
        #[serde(skip_serializing_if = "Option::is_none")]
        snapshot_id: Option<SnapshotId>,
        #[serde(default, rename = "refId", alias = "ref_id", alias = "ref")]
        #[serde(skip_serializing_if = "Option::is_none")]
        ref_id: Option<String>,
    },
    PressKey {
        key: String,
    },
    Button {
        button: String,
    },
    OpenApp {
        #[serde(rename = "bundleId", alias = "bundle_id")]
        bundle_id: String,
    },
    /// Opens a strictly validated URL on the device (`https:`/`http:` or vetted safe schemes).
    OpenUrl {
        url: String,
        #[serde(
            default,
            rename = "targetBundleId",
            alias = "target_bundle_id",
            skip_serializing_if = "Option::is_none"
        )]
        target_bundle_id: Option<String>,
    },
    /// Capability-scoped device clipboard read or write (fail-closed on locked, curtained, or
    /// protected/sensitive foreground apps).
    Clipboard {
        action: ClipboardAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<ClipboardCapabilityScope>,
    },
    WaitFor {
        text: String,
        #[serde(
            default = "default_wait_timeout_ms",
            rename = "timeoutMs",
            alias = "timeout_ms"
        )]
        timeout_ms: u64,
    },
    WaitStable {
        #[serde(
            default = "default_stable_ms",
            rename = "stableMs",
            alias = "stable_ms"
        )]
        stable_ms: u64,
        #[serde(
            default = "default_wait_timeout_ms",
            rename = "timeoutMs",
            alias = "timeout_ms"
        )]
        timeout_ms: u64,
        #[serde(
            default,
            skip_serializing_if = "crate::wait::WaitStableIgnore::is_empty"
        )]
        ignore: crate::wait::WaitStableIgnore,
    },
    WaitGone {
        text: String,
        #[serde(
            default = "default_wait_timeout_ms",
            rename = "timeoutMs",
            alias = "timeout_ms"
        )]
        timeout_ms: u64,
    },
    WaitAuth {
        reason: String,
        #[serde(
            default = "default_wait_timeout_ms",
            rename = "timeoutMs",
            alias = "timeout_ms"
        )]
        timeout_ms: u64,
    },
    ReleaseHid,
}

impl PhoneCommand {
    /// Returns `true` if this command mutates device state.
    pub const fn is_mutating(&self) -> bool {
        match self {
            Self::Tap { .. }
            | Self::Swipe { .. }
            | Self::Pinch { .. }
            | Self::Rotate { .. }
            | Self::ScrollUntilVisible { .. }
            | Self::Fill { .. }
            | Self::FillSecret { .. }
            | Self::PressKey { .. }
            | Self::Button { .. }
            | Self::OpenApp { .. }
            | Self::OpenUrl { .. } => true,
            Self::Clipboard { action, .. } => matches!(action, ClipboardAction::Write),
            Self::Observe
            | Self::WaitFor { .. }
            | Self::WaitStable { .. }
            | Self::WaitGone { .. }
            | Self::WaitAuth { .. }
            | Self::ReleaseHid => false,
        }
    }

    /// Returns the canonical method name for receipts, journals, and policy checks.
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Observe => "phone.observe",
            Self::Tap { .. } => "phone.tap",
            Self::Swipe { .. } => "phone.swipe",
            Self::Pinch { .. } => "phone.pinch",
            Self::Rotate { .. } => "phone.rotate",
            Self::ScrollUntilVisible { .. } => "phone.scrollUntilVisible",
            Self::Fill { .. } => "phone.fill",
            Self::FillSecret { .. } => "phone.fillSecret",
            Self::PressKey { .. } => "phone.pressKey",
            Self::Button { .. } => "phone.button",
            Self::OpenApp { .. } => "phone.openApp",
            Self::OpenUrl { .. } => "phone.openUrl",
            Self::Clipboard { .. } => "phone.clipboard",
            Self::WaitFor { .. } => "phone.waitFor",
            Self::WaitStable { .. } => "phone.waitStable",
            Self::WaitGone { .. } => "phone.waitGone",
            Self::WaitAuth { .. } => "phone.waitAuth",
            Self::ReleaseHid => "phone.releaseHid",
        }
    }
}

/// Ordered sequence of [`PhoneCommand`] steps executed as a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchActionRequest {
    pub steps: Vec<PhoneCommand>,
    #[serde(default = "default_stop_on_failure", alias = "stop_on_failure")]
    pub stop_on_failure: bool,
}

impl BatchActionRequest {
    /// Creates a batch request with `stop_on_failure = true` (fail-fast default).
    pub fn new(steps: Vec<PhoneCommand>) -> Self {
        Self {
            steps,
            stop_on_failure: true,
        }
    }
}

/// Honest 3-state verdict returned for every executed [`PhoneCommand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandVerdict {
    Confirmed,
    Refused,
    Unverifiable,
}

/// Structured single-command execution receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandReceipt {
    pub verdict: CommandVerdict,
    pub effect: ActionEffect,
    pub snapshot_id: Option<SnapshotId>,
    pub error_code: Option<String>,
    pub nothing_sent: bool,
    pub detail: serde_json::Value,
}

/// Structured multi-step batch execution receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchActionReceipt {
    pub completed_steps: usize,
    pub total_steps: usize,
    pub halted: bool,
    pub final_verdict: CommandVerdict,
    pub receipts: Vec<CommandReceipt>,
}
