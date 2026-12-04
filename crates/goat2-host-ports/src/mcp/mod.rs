//! The shared MCP model (PART_HOT Wave 2 W2-ports): what the MCP router and core both use, moved
//! out of goat2-host `mcp/`. goat2-host re-exports each module at its old path
//! (`crate::mcp::keys`, `crate::mcp::code_mode`, ...).

use serde_json::{Value, json};

use crate::api::{self, ErrorCode, SurfaceResult};

pub mod cell_recover;
pub mod code_mode;
pub mod code_run;
pub mod control_extended;
pub mod device_dispatch;
pub mod docs;
pub mod environment;
pub mod extra_dispatch;
pub mod failure_classes;
pub mod key_domains;
// Unused on Windows, where keyed outcomes stay memory-only (lane E decision).
#[cfg_attr(windows, allow(dead_code))]
pub mod keys;
pub mod outbound;
pub mod part5_ops;
pub mod remote_dispatch;
pub mod schedule;
pub mod workspace_path;

/// The call signature of a registry entry, `(path :required :optional?)`.
pub fn signature(e: &Value) -> String {
    let schema = &e["inputSchema"];
    let required = schema["required"].as_array();
    let mut s = format!("({}", e["path"].as_str().unwrap_or(""));
    if let Some(props) = schema["properties"].as_object() {
        for k in props.keys() {
            let needed = required.is_some_and(|r| r.contains(&json!(k)));
            s.push_str(&format!(" :{k}{}", if needed { "" } else { "?" }));
        }
    }
    s.push(')');
    s
}

/// `invalid_params` with the expected signature of `e`.
pub fn invalid(e: &Value, message: String) -> SurfaceResult {
    let mut err =
        api::SurfaceError::new(ErrorCode::InvalidRequest, "invalid_params", message, false);
    err.details = Some(json!({"expectedSignature":signature(e)}));
    err.into()
}

/// [invalid] naming the first argument that does not fit the entry's schema and the shape it needs
/// (`details.argument`, `details.expectedShape`; docs/lanes/MCP-T3.md S3).
pub fn invalid_args(e: &Value, args: &Value, message: String) -> SurfaceResult {
    let mut result = invalid(e, message);
    // Screen and code cells never echo what the caller sent (their arguments may hold secrets).
    if matches!(e["path"].as_str(), Some("screen.run" | "code.run")) {
        return result;
    }
    let misfit = goat2_host_mcp_catalog::shapes::misfit(&e["inputSchema"], args);
    if let (SurfaceResult::Error { error }, Some((arg, want))) = (&mut result, misfit)
        && let Some(details) = error.details.as_mut()
    {
        details["argument"] = json!(arg);
        details["expectedShape"] = json!(want);
    }
    result
}
