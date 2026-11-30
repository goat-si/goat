//! MCP tool calls among ACP tool calls: which server and tool a call ran, the goat_call target the
//! log keeps, and the compact output metadata (`outputMeta`: htmlRender, mcpApp, ids) the client
//! renders rows from.
//!
//! ACP has no typed MCP tool call, so each agent reports one in its own shape. [mcp_call] reads
//! the shapes GOAT 2's ACP agents send, a subset of v1 extractMcpToolCallIdentity
//! (packages/provider-acp/src/server/acpMcpCallIdentity.ts:46-150 @0ef9f693032):
//! - _meta.is_mcp_tool_call with rawInput.server / rawInput.tool: Grok's use_tool once
//!   [crate::agents::grok_tools::normalize_mcp_tool_call] rewrote it, and codex-acp;
//! - rawInput.ServerName / rawInput.ToolName: Antigravity's call_mcp_tool ("MCP Tool <tool>");
//! - mcp__<server>__<tool> in _meta.toolName, _meta.claudeCode.toolName or the title (agents on
//!   the MCP-over-ACP bridge or the stdio bridge that qualify names that way);
//! - a GOAT tool named by the title in v1's GOAT title conventions ("mcp_goat_<tool>", Antigravity's
//!   "Running <tool>" / "Run <tool>?" / "Ran <tool>", a bare tool name), only for a name in GOAT's
//!   tool inventory ([crate::agents::antigravity_goat_tools::is_goat_mcp_tool]).
//!
//! Not ported (no GOAT 2 ACP agent sends them yet): qwen's _meta.serverId, goose extensions,
//! Hermes names, omp device calls and the acp-mcp-call terminal fallback.
//!
//! The output follows v1 acpMcpToolCallOutput (toolProjection.ts:7-21) over rawOutput, else
//! content (adapter.ts:1722), and its metadata is the shared
//! [goat2_contracts::tool_output::compact_tool_output], as the Codex driver keeps it
//! (goat2-engine-codex src/items.rs output_meta, lane B 13b @2041212dd3f). An agent that reports a
//! summary in place of the MCP result (Antigravity agy 1.3/1.4, v1
//! AntigravityAdapterV2.test.ts:527-660) has no metadata here: the host gives that row the page it
//! recorded for the run (goat2-host html_render/recover.rs, v1 McpProviderSessions.takeHtmlRender),
//! matched on the title and height [goat_call_target] keeps for an html.render row.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::agents::antigravity_goat_tools::is_goat_mcp_tool;
use crate::items::ToolState;
use crate::mcp::SERVER_NAME;

/// Longest goat_call target kept (the Codex driver's SUMMARY_MAX_CHARS).
pub const TARGET_MAX_CHARS: usize = 200;

/// The MCP server and tool one ACP tool call ran, and the arguments it ran with.
#[derive(Debug, Clone, PartialEq)]
pub struct McpCall {
    pub server: String,
    pub tool: String,
    pub arguments: Value,
}

impl McpCall {
    /// v1's MCP row name, <server>.<tool> (adapter.ts:2757).
    pub fn tool_name(&self) -> String {
        format!("{}.{}", self.server, self.tool)
    }
}

/// v1 GOAT_MCP_TITLE_CALL (acpMcpCallIdentity.ts:21-22).
static GOAT_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:@|mcp[-_]{1,2})?goat[-_.:/ ]{1,3}(?<tool>[A-Za-z0-9][A-Za-z0-9_.-]*)(?::.*)?$",
    )
    .expect("goat title")
});
/// v1 GOAT_MCP_TITLE_SUFFIX_CALL (:29-30).
static GOAT_SUFFIX_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?<tool>[A-Za-z0-9][A-Za-z0-9_.-]*?)(?: \(goat MCP Server\)(?::|$)|[-_.]goat$)",
    )
    .expect("goat suffix title")
});
/// v1 GOAT_MCP_BARE_TITLE_CALL (:37).
static GOAT_BARE_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?<tool>[A-Za-z0-9_]+)(?::\s*\{|$)").expect("bare title"));
/// v1 ANTIGRAVITY_TOOL_TITLE (:38).
static ANTIGRAVITY_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:Run(?:ning)?|Ran) (?<name>[^\s?]+)\??$").expect("antigravity title")
});
/// mcp__<server>__<tool> (v1 :114).
static QUALIFIED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^mcp__(.+?)__(.+)$").expect("qualified"));

