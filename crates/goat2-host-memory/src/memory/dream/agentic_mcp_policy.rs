//! Fail-closed tool-name and approval-request policy matching for Agentic Dreaming MCP sessions.

use goat2_contracts::{ProviderRequestKind, RequestKind, TurnItem, TurnItemBody};

use super::ALLOWED_DREAM_MCP_TOOLS;

/// Checks whether a candidate tool name token matches one of the 4 allowed memory sandbox tools
/// on the built-in `goat` MCP server (bare or provider-prefixed, and nothing else).
pub fn matches_allowed_dream_tool_name(raw: &str) -> bool {
    let normalized = raw.trim().to_ascii_lowercase();
    let normalized = normalized
        .strip_prefix("default_api:")
        .unwrap_or(&normalized);
    if normalized.is_empty() {
        return false;
    }
    for allowed in ALLOWED_DREAM_MCP_TOOLS {
        if normalized == *allowed
            || normalized == format!("mcp__goat__{allowed}")
            || normalized == format!("mcp_goat_{allowed}")
            || normalized == format!("mcp:goat:{allowed}")
            || normalized == format!("goat__{allowed}")
            || normalized == format!("goat:{allowed}")
            || normalized == format!("goat: {allowed}")
            || normalized == format!("goat/{allowed}")
            || normalized == format!("goat.{allowed}")
        {
            return true;
        }
    }
    false
}

fn is_mcp_qualified_allowed_dream_tool(raw: &str) -> bool {
    let normalized = raw.trim().to_ascii_lowercase();
    let normalized = normalized
        .strip_prefix("default_api:")
        .unwrap_or(&normalized);
    ALLOWED_DREAM_MCP_TOOLS.iter().any(|allowed| {
        normalized == format!("mcp__goat__{allowed}")
            || normalized == format!("mcp_goat_{allowed}")
            || normalized == format!("mcp:goat:{allowed}")
    })
}

/// Fail-closed permission gate for Dreaming engine approval requests (defense in depth behind
/// each driver's `start_strict_mcp_session` isolation). Never permits `Command` approvals.
pub fn is_allowed_dream_permission_request(
    kind: &RequestKind,
    summary: &str,
    item: Option<&TurnItem>,
) -> bool {
    if !matches!(kind, RequestKind::Approval) {
        return false;
    }
    if let Some(turn_item) = item {
        match &turn_item.body {
            TurnItemBody::ApprovalRequest {
                request_kind,
                prompt,
                ..
            } => {
                if !matches!(
                    request_kind,
                    ProviderRequestKind::Permission | ProviderRequestKind::McpElicitation
                ) {
                    return false;
                }
                if let Some(prompt_text) = prompt
                    && is_single_allowed_tool_text(prompt_text)
                {
                    return true;
                }
            }
            _ => return false,
        }
    }
    is_single_allowed_tool_text(summary)
}

fn is_single_allowed_tool_text(text: &str) -> bool {
    let trimmed = text.trim();
    if matches_allowed_dream_tool_name(trimmed) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    for prefix in [
        "use tool ",
        "run tool ",
        "call tool ",
        "mcp tool: ",
        "mcp tool ",
        "tool ",
    ] {
        if let Some(rest) = lower.strip_prefix(prefix)
            && matches_allowed_dream_tool_name(rest.trim())
        {
            return true;
        }
    }
    // Antigravity approval titles wrap MCP-qualified names as `Run mcp_goat_<tool>?` /
    // `Running mcp_goat_<tool>` / `Ran mcp_goat_<tool>`. Never match bare `run memory_list`.
    for prefix in ["running ", "run ", "ran "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let candidate = rest.trim().strip_suffix('?').unwrap_or(rest.trim()).trim();
            if is_mcp_qualified_allowed_dream_tool(candidate) {
                return true;
            }
        }
    }
    false
}
