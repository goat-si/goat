//! Router half of the device MCP paths (`device.list`, `device.open`, `device.screenshot`,
//! `device.close`): pre-validation and dispatch into `McpHost::dispatch_extra`. The host-backed
//! handlers stay in goat2-host `mcp/device_dispatch.rs` (PART_HOT Wave 2 W2-mcp), which re-exports this
//! module.

use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceResult};

use super::{Service, invalid};

// `DEVICE_PATHS`, `handles` and the typed arguments live in goat2-host-ports (the router and core both
// use them).
pub use goat2_host_ports::mcp::device_dispatch::*;

pub fn prevalidate(path: &str, args: &Value, entry: &Value) -> Option<SurfaceResult> {
    if !handles(path) {
        return None;
    }
    if let Some(id) = args.get("hostId").and_then(Value::as_str)
        && (id.trim().is_empty() || id.len() > 128)
    {
        return Some(invalid(entry, "hostId must be 1 to 128 characters".into()));
    }
    if let Some(id) = args.get("deviceId").and_then(Value::as_str)
        && (id.trim().is_empty() || id.len() > 256)
    {
        return Some(invalid(
            entry,
            "deviceId must be 1 to 256 characters".into(),
        ));
    }
    if path == "device.open"
        && let Some(key) = args.get("clientRequestId").and_then(Value::as_str)
        && (key.trim().is_empty() || key.encode_utf16().count() > 256)
    {
        return Some(invalid(
            entry,
            "clientRequestId must be 1 to 256 characters".into(),
        ));
    }
    None
}

pub async fn dispatch(
    service: &Service,
    caller: &Caller,
    path: &str,
    args: Value,
    entry: &Value,
) -> SurfaceResult {
    if let Some(err) = prevalidate(path, &args, entry) {
        return err;
    }
    service
        .host
        .dispatch_extra(caller, path, args)
        .await
        .unwrap_or_else(|| {
            SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_supported",
                format!("{path} is not supported on this host"),
                false,
            )
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn plan_mode_allows_read_device_tools_and_blocks_mutations() {
        for read_path in ["device.list", "device.screenshot"] {
            let entry = crate::mcp::entry(read_path).expect("registered");
            assert!(
                crate::mcp::plan_mode_allows_path(read_path, entry),
                "{read_path} must be allowed in Plan mode"
            );
        }
        for write_path in ["device.open", "device.close"] {
            let entry = crate::mcp::entry(write_path).expect("registered");
            assert!(
                !crate::mcp::plan_mode_allows_path(write_path, entry),
                "{write_path} must be blocked in Plan mode"
            );
        }
    }
}
