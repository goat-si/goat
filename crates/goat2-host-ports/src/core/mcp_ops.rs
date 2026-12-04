//! The pure helpers of goat2-host `core/mcp_ops.rs` that the MCP router uses (PART_HOT Wave 2 W2-ports).

use crate::api::Caller;

/// Return the active external MCP client grant when both the `ACTIVE_OUTSIDE_CLIENT` task-local
/// is set and `caller.thread_id` matches `client:<token_id>` (defense in depth).
pub fn outside_client_for_caller(caller: &Caller) -> Option<crate::auth::ClientTokenGrant> {
    let client = crate::auth::active_outside_client()?;
    if caller.thread_id.as_str() == format!("client:{}", client.token_id) {
        Some(client)
    } else {
        None
    }
}

// `is_plan_mode_key` lives in goat2-host-engines (W2-engines: the providers module reads it too).
pub use goat2_host_engines::providers::is_plan_mode_key;

pub fn is_plan_mode_option_id(id: &str) -> bool {
    let key: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        key.as_str(),
        "interactionmode" | "mode" | "permissionmode" | "collaborationmode"
    )
}
