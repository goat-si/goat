//! Settings > Devices for another Pen-linked machine (`device_settings`): what the home window asks that
//! machine's device service. Each request is what the local `/api/device/*` route of the same name does.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One Settings > Devices step on the machine named by the frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DeviceSettingsRequest {
    /// The device service state (`GET /api/device/state`).
    State,
    /// Check simulators and emulators again, retry one device host, or update a pinned tool
    /// (`POST /api/device/list`).
    List {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        inspect_only: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        retry_host_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        update_tool: Option<DeviceSettingsTool>,
    },
    /// Device support, agent device access, onboarding, sensitive apps, the Android `FLAG_SECURE`
    /// privacy curtain, per-project agent access and the person's protected apps (`POST /api/device/configure`).
    Configure {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        enable_device_support: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        enable_agent_device_access: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        onboarding_completed: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        block_sensitive_apps: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        phone_secure_screen_curtain: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        project_agent_access: Option<BTreeMap<String, Option<bool>>>,
        /// Replaces the person's whole list of protected apps.
        /// A host that can not tell which app a device shows keeps agents off that device while there are any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        protected_apps: Option<crate::PhoneProtectedApps>,
    },
    /// The physical iPhones and iPads connected to that machine
    /// (`GET /api/device/physical-ios/devices`).
    PhysicalIosList,
    /// Let agents control one physical iPhone or iPad there, or stop them
    /// (`POST /api/device/physical-ios/{udid}/control-mode`).
    PhysicalIosControlMode {
        #[schemars(length(min = 1, max = 256))]
        udid: String,
        allow_control: bool,
    },
    /// One latest picture of a device on that machine, for the remote Device tab (Pen 2 phone
    /// relay, `ui_remote_settings.devices.phone_relay/1`). [PhoneRelayFrame] carries the picture
    /// the OS provides to the person, including any OS-imposed blanking of protected layers.
    PhoneFrame {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        host_id: Option<String>,
        #[schemars(length(min = 1, max = 256))]
        device_id: String,
    },
    /// One input to a device on that machine from a person's remote Device tab (Pen 2 phone relay).
    /// Each input is complete on its own (a tap is down and up), so nothing stays pressed between
    /// requests. A person with live control can send input on locked and protected screens.
    /// The device itself may decline the input.
    PhoneInput {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        host_id: Option<String>,
        #[schemars(length(min = 1, max = 256))]
        device_id: String,
        input: PhoneRelayInput,
    },
}

/// One input a person sends to a device on another machine. Points are in ten-thousandths of the
/// picture from its top-left corner (`0..=10000` on each axis), whatever its pixel size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PhoneRelayInput {
    Tap {
        #[schemars(range(max = 10000))]
        x: u16,
        #[schemars(range(max = 10000))]
        y: u16,
    },
    Swipe {
        #[schemars(range(max = 10000))]
        x1: u16,
        #[schemars(range(max = 10000))]
        y1: u16,
        #[schemars(range(max = 10000))]
        x2: u16,
        #[schemars(range(max = 10000))]
        y2: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(range(min = 1, max = 5000))]
        duration_ms: Option<u64>,
    },
    /// A key by its DOM `KeyboardEvent.key` name (`Escape`, `Enter`, `Backspace`, `Tab`,
    /// arrows, `Space`) or one printable ASCII character.
    PressKey {
        #[schemars(length(min = 1, max = 32))]
        key: String,
    },
    Button {
        name: PhoneRelayButton,
    },
    /// Let go of anything the device's input session may still hold (the remote twin of
    /// `screen.phone()`'s `releaseHid`).
    ReleaseHid,
}

impl PhoneRelayInput {
    /// Largest coordinate: the picture's right or bottom edge.
    pub const SCALE: u16 = 10_000;

    /// True when every coordinate is within the picture and a key is short and printable; the
    /// owner refuses anything else before it reaches the device.
    pub fn is_valid(&self) -> bool {
        let unit = |v: u16| v <= Self::SCALE;
        match self {
            Self::Tap { x, y } => unit(*x) && unit(*y),
            Self::Swipe {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                unit(*x1)
                    && unit(*y1)
                    && unit(*x2)
                    && unit(*y2)
                    && duration_ms.is_none_or(|d| (1..=5000).contains(&d))
            }
            Self::PressKey { key } => {
                !key.is_empty() && key.len() <= 32 && key.chars().all(|c| !c.is_control())
            }
            Self::Button { .. } | Self::ReleaseHid => true,
        }
    }
}

/// A hardware button a remote Device tab can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PhoneRelayButton {
    Home,
    /// Android back (iOS has none and refuses it).
    Back,
    AppSwitcher,
}

/// The answer to [DeviceSettingsRequest::PhoneFrame].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneRelayFrame {
    /// Informational for the owner. A locked, secure or unconfirmed screen can still have a
    /// `frame`. Always false for the iOS Simulator, which reports no such state.
    pub secure_screen: bool,
    /// Screen status: `device_locked`, `secure_screen_active` or `secure_state_unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub frame: Option<PhoneRelayImage>,
}

/// One re-encoded picture (JPEG, no metadata) of a device screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneRelayImage {
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub data_base64: String,
}

/// A pinned device tool Settings > Devices can update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DeviceSettingsTool {
    Hub,
    Agent,
}

impl DeviceSettingsRequest {
    /// True for the steps that change that machine's device setup or start work there (not a
    /// plain read): configure, a tool update, retrying a device host (it starts agent readiness),
    /// and a physical device's control.
    pub fn changes_setup(&self) -> bool {
        !matches!(
            self,
            Self::State
                | Self::PhysicalIosList
                | Self::PhoneFrame { .. }
                | Self::List {
                    update_tool: None,
                    retry_host_id: None,
                    ..
                }
        )
    }

    /// True for the phone relay steps (a device's picture or input) that only an owner
    /// advertising `ui_remote_settings.devices.phone_relay/1` serves. Both show or drive what is
    /// on a device screen there, so both need thread-control trust on the owner.
    pub fn is_phone_relay(&self) -> bool {
        matches!(self, Self::PhoneFrame { .. } | Self::PhoneInput { .. })
    }
}