fn trimmed(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The MCP call a tool call is, or None for the agent's own tools.
pub fn mcp_call(state: &ToolState) -> Option<McpCall> {
    let raw_input = state.raw_input.as_ref().filter(|v| v.is_object());
    let meta = state.meta.as_ref().filter(|v| v.is_object());
    let input = |key: &str| trimmed(raw_input.and_then(|i| i.get(key)));
    // v1 adapter.ts:2758: the identity's own arguments, else rawInput.arguments, else rawInput.
    let fallback_arguments = || {
        raw_input
            .and_then(|i| i.get("arguments"))
            .filter(|a| a.is_object())
            .or(raw_input)
            .cloned()
            .unwrap_or_else(|| json!({}))
    };
    let call = |server: &str, tool: &str, arguments: Value| McpCall {
        server: server.to_owned(),
        tool: tool.to_owned(),
        arguments,
    };
    if meta.and_then(|m| m.get("is_mcp_tool_call")) == Some(&Value::Bool(true))
        && let (Some(server), Some(tool)) = (input("server"), input("tool"))
    {
        return Some(call(server, tool, fallback_arguments()));
    }
    if let (Some(server), Some(tool)) = (input("ServerName"), input("ToolName")) {
        let arguments = raw_input
            .and_then(|i| i.get("Arguments"))
            .filter(|a| a.is_object())
            .cloned()
            .unwrap_or_else(fallback_arguments);
        return Some(call(server, tool, arguments));
    }
    let names = [
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|c| c.get("toolName")),
    ]
    .into_iter()
    .filter_map(|name| name.and_then(Value::as_str))
    .chain(state.title.as_deref());
    for name in names {
        let name = name.trim();
        let qualified = QUALIFIED.captures(name);
        if let Some(q) = &qualified
            && !q[1].eq_ignore_ascii_case(SERVER_NAME)
        {
            return Some(call(&q[1], &q[2], fallback_arguments()));
        }
        // GOAT's server key and its tools' prefix are both "goat": try every convention and keep
        // the first that names a known tool (v1 :119-133).
        let name = ANTIGRAVITY_TITLE
            .captures(name)
            .and_then(|c| c.name("name"))
            .map_or(name, |m| m.as_str());
        for convention in [&*GOAT_TITLE, &*GOAT_SUFFIX_TITLE, &*GOAT_BARE_TITLE] {
            if let Some(tool) = convention.captures(name).and_then(|c| c.name("tool"))
                && is_goat_mcp_tool(tool.as_str())
            {
                return Some(call(SERVER_NAME, tool.as_str(), fallback_arguments()));
            }
        }
    }
    None
}

