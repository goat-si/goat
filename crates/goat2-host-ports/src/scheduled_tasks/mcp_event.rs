//! The `mcp_event` schedule model (B-15): event kinds, the optional filter and its validation.

use serde::{Deserialize, Serialize};

use super::{ScheduleError, StoredWebhookFilter, StoredWebhookFilterOp};

/// Maximum UTF-8 bytes of an MCP event trigger's server name (matches the `mcp.events` bus).
pub const MAX_MCP_EVENT_SERVER_BYTES: usize = 128;
/// Maximum UTF-8 bytes of an MCP event trigger's `filter.method`.
pub const MAX_MCP_EVENT_METHOD_BYTES: usize = 128;
/// Maximum UTF-8 bytes of an MCP event trigger's `filter.uriPrefix`.
pub const MAX_MCP_EVENT_URI_PREFIX_BYTES: usize = 512;
/// Maximum payload predicates of one MCP event trigger.
pub const MAX_MCP_EVENT_PAYLOAD_FILTERS: usize = 16;
/// Maximum values of one MCP event payload `in` predicate.
pub const MAX_MCP_EVENT_FILTER_IN_VALUES: usize = 64;
/// Maximum UTF-8 bytes of one MCP event payload predicate path.
pub const MAX_MCP_EVENT_FILTER_PATH_BYTES: usize = 256;

/// Category of an external MCP server event that fires an `mcp_event` scheduled task.
/// Mirrors `goat2_host_mcp::mcp::events::McpEventKind` (same snake_case names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredMcpEventKind {
    ToolsListChanged,
    ResourcesUpdated,
    ResourcesListChanged,
    PromptsListChanged,
    ServerStateChanged,
    ToolApprovalBlocked,
    Notification,
}

impl StoredMcpEventKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 7] = [
        Self::ToolsListChanged,
        Self::ResourcesUpdated,
        Self::ResourcesListChanged,
        Self::PromptsListChanged,
        Self::ServerStateChanged,
        Self::ToolApprovalBlocked,
        Self::Notification,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToolsListChanged => "tools_list_changed",
            Self::ResourcesUpdated => "resources_updated",
            Self::ResourcesListChanged => "resources_list_changed",
            Self::PromptsListChanged => "prompts_list_changed",
            Self::ServerStateChanged => "server_state_changed",
            Self::ToolApprovalBlocked => "tool_approval_blocked",
            Self::Notification => "notification",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == raw)
    }
}

/// Optional narrowing of an MCP event trigger; every set field must match.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMcpEventFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Vec<StoredWebhookFilter>>,
}

/// Same rule as the `mcp.events` bus (`is_valid_event_server_name`): 1-128 bytes of ASCII
/// letters, digits, `.`, `_`, `-`, `:`, never `.`, `..` or a `..` sequence.
pub fn is_valid_mcp_event_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_MCP_EVENT_SERVER_BYTES
        && name != "."
        && name != ".."
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
}

pub(super) fn invalid(msg: impl Into<String>) -> ScheduleError {
    ScheduleError::InvalidRequest(msg.into())
}

fn normalize_bounded_text(
    field: &str,
    raw: Option<String>,
    max_bytes: usize,
) -> Result<Option<String>, ScheduleError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid(format!("{field} must not be empty when set")));
    }
    if trimmed.len() > max_bytes {
        return Err(invalid(format!(
            "{field} must be at most {max_bytes} bytes"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(invalid(format!(
            "{field} must not contain control characters"
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

fn is_scalar_json(value: &serde_json::Value) -> bool {
    matches!(
        value,
        serde_json::Value::String(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::Bool(_)
            | serde_json::Value::Null
    )
}

/// Validate one MCP event payload predicate (same operator rules as webhook filters).
pub fn validate_mcp_event_payload_filter(
    index: usize,
    filter: &StoredWebhookFilter,
) -> Result<(), ScheduleError> {
    let field = format!("schedule.filter.payload[{index}]");
    let path = filter.path.as_str();
    if path.trim().is_empty()
        || path.trim() != path
        || path.len() > MAX_MCP_EVENT_FILTER_PATH_BYTES
        || path.chars().any(char::is_control)
        || path.split('.').any(str::is_empty)
    {
        return Err(invalid(format!(
            "{field}.path must be a dot path of non-empty segments, at most {MAX_MCP_EVENT_FILTER_PATH_BYTES} bytes"
        )));
    }
    use serde_json::Value;
    match filter.op {
        StoredWebhookFilterOp::Equals | StoredWebhookFilterOp::NotEquals => match &filter.value {
            // `null` is refused: a stored `null` reads back as no value. Use `exists` instead.
            Some(v) if is_scalar_json(v) && !v.is_null() => Ok(()),
            Some(_) => Err(invalid(format!(
                "{field}.value must be a string, number or boolean (use exists for null)"
            ))),
            None => Err(invalid(format!(
                "{field}.value is required for equals/notEquals"
            ))),
        },
        StoredWebhookFilterOp::StartsWith => match &filter.value {
            Some(Value::String(s)) if !s.is_empty() => Ok(()),
            _ => Err(invalid(format!(
                "{field}.value must be a non-empty string for startsWith"
            ))),
        },
        StoredWebhookFilterOp::In => {
            let Some(Value::Array(values)) = &filter.value else {
                return Err(invalid(format!(
                    "{field}.value must be a non-empty array for op \"in\""
                )));
            };
            if values.is_empty() || values.len() > MAX_MCP_EVENT_FILTER_IN_VALUES {
                return Err(invalid(format!(
                    "{field}.value must contain between 1 and {MAX_MCP_EVENT_FILTER_IN_VALUES} items"
                )));
            }
            if values.iter().any(|v| !is_scalar_json(v) || v.is_null()) {
                return Err(invalid(format!(
                    "{field}.value items for op \"in\" must be strings, numbers or booleans"
                )));
            }
            Ok(())
        }
        StoredWebhookFilterOp::Exists => match &filter.value {
            None | Some(Value::Bool(_)) => Ok(()),
            Some(_) => Err(invalid(format!(
                "{field}.value must be omitted or a boolean for op \"exists\""
            ))),
        },
    }
}

impl StoredMcpEventFilter {
    /// Trim and bound every field; `None` when nothing is left to narrow by.
    pub fn validate_and_normalize(self) -> Result<Option<Self>, ScheduleError> {
        let method = normalize_bounded_text(
            "schedule.filter.method",
            self.method,
            MAX_MCP_EVENT_METHOD_BYTES,
        )?;
        let uri_prefix = normalize_bounded_text(
            "schedule.filter.uriPrefix",
            self.uri_prefix,
            MAX_MCP_EVENT_URI_PREFIX_BYTES,
        )?;
        let payload = match self.payload {
            Some(list) if list.is_empty() => None,
            Some(list) => {
                if list.len() > MAX_MCP_EVENT_PAYLOAD_FILTERS {
                    return Err(invalid(format!(
                        "schedule.filter.payload must contain at most {MAX_MCP_EVENT_PAYLOAD_FILTERS} predicates"
                    )));
                }
                for (index, filter) in list.iter().enumerate() {
                    validate_mcp_event_payload_filter(index, filter)?;
                }
                Some(list)
            }
            None => None,
        };
        let normalized = Self {
            method,
            uri_prefix,
            payload,
        };
        Ok((normalized != Self::default()).then_some(normalized))
    }
}
