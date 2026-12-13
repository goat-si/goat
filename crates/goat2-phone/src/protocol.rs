//! Pure serde wire protocol types and driver trait matching the standalone `agent-iphone`
//! UDS JSON-RPC / WebSocket contract with zero private Rust dependencies.

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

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

fn is_default_swipe_motion(motion: &SwipeMotion) -> bool {
    *motion == SwipeMotion::Flick
}

fn is_default_digitizer_edge(edge: &DigitizerEdge) -> bool {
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Platform-agnostic device commands dispatched through [`PhoneDriver::send_command`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DriverCommand {
    Tap {
        target: ElementRef,
    },
    Swipe {
        start_x: i32,
        start_y: i32,
        end_x: i32,
        end_y: i32,
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "is_default_swipe_motion")]
        motion: SwipeMotion,
        #[serde(default, skip_serializing_if = "is_default_digitizer_edge")]
        edge: DigitizerEdge,
    },
    FillText {
        target: ElementRef,
        text: String,
    },
    FillSecret {
        handle: SecretHandle,
        mode: FillSecretMode,
        snapshot_id: SnapshotId,
    },
    PressKey {
        key: String,
    },
    OpenApp {
        bundle_id: String,
    },
    PressButton {
        button: String,
    },
    WaitStable {
        stable_ms: u64,
        timeout_ms: u64,
    },
}

impl DriverCommand {
    /// Returns `true` if this command mutates device state.
    pub const fn is_mutating(&self) -> bool {
        !matches!(self, Self::WaitStable { .. })
    }

    /// Returns the short canonical method name for journals and policies.
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Tap { .. } => "phone.tap",
            Self::Swipe { .. } => "phone.swipe",
            Self::FillText { .. } => "phone.fill",
            Self::FillSecret { .. } => "phone.fillSecret",
            Self::PressKey { .. } => "phone.pressKey",
            Self::OpenApp { .. } => "phone.openApp",
            Self::PressButton { .. } => "phone.button",
            Self::WaitStable { .. } => "phone.waitStable",
        }
    }
}

/// Target device and optional caller-held `control_epoch`, `commandId`, and `devicePin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandTarget {
    pub device_id: String,
    #[serde(default)]
    pub control_epoch: Option<u64>,
    #[serde(default, alias = "command_id", skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(default, alias = "device_pin", skip_serializing_if = "Option::is_none")]
    pub device_pin: Option<String>,
}

impl CommandTarget {
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            control_epoch: None,
            command_id: None,
            device_pin: None,
        }
    }

    pub fn with_epoch(device_id: impl Into<String>, control_epoch: u64) -> Self {
        Self {
            device_id: device_id.into(),
            control_epoch: Some(control_epoch),
            command_id: None,
            device_pin: None,
        }
    }

    pub fn with_command_id(mut self, command_id: impl Into<String>) -> Self {
        self.command_id = Some(command_id.into());
        self
    }

    pub fn with_device_pin(mut self, device_pin: impl Into<String>) -> Self {
        self.device_pin = Some(device_pin.into());
        self
    }
}

impl From<&str> for CommandTarget {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for CommandTarget {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// Evaluation input passed to a [`PolicyGuard`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyContext {
    pub device_id: String,
    pub platform: Platform,
    pub foreground_bundle: Option<String>,
    pub allow_control: bool,
    pub method: String,
    pub is_mutating: bool,
    pub secret_handle: Option<SecretHandle>,
}

/// Outcome returned by a [`PolicyGuard`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    RequireSecret {
        alias_hint: Option<String>,
    },
    RequireHuman {
        reason: String,
        require_explicit_resume_token: bool,
    },
    Deny {
        code: String,
        reason: String,
    },
}

/// Policy-neutral extension point injected by the host.
pub trait PolicyGuard: Send + Sync {
    fn profile_name(&self) -> &str;
    fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision;
}

/// Opaque, non-secret reference handle for host-side secret resolution.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SecretHandle(String);

impl SecretHandle {
    pub fn new(alias: impl Into<String>) -> Result<Self, PhoneError> {
        let alias = alias.into();
        if alias.trim().is_empty() || alias.len() > 128 || alias.chars().any(char::is_control) {
            return Err(PhoneError::InvalidArgument(
                "secret handle must be 1..=128 non-control characters".to_owned(),
            ));
        }
        Ok(Self(alias))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn redacted_tag(&self) -> String {
        format!("[REDACTED:secret:{}]", self.0)
    }
}

/// Secret material zeroized on drop, confined strictly inside the trusted host boundary.
pub struct SecretValue(Vec<u8>);

impl SecretValue {
    /// Wraps raw secret material for immediate host-side driver consumption.
    pub fn new(raw: String) -> Self {
        Self(raw.into_bytes())
    }

