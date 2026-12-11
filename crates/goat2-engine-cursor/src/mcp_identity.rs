//! Cursor's MCP tool calls in the shape GOAT's ACP driver reads (P2-B screen approval identity,
//! docs/gaps/acp-screen-identity.md).
//!
//! Recorded from the installed `cursor-agent` 2026.09.18 ACP server (`src/acp/tool-call-presentation.ts`
//! `summarizeToolCall` / `extractToolCallInput` and `src/acp/session-resources.ts` `formatOperation`):
//! - a `tool_call` / `tool_call_update` for an MCP call has `kind: "other"`, `title: "<server>: <tool>"`
//!   and `rawInput: {providerIdentifier, toolName, args}`, where `providerIdentifier` is the MCP server
//!   name the client gave in `session/new` (`goat` for GOAT's server) and `toolName` the server's
//!   own tool name;
//! - the `session/request_permission` for it repeats the call's `toolCallId` with only
//!   `title: "<name>: <toolName>"`, `kind: "other"` and the arguments as JSON text in `content` (no
//!   `rawInput`, no `_meta`).
//!
//! [normalize] rewrites the call's `rawInput` into the marked wrapper the shared driver reads
//! (`_meta.is_mcp_tool_call` with `rawInput.server` / `rawInput.tool` / `rawInput.arguments`,
//! goat2_engine_acp::mcp_tool), so the driver's record of the call names its server and tool and
//! a permission is checked against it. The permission's title is left as Cursor sent it: it names the
//! tool but its first part is Cursor's display name, so it can only agree with the record or make the
//! driver refuse the approval.
use goat2_engine_acp::items::ToolState;
use serde_json::{Map, Value};

/// The wrapper keys the shared driver reads; a Cursor input that already carries one is not rewritten.
const WRAPPER_KEYS: [&str; 6] = [
    "server",
    "tool",
    "arguments",
    "ServerName",
    "ToolName",
    "tool_name",
];

fn field<'a>(input: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The arguments of a permission request's `toolCall` (`formatOperation`'s Mcp case): no `rawInput`,
/// `kind: "other"`, a `"<name>: <tool>"` title and one text block holding exactly
/// `\`\`\`json\n<object>\n\`\`\``. Without them a goat_call approval has no target and is refused.
fn permission_arguments(tool: &ToolState) -> Option<Value> {
    if tool.raw_input.is_some()
        || tool.kind.as_deref() != Some("other")
        || !tool.title.as_deref().is_some_and(|t| t.contains(": "))
    {
        return None;
    }
    let [block] = tool.content.as_ref()?.as_array()?.as_slice() else {
        return None;
    };
    if block.get("type").and_then(Value::as_str) != Some("content") {
        return None;
    }
    let inner = block.get("content")?;
    if inner.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let text = inner.get("text")?.as_str()?;
    let json = text.strip_prefix("```json\n")?.strip_suffix("\n```")?;
    serde_json::from_str::<Value>(json)
        .ok()
        .filter(Value::is_object)
}

/// Cursor's MCP call input (`{providerIdentifier, toolName, args}`) as the shared driver's marked MCP
/// wrapper, and a permission request's JSON argument text as its input. Any other tool call is
/// returned unchanged, and so is an input that already names a server or tool in another spelling.
pub fn normalize(mut tool: ToolState) -> ToolState {
    if let Some(arguments) = permission_arguments(&tool) {
        tool.raw_input = Some(arguments);
        return tool;
    }
    let Some(input) = tool.raw_input.as_ref().and_then(Value::as_object) else {
        return tool;
    };
    let (Some(server), Some(name)) = (field(input, "providerIdentifier"), field(input, "toolName"))
    else {
        return tool;
    };
    if WRAPPER_KEYS.iter().any(|key| input.contains_key(*key)) {
        return tool;
    }
    let meta = match tool.meta.take() {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(meta)) => meta,
        Some(other) => {
            tool.meta = Some(other);
            return tool;
        }
    };
    let arguments = match input.get("args") {
        Some(args @ Value::Object(_)) => args.clone(),
        _ => Value::Object(Map::new()),
    };
    let mut wrapper = Map::new();
    wrapper.insert("server".into(), Value::String(server.to_owned()));
    wrapper.insert("tool".into(), Value::String(name.to_owned()));
    wrapper.insert("arguments".into(), arguments);
    let mut meta = meta;
    meta.insert("is_mcp_tool_call".into(), Value::Bool(true));
    tool.raw_input = Some(Value::Object(wrapper));
    tool.meta = Some(Value::Object(meta));
    tool
}

#[cfg(test)]
#[path = "mcp_identity_tests.rs"]
mod tests;
