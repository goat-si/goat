//! The device MCP paths (moved from goat2-host `mcp/device_dispatch.rs`, PART_HOT Wave 2 W2-ports):
//! the router and core both route by them.

pub const DEVICE_PATHS: &[&str] = &[
    "device.list",
    "device.open",
    "device.screenshot",
    "device.close",
];

pub fn handles(path: &str) -> bool {
    DEVICE_PATHS.contains(&path)
}
