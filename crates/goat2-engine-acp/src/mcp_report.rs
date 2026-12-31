//! The GOAT tool a call runs, as the agent program itself reports it.
//!
//! [crate::mcp_tool] reads a call to show it. Approvals read it here.

use std::sync::LazyLock;

use goat2_acp_mcp_bridge::tool_preflight::INTERNAL_ARGUMENTS;
use regex::Regex;
use serde_json::{Value, json};

use crate::agents::antigravity_goat_tools::is_goat_mcp_tool;
use crate::approval_identity::{ToolIdentity, full_identity, same_tool};
use crate::engine::approval_prompt::{SINGLE_PATH_KEYS, has_any_command_key};
use crate::items::ToolState;
use crate::mcp::SERVER_NAME;
use crate::mcp_tool::{McpCall, innermost_args, server_call};

/// Where an agent program names the MCP server and tool of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpReport {
    /// In ACP's `name` or in `_meta`.
    Fields,
    /// In the title agy makes, and in the input of its `call_mcp_tool`.
    Antigravity,
    /// Nowhere that GOAT can rely on, so no call is confirmed.
    Unproven,
}

/// What agy writes before the function name in a title.
static AGY_FUNCTION_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^(?:Running |Ran |Run )?(?:default_api:)?").expect("agy title"));

impl McpReport {
    /// Whether the program reports `identity`'s tool on GOAT's server. `sent` holds the request and the recorded
    /// updates as the agent sent them. One of them has to name the tool, and all have to be MCP calls of one kind.
    pub(crate) fn confirms(self, identity: &ToolIdentity, sent: &[ToolState]) -> bool {
        let named: Vec<McpCall> = sent
            .iter()
            .filter_map(|call| self.goat_call(call))
            .collect();
        let mut kinds = sent.iter().filter_map(|call| call.kind.as_deref());
        let kind = kinds.next();
        !named.is_empty()
            && named
                .iter()
                .all(|call| same_tool(&full_identity(call), &identity.named()))
            && sent.iter().all(|call| self.is_plain_call(call))
            && kinds.all(|other| Some(other) == kind)
    }

    /// Whether kind and shape fit an MCP call. Only agy and calls marked as MCP use `execute`, and
    /// Qwen Code gives a tool with a read-only hint the kind `read`.
    fn is_plain_call(self, call: &ToolState) -> bool {
        let kind_fits = match call.kind.as_deref() {
            Some("execute") => self == Self::Antigravity || call.is_mcp_tool_call(),
            Some("read") => self == Self::Fields,
            _ => true,
        };
        kind_fits && !is_other_call(call)
    }

    /// The tool of GOAT's server that one payload names in the program's own fields.
    pub(crate) fn goat_call(self, call: &ToolState) -> Option<McpCall> {
        self.is_plain_call(call).then_some(())?;
        let input = call.raw_input.clone().unwrap_or_default();
        let (tool, arguments) = match self {
            Self::Fields => named_in_fields(call, input)?,
            Self::Antigravity => named_by_antigravity(call, input)?,
            Self::Unproven => return None,
        };
        Some(server_call(SERVER_NAME, &tool, arguments))
    }
}

/// A command, a file, or a kind that is not one of an MCP call.
pub(crate) fn is_other_call(call: &ToolState) -> bool {
    let entries = |value: &Option<Value>| value.clone().filter(|v| !v.is_null() && *v != json!([]));
    let text_only = |content: &Value| {
        let mut entries = content.as_array().into_iter().flatten();
        content.is_array() && entries.all(|entry| entry["type"] == "content")
    };
    !matches!(
        call.kind.as_deref(),
        None | Some("other" | "read" | "execute")
    ) || call.raw_input.as_ref().is_some_and(has_any_command_key)
        || entries(&call.locations).is_some()
        || entries(&call.content).is_some_and(|content| !text_only(&content))
}

