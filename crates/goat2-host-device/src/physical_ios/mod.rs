//! Physical iOS service and protocol primitives.
mod agent_apps;
pub mod hevc;
pub mod idle;
#[cfg(feature = "native-rust-ios")]
pub mod native_backend;
#[cfg(feature = "native-rust-ios")]
mod native_backend_map;
#[cfg(feature = "native-rust-ios")]
mod native_backend_media;
#[cfg(all(test, feature = "native-rust-ios"))]
mod native_backend_tests;
#[cfg(feature = "native-rust-ios")]
mod native_backend_uds;
#[cfg(feature = "native-rust-ios")]
mod native_daemon;
#[cfg(all(test, unix, feature = "native-rust-ios"))]
mod native_daemon_tests;
#[cfg(feature = "native-rust-ios")]
mod native_input;
pub mod phone_use;
pub mod protocol;
mod revocation;
mod screenshot_flight;
#[cfg(feature = "native-rust-ios")]
mod service_lease;
pub mod sidecar;
mod stream_end;
pub mod stream_proxy;
mod tailnet;
#[cfg(test)]
mod tailnet_tests;
#[cfg(test)]
mod tests;
pub use hevc::*;
pub use idle::*;
#[cfg(feature = "native-rust-ios")]
pub use native_backend::NativeRustIosBackend;
#[cfg(feature = "native-rust-ios")]
pub use native_daemon::{DaemonConfig, NativeDaemon};
pub use phone_use::*;
pub use protocol::*;
pub use revocation::Revocations;
pub use sidecar::*;
pub use stream_proxy::*;
pub use tailnet::{PairWifiRequest, TailnetGate, VerifiedWifiHost};

/// Whether the pure-Rust [`NativeRustIosBackend`] serves physical iPhones (it needs the
/// `native-rust-ios` feature, on by default).
///
/// It is the runtime default on Unix hosts with a pinned agent-iphone release. `GOAT2_LEGACY_PYTHON_IOS=1` or
/// `GOAT2_NATIVE_RUST_IOS=0` selects the Python sidecar instead; Windows keeps the Python sidecar
/// unless `GOAT2_NATIVE_RUST_IOS=1` (agent-iphone's daemon speaks a Unix socket), and so does any
/// Unix host without a pinned agent-iphone release (for example an Intel Mac).
pub fn native_rust_ios_enabled() -> bool {
    #[cfg(feature = "native-rust-ios")]
    {
        native_rust_ios_selected(
            std::env::var(NATIVE_RUST_IOS_ENV).ok().as_deref(),
            std::env::var(LEGACY_PYTHON_IOS_ENV).ok().as_deref(),
            cfg!(unix) && goat2_phone::TargetPlatform::current().is_some(),
        )
    }
    #[cfg(not(feature = "native-rust-ios"))]
    {
        false
    }
}

/// `1` forces the native backend, `0` forces the Python sidecar.
pub const NATIVE_RUST_IOS_ENV: &str = "GOAT2_NATIVE_RUST_IOS";
/// `1` selects the Python sidecar (wins over [`NATIVE_RUST_IOS_ENV`]).
pub const LEGACY_PYTHON_IOS_ENV: &str = "GOAT2_LEGACY_PYTHON_IOS";

#[cfg(feature = "native-rust-ios")]
pub(crate) fn native_rust_ios_selected(
    native: Option<&str>,
    legacy_python: Option<&str>,
    unix_host: bool,
) -> bool {
    if legacy_python.map(str::trim) == Some("1") {
        return false;
    }
    match native.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => unix_host,
    }
}

use async_trait::async_trait;
use axum::http::StatusCode;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, RwLock, watch};

/// Longest an idle reclaim pass waits for in-flight requests before deferring to the next sweep.
const RECLAIM_GATE_WAIT: Duration = Duration::from_secs(2);

/// A step a person takes on this machine when physical iPhone and iPad discovery cannot run here.
/// It travels as the additive `recovery` id next to the unchanged `sidecar_unavailable` code: in the
/// 503 body of the local routes and in `CommandError.details` of a `device_settings` reply over Pen 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalIosRecovery {
    /// The Linux usbmuxd probe could not connect, timed out or read no answer.
    UsbmuxdUnreachable,
}

impl PhysicalIosRecovery {
    /// The public id the clients allowlist.
    pub fn id(self) -> &'static str {
        match self {
            Self::UsbmuxdUnreachable => "usbmuxd_unreachable",
        }
    }

    /// Fixed public text: never a socket path or the probe's own error.
    pub fn hint(self) -> &'static str {
        match self {
            Self::UsbmuxdUnreachable => {
                "usbmuxd is not reachable on this Linux machine: install usbmuxd, check that it is running and that GOAT can use it, connect the iPhone or iPad by USB, then retry."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalIosError {
    NotFound,
    InvalidInput(String),
    Unauthorized,
    Forbidden,
    OperatorOnly,
    ControlDisabled,
    DevicePaused,
    BlockedBundle,
    LaunchRejected,
    DeviceLocked,
    ForegroundUnknown,
    IncomingCallActive,
    StaleScreen,
    ControlLockHeld,
    UnsupportedIosVersion,
    SensorConflict9022,
    RemoteVpnBlocked,
    PairingRequired,
    WifiUnavailable,
    SidecarUnavailable(String),
    /// Discovery cannot run until a person fixes this machine (`sidecar_unavailable`, 503).
    NeedsSetup(PhysicalIosRecovery),
    Timeout,
    /// The device is busy with another capture or lifecycle step (bounded wait expired).
    /// Retryable; never a statement about the device's lock state.
    DeviceBusy,
    /// Lock state could not be confirmed. Agent capture and input fail closed. An operator
    /// may still receive a picture if the device supplied one.
    LockStateUnknown,
    /// Pixels are held back: a privacy curtain is up (GOAT's own, such as a secret fill, a pause or
    /// an emergency stop, or the device's until a confirmed observation), or the curtain moved while
    /// the capture was in flight. Retryable; never a statement that control is off (#6351).
    PrivacyCurtainActive,
    /// Developer Mode is disabled on this physical iPhone or iPad (iOS 16+): the person must turn
    /// it on in Settings -> Privacy & Security -> Developer Mode, restart the device and confirm
    /// before GOAT can observe or control it (#6351).
    DeveloperModeDisabled,
    UpstreamError(String),
    /// A person's control change could not be saved (`config.json`); a Disable stays in effect.
    SettingsFailed(String),
}
const HEVC_UNAVAILABLE: &str =
    "HEVC live video is unavailable on this device. Use a screenshot instead.";

impl PhysicalIosError {
    /// An unreachable usbmuxd probe on a host running `os` (`std::env::consts::OS`). Only Linux names
    /// the usbmuxd step: macOS runs usbmuxd itself and Windows reaches Apple Mobile Device Service
    /// over TCP, so both keep the generic answer until their own step is verified.
    pub fn usbmuxd_unreachable(os: &str) -> Self {
        if os == "linux" {
            Self::NeedsSetup(PhysicalIosRecovery::UsbmuxdUnreachable)
        } else {
            Self::SidecarUnavailable(
                "usbmuxd is not reachable, so attached iOS devices cannot be seen".into(),
            )
        }
    }

    /// The step a person can take here, when this error has one.
    pub fn recovery(&self) -> Option<PhysicalIosRecovery> {
        match self {
            Self::NeedsSetup(recovery) => Some(*recovery),
            _ => None,
        }
    }

    /// Whether retrying the same request shortly can succeed without a person acting.
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Timeout | Self::DeviceBusy | Self::LockStateUnknown | Self::PrivacyCurtainActive
        )
    }
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InvalidInput(_) => "invalid_input",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::OperatorOnly => "operator_only",
            Self::ControlDisabled => "control_disabled",
            Self::DevicePaused => "device_paused",
            Self::BlockedBundle => "blocked_bundle",
            Self::LaunchRejected => "launch_rejected",
            Self::DeviceLocked => "device_locked",
            Self::ForegroundUnknown => "foreground_unknown",
            Self::IncomingCallActive => "incoming_call_active",
            Self::StaleScreen => "stale_screen",
            Self::ControlLockHeld => "control_lock_held",
            Self::UnsupportedIosVersion => "unsupported_ios_version",
            Self::SensorConflict9022 => "sensor_conflict_9022",
            Self::RemoteVpnBlocked => "remote_vpn_blocked",
            Self::PairingRequired => "pairing_required",
            Self::WifiUnavailable => "wifi_unavailable",
            Self::SidecarUnavailable(_) | Self::NeedsSetup(_) => "sidecar_unavailable",
            Self::Timeout => "timeout",
            Self::DeviceBusy => "device_busy",
            Self::LockStateUnknown => "lock_state_unknown",
            Self::PrivacyCurtainActive => "privacy_curtain_active",
            Self::DeveloperModeDisabled => goat2_phone::DEVELOPER_MODE_DISABLED_CODE,
            Self::UpstreamError(_) => "upstream_error",
            Self::SettingsFailed(_) => "settings_failed",
        }
    }
    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::InvalidInput(_) | Self::RemoteVpnBlocked => StatusCode::BAD_REQUEST,
            Self::UnsupportedIosVersion => StatusCode::UNPROCESSABLE_ENTITY,
            Self::DeveloperModeDisabled => StatusCode::PRECONDITION_FAILED,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden | Self::OperatorOnly | Self::ControlDisabled | Self::BlockedBundle => {
                StatusCode::FORBIDDEN
            }
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::SidecarUnavailable(_)
            | Self::NeedsSetup(_)
            | Self::DeviceBusy
            | Self::LockStateUnknown
            | Self::PrivacyCurtainActive => StatusCode::SERVICE_UNAVAILABLE,
            Self::UpstreamError(_) | Self::WifiUnavailable => StatusCode::BAD_GATEWAY,
            Self::SettingsFailed(_) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::LaunchRejected => StatusCode::CONFLICT,
            _ => StatusCode::CONFLICT,
        }
    }
    pub fn public_message(&self) -> &'static str {
        match self {
            Self::NotFound => "Device not found",
            Self::InvalidInput(_) => "Invalid input",
            Self::Unauthorized => "Unauthorized",
            Self::Forbidden => "Forbidden",
            Self::OperatorOnly => "Operator access required",
            Self::ControlDisabled => "Control is disabled",
            Self::DevicePaused => "Device is paused",
            Self::BlockedBundle => "App is blocked",
            Self::LaunchRejected => "Application could not be launched on this device",
            Self::DeviceLocked => "Device is locked",
            Self::ForegroundUnknown => "Foreground app is unknown",
            Self::IncomingCallActive => "Incoming call is active",
            Self::StaleScreen => "Screen observation is stale",
            Self::ControlLockHeld => "Control lock is held",
            Self::UnsupportedIosVersion => {
                "Live video requires iOS/iPadOS 27.0 or newer (26.x emits 0 frames)"
            }
            Self::SensorConflict9022 => {
                "Device media sensor is busy (error 9022); call stop-all-streams"
            }
            Self::RemoteVpnBlocked => LAN_WIFI_HOST_DIAGNOSTIC,
            Self::PairingRequired => {
                "Connect by USB, unlock the device and approve trust during explicit pairing."
            }
            Self::WifiUnavailable => {
                "Check the device address, local network access and VPN routing. Reconnect by USB to verify pairing."
            }
            Self::SidecarUnavailable(reason) if reason == HEVC_UNAVAILABLE => HEVC_UNAVAILABLE,
            Self::SidecarUnavailable(_) | Self::NeedsSetup(_) => "Device service unavailable",
            Self::Timeout => "Device operation timed out",
            Self::DeviceBusy => "Device is busy; retry shortly",
            Self::LockStateUnknown => "Device lock state could not be confirmed; retry shortly",
            Self::PrivacyCurtainActive => {
                "The screen is held back by the privacy curtain; retry shortly"
            }
            Self::DeveloperModeDisabled => "Developer Mode is off on this iOS device.",
            Self::UpstreamError(_) => "Device operation failed",
            Self::SettingsFailed(_) => "The device control setting could not be saved",
        }
    }

    /// What a person or agent may read about an upstream failure: a known device-side error code and
    /// a fixed sentence for a diagnostic it recognizes (for example Developer Mode off), never the
    /// device's own text, which can carry paths, names, addresses or credentials. `None` for every
    /// other error and for an upstream message with neither.
    pub fn public_detail(&self) -> Option<String> {
        match self {
            Self::UpstreamError(raw) => upstream_public_detail(raw),
            _ => None,
        }
    }
}

