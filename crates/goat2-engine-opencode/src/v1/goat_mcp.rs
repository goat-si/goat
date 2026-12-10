//! MCP configuration for the OpenCode 1 server.

use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use serde_json::{Value, json};

/// Port of `apps/engine-helper/src/engines/opencode/goatMcpConfig.ts:5-10`.
pub(super) fn goat_remote_config(endpoint: &str, authorization: &str) -> Value {
    json!({"type": "remote", "url": endpoint, "headers": {"Authorization": authorization}, "oauth": false})
}

/// Port of `apps/engine-helper/src/engines/opencode/goatMcpConfig.ts:22-48`.
pub(super) fn reserved_name(name: &str) -> bool {
    if name.trim().is_empty()
        || name.trim() != name
        || name.contains("..")
        || name
            .chars()
            .any(|c| c.is_ascii_control() || c.is_whitespace() || "*?[]{}/\\".contains(c))
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    for prefix in ["goat", "cua-driver", "cua_driver"] {
        if let Some(suffix) = lower.strip_prefix(prefix)
            && (suffix.is_empty() || suffix.starts_with('-') || suffix.starts_with('_'))
        {
            return true;
        }
    }
    false
}

/// Port of `apps/engine-helper/src/engines/opencode/goatMcpConfig.ts:54-69`.
pub(super) fn external_config(server: &ResolvedExternalMcpServer) -> Value {
    match &server.transport {
        ExternalMcpTransport::Http { url, headers } => {
            json!({"type": "remote", "url": url, "headers": headers, "oauth": false})
        }
        ExternalMcpTransport::Stdio { command, args, env } => {
            let command: Vec<&str> = std::iter::once(command.as_str())
                .chain(args.iter().map(String::as_str))
                .collect();
            json!({"type": "local", "command": command, "environment": env})
        }
    }
}

#[cfg(test)]
#[path = "goat_mcp_tests.rs"]
mod tests;