fn named_in_fields(call: &ToolState, input: Value) -> Option<(String, Value)> {
    let none = Value::Null;
    let meta = call.meta.as_ref().unwrap_or(&none);
    let text = |path: &str| meta.pointer(path).and_then(Value::as_str);
    // Grok's use_tool runs the tool its input names.
    if text("/x.ai~1tool/name") == Some("use_tool") {
        let tool = input["tool_name"].as_str()?.strip_prefix("goat__")?;
        return Some((tool.to_owned(), input["tool_input"].clone()));
    }
    if call.is_mcp_tool_call() {
        (input["server"] == SERVER_NAME).then_some(())?;
        return Some((
            input["tool"].as_str()?.to_owned(),
            input["arguments"].clone(),
        ));
    }
    if let Some(extension) = text("/goose/toolCall/extensionName") {
        let tool = text("/goose/toolCall/toolName").filter(|_| extension == SERVER_NAME)?;
        return Some((
            tool.strip_prefix("goat__").unwrap_or(tool).to_owned(),
            input,
        ));
    }
    let names = [
        call.name.as_deref(),
        text("/claudeCode/toolName"),
        text("/toolName"),
    ];
    let name = names.into_iter().flatten().next()?;
    let agree = names.into_iter().flatten().all(|other| other == name)
        && text("/serverId").is_none_or(|server| server == SERVER_NAME);
    let tool = name.strip_prefix("mcp__goat__").filter(|_| agree)?;
    Some((tool.to_owned(), input))
}

fn named_by_antigravity(call: &ToolState, input: Value) -> Option<(String, Value)> {
    let title = call.title.as_deref().unwrap_or_default();
    let title = title.trim_end_matches('?');
    let function = AGY_FUNCTION_TITLE.replace(title, "");
    let names_file = |own: &str| {
        let mut keys = SINGLE_PATH_KEYS.iter().filter(|key| **key != own);
        keys.any(|key| !input[*key].is_null())
    };
    if let Some(tool) = function.strip_prefix("mcp_goat_") {
        let is_other = call.kind.as_deref() == Some("other");
        let fits = !names_file("path") && is_input_of(tool, &input, is_other);
        return fits.then(|| (tool.to_owned(), input));
    }
    let tool = input["ToolName"].as_str()?;
    let is_proxy = call.name.as_deref() == Some("call_mcp_tool")
        || function == "call_mcp_tool"
        || title.strip_prefix("MCP Tool ") == Some(tool);
    (is_proxy && !names_file("") && input["ServerName"] == SERVER_NAME).then_some(())?;
    let arguments = match &input["Arguments"] {
        Value::String(text) => goat2_contracts::parse_string_arguments(text).unwrap_or_default(),
        arguments => arguments.clone(),
    };
    Some((tool.to_owned(), arguments))
}

/// Whether `input` has a field of the tool that runs. The kind `other` is enough for a tool not listed here,
/// and a known route for the tool a goat_call routes to.
fn is_input_of(tool: &str, input: &Value, is_other: bool) -> bool {
    let is_routed = matches!(tool, "goat_call" | "goat_surface_call" | "surface.call");
    let target = is_routed.then(|| goat2_contracts::goat_call_target(input));
    let no_input = json!({});
    let (tool, input) = match &target {
        Some(target) => (
            target["path"].as_str().unwrap_or_default(),
            innermost_args(input).unwrap_or(&no_input),
        ),
        None => (tool, input),
    };
    // A path like code.run is the tool goat_code_run.
    let tool = match tool.contains('.') {
        true => format!("goat_{}", tool.replace('.', "_")),
        false => tool.to_owned(),
    };
    let has = |fields: &[&str]| {
        let mut values = fields.iter().map(|field| &input[*field]);
        values.any(|value| value.is_string() || value.is_array())
    };
    match tool.as_str() {
        "goat_run" | "goat_code_run" | "goat_screen_run" => input["code"].is_string(),
        "goat_describe" | "goat_surface_describe" => {
            has(&[
                "path", "paths", "query", "name", "tool", "resource", "verb", "detail", "topic",
                "cursor",
            ]) || (is_other && is_empty(input))
        }
        "goat_call" | "goat_surface_call" => false,
        "memory_read" | "memory_search" | "memory_edit" => has(&["path", "query"]),
        "memory_list" => true,
        _ if is_routed => is_goat_mcp_tool(&tool),
        _ => is_other,
    }
}

/// Whether `input` has only fields that agents add for their own display.
fn is_empty(input: &Value) -> bool {
    let is_internal = |field: &String| INTERNAL_ARGUMENTS.contains(&field.as_str());
    input
        .as_object()
        .is_some_and(|input| input.keys().all(is_internal))
}
