//! Driver command IR, host secret broker traits, device capability/descriptor types,
//! and the unified [`PhoneError`] enum.

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::protocol::{
    ActionEffect, DigitizerEdge, ElementRef, FillSecretMode, LiveInputEvent, Observation,
    ObservationMedia, Orientation, Platform, ScrollUntilVisibleOptions, SnapshotId, SwipeMotion,
    is_default_digitizer_edge, is_default_swipe_motion, sha256_hex,
};

/// Platform-agnostic device commands dispatched through [`PhoneDriver::send_command`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    Pinch {
        center_x: f64,
        center_y: f64,
        scale: f64,
        span_pt: Option<f64>,
        duration_ms: u64,
    },
    Rotate {
        center_x: f64,
        center_y: f64,
        angle_radians: f64,
        radius_pt: Option<f64>,
        duration_ms: u64,
    },
    ScrollUntilVisible {
        options: ScrollUntilVisibleOptions,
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
    OpenUrl {
        url: String,
    },
    ClipboardRead,
    ClipboardWrite {
        text: String,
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
        !matches!(self, Self::WaitStable { .. } | Self::ClipboardRead)
    }

    /// Returns the short canonical method name for journals and policies.
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::Tap { .. } => "phone.tap",
            Self::Swipe { .. } => "phone.swipe",
            Self::Pinch { .. } => "phone.pinch",
            Self::Rotate { .. } => "phone.rotate",
            Self::ScrollUntilVisible { .. } => "phone.scrollUntilVisible",
            Self::FillText { .. } => "phone.fill",
            Self::FillSecret { .. } => "phone.fillSecret",
            Self::PressKey { .. } => "phone.pressKey",
            Self::OpenApp { .. } => "phone.openApp",
            Self::OpenUrl { .. } => "phone.openUrl",
            Self::ClipboardRead | Self::ClipboardWrite { .. } => "phone.clipboard",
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
    /// The pauses that had happened when the command was given. The adapter and the engine set it when the command comes in,
    /// and refuse the command once there was another one. A batch keeps it for all of its steps.
    #[serde(skip)]
    pub(crate) pause_fence: Option<crate::guards::PauseFence>,
}

impl CommandTarget {
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
            control_epoch: None,
            command_id: None,
            device_pin: None,
            pause_fence: None,
        }
    }

    pub fn with_epoch(device_id: impl Into<String>, control_epoch: u64) -> Self {
        Self {
            device_id: device_id.into(),
            control_epoch: Some(control_epoch),
            command_id: None,
            device_pin: None,
            pause_fence: None,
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

    /// Holds the command to the pauses so far, unless it already is.
    pub(crate) fn fenced(
        mut self,
        gate: &std::sync::Arc<crate::guards::PrivacyCurtainGate>,
    ) -> Self {
        self.pause_fence
            .get_or_insert_with(|| crate::guards::PauseFence::now(gate, &self.device_id));
        self
    }

    /// Fails when the device was paused since the command was given, also when it was resumed.
    pub(crate) fn check_pause(&self) -> Result<(), PhoneError> {
        self.pause_fence
            .as_ref()
            .map_or(Ok(()), |fence| fence.check())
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

    /// Transient sidecar or accessibility busy refusal (`Effect::NotSent`, safe to retry).
    #[error("transient busy ({code}): {reason}")]
    Busy { code: String, reason: String },

    #[error("session tainted after unknown action effect (call_id={call_id}): {reason}")]
    TaintedSession { call_id: u64, reason: String },

    #[error("control lock denied: {0}")]
    ControlLocked(String),

    #[error("stale control epoch: expected {expected}, current {current}")]
    StaleControlEpoch { expected: u64, current: u64 },

    #[error(
        "the device was paused after this command was given (pause epoch {given_at}, now {current})"
    )]
    StalePauseEpoch { given_at: u64, current: u64 },

    /// A phone that connects by itself, or a service on it, is away. Nothing was sent.
    #[error("{cause}")]
    Disconnected { cause: crate::DisconnectCause },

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
    /// Non-mutating live observation probe for pre-dispatch foreground and security checks.
    /// Drivers whose [`Self::observe`] overwrites internal snapshot state (such as companion
    /// bridges) override this to read live screen state without invalidating caller refs.
    async fn peek_observation(&self, device_id: &str) -> Result<Observation, PhoneError> {
        self.observe(device_id).await
    }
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

    /// [Self::fill_secret] into the field `ref_id` of `snapshot_id`. A driver whose device can hold
    /// more than one field must check that field itself; the default ignores the ref.
    async fn fill_secret_at(
        &self,
        device_id: &str,
        mode: FillSecretMode,
        snapshot_id: &SnapshotId,
        _ref_id: Option<&str>,
        secret: &SecretValue,
        control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        self.fill_secret(device_id, mode, snapshot_id, secret, control_epoch)
            .await
    }

    /// The control epoch input may carry from now on (`None`: no input at all). The engine calls it
    /// in the critical section that changes the epoch, so a driver that waits before it writes can
    /// compare the epoch once more and drop input whose lease ended meanwhile. Must not block.
    fn fence_control(&self, _device_id: &str, _live_epoch: Option<u64>) {}

    /// An emergency stop took this device, whoever asked for it. The engine calls it in the critical
    /// section of the stop, after [Self::fence_control]. A driver with a pause of its own raises it
    /// here, so a resume still under way comes to nothing. Must not block.
    fn emergency_stopped(&self, _device_id: &str) {}

    /// Why this driver's phone is away. None while it is there. The engine asks before it admits a command, so the caller hears
    /// the cause and not the lost control lease that follows from it. Must not block.
    fn disconnect_cause(&self) -> Option<crate::DisconnectCause> {
        None
    }

    /// The current screen as an encoded PNG or JPEG, for an observation that asked for one.
    /// `None`: this driver takes no pictures, or the screen must not be shown.
    async fn capture_screen_image(&self, _device_id: &str) -> Result<Option<Vec<u8>>, PhoneError> {
        Ok(None)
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

    /// Resolves the mobile app bundle/package identifier that would handle `url`, if known.
    /// Returning `Err` fails closed so unverified handlers never bypass protected-app policy.
    async fn resolve_url_handler(
        &self,
        _device_id: &str,
        _url: &str,
    ) -> Result<Option<String>, PhoneError> {
        Ok(None)
    }

    /// Reads the device clipboard (invoked only after explicit capability scope, lock, curtain,
    /// secure-screen, and protected-app checks pass).
    async fn read_clipboard(&self, _device_id: &str) -> Result<String, PhoneError> {
        Err(PhoneError::Unimplemented(
            "clipboard_unsupported".to_owned(),
        ))
    }

    /// Writes `text` to the device clipboard (invoked only after explicit capability scope,
    /// control-epoch, lock, curtain, secure-screen, and protected-app checks pass).
    async fn write_clipboard(
        &self,
        _device_id: &str,
        _text: &str,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        Err(PhoneError::Unimplemented(
            "clipboard_unsupported".to_owned(),
        ))
    }
}
