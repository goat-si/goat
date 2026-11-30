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

/// Longest html.render title an MCP row keeps, in UTF-16 units as the host's HtmlRenderArgs::check
/// counts them (goat2-host api.rs): html.render refuses a longer one, so no page is kept for it.
pub const HTML_RENDER_TITLE_MAX_UNITS: usize =
    goat2_contracts::tool_output::HTML_RENDER_MAX_TITLE_LENGTH;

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
    // A titled goat_call may itself have an `arguments` field. Do not unwrap it when the
    // surrounding object is a dispatcher input: doing so would hide conflicting spellings.
    let titled_arguments = |tool: &str| {
        let dispatcher_input = tool == "goat_call"
            && raw_input.is_some_and(|input| {
                ["path", "name", "tool", "resource", "verb"]
                    .iter()
                    .any(|key| input.get(key).is_some())
                    || ["args", "arguments", "input"]
                        .iter()
                        .filter(|key| input.get(**key).is_some())
                        .count()
                        > 1
            });
        if dispatcher_input {
            raw_input.cloned().unwrap_or_else(|| json!({}))
        } else {
            fallback_arguments()
        }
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
    .chain(state.title.as_deref())
    .chain(state.name.as_deref());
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
                return Some(call(
                    SERVER_NAME,
                    tool.as_str(),
                    titled_arguments(tool.as_str()),
                ));
            }
        }
    }
    None
}

/// The input an MCP row keeps: for a goat_call to GOAT's own server only, {path}, the GOAT tool it
/// ran; Null otherwise. The route comes from the shared strict resolver goat2_contracts::goat_call_target (P3-S): v1's fold of the call's spellings
/// (packages/contracts/src/agentSurface/callArguments.ts:11-13,58-99: path, name, tool, or resource
/// with verb). Every spelling present must name the same string target and the argument spellings
/// (args, arguments, input) must agree, else the server refused the call and nothing is kept. One
/// line of at most 200 characters; the call's args are never kept.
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
    let mut target = goat2_contracts::goat_call_target(&call.arguments);
    if target.get("path").and_then(Value::as_str) == Some(HTML_RENDER_PATH)
        && let Some(args) = innermost_args(&call.arguments)
    {
        html_render_keys(&mut target, args);
    }
    target
}

/// The arguments of the GOAT tool a (possibly nested) goat_call finally runs: follows
/// surface.call / goat_call through args, arguments or input, as the resolver does.
fn innermost_args(arguments: &Value) -> Option<&Value> {
    let mut current = arguments;
    for _ in 0..=goat2_contracts::MAX_DISPATCH_DEPTH {
        let object = current.as_object()?;
        let args = ["args", "arguments", "input"]
            .into_iter()
            .find_map(|key| object.get(key));
        let path = object.get("path").and_then(Value::as_str);
        match path {
            Some("surface.call" | "goat_call") => current = args?,
            _ => return args,
        }
    }
    None
}

/// GOAT's html.render path, as goat_call names it and the host matches it.
const HTML_RENDER_PATH: &str = "html.render";
/// GOAT's html.render tool under the names [mcp_call] finds for it (v1 GOAT_MCP_TOOL_NAMES).
const HTML_RENDER_TOOLS: [&str; 2] = ["html_render", "goat_html_render"];

