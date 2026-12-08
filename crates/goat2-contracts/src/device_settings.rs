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
    /// Device support, agent device access, onboarding, sensitive apps and per-project agent
    /// access (`POST /api/device/configure`).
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
        project_agent_access: Option<BTreeMap<String, Option<bool>>>,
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
                | Self::List {
                    update_tool: None,
                    retry_host_id: None,
                    ..
                }
        )
    }
}