/// How much of an upstream message [`PhysicalIosError::public_detail`] reads (a daemon answer may
/// be megabytes); the rest is ignored.
const UPSTREAM_DETAIL_SCAN_BYTES: usize = 4096;

/// Device-side error codes that may lead an upstream message (`<code>: <message>`) and are shown
/// as they are. Any other leading word is dropped: it may be a device identifier or other text.
const UPSTREAM_PUBLIC_CODES: &[&str] = &[
    "transport_error",
    "command_failed",
    "method_not_found",
    "unimplemented",
    "internal_error",
    "io_error",
    "timeout",
    "not_supported",
    "unexpected_driver_fault",
    "readiness_read_failed",
    "readiness_timed_out",
    "exited_before_ready",
    "killed_before_ready",
    "ready_without_socket",
    "stale_observation",
    "foreground_app_unknown",
    "foreground_changed",
    "window_not_ready",
    "screenshot_consent",
    "tunnel_error",
    "pairing_failed",
    "mount_failed",
];

/// Diagnostics recognized in an upstream message (lowercase needles, matched on the message
/// without its leading code and without path-like words), each with the fixed public sentence
/// that replaces it. The first matching row wins, so the generic connection row comes last.
/// Nothing from the message itself is ever repeated.
const UPSTREAM_DIAGNOSTICS: &[(&[&str], &str)] = &[
    (
        &[
            "developer mode",
            "kamdmobileimagemounterdiskimagerestricted",
        ],
        "Developer Mode is off on the device. Turn it on in Settings > Privacy & Security > Developer Mode, restart the device and confirm.",
    ),
    (
        &["not paired", "pairing", "untrusted", "trust this computer"],
        "The device is not paired with this computer. Connect it by USB, unlock it and approve Trust.",
    ),
    (
        &["passcode", "device is locked"],
        "The device is locked. Unlock it, then retry.",
    ),
    (
        &["image mounter", "disk image"],
        "The developer disk image could not be mounted on the device.",
    ),
    (
        &["tunnel"],
        "The secure tunnel to the device could not be opened.",
    ),
    (&["usbmuxd"], "usbmuxd is not reachable on this computer."),
    (
        &["timed out", "timeout"],
        "The device did not answer in time.",
    ),
    (
        &["not supported", "unsupported"],
        "The device's iOS version does not support this operation.",
    ),
    (
        &[
            "socket",
            "transport",
            "connection reset",
            "connection refused",
            "broken pipe",
            "disconnected",
        ],
        "The connection to the device failed.",
    ),
];

/// The public detail of one upstream message (see [`PhysicalIosError::public_detail`]): its
/// leading error code when that code is one of [`UPSTREAM_PUBLIC_CODES`], and the fixed sentence of
/// the first diagnostic the rest of the message mentions (words naming a path are ignored, so a
/// socket path cannot decide the diagnosis). Only the first [`UPSTREAM_DETAIL_SCAN_BYTES`] are
/// read. `None` when neither is found.
pub(crate) fn upstream_public_detail(raw: &str) -> Option<String> {
    let mut end = raw.len().min(UPSTREAM_DETAIL_SCAN_BYTES);
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    let scanned = &raw[..end];
    let (code, body) = match scanned.split_once(':') {
        Some((head, rest)) => match UPSTREAM_PUBLIC_CODES.iter().find(|c| **c == head.trim()) {
            Some(code) => (Some(*code), rest),
            None => (None, scanned),
        },
        // No `<code>:` prefix: the message is a bare known code, or words to match as a whole
        // ("UDS sidecar request timed out").
        None => match UPSTREAM_PUBLIC_CODES.iter().find(|c| **c == scanned.trim()) {
            Some(code) => (Some(*code), ""),
            None => (None, scanned),
        },
    };
    let words: Vec<String> = body
        .split_whitespace()
        .filter(|word| !word.contains(['/', '\\']))
        .map(str::to_ascii_lowercase)
        .collect();
    let haystack = words.join(" ");
    let sentence = UPSTREAM_DIAGNOSTICS
        .iter()
        .find(|(needles, _)| needles.iter().any(|needle| haystack.contains(needle)))
        .map(|(_, sentence)| *sentence);
    match (code, sentence) {
        (Some(code), Some(sentence)) => Some(format!("{code}: {sentence}")),
        (Some(code), None) => Some(code.to_owned()),
        (None, Some(sentence)) => Some(sentence.to_owned()),
        (None, None) => None,
    }
}
impl std::fmt::Display for PhysicalIosError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.public_message())
    }
}
impl std::error::Error for PhysicalIosError {}
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundState {
    pub bundle_id: Option<String>,
    pub locked: bool,
    pub incoming_call_detected: bool,
    pub top_banner_detected: bool,
    /// Every app the backend saw on the screen, when it lists them.
    #[serde(default)]
    pub observed_bundle_ids: Vec<String>,
}
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairWifiResult {
    pub udid: String,
    pub paired: bool,
    pub address: Option<String>,
}
#[derive(Clone)]
pub struct SidecarWsEndpoint {
    pub url: String,
    pub bearer_token: String,
    pub wifi_host: Option<String>,
    /// Set when the address is one of the tailnet: the port the phone answers pairing on.
    pub tailnet_port: Option<u16>,
}
/// Encoded pixels and optional screen status for the relay.
pub type PhysicalScreenshot = (Vec<u8>, Option<&'static str>);

/// Set by the authenticated host route. Never deserialized from an input message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    Agent,
    Operator,
}

