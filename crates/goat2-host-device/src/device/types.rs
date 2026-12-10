//! Wire contract types, error definitions, and pure state reducers for the device subsystem.
//!
//! Port of GOAT 1 `packages/contracts/src/device.ts`, `DeviceBootRecords.ts`, and
//! `DeviceDiscoveryState.ts` (`916b5ccc1b2`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

pub const LOCAL_DEVICE_HOST_ID: &str = "local";
pub const LOCAL_DEVICE_HOST_LABEL: &str = "This machine";
pub const DEVICE_HUB_ROUTE_PREFIX: &str = "/api/device-hub";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevicePlatform {
    Ios,
    Android,
}

impl DevicePlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

impl fmt::Display for DevicePlatform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceState {
    Booted,
    Shutdown,
    Booting,
    ShuttingDown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceWaitAuth {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Host-only: which wait this is, unique per wait in this process, so a consumer that missed
    /// updates (a lagged subscriber) can tell a new wait on the same phone from the old one.
    /// Never on the wire.
    #[serde(skip)]
    pub generation: u64,
}

impl DeviceWaitAuth {
    /// A new wait with a fresh [Self::generation].
    pub fn new(reason: String, thread_id: Option<String>) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            reason,
            thread_id,
            generation: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSummary {
    pub host_id: String,
    pub id: String,
    pub platform: DevicePlatform,
    pub name: String,
    pub version: String,
    pub booted: bool,
    pub physical: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_control: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_auth: Option<DeviceWaitAuth>,
}

impl DeviceSummary {
    pub fn state(&self) -> DeviceState {
        if self.booted {
            DeviceState::Booted
        } else {
            DeviceState::Shutdown
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceHostKind {
    Local,
    Ssh,
    Eas,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePlatformAvailability {
    pub platform: DevicePlatform,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceToolVersion {
    pub required_version: String,
    pub installed_versions: Vec<String>,
    pub running_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceToolVersions {
    pub hub: DeviceToolVersion,
    pub agent: DeviceToolVersion,
}

pub fn device_tool_install_message(name: &str, tool: Option<&DeviceToolVersion>) -> String {
    let Some(tool) = tool else {
        return format!("Installing {name}…");
    };
    let previous = tool
        .running_version
        .as_deref()
        .or_else(|| tool.installed_versions.last().map(String::as_str));
    if let Some(prev) = previous
        && !tool
            .installed_versions
            .iter()
            .any(|v| v == &tool.required_version)
    {
        format!("Updating {name} from {prev} to {}…", tool.required_version)
    } else {
        format!("Installing {name} {}…", tool.required_version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceHostSummary {
    pub id: String,
    pub kind: DeviceHostKind,
    pub label: String,
    pub platforms: Vec<DevicePlatformAvailability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<DeviceToolVersions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_inspection_error: Option<String>,
    pub hub_installed: bool,
    pub agent_device_installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceHostStatus {
    Disabled,
    Idle,
    Installing,
    Starting,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceHostStatusEntry {
    pub status: DeviceHostStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android_discovery_incomplete: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete_platforms: Option<Vec<DevicePlatform>>,
}

impl DeviceHostStatusEntry {
    pub fn simple(status: DeviceHostStatus, detail: Option<String>) -> Self {
        Self {
            status,
            detail,
            android_discovery_incomplete: None,
            incomplete_platforms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceHostDiagnostics {
    pub xcrun_available: bool,
    pub node_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_path: Option<String>,
    pub platforms: Vec<DevicePlatformAvailability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSession {
    pub thread_id: String,
    pub host_id: String,
    pub device_id: String,
    pub platform: DevicePlatform,
    pub opened_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootingDevice {
    #[serde(flatten)]
    pub device: DeviceSummary,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceBootRecord {
    pub host_id: String,
    pub device_id: String,
    pub device_name: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceServiceState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_host_retry: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tool_update: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tool_inspection: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_eas_hosts: Option<bool>,
    pub hosts: Vec<DeviceHostSummary>,
    pub host_status: DeviceHostStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_status_detail: Option<String>,
    pub host_statuses: BTreeMap<String, DeviceHostStatusEntry>,
    pub devices: Vec<DeviceSummary>,
    pub sessions: Vec<DeviceSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booting_devices: Option<Vec<BootingDevice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub booted_by: Option<Vec<DeviceBootRecord>>,
    pub onboarding_completed: bool,
    pub agent_access_enabled: bool,
    #[serde(default)]
    pub block_sensitive_apps: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_agent_access: Option<BTreeMap<String, bool>>,
    pub hub_base_path: String,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceAppearance {
    Light,
    Dark,
}

impl DeviceAppearance {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceTextSize {
    #[serde(rename = "small")]
    Small,
    #[serde(rename = "default")]
    Default,
    #[serde(rename = "large")]
    Large,
    #[serde(rename = "extra-large")]
    ExtraLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceColorFilter {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "grayscale")]
    Grayscale,
    #[serde(rename = "red-green")]
    RedGreen,
    #[serde(rename = "green-red")]
    GreenRed,
    #[serde(rename = "blue-yellow")]
    BlueYellow,
}

impl DeviceColorFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Grayscale => "grayscale",
            Self::RedGreen => "red-green",
            Self::GreenRed => "green-red",
            Self::BlueYellow => "blue-yellow",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceOrientation {
    #[serde(rename = "portrait")]
    Portrait,
    #[serde(rename = "landscape_left")]
    LandscapeLeft,
    #[serde(rename = "portrait_upside_down")]
    PortraitUpsideDown,
    #[serde(rename = "landscape_right")]
    LandscapeRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceLiquidGlass {
    Clear,
    Tinted,
}

impl DeviceLiquidGlass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Tinted => "tinted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLocation {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<DeviceAppearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_size: Option<DeviceTextSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduce_motion: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub increase_contrast: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduce_transparency: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_borders: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_over: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid_glass: Option<DeviceLiquidGlass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_filter: Option<DeviceColorFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Option<DeviceLocation>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceForegroundApp {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDetail {
    pub host_id: String,
    pub device_id: String,
    pub settings: DeviceSettings,
    pub foreground_app: Option<DeviceForegroundApp>,
    pub read_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DevicePermission {
    #[serde(rename = "camera")]
    Camera,
    #[serde(rename = "microphone")]
    Microphone,
    #[serde(rename = "photos")]
    Photos,
    #[serde(rename = "contacts")]
    Contacts,
    #[serde(rename = "calendar")]
    Calendar,
    #[serde(rename = "reminders")]
    Reminders,
    #[serde(rename = "location")]
    Location,
    #[serde(rename = "notifications")]
    Notifications,
    #[serde(rename = "motion")]
    Motion,
    #[serde(rename = "media-library")]
    MediaLibrary,
    #[serde(rename = "faceid")]
    FaceId,
}

impl DevicePermission {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Photos => "photos",
            Self::Contacts => "contacts",
            Self::Calendar => "calendar",
            Self::Reminders => "reminders",
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::Motion => "motion",
            Self::MediaLibrary => "media-library",
            Self::FaceId => "faceid",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevicePermissionDecision {
    Grant,
    Revoke,
    Reset,
}

impl DevicePermissionDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grant => "grant",
            Self::Revoke => "revoke",
            Self::Reset => "reset",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceToggleSetting {
    ReduceMotion,
    IncreaseContrast,
    ReduceTransparency,
    ShowBorders,
    VoiceOver,
    NetworkEnabled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum DeviceActionInput {
    #[serde(rename_all = "camelCase")]
    SetAppearance {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        value: DeviceAppearance,
    },
    #[serde(rename_all = "camelCase")]
    SetTextSize {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        value: DeviceTextSize,
    },
    #[serde(rename_all = "camelCase")]
    SetToggle {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        setting: DeviceToggleSetting,
        value: bool,
    },
    #[serde(rename_all = "camelCase")]
    SetLiquidGlass {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        value: DeviceLiquidGlass,
    },
    #[serde(rename_all = "camelCase")]
    SetColorFilter {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        value: DeviceColorFilter,
    },
    #[serde(rename_all = "camelCase")]
    SetOrientation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        value: DeviceOrientation,
    },
    #[serde(rename_all = "camelCase")]
    SetLocation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        latitude: f64,
        longitude: f64,
    },
    #[serde(rename_all = "camelCase")]
    ClearLocation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
    },
    #[serde(rename_all = "camelCase")]
    SetPermission {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        app_id: String,
        permission: DevicePermission,
        decision: DevicePermissionDecision,
    },
    #[serde(rename_all = "camelCase")]
    OpenUrl {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        url: String,
    },
    #[serde(rename_all = "camelCase")]
    LaunchApp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        app_id: String,
    },
    #[serde(rename_all = "camelCase")]
    TerminateApp {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        app_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Shake {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
    },
    #[serde(rename_all = "camelCase")]
    SendPush {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        device_id: String,
        app_id: String,
        payload: serde_json::Value,
    },
}

impl DeviceActionInput {
    pub fn host_id(&self) -> Option<&str> {
        match self {
            Self::SetAppearance { host_id, .. }
            | Self::SetTextSize { host_id, .. }
            | Self::SetToggle { host_id, .. }
            | Self::SetLiquidGlass { host_id, .. }
            | Self::SetColorFilter { host_id, .. }
            | Self::SetOrientation { host_id, .. }
            | Self::SetLocation { host_id, .. }
            | Self::ClearLocation { host_id, .. }
            | Self::SetPermission { host_id, .. }
            | Self::OpenUrl { host_id, .. }
            | Self::LaunchApp { host_id, .. }
            | Self::TerminateApp { host_id, .. }
            | Self::Shake { host_id, .. }
            | Self::SendPush { host_id, .. } => host_id.as_deref(),
        }
    }

    pub fn device_id(&self) -> &str {
        match self {
            Self::SetAppearance { device_id, .. }
            | Self::SetTextSize { device_id, .. }
            | Self::SetToggle { device_id, .. }
            | Self::SetLiquidGlass { device_id, .. }
            | Self::SetColorFilter { device_id, .. }
            | Self::SetOrientation { device_id, .. }
            | Self::SetLocation { device_id, .. }
            | Self::ClearLocation { device_id, .. }
            | Self::SetPermission { device_id, .. }
            | Self::OpenUrl { device_id, .. }
            | Self::LaunchApp { device_id, .. }
            | Self::TerminateApp { device_id, .. }
            | Self::Shake { device_id, .. }
            | Self::SendPush { device_id, .. } => device_id,
        }
    }

    pub(crate) fn set_device_id(&mut self, next_id: String) {
        let slot = match self {
            Self::SetAppearance { device_id, .. }
            | Self::SetTextSize { device_id, .. }
            | Self::SetToggle { device_id, .. }
            | Self::SetLiquidGlass { device_id, .. }
            | Self::SetColorFilter { device_id, .. }
            | Self::SetOrientation { device_id, .. }
            | Self::SetLocation { device_id, .. }
            | Self::ClearLocation { device_id, .. }
            | Self::SetPermission { device_id, .. }
            | Self::OpenUrl { device_id, .. }
            | Self::LaunchApp { device_id, .. }
            | Self::TerminateApp { device_id, .. }
            | Self::Shake { device_id, .. }
            | Self::SendPush { device_id, .. } => device_id,
        };
        *slot = next_id;
    }

    pub fn action_type(&self) -> &'static str {
        match self {
            Self::SetAppearance { .. } => "setAppearance",
            Self::SetTextSize { .. } => "setTextSize",
            Self::SetToggle { .. } => "setToggle",
            Self::SetLiquidGlass { .. } => "setLiquidGlass",
            Self::SetColorFilter { .. } => "setColorFilter",
            Self::SetOrientation { .. } => "setOrientation",
            Self::SetLocation { .. } => "setLocation",
            Self::ClearLocation { .. } => "clearLocation",
            Self::SetPermission { .. } => "setPermission",
            Self::OpenUrl { .. } => "openUrl",
            Self::LaunchApp { .. } => "launchApp",
            Self::TerminateApp { .. } => "terminateApp",
            Self::Shake { .. } => "shake",
            Self::SendPush { .. } => "sendPush",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceOpenInput {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub device_id: String,
    pub platform: DevicePlatform,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCloseInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shutdown: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceConfigureInput {
    #[serde(
        default,
        alias = "enableDeviceSupport",
        skip_serializing_if = "Option::is_none"
    )]
    pub enabled: Option<bool>,
    #[serde(
        default,
        alias = "enableAgentDeviceAccess",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_access_enabled: Option<bool>,
    #[serde(
        default,
        alias = "deviceOnboardingCompleted",
        skip_serializing_if = "Option::is_none"
    )]
    pub onboarding_completed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_sensitive_apps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_agent_access: Option<BTreeMap<String, Option<bool>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceScreenshot {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDeviceTargetInfo {
    pub command: String,
    pub target_args: Vec<String>,
    pub quick_start: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceError {
    pub code: &'static str,
    pub reason: String,
    pub message: String,
    pub retryable: bool,
}

impl DeviceError {
    pub fn host_unavailable(host_id: &str, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        let label = if host_id == LOCAL_DEVICE_HOST_ID {
            LOCAL_DEVICE_HOST_LABEL.to_owned()
        } else {
            format!("Device host {host_id}")
        };
        Self {
            code: "device_host_unavailable",
            message: format!("{label} is unavailable: {reason}"),
            reason,
            retryable: true,
        }
    }

    pub fn platform_unavailable(
        host_id: &str,
        platform: DevicePlatform,
        reason: impl Into<String>,
    ) -> Self {
        let reason = reason.into();
        Self {
            code: "device_platform_unavailable",
            message: format!("{platform} devices are unavailable on host {host_id}: {reason}"),
            reason,
            retryable: false,
        }
    }

    pub fn not_found(host_id: &str, device_id: &str) -> Self {
        Self {
            code: "device_not_found",
            reason: "not_found".to_owned(),
            message: format!("Device {device_id} was not found on host {host_id}."),
            retryable: false,
        }
    }

    pub fn boot_failed(reason: impl Into<String>, message: impl Into<String>) -> Self {
        let reason = reason.into();
        let retryable = reason != "disk_space";
        Self {
            code: "device_boot_failed",
            reason,
            message: message.into(),
            retryable,
        }
    }

    pub fn operation_failed(
        _operation: &str,
        reason: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            code: "device_operation_failed",
            reason: reason.into(),
            message: message.into(),
            retryable,
        }
    }

    pub fn action_unavailable(
        operation: &str,
        platform: DevicePlatform,
        reason: &'static str,
    ) -> Self {
        let message = if reason == "helper_missing" {
            format!(
                "Device {operation} requires a helper missing from this install. Set up device support again."
            )
        } else {
            format!("Device {operation} is not supported on {platform}.")
        };
        Self {
            code: "device_action_unavailable",
            reason: reason.to_owned(),
            message,
            retryable: false,
        }
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            code: "invalid_input",
            reason: "invalid_input".to_owned(),
            message,
            retryable: false,
        }
    }

    pub fn permission_denied(reason: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: "permission_denied",
            reason: reason.into(),
            message: message.into(),
            retryable: false,
        }
    }
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DeviceError {}

/// Port of v1 `DeviceBootRecords.ts`: keeps attribution of which thread booted each running device.
pub fn with_boot_records(
    previous: &DeviceServiceState,
    mut next: DeviceServiceState,
    devices_updated: bool,
) -> DeviceServiceState {
    let starting: Vec<DeviceBootRecord> = next
        .booting_devices
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|entry| !entry.device.physical)
        .map(|entry| DeviceBootRecord {
            host_id: entry.device.host_id.clone(),
            device_id: entry.device.id.clone(),
            device_name: entry.device.name.clone(),
            thread_id: entry.thread_id.clone(),
        })
        .collect();
    // A record that stood only for a boot in flight ends with that boot: a successful open
    // records the booted device itself, and a failed boot must not leave GOAT owning a device a
    // person may boot next.
    let finished: Vec<(&str, &str)> = previous
        .booting_devices
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|entry| {
            !starting
                .iter()
                .any(|s| s.host_id == entry.device.host_id && s.device_id == entry.device.id)
        })
        .map(|entry| (entry.device.host_id.as_str(), entry.device.id.as_str()))
        .collect();
    let hosts: HashSet<&str> = next.hosts.iter().map(|h| h.id.as_str()).collect();
    let listed: &[DeviceSummary] = if devices_updated { &next.devices } else { &[] };
    let mut kept: Vec<DeviceBootRecord> = previous
        .booted_by
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|rec| {
            hosts.contains(rec.host_id.as_str())
                && !finished
                    .iter()
                    .any(|(host, id)| rec.host_id == *host && rec.device_id == *id)
                && !starting
                    .iter()
                    .any(|s| s.host_id == rec.host_id && s.device_id == rec.device_id)
                && !listed.iter().any(|d| {
                    // Simulators can share a name, so only an emulator's AVD name stands in for
                    // its serial; a simulator record goes only when its own UUID is listed stopped.
                    d.host_id == rec.host_id
                        && (d.id == rec.device_id
                            || (d.platform == DevicePlatform::Android && d.name == rec.device_name))
                        && !d.booted
                })
        })
        .cloned()
        .collect();
    kept.extend(starting);
    next.booted_by = Some(kept);
    next
}

/// Port of v1 `DeviceDiscoveryState.ts`: merges host status while retaining incomplete-discovery notes.
pub fn with_host_status(
    mut state: DeviceServiceState,
    host_id: &str,
    mut status: DeviceHostStatusEntry,
    discovery_details: &HashMap<String, String>,
) -> DeviceServiceState {
    let previous = state.host_statuses.get(host_id);
    if status.detail.is_none()
        && status.status == DeviceHostStatus::Ready
        && previous.is_some_and(|p| {
            p.incomplete_platforms.is_some() || p.android_discovery_incomplete == Some(true)
        })
    {
        status.detail = discovery_details.get(host_id).cloned();
    }
    if status.android_discovery_incomplete.is_none() {
        status.android_discovery_incomplete = previous.and_then(|p| p.android_discovery_incomplete);
    }
    if status.incomplete_platforms.is_none() {
        status.incomplete_platforms = previous.and_then(|p| p.incomplete_platforms.clone());
    }
    if host_id == LOCAL_DEVICE_HOST_ID {
        state.host_status = status.status;
        state.host_status_detail = status.detail.clone();
    }
    state.host_statuses.insert(host_id.to_owned(), status);
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_summary_physical_meta_round_trips_and_omits_none_fields() {
        let sim = DeviceSummary {
            host_id: LOCAL_DEVICE_HOST_ID.into(),
            id: "SIM-1".into(),
            platform: DevicePlatform::Ios,
            name: "iPhone 16".into(),
            version: "18.0".into(),
            booted: true,
            physical: false,
            transport: None,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        };
        let sim_json = serde_json::to_value(&sim).unwrap();
        assert!(sim_json.get("transport").is_none());
        assert!(sim_json.get("paused").is_none());
        assert!(sim_json.get("allowControl").is_none());
        assert!(sim_json.get("locked").is_none());
        assert!(sim_json.get("waitAuth").is_none());

        let phys = DeviceSummary {
            host_id: LOCAL_DEVICE_HOST_ID.into(),
            id: "UDID-1".into(),
            platform: DevicePlatform::Ios,
            name: "Jun's iPhone".into(),
            version: "27.0".into(),
            booted: true,
            physical: true,
            transport: Some("wifi".into()),
            paused: Some(false),
            allow_control: Some(true),
            locked: Some(false),
            wait_auth: Some(DeviceWaitAuth {
                reason: "Face ID".into(),
                thread_id: Some("thr-1".into()),
                generation: 0,
            }),
        };
        let phys_json = serde_json::to_value(&phys).unwrap();
        assert_eq!(phys_json["transport"], "wifi");
        assert_eq!(phys_json["paused"], false);
        assert_eq!(phys_json["allowControl"], true);
        assert_eq!(phys_json["locked"], false);
        assert_eq!(phys_json["waitAuth"]["reason"], "Face ID");
        assert_eq!(phys_json["waitAuth"]["threadId"], "thr-1");
        let decoded: DeviceSummary = serde_json::from_value(phys_json).unwrap();
        assert_eq!(decoded, phys);
    }
}
