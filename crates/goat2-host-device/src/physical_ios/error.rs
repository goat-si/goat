//! Public error taxonomy, HTTP status mapping, and sanitized upstream diagnostics for physical iOS.

use axum::http::StatusCode;

use super::protocol::LAN_WIFI_HOST_DIAGNOSTIC;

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

pub(super) const HEVC_UNAVAILABLE: &str =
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
            Self::ForegroundUnknown => {
                "This host can not tell which app the device shows, and there are protected apps"
            }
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