#[async_trait]
pub trait PhysicalIosBackend: Send + Sync {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError>;
    /// Stream discovery can report a setup failure for the selected device
    /// without making other devices disappear from ordinary discovery.
    async fn list_devices_for_stream(
        &self,
        _udid: &str,
    ) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.list_devices().await
    }
    /// Pre-open readiness check for `device.open` (#6351). Fails closed with
    /// [`PhysicalIosError::DeveloperModeDisabled`] when Developer Mode is known to be off.
    async fn check_open_readiness(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    /// Returns `true` when any `SERVICE_OWNER` (`"physical-ios-service"`) lease held on `udid`
    /// is stale/owed/idle (no active human touch or in-flight input, not paused) and safe to
    /// release via CAS before an agent `claimControl`. Default fails closed (`false`).
    async fn can_reclaim_stale_service_lease(&self, _udid: &str) -> bool {
        false
    }
    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError>;
    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError>;
    /// The operator receives any pixels the device can supply, with advisory screen status.
    async fn operator_screenshot(
        &self,
        udid: &str,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        let png = self.screenshot_png(udid).await?;
        let status = match self.foreground_state(udid).await {
            Ok(fg) if !fg.locked => None,
            Ok(_) | Err(PhysicalIosError::DeviceLocked) => Some("device_locked"),
            Err(_) => Some("secure_state_unknown"),
        };
        Ok((png, status))
    }
    async fn input_foreground(
        &self,
        udid: &str,
        _source: InputSource,
    ) -> Result<ForegroundState, PhysicalIosError> {
        self.foreground_state(udid).await
    }
    async fn observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError>;
    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError>;
    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError>;
    /// Address verification alone needs no prompt. Backends that can establish
    /// new USB trust must declare it so the route requires an operator.
    fn pair_wifi_requests_usb_trust(&self) -> bool {
        false
    }
    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError>;
    /// Pairs at an address that was verified. A backend that knows only the local network refuses
    /// one of the tailnet.
    async fn pair_verified_wifi(
        &self,
        udid: &str,
        host: Option<&VerifiedWifiHost>,
        _renew_trust: bool,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        if host.is_some_and(VerifiedWifiHost::is_tailnet) {
            return Err(PhysicalIosError::RemoteVpnBlocked);
        }
        self.pair_wifi(udid, host.map(VerifiedWifiHost::host)).await
    }
    /// Stops using the tailnet address of a device. False when the backend can not promise that.
    fn forget_tailnet_host(&self, _udid: &str) -> bool {
        true
    }
    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError>;
    async fn springboard_icons(&self, udid: &str)
    -> Result<SpringBoardIconState, PhysicalIosError>;
    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError>;
    async fn send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        _source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.send_input(udid, command, control_epoch, orientation)
            .await
    }
    async fn send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        _source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch(udid, event, control_epoch, orientation)
            .await
    }
    /// Low-latency 60Hz interactive touch phase (`touchBegin`/`touchMove`/`touchEnd`/`touchCancel`).
    ///
    /// Legacy backends that do not override live touch synthesize a tap on `TouchEnd` and
    /// release HID on `TouchCancel`.
    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        match event {
            PhysicalLiveTouchEvent::TouchBegin { .. }
            | PhysicalLiveTouchEvent::TouchMove { .. } => Ok(()),
            PhysicalLiveTouchEvent::TouchEnd { x, y, .. } => {
                self.send_input(
                    udid,
                    PhysicalInputCommand::Tap { x, y },
                    control_epoch,
                    orientation,
                )
                .await
            }
            PhysicalLiveTouchEvent::TouchCancel { .. } => self.release_hid(udid).await,
        }
    }
    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError>;
    /// [Self::launch_app] for an explicit caller. Backends that enforce agent-only refusals
    /// (sensitive apps, lock, wait_auth holds) override it; the default keeps agent behavior.
    async fn launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        _source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        self.launch_app(udid, bundle_id, control_epoch).await
    }
    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError>;
    async fn ax_elements(&self, udid: &str) -> Result<serde_json::Value, PhysicalIosError>;
    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError>;
    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError>;
    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError>;
    fn set_block_sensitive_apps(&self, _enabled: bool) {}
    fn set_protected_apps(&self, _apps: goat2_contracts::PhoneProtectedApps) {}
    fn is_privacy_curtain_active(&self, _udid: &str) -> bool {
        false
    }
    async fn pause_device(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    async fn resume_device(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }
    fn seal_shutdown(&self) {}
    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError>;
    async fn stream_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError>;
    async fn operator_stream_endpoint(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.stream_ws_endpoint_for_format(udid, format).await
    }
    /// Sidecar `/stream.hevc` endpoint for a normalized wire format (`hvcc`, `annexb`, `mjpeg`).
    /// Backends that only speak the default format refuse the others instead of silently
    /// serving hvcc to a client that asked for something else.
    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        if format == "hvcc" {
            self.stream_ws_endpoint(udid).await
        } else {
            Err(PhysicalIosError::InvalidInput(
                "Unsupported stream format".into(),
            ))
        }
    }
    async fn input_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError>;
    /// Start (`enabled`) or stop the two-part keep-awake (RSD power assertions + IndigoHID
    /// idle-timer heartbeat) for one device. Returns whether keep-awake is now holding.
    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError>;
}
#[derive(Debug, Clone, Copy, Default)]
pub struct DevicePolicy {
    pub allow_control: bool,
    pub paused: bool,
    /// The control came from the USB default (not a person's Enable): it ends when the device leaves
    /// USB and comes back when it returns on USB, unless a person changed it meanwhile.
    pub auto_usb: bool,
    /// How often the device was paused, so that a resume under way notices a new pause.
    pub pauses: u64,
}
/// Whether a physical iPhone or iPad on USB gets agent control without a person's grant (its UDID).
pub type UsbControlDefault = Arc<dyn Fn(&str) -> bool + Send + Sync>;
/// One entry per UDID, the USB one when a device shows on both USB and Wi-Fi (its Wi-Fi host is kept),
/// so the USB default and the device list never depend on the order discovery reported them in.
fn prefer_usb(devices: Vec<PhysicalDeviceInfo>) -> Vec<PhysicalDeviceInfo> {
    let mut out: Vec<PhysicalDeviceInfo> = Vec::with_capacity(devices.len());
    for device in devices {
        match out
            .iter_mut()
            .find(|o| o.udid.eq_ignore_ascii_case(&device.udid))
        {
            Some(kept)
                if kept.transport != TransportKind::Usb
                    && device.transport == TransportKind::Usb =>
            {
                let wifi_host = kept.wifi_host.take();
                *kept = device;
                if kept.wifi_host.is_none() {
                    kept.wifi_host = wifi_host;
                }
            }
            Some(_) => {}
            None => out.push(device),
        }
    }
    out
}
/// Complete listings in a row without a device before its control sessions end.
const ABSENT_AFTER_LISTINGS: u8 = 2;
struct LiveTouchAuth<'a> {
    source: InputSource,
    owner: &'a str,
    conn_id: u64,
    start_agent_epoch: u64,
    control_lease_id: Option<&'a str>,
}
#[derive(Debug, Clone)]
struct ActiveLiveTouch {
    source: InputSource,
    conn_id: u64,
    owner: String,
    control_epoch: u64,
    orientation: Orientation,
}
pub struct PhysicalIosService {
    backend: Arc<dyn PhysicalIosBackend>,
    policies: StdMutex<HashMap<String, DevicePolicy>>,
    usb_control_default: StdMutex<Option<UsbControlDefault>>,
    wifi_hosts: StdMutex<BoundedWifiHosts>,
    tailnet: TailnetGate,
    /// Grows each time a person turns a tailnet address off.
    tailnet_turned_off: AtomicU64,
    control_epochs: StdMutex<HashMap<String, u64>>,
    locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
    screenshot_locks: StdMutex<HashMap<String, Arc<Mutex<()>>>>,
    screenshots: screenshot_flight::ScreenshotFlights,
    operator_screenshots: screenshot_flight::ScreenshotFlights,
    idle: IdleReclaimer,
    leases: StdMutex<ControlLockTable>,
    observations: StdMutex<HashMap<String, ObserveResult>>,
    active_live_touches: StdMutex<HashMap<(String, u8), ActiveLiveTouch>>,
    extra_blocked: Vec<String>,
    block_sensitive_apps: AtomicBool,
    protected_apps: std::sync::RwLock<goat2_contracts::PhoneProtectedApps>,
    revocations: revocation::RevocationHub,
    /// Complete listings in a row each known device has been missing from.
    missing_listings: StdMutex<HashMap<String, u8>>,
    /// Devices whose control ended here but whose sidecar has not confirmed it yet.
    pending_revokes: StdMutex<std::collections::HashSet<String>>,
    agent_revocation_epoch: AtomicU64,
    shutting_down: AtomicBool,
    last_list_activity: StdMutex<Option<Instant>>,
    list_idle_close_after: Duration,
    has_device_activity: AtomicBool,
    activity_gate: RwLock<()>,
}
impl PhysicalIosService {
    pub fn new(backend: Arc<dyn PhysicalIosBackend>) -> Self {
        Self::with_config(backend, IdleReclaimConfig::default(), vec![])
    }
    pub fn with_config(
        backend: Arc<dyn PhysicalIosBackend>,
        config: IdleReclaimConfig,
        extra_blocked: Vec<String>,
    ) -> Self {
        let list_idle_close_after = config.tunnel_close_after;
        Self {
            backend,
            policies: StdMutex::new(HashMap::new()),
            usb_control_default: StdMutex::new(None),
            wifi_hosts: StdMutex::new(BoundedWifiHosts::default()),
            tailnet: TailnetGate::default(),
            tailnet_turned_off: AtomicU64::new(0),
            control_epochs: StdMutex::new(HashMap::new()),
            locks: StdMutex::new(HashMap::new()),
            screenshot_locks: StdMutex::new(HashMap::new()),
            screenshots: screenshot_flight::ScreenshotFlights::default(),
            operator_screenshots: screenshot_flight::ScreenshotFlights::default(),
            idle: IdleReclaimer::new(config),
            leases: StdMutex::new(ControlLockTable::default()),
            observations: StdMutex::new(HashMap::new()),
            active_live_touches: StdMutex::new(HashMap::new()),
            extra_blocked,
            block_sensitive_apps: AtomicBool::new(false),
            protected_apps: Default::default(),
            revocations: revocation::RevocationHub::new(),
            missing_listings: StdMutex::new(HashMap::new()),
            pending_revokes: StdMutex::new(std::collections::HashSet::new()),
            agent_revocation_epoch: AtomicU64::new(0),
            shutting_down: AtomicBool::new(false),
            last_list_activity: StdMutex::new(None),
            list_idle_close_after,
            has_device_activity: AtomicBool::new(false),
            activity_gate: RwLock::new(()),
        }
    }
    fn lock(&self, id: &str) -> Arc<Mutex<()>> {
        self.locks
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone()
    }
    fn screenshot_lock(&self, id: &str) -> Arc<Mutex<()>> {
        self.screenshot_locks
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone()
    }
    fn ensure(&self, id: &str, control: bool) -> Result<(), PhysicalIosError> {
        self.ensure_for(id, control, InputSource::Agent)
    }
    fn ensure_for(
        &self,
        id: &str,
        control: bool,
        source: InputSource,
    ) -> Result<(), PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        let p = self.device_policy(id);
        if p.paused || (source == InputSource::Agent && self.backend.is_privacy_curtain_active(id))
        {
            return Err(PhysicalIosError::DevicePaused);
        }
        if control && !p.allow_control {
            return Err(PhysicalIosError::ControlDisabled);
        }
        Ok(())
    }
    fn control_epoch(&self, id: &str) -> u64 {
        self.control_epochs
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or(0)
    }
    fn bump_control_epoch(&self, id: &str) -> u64 {
        let mut epochs = self.control_epochs.lock().unwrap();
        let entry = epochs.entry(id.into()).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }
    fn revoke(&self) {
        self.revocations.revoke_all();
    }
    fn revoke_device(&self, id: &str) {
        self.revocations.revoke_device(id);
    }
    fn clear_active_live_touches_for_device(&self, id: &str) {
        self.active_live_touches
            .lock()
            .unwrap()
            .retain(|(udid, _), _| udid != id);
    }
    fn clear_all_active_live_touches(&self) {
        self.active_live_touches.lock().unwrap().clear();
    }
    pub(crate) fn revoke_sessions(&self) {
        self.revoke();
    }
    pub(crate) fn agent_revocation_epoch(&self) -> u64 {
        self.agent_revocation_epoch.load(Ordering::Acquire)
    }
    pub(crate) async fn revoke_agent_sessions_and_fence(&self) {
        let fenced: Vec<(String, u64)> = {
            let mut leases = self.leases.lock().unwrap();
            self.agent_revocation_epoch.fetch_add(1, Ordering::AcqRel);
            self.clear_all_active_live_touches();
            self.revoke();
            let mut ids = std::collections::BTreeSet::new();
            ids.extend(self.policies.lock().unwrap().keys().cloned());
            ids.extend(self.control_epochs.lock().unwrap().keys().cloned());
            ids.extend(self.locks.lock().unwrap().keys().cloned());
            ids.into_iter()
                .map(|udid| {
                    let epoch = self.bump_control_epoch(&udid);
                    leases.revoke_udid(&udid);
                    (udid, epoch)
                })
                .collect()
        };
        futures_util::future::join_all(
            fenced
                .iter()
                .map(|(udid, epoch)| self.backend.revoke_control(udid, *epoch)),
        )
        .await;
    }
    pub(crate) fn ensure_agent_not_revoked(
        &self,
        owner: &str,
        epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        if owner != "operator" && self.agent_revocation_epoch.load(Ordering::Acquire) != epoch {
            return Err(PhysicalIosError::Unauthorized);
        }
        Ok(())
    }
    fn ensure_running(&self) -> Result<(), PhysicalIosError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(PhysicalIosError::SidecarUnavailable("shutting down".into()));
        }
        Ok(())
    }
    pub fn subscribe_revocations(&self) -> watch::Receiver<u64> {
        self.revocations.subscribe_all()
    }
    /// Signals that end this device's sockets: its own (pause, control off, unplug) and the
    /// service-wide ones. `id` must be canonical (`validate_udid`).
    pub fn subscribe_device_revocations(&self, id: &str) -> Revocations {
        self.revocations.subscribe(id)
    }
    pub fn block_sensitive_apps(&self) -> bool {
        self.block_sensitive_apps.load(Ordering::Acquire)
    }
    pub fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
        self.clear_all_active_live_touches();
        self.backend.set_block_sensitive_apps(enabled);
    }
    /// Sets who decides whether a USB device gets agent control on discovery (the device service: on
    /// unless a person revoked it). Without it every device starts read-only, as before.
    pub fn set_usb_control_default(&self, decide: UsbControlDefault) {
        *self
            .usb_control_default
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(decide);
    }
    /// Applies the USB default after a discovery pass (plan 2026-12-09 S12): a USB device with no policy,
    /// or whose automatic control ended when it left USB, gets control when the default allows it; an
    /// automatic control whose device is no longer on USB (now Wi-Fi only, or gone) ends at once: its
    /// epoch is bumped, leases and live touches are revoked and its HID is released. A person's own
    /// choices (Disable, Enable) and pauses are never changed here. Before the first pass nothing is
    /// granted, so a device opened before discovery stays read-only.
    async fn apply_usb_control_default(&self, devices: &[PhysicalDeviceInfo]) {
        let Some(decide) = self
            .usb_control_default
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        else {
            return;
        };
        // Keyed like a person's choice (`validate_udid` upper-cases), so both meet in one policy.
        // Never auto-grant USB control to a device whose Developer Mode is disabled (#6351).
        let usb: std::collections::HashSet<String> = devices
            .iter()
            .filter(|d| d.transport == TransportKind::Usb && d.developer_mode != Some(false))
            .map(|d| d.udid.to_ascii_uppercase())
            .collect();
        let allowed: Vec<&String> = usb.iter().filter(|udid| decide(udid)).collect();
        let mut ended = Vec::new();
        {
            let mut policies = self.policies.lock().unwrap();
            for udid in allowed {
                let policy = policies.entry(udid.clone()).or_insert(DevicePolicy {
                    allow_control: false,
                    paused: false,
                    auto_usb: true,
                    pauses: 0,
                });
                if policy.auto_usb {
                    policy.allow_control = true;
                }
            }
            for (udid, policy) in policies.iter_mut() {
                if policy.auto_usb && policy.allow_control && !usb.contains(udid) {
                    policy.allow_control = false;
                    ended.push(udid.clone());
                }
            }
        }
        for udid in ended {
            self.end_device_control(&udid).await;
        }
    }
    /// Ends every control session on one device: epoch, live touches, leases, open sockets, then the
    /// sidecar's lease and HID. The person's policy is left alone. A sidecar that does not confirm
    /// keeps the device in `pending_revokes`, and the next listing asks again.
    async fn end_device_control(&self, udid: &str) {
        let epoch = self.bump_control_epoch(udid);
        self.clear_active_live_touches_for_device(udid);
        self.leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .revoke_udid(udid);
        self.revoke_device(udid);
        self.pending_revokes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(udid.to_owned());
        self.confirm_revoke(udid, epoch).await;
        let _ = self.backend.release_hid(udid).await;
    }
    async fn confirm_revoke(&self, udid: &str, epoch: u64) {
        match self.backend.revoke_control(udid, epoch).await {
            Ok(()) => {
                self.pending_revokes
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(udid);
            }
            Err(err) => tracing::warn!(
                code = err.code(),
                "ending control failed at the sidecar; the next listing retries"
            ),
        }
    }
    /// After a complete listing: retries unconfirmed revokes, then ends the control sessions of a
    /// device missing from two listings in a row. One missed listing (a Wi-Fi dropout) changes
    /// nothing, and a person's permission survives, so a replug only needs a new claim.
    async fn end_absent_device_control(&self, devices: &[PhysicalDeviceInfo]) {
        let present: std::collections::HashSet<String> = devices
            .iter()
            .map(|d| d.udid.to_ascii_uppercase())
            .collect();
        let pending: Vec<String> = self
            .pending_revokes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .cloned()
            .collect();
        for udid in pending {
            let epoch = self.control_epoch(&udid);
            self.confirm_revoke(&udid, epoch).await;
        }
        let gone: Vec<String> = {
            let mut missing = self
                .missing_listings
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            for udid in &present {
                missing.insert(udid.clone(), 0);
            }
            for (udid, count) in missing.iter_mut() {
                if !present.contains(udid) {
                    *count += 1;
                }
            }
            let gone = missing
                .iter()
                .filter(|(_, count)| **count >= ABSENT_AFTER_LISTINGS)
                .map(|(udid, _)| udid.clone())
                .collect();
            missing.retain(|_, count| *count < ABSENT_AFTER_LISTINGS);
            gone
        };
        for udid in gone {
            // Automatic USB control already ended on the first listing without the device.
            if self.device_policy(&udid).allow_control {
                self.end_device_control(&udid).await;
            }
        }
    }
    pub fn device_policy(&self, id: &str) -> DevicePolicy {
        self.policies
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or_default()
    }
    pub async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.list_devices_inner(None).await
    }
    async fn list_devices_inner(
        &self,
        stream_for: Option<&str>,
    ) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        self.ensure_running()?;
        let mut devices = prefer_usb(match stream_for {
            Some(id) => self.backend.list_devices_for_stream(id).await?,
            None => self.backend.list_devices().await?,
        });
        // A listing for one stream may be partial, so only a full one says a device is gone.
        if stream_for.is_none() {
            self.end_absent_device_control(&devices).await;
        }
        self.apply_usb_control_default(&devices).await;
        self.ensure_running()?;
        *self.last_list_activity.lock().unwrap() = Some(Instant::now());
        for d in &mut devices {
            let p = self.device_policy(&d.udid);
            d.paused = p.paused || self.backend.is_privacy_curtain_active(&d.udid);
            d.allow_control = p.allow_control && d.developer_mode != Some(false);
            if let Some(host) = self
                .wifi_hosts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&d.udid)
            {
                d.wifi_host = Some(host);
            }
        }
        Ok(devices)
    }

    /// Returns `true` when any `physical-ios-service` control lease on `id` is stale/idle and
    /// safe to release via CAS without preempting an active human touch or paused device.
    pub async fn can_reclaim_stale_service_lease(&self, id: &str) -> bool {
        let Ok(id) = validate_udid(id) else {
            return false;
        };
        if self.ensure_running().is_err() {
            return false;
        }
        let policy = self.device_policy(&id);
        if policy.paused || !policy.allow_control {
            return false;
        }
        self.backend.can_reclaim_stale_service_lease(&id).await
    }

    /// Checks whether a physical iOS device is ready to open (`device.open`), refusing with
    /// [`PhysicalIosError::DeveloperModeDisabled`] when Developer Mode is off (#6351).
    pub async fn check_open_readiness(&self, id: &str) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure_running()?;
        let res = self.backend.check_open_readiness(&id).await;
        if matches!(res, Err(PhysicalIosError::DeveloperModeDisabled)) {
            let revoked = {
                let mut policies = self.policies.lock().unwrap_or_else(|p| p.into_inner());
                policies.get_mut(&id).is_some_and(|policy| {
                    if policy.auto_usb && policy.allow_control {
                        policy.allow_control = false;
                        true
                    } else {
                        false
                    }
                })
            };
            if revoked {
                self.end_device_control(&id).await;
            }
        }
        res
    }
    pub(crate) async fn operator_screenshot(
        &self,
        id: &str,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        self.capture(id, InputSource::Operator).await
    }
    pub async fn screenshot_png(&self, id: &str) -> Result<Vec<u8>, PhysicalIosError> {
        self.capture(id, InputSource::Agent)
            .await
            .map(|(png, _)| png)
    }
    async fn capture(
        &self,
        id: &str,
        source: InputSource,
    ) -> Result<PhysicalScreenshot, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure_for(&id, false, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        // Serialize on the same device lock, but never share operator pixels with agent waiters.
        let flights = match source {
            InputSource::Agent => &self.screenshots,
            InputSource::Operator => &self.operator_screenshots,
        };
        let shot = flights
            .run(&id, || async {
                let lock = self.screenshot_lock(&id);
                let _guard = lock.lock().await;
                self.ensure_for(&id, false, source)?;
                match source {
                    InputSource::Agent => {
                        self.ensure_agent_may_see(&id).await?;
                        let png = self.backend.screenshot_png(&id).await?;
                        self.ensure_agent_may_see(&id).await?;
                        Ok((png, None))
                    }
                    InputSource::Operator => self.backend.operator_screenshot(&id).await,
                }
            })
            .await?;
        self.ensure_for(&id, false, source)?;
        Ok(shot)
    }
    pub async fn observe(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.observe_inner(id, opts).await
    }
    async fn observe_inner(
        &self,
        id: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let shot_lock = opts.include_image.then(|| self.screenshot_lock(&id));
        let _shot_guard = match shot_lock.as_ref() {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        self.ensure(&id, false)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        let result = self.backend.observe(&id, opts).await?;
        self.observations
            .lock()
            .unwrap()
            .insert(id.clone(), result.clone());
        self.idle.record_activity_at(&id, Instant::now());
        Ok(result)
    }
    pub async fn wait_stable(
        &self,
        id: &str,
        opts: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.wait_stable(&id, opts).await
    }
    pub async fn wait_auth(
        &self,
        id: &str,
        opts: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.wait_auth(&id, opts).await
    }
    pub async fn pair_wifi_with_host(
        &self,
        id: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let request = PairWifiRequest {
            wifi_host: wifi_host.map(str::to_owned),
            ..Default::default()
        };
        self.pair_wifi_as_asked(id, &request).await
    }
    /// Pairs as a person asked. The caller made sure that a person asked for a tailnet address or
    /// a new trust.
    pub async fn pair_wifi_as_asked(
        &self,
        id: &str,
        request: &PairWifiRequest,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        let turned_off = self.tailnet_turned_off.load(Ordering::Acquire);
        let verified = request.verify(&self.tailnet).await?;
        let result = self
            .backend
            .pair_verified_wifi(&id, verified.as_ref(), request.renew_trust)
            .await?;
        let asked = verified.as_ref().map(VerifiedWifiHost::host);
        if result.paired
            && let Some(addr) = result.address.as_deref().or(asked)
            && (validate_lan_wifi_host(addr).is_ok() || asked == Some(addr))
        {
            self.wifi_hosts
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(id.clone(), addr.to_owned());
        }
        if verified.is_some_and(|host| host.is_tailnet())
            && self.tailnet_turned_off.load(Ordering::Acquire) != turned_off
        {
            // The person turned it off while this pairing was running.
            self.forget_tailnet_host(&id).await?;
            return Err(PhysicalIosError::RemoteVpnBlocked);
        }
        Ok(result)
    }
    /// Stops using the tailnet address of a device. An address on the local network stays.
    pub async fn forget_tailnet_host(&self, id: &str) -> Result<(), PhysicalIosError> {
        self.tailnet_turned_off.fetch_add(1, Ordering::AcqRel);
        let used = self
            .wifi_hosts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .forget_tailnet(id);
        let forgotten = self.backend.forget_tailnet_host(id);
        if !used {
            return Ok(());
        }
        // Also ends a stream or tunnel that is open to that address.
        self.backend.close_tunnel(id).await?;
        if forgotten {
            return Ok(());
        }
        Err(PhysicalIosError::UpstreamError(
            "The iPhone helper can not forget an address. Remove the iPhone from the tailnet to end access."
                .into(),
        ))
    }
    #[cfg(test)]
    pub(crate) fn with_tailnet(mut self, tailnet: TailnetGate) -> Self {
        self.tailnet = tailnet;
        self
    }
    pub async fn pair_wifi(&self, id: &str) -> Result<PairWifiResult, PhysicalIosError> {
        self.pair_wifi_with_host(id, None).await
    }
    pub async fn list_apps(&self, id: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        Ok(self.mark_blocked_apps(self.backend.list_apps(&id).await?))
    }
    pub async fn springboard_icons(
        &self,
        id: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.springboard_icons(&id).await
    }
    pub async fn ax_elements(&self, id: &str) -> Result<serde_json::Value, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, false)?;
        self.backend.ax_elements(&id).await
    }
    pub fn acquire_control_lock(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        self.acquire_control_lock_at(id, owner, ttl, Instant::now())
    }
    pub(crate) fn acquire_control_lock_with_agent_epoch(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
        agent_epoch: u64,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        let mut leases = self.leases.lock().unwrap();
        self.ensure_agent_not_revoked(owner, agent_epoch)?;
        self.control_epochs
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_insert(0);
        leases.acquire_at(&id, owner, ttl, Instant::now())
    }
    pub fn acquire_control_lock_at(
        &self,
        id: &str,
        owner: &str,
        ttl: u64,
        now: Instant,
    ) -> Result<ControlLockLease, PhysicalIosError> {
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        let mut leases = self.leases.lock().unwrap();
        self.control_epochs
            .lock()
            .unwrap()
            .entry(id.clone())
            .or_insert(0);
        leases.acquire_at(&id, owner, ttl, now)
    }
    pub fn release_control_lock(
        &self,
        id: &str,
        owner: &str,
        lease: &str,
    ) -> Result<(), PhysicalIosError> {
        self.release_control_lock_at(id, owner, lease, Instant::now())
    }
    pub fn release_control_lock_at(
        &self,
        id: &str,
        owner: &str,
        lease: &str,
        now: Instant,
    ) -> Result<(), PhysicalIosError> {
        let id = validate_udid(id)?;
        self.leases
            .lock()
            .unwrap()
            .release_at(&id, owner, lease, now)
    }
    pub async fn execute_action(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action_at(id, owner, request, Instant::now())
            .await
    }
    /// A lock-only refusal supplies no foreground hints. Operators may still try HID.
    /// All other failures and all agent refusals propagate.
    async fn input_foreground(
        &self,
        id: &str,
        source: InputSource,
    ) -> Result<Option<ForegroundState>, PhysicalIosError> {
        match self.backend.input_foreground(id, source).await {
            Err(PhysicalIosError::DeviceLocked | PhysicalIosError::LockStateUnknown)
                if source == InputSource::Operator =>
            {
                Ok(None)
            }
            result => result.map(Some),
        }
    }
    pub(crate) async fn operator_action(
        &self,
        id: &str,
        request: PhysicalActionRequest,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action_at_epoch(
            id,
            "operator",
            request,
            Instant::now(),
            self.agent_revocation_epoch(),
            InputSource::Operator,
        )
        .await
    }
    pub(crate) async fn execute_action_with_agent_epoch(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        agent_epoch: u64,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action_at_epoch(
            id,
            owner,
            request,
            Instant::now(),
            agent_epoch,
            InputSource::Agent,
        )
        .await
    }
    /// The device can change foreground after the check and before the HID event; the device-side race cannot be eliminated here.
    pub async fn execute_action_at(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        now: Instant,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        let start_agent_epoch = self.agent_revocation_epoch.load(Ordering::Acquire);
        self.execute_action_at_epoch(
            id,
            owner,
            request,
            now,
            start_agent_epoch,
            InputSource::Agent,
        )
        .await
    }
    async fn execute_action_at_epoch(
        &self,
        id: &str,
        owner: &str,
        request: PhysicalActionRequest,
        now: Instant,
        start_agent_epoch: u64,
        source: InputSource,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        let start_epoch = self.control_epoch(&id);
        self.ensure_for(&id, true, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, now);
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        // Started in the background: an action never waits on the power-assertion call.
        self.idle.kick_keep_awake(&id, self.backend.clone());
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        if self.control_epoch(&id) != start_epoch {
            return Err(if self.device_policy(&id).paused {
                PhysicalIosError::DevicePaused
            } else {
                PhysicalIosError::ControlDisabled
            });
        }
        self.ensure_for(&id, true, source)?;
        self.leases.lock().unwrap().verify_holder_at(
            &id,
            owner,
            request.control_lease_id.as_deref(),
            now,
        )?;
        // Sensitive-app blocking guards agents. The person may open and use any app, banking and
        // authenticator apps included (owner mandate 2026-12-16).
        let blocked = |bundle: &str| source == InputSource::Agent && self.blocks_for_agents(bundle);
        let requested_orientation = request.orientation;
        let (mut command, orientation) = {
            let observations = self.observations.lock().unwrap();
            let obs = observations.get(&id);
            if let Some(expected) = request.expected_observation_id.as_ref()
                && obs.is_none_or(|o| &o.observation_id != expected)
            {
                return Err(PhysicalIosError::StaleScreen);
            }
            // Normalized coordinates are relative to the screen as last observed, so the HID
            // rotation follows the caller's explicit orientation, else the last observation.
            let orientation = requested_orientation
                .or_else(|| obs.map(|o| o.geometry.orientation))
                .unwrap_or(Orientation::Portrait);
            (
                resolve_action_command(request.command, obs, false, &[])?,
                orientation,
            )
        };
        if let PhysicalInputCommand::LaunchApp { bundle_id } = &command
            && blocked(bundle_id)
        {
            return Err(PhysicalIosError::BlockedBundle);
        }
        let fg = self.input_foreground(&id, source).await?;
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        // Re-check revocation & control epoch AFTER awaiting foreground_state so a concurrent
        // pause() or set_control_mode(false) aborts before any HID event can be injected.
        if self.control_epoch(&id) != start_epoch {
            return Err(if self.device_policy(&id).paused {
                PhysicalIosError::DevicePaused
            } else {
                PhysicalIosError::ControlDisabled
            });
        }
        self.ensure_for(&id, true, source)?;
        self.leases.lock().unwrap().verify_holder_at(
            &id,
            owner,
            request.control_lease_id.as_deref(),
            now,
        )?;
        if source == InputSource::Agent && fg.as_ref().is_some_and(|f| f.locked) {
            return Err(PhysicalIosError::DeviceLocked);
        }
        // Agents always fail closed on incoming calls; the person may answer or decline them.
        if source == InputSource::Agent && fg.as_ref().is_some_and(|f| f.incoming_call_detected) {
            return Err(PhysicalIosError::IncomingCallActive);
        }
        // Sensitive-app blocking is opt-in (default false for hands-free execution); when enabled,
        // enforce blocked-bundle refusal on reported foreground bundles and app launches by agents.
        if source == InputSource::Agent
            && let Some(fg) = fg.as_ref()
        {
            self.agent_may_meet(fg)?;
        }
        let mut banner_dismissed = false;
        if request.banner_guard
            && fg.as_ref().is_some_and(|f| f.top_banner_detected)
            && matches!(&command,PhysicalInputCommand::Tap{y,..} if is_top_banner_tap(*y))
        {
            self.backend
                .send_input_for(
                    &id,
                    PhysicalInputCommand::Swipe {
                        x1: 0.5,
                        y1: 0.1,
                        x2: 0.5,
                        y2: 0.0,
                        duration_ms: 250,
                    },
                    start_epoch,
                    Orientation::Portrait,
                    source,
                )
                .await?;
            banner_dismissed = true;
            // Re-check revocation right before the final HID tap after banner dismissal.
            if self.control_epoch(&id) != start_epoch {
                return Err(if self.device_policy(&id).paused {
                    PhysicalIosError::DevicePaused
                } else {
                    PhysicalIosError::ControlDisabled
                });
            }
            self.ensure_for(&id, true, source)?;
        }
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        let text_strategy = if let PhysicalInputCommand::TypeText { text, strategy } = &mut command
        {
            let s = match *strategy {
                Some(TextInputStrategy::AsciiHid) if text.is_ascii() => TextInputStrategy::AsciiHid,
                Some(TextInputStrategy::PasteboardCmdV) => TextInputStrategy::PasteboardCmdV,
                _ => select_text_input_strategy(text),
            };
            *strategy = Some(s);
            Some(s)
        } else {
            None
        };
        match command {
            PhysicalInputCommand::LaunchApp { bundle_id } => {
                let canonical = validate_bundle_id(&bundle_id)?;
                if blocked(&canonical) {
                    return Err(PhysicalIosError::BlockedBundle);
                }
                self.backend
                    .launch_app_for(&id, &canonical, start_epoch, source)
                    .await?
            }
            other => {
                self.backend
                    .send_input_for(&id, other, start_epoch, orientation, source)
                    .await?
            }
        };
        self.idle.record_activity_at(&id, now);
        let observation = if request.observe_after {
            if request.settle_before_observe {
                self.backend
                    .wait_stable(
                        &id,
                        WaitStableOptions {
                            stable_ms: 500,
                            timeout_ms: 5000,
                            diff_threshold: 0.01,
                        },
                    )
                    .await?;
            }
            let options = request.observe_options.unwrap_or_default();
            match source {
                InputSource::Agent => match self.observe_for_agent_inner(&id, options).await {
                    // The action was sent. Only what it brought up is withheld.
                    Err(PhysicalIosError::BlockedBundle | PhysicalIosError::ForegroundUnknown) => {
                        None
                    }
                    seen => Some(seen?),
                },
                InputSource::Operator => Some(self.observe_inner(&id, options).await?),
            }
        } else {
            None
        };
        Ok(PhysicalActionResult {
            action_applied: true,
            banner_dismissed,
            text_strategy,
            observation,
        })
    }
    pub async fn send_live_touch(
        &self,
        id: &str,
        owner: &str,
        event: PhysicalLiveTouchEvent,
    ) -> Result<(), PhysicalIosError> {
        let start_agent_epoch = self.agent_revocation_epoch.load(Ordering::Acquire);
        self.send_live_touch_for_connection_at_epoch(
            id,
            LiveTouchAuth {
                source: InputSource::Agent,
                owner,
                conn_id: 0,
                start_agent_epoch,
                control_lease_id: None,
            },
            event,
            Instant::now(),
        )
        .await
    }
    pub(crate) async fn send_socket_touch(
        &self,
        id: &str,
        owner: &str,
        event: PhysicalLiveTouchEvent,
        agent_epoch: u64,
        source: InputSource,
        conn_id: u64,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch_for_connection_at_epoch(
            id,
            LiveTouchAuth {
                owner,
                conn_id,
                start_agent_epoch: agent_epoch,
                control_lease_id: None,
                source,
            },
            event,
            Instant::now(),
        )
        .await
    }
    #[cfg(test)]
    pub(crate) async fn send_live_touch_at_epoch(
        &self,
        id: &str,
        owner: &str,
        event: PhysicalLiveTouchEvent,
        now: Instant,
        start_agent_epoch: u64,
        control_lease_id: Option<&str>,
    ) -> Result<(), PhysicalIosError> {
        self.send_live_touch_for_connection_at_epoch(
            id,
            LiveTouchAuth {
                source: InputSource::Agent,
                owner,
                conn_id: 0,
                start_agent_epoch,
                control_lease_id,
            },
            event,
            now,
        )
        .await
    }
    async fn send_live_touch_for_connection_at_epoch(
        &self,
        id: &str,
        auth: LiveTouchAuth<'_>,
        event: PhysicalLiveTouchEvent,
        now: Instant,
    ) -> Result<(), PhysicalIosError> {
        let LiveTouchAuth {
            source,
            owner,
            conn_id,
            start_agent_epoch,
            control_lease_id,
        } = auth;
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        event.validate()?;
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        let start_epoch = self.control_epoch(&id);
        self.ensure_for(&id, true, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, now);
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
        if self.control_epoch(&id) != start_epoch {
            return Err(if self.device_policy(&id).paused {
                PhysicalIosError::DevicePaused
            } else {
                PhysicalIosError::ControlDisabled
            });
        }
        self.ensure_for(&id, true, source)?;
        self.leases
            .lock()
            .unwrap()
            .verify_holder_at(&id, owner, control_lease_id, now)?;

        let contact_id = event.contact_id();
        match &event {
            PhysicalLiveTouchEvent::TouchBegin { orientation, .. } => {
                if let Some(existing) = self
                    .active_live_touches
                    .lock()
                    .unwrap()
                    .get(&(id.clone(), contact_id))
                    && (existing.conn_id != conn_id || existing.owner != owner)
                {
                    return Err(PhysicalIosError::ControlLockHeld);
                }
                let effective_orientation = orientation
                    .or_else(|| {
                        self.observations
                            .lock()
                            .unwrap()
                            .get(&id)
                            .map(|o| o.geometry.orientation)
                    })
                    .unwrap_or(Orientation::Portrait);
                // Always perform a fresh foreground check at TouchBegin (zero stale bypass window),
                // while TouchMove/TouchEnd/TouchCancel remain strictly O(1) with zero AX/foreground calls.
                let fg = match self.input_foreground(&id, source).await {
                    Ok(fg) => fg,
                    Err(err) => {
                        if err == PhysicalIosError::LockStateUnknown {
                            self.clear_active_live_touches_for_device(&id);
                        }
                        return Err(err);
                    }
                };
                self.ensure_agent_not_revoked(owner, start_agent_epoch)?;
                if self.control_epoch(&id) != start_epoch {
                    return Err(if self.device_policy(&id).paused {
                        PhysicalIosError::DevicePaused
                    } else {
                        PhysicalIosError::ControlDisabled
                    });
                }
                self.ensure_for(&id, true, source)?;
                self.leases
                    .lock()
                    .unwrap()
                    .verify_holder_at(&id, owner, control_lease_id, now)?;
                if source == InputSource::Agent && fg.as_ref().is_some_and(|f| f.locked) {
                    self.clear_active_live_touches_for_device(&id);
                    return Err(PhysicalIosError::DeviceLocked);
                }
                if fg.as_ref().is_some_and(|f| f.incoming_call_detected) {
                    self.clear_active_live_touches_for_device(&id);
                    return Err(PhysicalIosError::IncomingCallActive);
                }
                if source == InputSource::Agent
                    && let Some(fg) = fg.as_ref()
                    && let Err(refused) = self.agent_may_meet(fg)
                {
                    self.clear_active_live_touches_for_device(&id);
                    return Err(refused);
                }
                // Cancel-safe: record the active contact BEFORE awaiting send_live_touch so a
                // mid-await cancellation on revocation/disconnect still sees and cancels it.
                self.active_live_touches.lock().unwrap().insert(
                    (id.clone(), contact_id),
                    ActiveLiveTouch {
                        source,
                        conn_id,
                        owner: owner.to_owned(),
                        control_epoch: start_epoch,
                        orientation: effective_orientation,
                    },
                );
                if let Err(err) = self
                    .backend
                    .send_live_touch_for(&id, event, start_epoch, effective_orientation, source)
                    .await
                {
                    let mut active = self.active_live_touches.lock().unwrap();
                    if active
                        .get(&(id.clone(), contact_id))
                        .is_some_and(|e| e.conn_id == conn_id && e.control_epoch == start_epoch)
                    {
                        active.remove(&(id.clone(), contact_id));
                    }
                    return Err(err);
                }
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchMove { orientation, .. } => {
                // O(1) policy + epoch + active-touch validation only: ZERO foreground_state()/AX calls.
                let active = self
                    .active_live_touches
                    .lock()
                    .unwrap()
                    .get(&(id.clone(), contact_id))
                    .cloned();
                let Some(active) = active else {
                    return Err(PhysicalIosError::InvalidInput(
                        "no active touch for contact".into(),
                    ));
                };
                if active.control_epoch != start_epoch {
                    self.active_live_touches
                        .lock()
                        .unwrap()
                        .remove(&(id.clone(), contact_id));
                    return Err(if self.device_policy(&id).paused {
                        PhysicalIosError::DevicePaused
                    } else {
                        PhysicalIosError::ControlDisabled
                    });
                }
                if active.owner != owner || active.conn_id != conn_id {
                    return Err(PhysicalIosError::ControlLockHeld);
                }
                let effective_orientation = orientation.unwrap_or(active.orientation);
                self.backend
                    .send_live_touch_for(&id, event, start_epoch, effective_orientation, source)
                    .await?;
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchEnd { orientation, .. } => {
                // O(1) policy + epoch + active-touch validation only: ZERO foreground_state()/AX calls.
                // Cancel-safe: look up WITHOUT removing before awaiting send_live_touch so a mid-await
                // cancellation still leaves the contact tracked for WS-exit TouchCancel + release_hid.
                let active = self
                    .active_live_touches
                    .lock()
                    .unwrap()
                    .get(&(id.clone(), contact_id))
                    .cloned();
                let Some(active) = active else {
                    return Err(PhysicalIosError::InvalidInput(
                        "no active touch for contact".into(),
                    ));
                };
                if active.control_epoch != start_epoch {
                    self.active_live_touches
                        .lock()
                        .unwrap()
                        .remove(&(id.clone(), contact_id));
                    return Err(if self.device_policy(&id).paused {
                        PhysicalIosError::DevicePaused
                    } else {
                        PhysicalIosError::ControlDisabled
                    });
                }
                if active.owner != owner || active.conn_id != conn_id {
                    return Err(PhysicalIosError::ControlLockHeld);
                }
                let effective_orientation = orientation.unwrap_or(active.orientation);
                self.backend
                    .send_live_touch_for(&id, event, start_epoch, effective_orientation, source)
                    .await?;
                {
                    let mut touches = self.active_live_touches.lock().unwrap();
                    if touches
                        .get(&(id.clone(), contact_id))
                        .is_some_and(|e| e.conn_id == conn_id && e.control_epoch == start_epoch)
                    {
                        touches.remove(&(id.clone(), contact_id));
                    }
                }
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchCancel { .. } => {
                // O(1) policy + epoch + active-touch validation only: ZERO foreground_state()/AX calls.
                // Cancel-safe: remove ONLY AFTER send_live_touch completes.
                let active = self
                    .active_live_touches
                    .lock()
                    .unwrap()
                    .get(&(id.clone(), contact_id))
                    .cloned();
                let Some(active) = active else {
                    return Err(PhysicalIosError::InvalidInput(
                        "no active touch for contact".into(),
                    ));
                };
                if active.control_epoch != start_epoch {
                    self.active_live_touches
                        .lock()
                        .unwrap()
                        .remove(&(id.clone(), contact_id));
                    return Err(if self.device_policy(&id).paused {
                        PhysicalIosError::DevicePaused
                    } else {
                        PhysicalIosError::ControlDisabled
                    });
                }
                if active.owner != owner || active.conn_id != conn_id {
                    return Err(PhysicalIosError::ControlLockHeld);
                }
                self.backend
                    .send_live_touch_for(&id, event, start_epoch, active.orientation, source)
                    .await?;
                {
                    let mut touches = self.active_live_touches.lock().unwrap();
                    if touches
                        .get(&(id.clone(), contact_id))
                        .is_some_and(|e| e.conn_id == conn_id && e.control_epoch == start_epoch)
                    {
                        touches.remove(&(id.clone(), contact_id));
                    }
                }
                self.idle.record_activity_at(&id, now);
                Ok(())
            }
        }
    }
    pub(crate) async fn cancel_active_live_touches_for_connection(
        &self,
        id: &str,
        conn_id: u64,
        abnormal_exit: bool,
    ) {
        let Ok(id) = validate_udid(id) else {
            return;
        };
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        let to_cancel: Vec<_> = {
            let mut active = self.active_live_touches.lock().unwrap();
            let keys: Vec<(String, u8)> = active
                .iter()
                .filter(|((udid, _), entry)| udid == &id && entry.conn_id == conn_id)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter()
                .filter_map(|k| active.remove(&k).map(|entry| (k.1, entry)))
                .collect()
        };
        if to_cancel.is_empty() || self.shutting_down.load(Ordering::Acquire) {
            return;
        }
        let mut any_cancel_failed = false;
        for (contact_id, entry) in to_cancel {
            if self
                .backend
                .send_live_touch_for(
                    &id,
                    PhysicalLiveTouchEvent::TouchCancel { contact_id },
                    entry.control_epoch,
                    entry.orientation,
                    entry.source,
                )
                .await
                .is_err()
            {
                any_cancel_failed = true;
            }
        }
        if abnormal_exit || any_cancel_failed {
            let _ = self.backend.release_hid(&id).await;
        }
    }
    pub async fn send_input(
        &self,
        id: &str,
        owner: &str,
        command: PhysicalInputCommand,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.execute_action(id, owner, Self::input_request(command))
            .await
    }
    pub(crate) async fn send_operator_input(
        &self,
        id: &str,
        command: PhysicalInputCommand,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.operator_action(id, Self::input_request(command)).await
    }
    fn input_request(command: PhysicalInputCommand) -> PhysicalActionRequest {
        PhysicalActionRequest {
            command,
            expected_observation_id: None,
            control_lease_id: None,
            call_guard: true,
            banner_guard: true,
            observe_after: false,
            settle_before_observe: false,
            observe_options: None,
            orientation: None,
        }
    }
    pub async fn launch_app(
        &self,
        id: &str,
        owner: &str,
        bundle_id: &str,
    ) -> Result<PhysicalActionResult, PhysicalIosError> {
        self.send_input(
            id,
            owner,
            PhysicalInputCommand::LaunchApp {
                bundle_id: bundle_id.into(),
            },
        )
        .await
    }
    /// Let go of whatever the device's HID session may still hold (a person's relayed
    /// `releaseHid`). Allowed while paused or locked, like an emergency stop: it only releases.
    pub async fn release_hid(&self, id: &str) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        let id = validate_udid(id)?;
        self.clear_active_live_touches_for_device(&id);
        self.backend.release_hid(&id).await
    }
    pub async fn pause(&self, id: &str) -> Result<StopMediaOutcome, PhysicalIosError> {
        let id = validate_udid(id)?;
        // Flip policy and revoke open sessions immediately before awaiting the per-device lock.
        {
            let mut policies = self.policies.lock().unwrap();
            let policy = policies.entry(id.clone()).or_default();
            policy.paused = true;
            policy.pauses += 1;
        }
        let epoch = self.bump_control_epoch(&id);
        self.clear_active_live_touches_for_device(&id);
        self.leases.lock().unwrap().revoke_udid(&id);
        self.revoke_device(&id);
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        self.idle.set_paused(&id, true);
        // Synchronize revocation with sidecar immediately WITHOUT waiting on the per-UDID lock,
        // so any already-accepted in-flight sidecar request aborts before final HID injection.
        // If sidecar fails to acknowledge, SidecarBackend fences/terminates the sidecar fail-closed.
        let revoke_res = self.backend.revoke_control(&id, epoch).await;
        let pause_res = self.backend.pause_device(&id).await;
        self.ensure_running()?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.ensure_running()?;
        let outcome = self
            .idle
            .sleep_device_now(&id, self.backend.as_ref(), Instant::now())
            .await;
        if let Err(err) = revoke_res.and(pause_res) {
            return Ok(StopMediaOutcome::Failed(err.code().into()));
        }
        Ok(outcome)
    }
    pub async fn resume(&self, id: &str) -> Result<(), PhysicalIosError> {
        self.resume_unless_paused_since(id, self.pause_count(id))
            .await
    }
    /// How often the device was paused so far.
    pub fn pause_count(&self, id: &str) -> u64 {
        let Ok(id) = validate_udid(id) else {
            return 0;
        };
        let policies = self.policies.lock().unwrap();
        policies.get(&id).map_or(0, |policy| policy.pauses)
    }
    /// Resumes the device unless it was paused again after `pauses` was read. That pause stays.
    pub async fn resume_unless_paused_since(
        &self,
        id: &str,
        pauses: u64,
    ) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        let id = validate_udid(id)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        if self.pause_count(&id) != pauses {
            return Err(PhysicalIosError::DevicePaused);
        }
        self.backend.resume_device(&id).await?;
        let paused_again = {
            let mut policies = self.policies.lock().unwrap();
            let policy = policies.entry(id.clone()).or_default();
            policy.paused = policy.pauses != pauses;
            policy.paused
        };
        if paused_again {
            self.backend.pause_device(&id).await?;
            return Err(PhysicalIosError::DevicePaused);
        }
        self.clear_active_live_touches_for_device(&id);
        self.idle.set_paused(&id, false);
        Ok(())
    }
    pub async fn set_control_mode(&self, id: &str, enabled: bool) -> Result<(), PhysicalIosError> {
        self.ensure_running()?;
        let id = validate_udid(id)?;
        let epoch = if !enabled {
            // A person's choice: the USB default never changes it again (auto_usb off).
            let mut policies = self.policies.lock().unwrap();
            let policy = policies.entry(id.clone()).or_default();
            policy.allow_control = false;
            policy.auto_usb = false;
            drop(policies);
            let epoch = self.bump_control_epoch(&id);
            self.clear_active_live_touches_for_device(&id);
            self.leases.lock().unwrap().revoke_udid(&id);
            self.revoke_device(&id);
            Some(epoch)
        } else {
            self.clear_active_live_touches_for_device(&id);
            None
        };
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        if let Some(epoch) = epoch {
            self.backend.revoke_control(&id, epoch).await?;
        }
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        {
            let mut policies = self.policies.lock().unwrap();
            let policy = policies.entry(id.clone()).or_default();
            policy.allow_control = enabled;
            policy.auto_usb = false;
        }
        if !enabled {
            self.ensure_running()?;
            let _ = self.backend.release_hid(&id).await;
        }
        Ok(())
    }
    pub async fn stop_all_streams(&self, id: &str) -> Result<(), PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        self.ensure_running()?;
        let id = validate_udid(id)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        tokio::time::timeout(
            self.idle.stop_media_timeout(),
            self.backend.stop_media_stream(&id, true),
        )
        .await
        .map_err(|_| PhysicalIosError::Timeout)?
    }
    pub async fn open_stream_viewer(
        &self,
        id: &str,
        format: Option<&str>,
    ) -> Result<(SidecarWsEndpoint, ViewerGuard), PhysicalIosError> {
        self.open_stream_for(id, format, InputSource::Agent).await
    }
    /// Only the authenticated operator and media ticket route can open an uncurtained viewer.
    async fn open_stream_for(
        &self,
        id: &str,
        format: Option<&str>,
        source: InputSource,
    ) -> Result<(SidecarWsEndpoint, ViewerGuard), PhysicalIosError> {
        let format = normalize_stream_format(format)?;
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure_for(&id, false, source)?;
        let lock = self.lock(&id);
        let _guard = lock.lock().await;
        self.ensure_for(&id, false, source)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        // Whether this device has live video is the backend's capability answer, not its iOS version.
        let devices = self.list_devices_inner(Some(&id)).await?;
        if !devices.iter().any(|d| d.udid.eq_ignore_ascii_case(&id)) {
            return Err(PhysicalIosError::NotFound);
        }
        let endpoint = match source {
            InputSource::Agent => {
                self.backend
                    .stream_ws_endpoint_for_format(&id, format)
                    .await?
            }
            InputSource::Operator => self.backend.operator_stream_endpoint(&id, format).await?,
        };
        self.ensure_for(&id, false, source)?;
        let viewer = self.idle.acquire_viewer_at(&id, Instant::now());
        // The control lock is not needed for keep-awake, and holding it across that device call
        // would stall input and pause for its duration.
        drop(_guard);
        // A viewed phone stays awake even in read-only mode; released on pause, idle or close.
        self.idle.engage_keep_awake(&id, self.backend.clone()).await;
        Ok((endpoint, viewer))
    }
    pub async fn open_input_channel(
        &self,
        id: &str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        let _activity = self.activity_gate.read().await;
        let id = validate_udid(id)?;
        self.ensure(&id, true)?;
        self.has_device_activity.store(true, Ordering::Release);
        self.idle.record_activity_at(&id, Instant::now());
        let endpoint = self.backend.input_ws_endpoint(&id).await?;
        self.ensure(&id, true)?;
        self.idle.engage_keep_awake(&id, self.backend.clone()).await;
        Ok(endpoint)
    }
    /// Whether the two-part keep-awake is currently holding for `id` (last sidecar answer).
    pub fn keep_awake_active(&self, id: &str) -> bool {
        validate_udid(id).is_ok_and(|id| self.idle.keep_awake_active(&id))
    }
    pub async fn reclaim_idle_at(&self, now: Instant) -> IdleStepReport {
        self.reclaim_idle_at_protecting(now, &std::collections::HashSet::new())
            .await
    }
    /// Idle reclaim that keeps devices with an open thread session (canonical UDIDs in
    /// `protected`) awake and tunneled even with no stream viewer; pause still releases them.
    ///
    /// Sleeping a device, closing a tunnel or stopping the sidecar needs the service to itself
    /// (no request may lose the sidecar mid-flight), so only a pass with such work takes the
    /// activity gate for writing, and only for a bounded wait: a queued writer holds back every
    /// new request (screenshots included), and a pass that cannot get the gate runs again on the
    /// next sweep. Keep-awake revalidation is a device call per viewed phone and runs beside
    /// requests on the read side.
    pub async fn reclaim_idle_at_protecting(
        &self,
        now: Instant,
        protected: &std::collections::HashSet<String>,
    ) -> IdleStepReport {
        let list_idle_due = || {
            !self.has_device_activity.load(Ordering::Acquire)
                && self.last_list_activity.lock().unwrap().is_some_and(|last| {
                    now.saturating_duration_since(last) >= self.list_idle_close_after
                })
        };
        let mut report = IdleStepReport::default();
        if self.idle.has_reclaim_work(now, protected) || list_idle_due() {
            let Ok(_activity) =
                tokio::time::timeout(RECLAIM_GATE_WAIT, self.activity_gate.write()).await
            else {
                tracing::debug!("physical iOS idle reclaim deferred: requests in flight");
                return report;
            };
            if self.shutting_down.load(Ordering::Acquire) {
                return report;
            }
            report = self
                .idle
                .step_at_protecting(self.backend.as_ref(), now, protected)
                .await;
            if report.stopped_sidecar {
                self.has_device_activity.store(false, Ordering::Release);
                *self.last_list_activity.lock().unwrap() = None;
                return report;
            }
            if report.slept.is_empty()
                && report.closed_tunnels.is_empty()
                && !self.has_device_activity.load(Ordering::Acquire)
            {
                let last_list = *self.last_list_activity.lock().unwrap();
                if last_list.is_some_and(|last| {
                    now.saturating_duration_since(last) >= self.list_idle_close_after
                }) && self.backend.stop_sidecar().await.is_ok()
                {
                    report.stopped_sidecar = true;
                    let mut activity = self.last_list_activity.lock().unwrap();
                    if *activity == last_list {
                        *activity = None;
                    }
                    return report;
                }
            }
        }
        let _activity = self.activity_gate.read().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return report;
        }
        futures_util::future::join_all(self.idle.keep_awake_targets(protected).iter().map(|id| {
            self.idle
                .engage_keep_awake_at(id, self.backend.clone(), now)
        }))
        .await;
        report
    }
    #[cfg(test)]
    pub(crate) fn idle_acquire_viewer_for_test(&self, id: &str, now: Instant) -> ViewerGuard {
        self.idle.acquire_viewer_at(id, now)
    }
    #[cfg(test)]
    pub(crate) fn active_viewers_for_test(&self, id: &str) -> usize {
        self.idle.active_viewers(id)
    }
    pub async fn shutdown(&self) -> IdleStepReport {
        self.shutting_down.store(true, Ordering::Release);
        self.clear_all_active_live_touches();
        self.backend.seal_shutdown();
        self.revoke();
        *self.last_list_activity.lock().unwrap() = None;
        let timeout = self
            .idle
            .stop_media_timeout()
            .saturating_mul(3)
            .max(Duration::from_secs(10));
        // seal_shutdown() permanently prevents cold-starting any new sidecar and cancels any
        // in-flight install/startup immediately; wait briefly for active RPCs, then force stop.
        let gate_guard = match tokio::time::timeout(
            Duration::from_millis(250),
            self.activity_gate.write(),
        )
        .await
        {
            Ok(guard) => Some(guard),
            Err(_) => {
                let _ = tokio::time::timeout(timeout, self.backend.stop_sidecar()).await;
                tokio::time::timeout(timeout, self.activity_gate.write())
                    .await
                    .ok()
            }
        };
        let Some(_activity) = gate_guard else {
            return IdleStepReport {
                stopped_sidecar: matches!(
                    tokio::time::timeout(timeout, self.backend.stop_sidecar()).await,
                    Ok(Ok(()))
                ),
                ..Default::default()
            };
        };
        match tokio::time::timeout(
            timeout,
            self.idle
                .shutdown_all(self.backend.as_ref(), Instant::now()),
        )
        .await
        {
            Ok(report) => report,
            Err(_) => IdleStepReport {
                stopped_sidecar: matches!(
                    tokio::time::timeout(timeout, self.backend.stop_sidecar()).await,
                    Ok(Ok(()))
                ),
                ..Default::default()
            },
        }
    }
}