/// The input an MCP row keeps: for a goat_call to GOAT's own server only, {path}, the GOAT tool it
/// ran; Null otherwise. Ported from the Codex driver's goat_call_target (goat2-engine-codex
/// src/items.rs:169-211 @2041212dd3f, a private function of lane B's crate, so it cannot be shared
/// without touching that crate): v1's fold of the call's spellings
/// (packages/contracts/src/agentSurface/callArguments.ts:11-13,58-99: path, name, tool, or resource
/// with verb). Every spelling present must name the same string target and the argument spellings
/// (args, arguments, input) must agree, else the server refused the call and nothing is kept. One
/// line of at most [TARGET_MAX_CHARS] characters; the call's args are never kept.
///
/// html.render adds the two keys the host matches a recorded page on (goat2-host
/// html_render/recover.rs, P3-R): {path: "html.render", title, height}, for a goat_call to
/// html.render and for GOAT's own html_render tool (Antigravity's "Running html_render", whose
/// arguments are the call's). See [html_render_keys].
pub fn goat_call_target(call: &McpCall) -> Value {
    if call.server != SERVER_NAME {
        return Value::Null;
    }
    if HTML_RENDER_TOOLS.contains(&call.tool.as_str()) {
        let mut target = json!({ "path": HTML_RENDER_PATH });
        html_render_keys(&mut target, &call.arguments);
        return target;
    }
    if call.tool != "goat_call" {
        return Value::Null;
    }
    let Some(arguments) = call.arguments.as_object() else {
        return Value::Null;
    };
    let mut spellings: Vec<&Value> = ["path", "name", "tool"]
        .into_iter()
        .filter_map(|key| arguments.get(key))
        .collect();
    let joined = match (arguments.get("resource"), arguments.get("verb")) {
        (Some(Value::String(resource)), Some(Value::String(verb))) => {
            Some(Value::from(format!("{resource}.{verb}")))
        }
        _ => None,
    };
    spellings.extend(joined.as_ref());
    let args: Vec<&Value> = ["args", "arguments", "input"]
        .into_iter()
        .filter_map(|key| arguments.get(key))
        .collect();
    let Some(Value::String(path)) = spellings.first().copied() else {
        return Value::Null;
    };
    let agree = spellings.iter().all(|s| s.as_str() == Some(path.as_str()))
        && args.windows(2).all(|pair| pair[0] == pair[1]);
    if !agree || path.chars().count() > TARGET_MAX_CHARS || path.contains(['\n', '\r']) {
        return Value::Null;
    }
    let mut target = json!({ "path": path });
    if path == HTML_RENDER_PATH
        && let Some(args) = args.first()
    {
        html_render_keys(&mut target, args);
    }
    target
}

/// GOAT's html.render path, as goat_call names it and the host matches it.
const HTML_RENDER_PATH: &str = "html.render";
/// GOAT's html.render tool under the names [mcp_call] finds for it (v1 GOAT_MCP_TOOL_NAMES).
const HTML_RENDER_TOOLS: [&str; 2] = ["html_render", "goat_html_render"];

/// html.render's two match keys from its arguments into the target: `title`, the agent's own
/// string cut to its first non-blank line and to at most [TARGET_MAX_CHARS] characters (html.render
/// refuses a longer title, so a kept page's title is never cut; the host's page_title then trims it
/// as html.render did when it kept the page), and `height`, the number as sent (the host clamps
/// it). A key that is missing or not a string / number is left out, so the host matches nothing
/// for that row.
fn html_render_keys(target: &mut Value, arguments: &Value) {
    let Some(arguments) = arguments.as_object() else {
        return;
    };
    if let Some(Value::String(title)) = arguments.get("title") {
        let line = title
            .split(['\n', '\r'])
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default();
        let line: String = line.chars().take(TARGET_MAX_CHARS).collect();
        target["title"] = Value::String(line);
    }
    if let Some(height @ Value::Number(_)) = arguments.get("height") {
        target["height"] = height.clone();
    }
}

/// v1 acpMcpToolCallOutput (toolProjection.ts:7-21): a {result, error} envelope as the output v1
/// stored for an MCP result; anything else as sent.
pub fn mcp_output(raw: &Value) -> Value {
    let Some(record) = raw.as_object() else {
        return raw.clone();
    };
    if !record.contains_key("result") && !record.contains_key("error") {
        return raw.clone();
    }
    let result = record
        .get("result")
        .filter(|r| r.is_object())
        .and_then(goat2_contracts::tool_output::mcp_tool_result_output);
    let error = record
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str);
    match (error, result) {
        (None, Some(result)) => result,
        (None, None) => raw.clone(),
        (Some(error), None) => json!({ "error": error }),
        (Some(error), Some(result)) => json!({ "error": error, "result": result }),
    }
}