/// html.render's two match keys from its arguments into the target: `title`, the agent's own
/// string whole, inner newlines included (html.render keeps them, so a page titled "Two\nlines"
/// must not match a row logged as "Two"; the host's page_title trims it as html.render did when it
/// kept the page), and `height`, the number as sent (the host clamps it). A key that is missing or
/// not a string / number is left out, so the host matches nothing for that row. A title over
/// [HTML_RENDER_TITLE_MAX_UNITS] UTF-16 units is left out too: html.render refused the call and kept
/// no page, and a cut title could equal the title of another page of the same run and height, which
/// the refused row would then take (completed) or use up (failed).
fn html_render_keys(target: &mut Value, arguments: &Value) {
    let Some(arguments) = arguments.as_object() else {
        return;
    };
    if let Some(Value::String(title)) = arguments.get("title")
        && title.encode_utf16().count() <= HTML_RENDER_TITLE_MAX_UNITS
    {
        target["title"] = Value::String(title.clone());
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
    fn name_only_dispatcher_with_foreign_embedded_name_is_redacted() {
        let tool = state(json!({"name":"goat_call", "status":"completed",
            "rawInput":{"path":"screen.run", "args":{"code":"SOURCE_CANARY"}, "tool_name":"other__read"}}));
        for body in [
            crate::items::started_tool_body(&tool),
            crate::items::tool_body(&tool),
        ] {
            assert!(
                !serde_json::to_string(&body)
                    .unwrap()
                    .contains("SOURCE_CANARY")
            );
        }
        assert_eq!(mcp_call(&tool).unwrap().tool, "goat_call");
    }

    #[test]
    fn nested_routes_preserve_target_or_fail_closed() {
        for (arguments, expected, screen) in [
            (
                json!({"name":"surface.call", "input":{"tool":"html.render"}}),
                json!({"path":"html.render"}),
                false,
            ),
            (
                json!({"tool":"goat_call", "arguments":{"resource":"screen", "verb":"run", "args":{"code":"private"}}}),
                json!({"path":"screen.run"}),
                true,
            ),
            (json!({"path":"surface.call", "args":{}}), Value::Null, true),
            (
                json!({"path":"surface.call", "args":{"path":"html.render", "name":"screen.run"}}),
                Value::Null,
                true,
            ),
            (
                json!({"path":"surface.call", "args":{"path":"html.render"}, "input":{"path":"screen.run"}}),
                Value::Null,
                true,
            ),
        ] {
            let tool = state(
                json!({"status":"completed", "title":"mcp__goat__goat_call", "rawInput":arguments, "rawOutput": envelope()}),
            );
            let call = mcp_call(&tool).expect("an MCP call");
            let input = goat_call_target(&call);
            assert_eq!(input, expected);
            assert_eq!(
                goat2_contracts::is_screen_tool_call(Some(&call.tool_name()), &input),
                screen
            );
            let mut item: goat2_contracts::TurnItem = serde_json::from_value(json!({
                "id":"item", "threadId":"thread", "ordinal":1, "status":"running",
                "title":"provider title", "updatedAt":"2026-11-30T00:00:00Z",
                "type":"dynamic_tool", "toolName":call.tool_name(), "input":input
            }))
            .unwrap();
            item.redact_screen_tool();
            assert_eq!(item.title.as_deref() == Some("Screen tool"), screen);
        }
    }

    #[test]
    fn depth_limit_is_preserved_in_acp_projection() {
        for depth in [8, 9] {
            let mut input = json!({"path":"html.render"});
            for _ in 0..depth {
                input = json!({"path":"surface.call", "args":input});
            }
            let tool = state(
                json!({"status":"completed", "title":"mcp__goat__goat_call", "rawInput":input, "rawOutput":envelope()}),
            );
            let body = serde_json::to_value(crate::items::tool_body(&tool)).unwrap();
            if depth == 8 {
                assert_eq!(body["input"], json!({"path":"html.render"}));
                assert_eq!(body["outputMeta"], json!({"htmlRender":page()}));
            } else {
                assert_eq!(body["input"], Value::Null);
                assert_eq!(body["toolName"], "goat_screen_run");
                assert!(body.get("outputMeta").is_none());
            }
        }
    }

    #[test]
    fn conflicting_dispatcher_arguments_are_redacted_in_projection() {
        let html = json!({"path":"surface.call", "args":{"path":"html.render"}});
        let screen = json!({"path":"screen.run"});
        for input in [
            json!({"path":"surface.call", "arguments":html, "input":screen}),
            json!({"path":"surface.call", "arguments":html, "args":screen}),
            json!({"path":"surface.call", "args":html, "input":screen}),
        ] {
            let tool = state(
                json!({"status":"completed", "title":"mcp__goat__goat_call", "rawInput":input, "rawOutput":envelope()}),
            );
            let call = mcp_call(&tool).unwrap();
            assert_eq!(goat_call_target(&call), Value::Null, "{input}");
            let body = crate::items::tool_body(&tool);
            assert!(
                matches!(
                    body,
                    goat2_contracts::TurnItemBody::DynamicTool {
                        input: Value::Null,
                        output_meta: None,
                        ..
                    }
                ),
                "{input}: {body:?}"
            );
        }
        let input = json!({"path":"surface.call", "arguments":html, "args":html, "input":html});
        let tool = state(
            json!({"status":"completed", "title":"mcp__goat__goat_call", "rawInput":input, "rawOutput":envelope()}),
        );
        let body = serde_json::to_value(crate::items::tool_body(&tool)).unwrap();
        assert_eq!(body["input"], json!({"path":"html.render"}));
        assert_eq!(body["outputMeta"], json!({"htmlRender":page()}));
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

    fn html_call(tool: &str, title: &str) -> McpCall {
        let page = json!({"title": title, "height": 300, "html": "x"});
        let arguments = if tool == "goat_call" {
            json!({"path": "html.render", "args": page})
        } else {
            page
        };
        McpCall {
            server: SERVER_NAME.into(),
            tool: tool.into(),
            arguments,
        }
    }

    /// html.render refuses a title over 200 UTF-16 units and keeps no page, so the row logs no
    /// title: a cut one could match another page of the run. Counted in UTF-16 units as the host
    /// does, so 101 astral characters (202 units, 101 chars) are over too.
    #[test]
    fn an_over_long_html_render_title_is_left_out() {
        for title in ["x".repeat(201), "x".repeat(250), "\u{1F600}".repeat(101)] {
            for tool in ["goat_call", "html_render", "goat_html_render"] {
                assert_eq!(
                    goat_call_target(&html_call(tool, &title)),
                    json!({"path": "html.render", "height": 300}),
                    "{tool}: {} units",
                    title.encode_utf16().count()
                );
            }
        }
    }

    #[test]
    fn an_html_render_title_of_exactly_200_units_is_kept_whole() {
        for title in [
            "x".repeat(200),
            "\u{1F600}".repeat(100),
            format!("{}{}", "\u{1F600}".repeat(99), "ab"),
            format!(" {}\n{} ", "y".repeat(99), "z".repeat(98)),
        ] {
            assert_eq!(title.encode_utf16().count(), 200);
            for tool in ["goat_call", "html_render"] {
                assert_eq!(
                    goat_call_target(&html_call(tool, &title)),
                    json!({"path": "html.render", "title": title, "height": 300}),
                    "{tool}"
                );
            }
        }
    }
}