    /// Exposes the raw string strictly inside the trusted driver boundary.
    pub fn expose_for_driver(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    /// Computes a non-reversible SHA-256 hex digest without exposing plaintext.
    pub fn sha256_hex(&self) -> String {
        sha256_hex(&self.0)
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(self.0.as_slice());
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}

impl fmt::Display for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Scope metadata checked before resolving a secret to defeat prompt-injection exfiltration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretAccessScope {
    pub device_id: String,
    pub platform: Platform,
    pub foreground_bundle: Option<String>,
    pub operation: String,
    #[serde(default)]
    pub target_field: Option<String>,
}

/// Public alias metadata (never includes raw values) returned by `describe_summary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretAliasMeta {
    pub handle: SecretHandle,
    pub allowed_bundles: Vec<String>,
    pub description: String,
}

impl SecretAliasMeta {
    pub fn allows_bundle(&self, foreground_bundle: Option<&str>) -> bool {
        if self.allowed_bundles.is_empty() {
            return true;
        }
        foreground_bundle.is_some_and(|bundle| {
            self.allowed_bundles
                .iter()
                .any(|allowed| allowed == bundle || allowed == "*")
        })
    }
}

/// Host-side Zero-Touch secret broker trait.
#[async_trait]
pub trait SecretProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;
    /// A provider for host-held one-use refs: the engine then fills only an explicitly unlocked
    /// device's secure field in a known, non-browser foreground app on a driver that advertises
    /// zero-touch secrets, and re-checks its fences after resolving. Device-held aliases (the
    /// lock-screen passcode) keep the default `false`.
    fn requires_unlocked_device(&self) -> bool {
        false
    }
    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError>;
    async fn resolve(
        &self,
        handle: &SecretHandle,
        scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError>;
}

/// Honest capability advertisement reported by a [`PhoneDriver`] or sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCapabilities {
    pub platform: Platform,
    pub supports_ax_tree: bool,
    pub supports_hevc_stream: bool,
    pub supports_hid_input: bool,
    pub supports_lock_state: bool,
    pub supports_zero_touch_secret: bool,
    pub implemented: bool,
}

/// Summary descriptor for an attached or simulated mobile device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDescriptor {
    pub device_id: String,
    pub host_id: String,
    pub platform: Platform,
    pub name: String,
    pub os_version: String,
    pub transport: String,
    pub locked: Option<bool>,
    pub orientation: Orientation,
    pub scale_factor: f64,
    /// True when `scale_factor` was estimated by a bridge/driver fallback rather than measured.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scale_factor_estimated: bool,
}

/// Authoritative device lock-state report (`Unknown` is explicit, never faked).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockStateReport {
    Unlocked,
    Locked,
    Unknown,
}

/// Unified error type shared across drivers, guards, sidecar transport, and host surfaces.
#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", content = "message", rename_all = "snake_case")]
pub enum PhoneError {
    #[error("not implemented yet: {0}")]
    Unimplemented(String),

    #[error("stale snapshot: expected '{expected}', got '{got}'")]
    StaleSnapshot { expected: String, got: String },

    #[error("policy denied ({code}): {reason}")]
    PolicyDenied { code: String, reason: String },

    #[error("session tainted after unknown action effect (call_id={call_id}): {reason}")]
    TaintedSession { call_id: u64, reason: String },

    #[error("control lock denied: {0}")]
    ControlLocked(String),

    #[error("stale control epoch: expected {expected}, current {current}")]
    StaleControlEpoch { expected: u64, current: u64 },

    #[error("secret scope mismatch for '{handle}' in bundle '{bundle}'")]
    SecretScopeMismatch { handle: String, bundle: String },

    #[error("secret alias not found: {0}")]
    SecretNotFound(String),

    #[error("secret backend unavailable: {0}")]
    SecretUnavailable(String),

    #[error("device not found: {0}")]
    DeviceNotFound(String),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("transport error: {0}")]
    Transport(String),
}

/// Core async driver trait implemented by in-process mock/contract drivers and tests.
#[async_trait]
pub trait PhoneDriver: Send + Sync {
    fn platform(&self) -> Platform;
    fn capabilities(&self) -> DeviceCapabilities;
    async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError>;
    async fn lock_state(&self, device_id: &str) -> Result<LockStateReport, PhoneError>;
    async fn observe(&self, device_id: &str) -> Result<Observation, PhoneError>;
    async fn send_command(
        &self,
        device_id: &str,
        command: DriverCommand,
        control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError>;
    async fn release_hid(&self, device_id: &str) -> Result<(), PhoneError>;

    async fn release_hid_with_options(
        &self,
        device_id: &str,
        end_keep_awake: bool,
    ) -> Result<bool, PhoneError> {
        let _ = end_keep_awake;
        self.release_hid(device_id).await?;
        Ok(false)
    }

    async fn start_keep_awake(&self, _device_id: &str) -> Result<bool, PhoneError> {
        Ok(false)
    }

    async fn stop_keep_awake(&self, _device_id: &str) -> Result<(), PhoneError> {
        Ok(())
    }

    /// Types `secret` into the focused secure field. Contract the host relies on to keep or spend
    /// a one-use secret ref: `Err` (other than [PhoneError::Transport]) and
    /// `Ok(ActionEffect::NotSent)` mean no character was committed to the device; a driver that may
    /// have committed any input returns `Ok(ActionEffect::Unknown)` or a transport error instead.
    async fn fill_secret(
        &self,
        _device_id: &str,
        _mode: FillSecretMode,
        _snapshot_id: &SnapshotId,
        _secret: &SecretValue,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        Err(PhoneError::Unimplemented(
            "fill_secret_not_implemented".to_owned(),
        ))
    }

    async fn send_live_input(
        &self,
        _device_id: &str,
        _event: LiveInputEvent,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        Err(PhoneError::Unimplemented(
            "live_input_not_implemented".to_owned(),
        ))
    }

    async fn stop_streams(&self, _device_id: &str) -> Result<(), PhoneError> {
        Ok(())
    }

    async fn capture_observation_media(
        &self,
        _device_id: &str,
    ) -> Result<Option<ObservationMedia>, PhoneError> {
        Ok(None)
    }

    async fn emergency_stop(&self, device_id: &str) -> Result<(), PhoneError> {
        let hid_res = self.release_hid(device_id).await;
        let stream_res = self.stop_streams(device_id).await;
        hid_res.and(stream_res)
    }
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
