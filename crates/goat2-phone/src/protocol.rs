//! Pure serde wire protocol types and driver trait matching the standalone `agent-iphone`
//! UDS JSON-RPC / WebSocket contract with zero private Rust dependencies.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[path = "protocol_driver.rs"]
mod driver;
#[path = "protocol_scroll.rs"]
mod scroll;

pub use driver::{
    CommandTarget, DeviceCapabilities, DeviceDescriptor, DriverCommand, LockStateReport,
    PhoneDriver, PhoneError, PolicyContext, PolicyDecision, PolicyGuard, SecretAccessScope,
    SecretAliasMeta, SecretHandle, SecretProvider, SecretValue,
};
pub use scroll::{
    DEFAULT_SCROLL_MAX_SWIPES, DEFAULT_SCROLL_MIN_VISIBLE_RATIO, DEFAULT_SCROLL_SPINNER_GRACE_MS,
    DEFAULT_SCROLL_STEP_RATIO, ForegroundProbe, KeyboardSummary, MAX_SCROLL_SWIPES,
    ScrollDirection, ScrollMovement, ScrollUntilVisibleOptions,
};

/// Maximum number of entries retained in a single [`ExecutionJournal`].
pub const MAX_JOURNAL_ENTRIES: usize = 128;

/// Maximum serialized byte budget of an [`ExecutionJournal`] (16 KiB).
pub const MAX_JOURNAL_BYTES: usize = 16 * 1024;

/// Target device platform category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    PhysicalIos,
    IosSimulator,
    PhysicalAndroid,
    AndroidEmulator,
    Mock,
}

/// Device screen orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Portrait,
    LandscapeRight,
    PortraitUpsideDown,
    LandscapeLeft,
}

/// Monotonic per-session observation identifier bound to every [`ElementRef`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SnapshotId(pub String);

impl SnapshotId {
    /// Creates a new non-empty [`SnapshotId`].
    pub fn new(id: impl Into<String>) -> Result<Self, PhoneError> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(PhoneError::InvalidArgument(
                "snapshot_id must not be empty".to_owned(),
            ));
        }
        Ok(Self(id))
    }

    /// Returns the raw snapshot identifier string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Opaque element reference bound strictly to a specific [`SnapshotId`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementRef {
    pub snapshot_id: SnapshotId,
    pub ref_id: String,
}

impl ElementRef {
    /// Constructs a validated `@eN` handle bound to `snapshot_id`.
    pub fn new(snapshot_id: SnapshotId, ref_id: impl Into<String>) -> Result<Self, PhoneError> {
        let ref_id = ref_id.into();
        let valid = ref_id
            .strip_prefix("@e")
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        if !valid {
            return Err(PhoneError::InvalidArgument(
                "invalid element ref: expected '@e<digits>'".to_owned(),
            ));
        }
        Ok(Self {
            snapshot_id,
            ref_id,
        })
    }

    /// Verifies that this reference belongs to `current_snapshot`.
    pub fn verify_snapshot(&self, current_snapshot: &SnapshotId) -> Result<(), PhoneError> {
        if &self.snapshot_id != current_snapshot {
            return Err(PhoneError::StaleSnapshot {
                expected: current_snapshot.as_str().to_owned(),
                got: self.snapshot_id.as_str().to_owned(),
            });
        }
        Ok(())
    }
}

/// Normalized or pixel-space rectangle for UI elements and OCR detections.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl BoundingBox {
    /// Returns the non-negative area of this bounding box.
    pub fn area(&self) -> f64 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    /// Returns the center coordinate `(cx, cy)`.
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// Structured UI element returned from accessibility or OCR perception.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedElement {
    pub element_ref: ElementRef,
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    pub bounds: BoundingBox,
    pub enabled: bool,
    pub is_secure: bool,
}

/// Observation snapshot returned by a driver or sidecar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub device_id: String,
    pub snapshot_id: SnapshotId,
    pub platform: Platform,
    pub orientation: Orientation,
    pub foreground_bundle: Option<String>,
    pub locked: Option<bool>,
    #[serde(default)]
    pub secure_screen_detected: bool,
    #[serde(default)]
    pub has_password_field: bool,
    #[serde(default)]
    pub masked_regions: Vec<BoundingBox>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport_height: Option<f64>,
    #[serde(
        default,
        alias = "keyboard_summary",
        skip_serializing_if = "Option::is_none"
    )]
    pub keyboard_summary: Option<KeyboardSummary>,
    pub elements: Vec<ObservedElement>,
}

impl Observation {
    /// Clears the `value` of every `is_secure` element (password and passcode fields), so a
    /// typed secret never leaves the device boundary through an observation.
    pub fn redact_secure_values(&mut self) {
        for el in self.elements.iter_mut().filter(|el| el.is_secure) {
            el.value = None;
        }
    }
}

