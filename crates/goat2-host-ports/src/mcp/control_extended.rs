//! The extended control-plane MCP paths (moved from goat2-host `mcp/control_extended.rs`, PART_HOT
//! Wave 2 W2-ports): the router and core both route by them.

/// Returns `true` when `path` is handled by this module.
pub fn handles(path: &str) -> bool {
    matches!(
        path,
        "environment.settings_schema"
            | "bot.list"
            | "bot.read"
            | "bot.create"
            | "bot.update"
            | "mcp_server.list"
            | "mcp_server.status"
            | "skill.list"
            | "skill.set_enabled"
            | "secret.list"
            | "channel.list"
            | "channel.status"
    )
}
