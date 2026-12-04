//! The device MCP paths (moved from goat2-host `mcp/device_dispatch.rs`, PART_HOT Wave 2 W2-ports):
//! the router and core both route by them. W2-mcp added the typed arguments (the router validates
//! with them, the host handlers decode them).

use serde::{Deserialize, Serialize};

use crate::device::DevicePlatform;

pub const DEVICE_PATHS: &[&str] = &[
    "device.list",
    "device.open",
    "device.screenshot",
    "device.close",
];

pub fn handles(path: &str) -> bool {
    DEVICE_PATHS.contains(&path)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceListArgs {
    #[serde(default)]
    pub host_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceOpenArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub platform: Option<DevicePlatform>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceScreenshotArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceCloseArgs {
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub shutdown: Option<bool>,
}
