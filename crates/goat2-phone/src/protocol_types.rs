//! Core wire data types for the phone automation protocol: observations, element refs,
//! action effects, receipts, execution journals, live input events, and clipboard scoping.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::protocol::{LockStateReport, PhoneError, ScrollUntilVisibleOptions};

/// Maximum number of entries retained in a single [`ExecutionJournal`].
pub const MAX_JOURNAL_ENTRIES: usize = 128;

/// Maximum serialized byte budget of an [`ExecutionJournal`] (16 KiB).
pub const MAX_JOURNAL_BYTES: usize = 16 * 1024;

/// Maximum UTF-8 byte length accepted by `phone.clipboard` writes (64 KiB).
pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;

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

/// Requested `phone.clipboard` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardAction {
    Read,
    Write,
}

/// Explicit host capability scope governing `phone.clipboard` access (fail-closed default: `None`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardCapabilityScope {
    #[default]
    None,
    ReadOnly,
    WriteOnly,
    ReadWrite,
}

impl ClipboardCapabilityScope {
    /// Returns `true` when clipboard read operations are explicitly permitted.
    pub const fn allows_read(self) -> bool {
        matches!(self, Self::ReadOnly | Self::ReadWrite)
    }

    /// Returns `true` when clipboard write operations are explicitly permitted.
    pub const fn allows_write(self) -> bool {
        matches!(self, Self::WriteOnly | Self::ReadWrite)
    }

    /// Returns `true` when `action` is permitted by this scope.
    pub const fn allows(self, action: ClipboardAction) -> bool {
        match action {
            ClipboardAction::Read => self.allows_read(),
            ClipboardAction::Write => self.allows_write(),
        }
    }

    /// Intersects two scopes so a caller-supplied scope can only narrow, never escalate, host scope.
    pub const fn intersect(self, other: Self) -> Self {
        match (
            self.allows_read() && other.allows_read(),
            self.allows_write() && other.allows_write(),
        ) {
            (true, true) => Self::ReadWrite,
            (true, false) => Self::ReadOnly,
            (false, true) => Self::WriteOnly,
            (false, false) => Self::None,
        }
    }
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
    pub keyboard_summary: Option<crate::protocol::KeyboardSummary>,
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

impl LiveInputEvent {
    /// Whether the event takes a finger away. That is never held back.
    pub(crate) const fn lifts_touch(&self) -> bool {
        matches!(self, Self::TouchEnd { .. } | Self::TouchCancel { .. })
    }
}

pub(crate) fn is_default_swipe_motion(motion: &SwipeMotion) -> bool {
    *motion == SwipeMotion::Flick
}

pub(crate) fn is_default_digitizer_edge(edge: &DigitizerEdge) -> bool {
    *edge == DigitizerEdge::None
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

// Keep unused-import lints clean while ScrollUntilVisibleOptions is referenced via protocol.
#[allow(dead_code)] // -- trait-bound re-export anchor for protocol submodule symmetry
type _ScrollOptionsAnchor = ScrollUntilVisibleOptions;