/// Clears `value` on every `isSecure` element of an observation-shaped JSON `detail`
/// (`{"elements": [...]}`), the wire form the sidecar and the in-process engine both return.
/// Elements without a boolean `isSecure` are left alone; a non-array `elements` is replaced by an
/// empty array and marked `elementsMalformed: true`, so a reader can tell it from a screen that
/// really shows nothing (a wait never treats it as proof that text is gone).
pub fn redact_secure_element_values(detail: &mut serde_json::Value) {
    let Some(obj) = detail.as_object_mut() else {
        return;
    };
    match obj.get_mut("elements") {
        Some(serde_json::Value::Array(items)) => {
            for item in items.iter_mut() {
                let secure = item
                    .get("isSecure")
                    .or_else(|| item.get("is_secure"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if secure && let Some(el) = item.as_object_mut() {
                    el.insert("value".to_owned(), serde_json::Value::Null);
                }
            }
        }
        Some(_) => {
            obj.insert("elements".to_owned(), serde_json::Value::Array(Vec::new()));
            obj.insert(
                "elementsMalformed".to_owned(),
                serde_json::Value::Bool(true),
            );
        }
        None => {}
    }
}

/// Optional raw pixel buffer and/or PNG screenshot captured alongside an observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservationMedia {
    pub width: u32,
    pub height: u32,
    pub raw_pixels: Option<Vec<u8>>,
    pub raw_is_rgba: bool,
    pub screenshot_png: Option<Vec<u8>>,
    pub scale_factor_x100: u32,
}

/// Combined observation, lock-state, and optional PNG screenshot capture.
#[derive(Debug, Clone, PartialEq)]
pub struct ObserveCapture {
    pub observation: Observation,
    pub lock_state: LockStateReport,
    pub screenshot_png: Option<Vec<u8>>,
}

/// 3-state honesty contract for every device action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionEffect {
    Done,
    NotSent,
    Unknown,
}

impl ActionEffect {
    /// Returns `true` when this effect taints the session and blocks subsequent mutations.
    pub const fn is_tainting(self) -> bool {
        matches!(self, Self::Unknown)
    }

    /// Returns `true` if wire transmission started (or completed).
    pub const fn effect_started(self) -> bool {
        !matches!(self, Self::NotSent)
    }
}

/// Step-level receipt recorded inside an [`ExecutionJournal`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionReceipt {
    pub step_index: u32,
    pub call_id: u64,
    pub method: String,
    pub effect: ActionEffect,
    pub effect_started: bool,
    pub possible_commit: bool,
    pub control_epoch: u64,
    pub before_snapshot_id: Option<SnapshotId>,
    pub after_snapshot_id: Option<SnapshotId>,
    pub elapsed_ms: u64,
    pub error_code: Option<String>,
    pub redacted_summary: Option<String>,
}

/// Bounded append-only execution journal for non-atomic UI automation steps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionJournal {
    entries: Vec<ActionReceipt>,
    truncated: bool,
    serialized_bytes: usize,
}

impl ExecutionJournal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, receipt: ActionReceipt) -> bool {
        let entry_size = serde_json::to_vec(&receipt).map(|v| v.len()).unwrap_or(0);
        if self.entries.len() >= MAX_JOURNAL_ENTRIES
            || self.serialized_bytes.saturating_add(entry_size) > MAX_JOURNAL_BYTES
        {
            self.truncated = true;
            return false;
        }
        self.serialized_bytes = self.serialized_bytes.saturating_add(entry_size);
        self.entries.push(receipt);
        true
    }

    pub fn entries(&self) -> &[ActionReceipt] {
        &self.entries
    }

    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    pub fn has_unknown_effect(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.effect == ActionEffect::Unknown)
    }

    pub fn completed_steps(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.effect == ActionEffect::Done)
            .count()
    }
}

/// Secret fill input strategy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillSecretMode {
    #[default]
    Keypad,
    AxPress,
    Text,
}

/// Edge origin hint for system edge gestures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigitizerEdge {
    #[default]
    None,
    Top,
    Left,
    Bottom,
    Right,
}

/// Kinematics profile for host-paced swipe gestures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwipeMotion {
    #[default]
    Flick,
    Place,
}

/// Low-latency interactive input event delivered over UDS / loopback WebSocket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum LiveInputEvent {
    TouchBegin {
        #[serde(default, rename = "contactId", alias = "contact_id")]
        contact_id: u8,
        x: f64,
        y: f64,
        #[serde(default)]
        edge: DigitizerEdge,
    },
    TouchMove {
        #[serde(default, rename = "contactId", alias = "contact_id")]
        contact_id: u8,
        x: f64,
        y: f64,
    },
    TouchEnd {
        #[serde(default, rename = "contactId", alias = "contact_id")]
        contact_id: u8,
        x: f64,
        y: f64,
    },
    TouchCancel {
        #[serde(default, rename = "contactId", alias = "contact_id")]
        contact_id: u8,
    },
    Button {
        button: String,
    },
    Text {
        text: String,
    },
}

fn default_swipe_duration_ms() -> u64 {
    250
}

pub(crate) fn is_default_swipe_motion(motion: &SwipeMotion) -> bool {
    *motion == SwipeMotion::Flick
}

pub(crate) fn is_default_digitizer_edge(edge: &DigitizerEdge) -> bool {
    *edge == DigitizerEdge::None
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
        matches!(
            self,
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
        )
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

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
