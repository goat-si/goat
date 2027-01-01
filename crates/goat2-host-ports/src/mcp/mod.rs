//! The shared MCP model (PART_HOT Wave 2 W2-ports): what the MCP router and core both use, moved
//! out of goat2-host `mcp/`. goat2-host re-exports each module at its old path
//! (`crate::mcp::keys`, `crate::mcp::code_mode`, ...).

use serde_json::{Value, json};

use crate::api::{self, ErrorCode, SurfaceResult};

pub mod agent_attachments;
/// Host-free answers of the artifact commands and tools (moved from goat2-host-core).
pub mod artifact_answers;
pub mod artifact_transfer;
pub mod artifacts;
pub mod aside_answers;
pub mod aside_turns;
pub mod cell_recover;
pub mod cloud;
pub mod code_mode;
pub mod code_run;
pub mod completion_rules;
pub mod control_extended;
pub mod control_plane;
pub mod device_dispatch;
pub mod docs;
pub mod environment;
pub mod extra_dispatch;
pub mod failure_classes;
pub mod fleet_hub_grant;
pub mod goat_apps;
pub mod host_status_budget;
pub mod host_status_compact;
pub mod key_domains;
pub mod keys;
pub mod outbound;
pub mod part5_ops;
pub mod pen_pairing;
pub mod pr_action;
pub mod pr_cwd;
pub mod provider_lifecycle;
mod provider_lifecycle_gate;
pub mod provider_secret;
pub mod remote_attachments;
pub mod remote_dispatch;
pub mod remote_dispatch_framing;
pub mod remote_vault;
pub mod repo_map;
pub mod repo_map_policy;
pub mod schedule;
pub mod scheduler_status;
pub mod secret_fetch;
pub mod secret_save;
pub mod start_account;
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

/// `invalid_params` with the expected signature of `e` and its compact input schema
/// (`details.inputSchema`: structure only, at most
/// [goat2_host_mcp_catalog::shapes::COMPACT_SCHEMA_BUDGET] bytes; `inputSchemaTruncated` when
/// depth or values were left out), so a caller fixes its call without a goat_describe round trip.
pub fn invalid(e: &Value, message: String) -> SurfaceResult {
    let mut err =
        api::SurfaceError::new(ErrorCode::InvalidRequest, "invalid_params", message, false);
    let mut details = json!({"expectedSignature":signature(e)});
    if let Some((schema, truncated)) = goat2_host_mcp_catalog::shapes::compact_schema(
        &e["inputSchema"],
        goat2_host_mcp_catalog::shapes::COMPACT_SCHEMA_BUDGET,
    ) {
        details["inputSchema"] = schema;
        if truncated {
            details["inputSchemaTruncated"] = json!(true);
        }
    }
    err.details = Some(details);
    err.into()
}

/// [invalid] naming the first argument that does not fit the entry's schema and the shape it needs
/// (`details.argument`, `details.expectedShape`; docs/lanes/MCP-T3.md S3), and the values it may
/// take when it is an enum or a union of constants (`details.allowedValues`, JSON literals).
pub fn invalid_args(e: &Value, args: &Value, message: String) -> SurfaceResult {
    let mut result = invalid(e, message);
    // Screen and code cells never echo what the caller sent (their arguments may hold secrets).
    if matches!(e["path"].as_str(), Some("screen.run" | "code.run")) {
        return result;
    }
    let misfit = goat2_host_mcp_catalog::shapes::misfit_detail(&e["inputSchema"], args);
    if let (SurfaceResult::Error { error }, Some(misfit)) = (&mut result, misfit)
        && let Some(details) = error.details.as_mut()
    {
        details["argument"] = json!(misfit.argument);
        details["expectedShape"] = json!(misfit.expected_shape);
        if let Some(values) = misfit.allowed_values {
            details["allowedValues"] = Value::Array(values);
        }
    }
    result
}