/// The compact metadata of a finished MCP call's output (rawOutput, else content); None for a call
/// still running or without metadata.
pub fn output_meta(state: &ToolState) -> Option<Box<goat2_contracts::CompactToolOutput>> {
    if !state.is_terminal() {
        return None;
    }
    let raw = state.raw_output.as_ref().or(state.content.as_ref())?;
    goat2_contracts::tool_output::compact_tool_output(Some(&mcp_output(raw)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(update: Value) -> ToolState {
        let mut tool = ToolState {
            tool_call_id: "t".into(),
            ..ToolState::default()
        };
        tool.merge(&update);
        tool
    }

    fn page() -> Value {
        json!({"attachmentId": "att-1", "title": "Report", "height": 400})
    }

    fn envelope() -> Value {
        json!({"status": "ok", "value": {"htmlRender": page()}})
    }

    #[test]
    fn grok_use_tool_results_keep_their_page() {
        // Grok 1.x: use_tool with "<server>__<tool>", the MCP text as OkayOutput.
        let mut tool = state(json!({"status": "completed", "title": "use_tool",
            "_meta": {"x.ai/tool": {"name": "use_tool"}},
            "rawInput": {"tool_name": "goat__goat_call", "tool_input": {"path": "html.render", "args": {"html": "x"}}},
            "rawOutput": {"type": "MCP", "output": {"OkayOutput": envelope().to_string()}}}));
        crate::agents::grok_tools::normalize_mcp_tool_call(&mut tool);
        let call = mcp_call(&tool).expect("an MCP call");
        assert_eq!(call.tool_name(), "goat.goat_call");
        assert_eq!(goat_call_target(&call), json!({"path": "html.render"}));
        let meta = serde_json::to_value(output_meta(&tool)).unwrap();
        assert_eq!(meta, json!({"htmlRender": page()}));
    }

    #[test]
    fn antigravity_and_qualified_names_are_mcp_calls_and_built_ins_are_not() {
        let name = |update: Value| mcp_call(&state(update)).map(|c| c.tool_name());
        for title in [
            "Running html_render",
            "Run mcp_goat_html_render?",
            "Ran goat_html_render",
            "mcp__goat__html_render",
        ] {
            let found = name(json!({"title": title})).unwrap_or_default();
            assert!(
                found.starts_with("goat.") && found.ends_with("html_render"),
                "{title}: {found}"
            );
        }
        assert_eq!(
            name(
                json!({"title": "x", "_meta": {"claudeCode": {"toolName": "mcp__figma__get_code"}}})
            ),
            Some("figma.get_code".into())
        );
        assert_eq!(
            name(
                json!({"title": "MCP Tool lookup", "rawInput": {"ServerName": "docs", "ToolName": "lookup"}})
            ),
            Some("docs.lookup".into())
        );
        // The agent's own tools and unknown GOAT-looking names are not MCP calls.
        for title in [
            "Running client_view_file",
            "Terminal",
            "Run mcp_goat_not_a_tool?",
            "goat_nope",
        ] {
            assert_eq!(name(json!({"title": title})), None, "{title}");
        }
    }

    #[test]
    fn errors_keep_only_the_flag_and_plain_text_has_no_metadata() {
        let failed = state(json!({"title": "mcp__goat__goat_call", "status": "failed",
            "rawOutput": {"error": {"message": "private failure"}}}));
        assert_eq!(
            serde_json::to_value(output_meta(&failed)).unwrap(),
            json!({"isError": true})
        );
        let summary = state(
            json!({"title": "Running html_render", "status": "completed",
            "rawOutput": "Summary of the step"}),
        );
        assert!(output_meta(&summary).is_none());
        let running = state(
            json!({"title": "mcp__goat__goat_call", "status": "in_progress",
            "rawOutput": envelope()}),
        );
        assert!(output_meta(&running).is_none());
    }
}
