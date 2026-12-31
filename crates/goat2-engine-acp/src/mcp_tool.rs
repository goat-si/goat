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
//! - _meta.serverId / _meta.toolName (qwen-code), _meta.goose.toolCall.{extensionName,toolName}
//!   (goose extensions), and Hermes server names (`mcp__editor_goat_<8 hex>__<tool>`);
//! - mcp__<server>__<tool> in _meta.toolName, _meta.claudeCode.toolName or the title (agents on
//!   the MCP-over-ACP bridge or the stdio bridge that qualify names that way);
//! - a GOAT tool named by the title in v1's GOAT title conventions ("mcp_goat_<tool>", Antigravity's
//!   "Running <tool>" / "Run <tool>?" / "Ran <tool>", a bare tool name), only for a name in GOAT's
//!   tool inventory ([crate::agents::antigravity_goat_tools::is_goat_mcp_tool]);
//! - the `acp-mcp-call` terminal fallback (`acp-mcp-call <path> [<json>]`) in the tool command,
//!   verbatim title, or embedded client terminal command line (v1 `acpMcpCallIdentity.ts:15,134-146`
//!   and `acpMcpCallInput.ts:7-26`).
//!
//! Not ported: omp device calls (`xd://` paths).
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

use crate::agents::antigravity_goat_tools::{GOAT_MCP_TOOL_NAMES, is_goat_mcp_tool};
use crate::items::ToolState;
use crate::mcp::SERVER_NAME;

/// Longest html.render title an MCP row keeps (html.render refuses a longer one).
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
/// Hermes names GOAT's server `editor_goat_<8 lowercase hex>` (v1 acpMcpCallInput.ts:43-50).
static HERMES_GOAT_SERVER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^editor_goat_[0-9a-f]{8}$").expect("hermes goat server"));

/// Match qwen's `_meta.toolName` against GOAT's known tool inventory (plus optional strict-MCP
/// session allowlist): exact match first, else longest boundary-aligned suffix match (v1
/// acpMcpCallIdentity.ts:75-86).
fn match_goat_meta_tool<'a>(
    meta_tool_name: &str,
    extra_goat_tools: &'a [String],
) -> Option<&'a str> {
    if let Some(exact) = GOAT_MCP_TOOL_NAMES
        .iter()
        .copied()
        .find(|&known| meta_tool_name == known)
    {
        return Some(exact);
    }
    if let Some(exact) = extra_goat_tools
        .iter()
        .map(String::as_str)
        .find(|&known| !known.is_empty() && meta_tool_name == known)
    {
        return Some(exact);
    }
    GOAT_MCP_TOOL_NAMES
        .iter()
        .copied()
        .chain(
            extra_goat_tools
                .iter()
                .map(String::as_str)
                .filter(|s| !s.is_empty()),
        )
        .filter(|&known| {
            meta_tool_name
                .strip_suffix(known)
                .and_then(|prefix| prefix.chars().next_back())
                .is_some_and(|ch| !ch.is_ascii_alphanumeric())
        })
        .max_by_key(|known| known.len())
}
/// Strict single-invocation parser for the POSIX/direct `acp-mcp-call` terminal fallback:
/// - `"$GOAT_ACP_MCP_CALL" acp-mcp-call <path> [json_object]`
/// - `[path/]goat2-acp-mcp-bridge[.exe] acp-mcp-call <path> [json_object]`
///
/// Rejects `=` in program tokens (preventing POSIX env-assignment prefixes like
/// `PATH=/evil/goat2-acp-mcp-bridge acp-mcp-call ...`) and all shell metacharacters.
static ACP_MCP_FALLBACK_DIRECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^(?<prog>"\$GOAT_ACP_MCP_CALL"|'\$GOAT_ACP_MCP_CALL'|\$GOAT_ACP_MCP_CALL|"(?:[^"=;|&`$<>()\r\n]+)"|'(?:[^'=;|&`$<>()\r\n]+)'|[^\s"'=\\;|&`$<>()\r\n]+)\s+acp-mcp-call\s+(?<tool>[A-Za-z0-9_.-]+)(?:\s+(?<args>.+))?$"#,
    )
    .expect("acp-mcp-call direct")
});
/// Strict single-invocation parser for the documented PowerShell pipe-to-stdin form:
/// `'<json_object>' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call <path> -`
static ACP_MCP_FALLBACK_POWERSHELL_RHS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^&\s+(?:"?\$env:GOAT_ACP_MCP_CALL"?|'\$env:GOAT_ACP_MCP_CALL')\s+acp-mcp-call\s+(?<tool>[A-Za-z0-9_.-]+)\s+-$"#,
    )
    .expect("acp-mcp-call powershell rhs")
});

fn is_allowed_fallback_program(raw: &str) -> bool {
    let trimmed = raw.trim();
    if matches!(
        trimmed,
        "\"$GOAT_ACP_MCP_CALL\"" | "'$GOAT_ACP_MCP_CALL'" | "$GOAT_ACP_MCP_CALL"
    ) {
        return true;
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .unwrap_or(trimmed);
    if unquoted.contains('=') || unquoted.contains("..") {
        return false;
    }
    let base = unquoted.rsplit(['/', '\\']).next().unwrap_or("");
    base.eq_ignore_ascii_case("goat2-acp-mcp-bridge")
        || base.eq_ignore_ascii_case("goat2-acp-mcp-bridge.exe")
}

/// The program an `acp-mcp-call` command starts, without the arguments a screen call must not show.
pub(crate) fn fallback_program(command: &str) -> Option<&str> {
    parse_acp_mcp_fallback_call(command)?;
    let direct = ACP_MCP_FALLBACK_DIRECT.captures(command.trim());
    let program = direct.and_then(|captures| captures.name("prog"));
    Some(program.map_or("$env:GOAT_ACP_MCP_CALL", |program| program.as_str()))
}

/// Returns `true` when `raw` contains any shell control, chaining, redirection, expansion, or
/// globbing character across POSIX `sh`/`bash`/`zsh`, PowerShell, and `cmd.exe`.
fn contains_unsafe_shell_chars(raw: &str) -> bool {
    raw.contains([
        ';', '&', '|', '<', '>', '$', '`', '#', '!', '%', '(', ')', '\n', '\r', '~', '*', '?',
    ])
}

/// Strictly parse a single-quoted JSON object `'...'` (with no embedded `'`).
/// Single-quoted strings are literal in POSIX `sh`/`bash`/`zsh` and PowerShell.
fn parse_single_quoted_json_object(trimmed: &str) -> Option<Value> {
    let inner = trimmed.strip_prefix('\'')?.strip_suffix('\'')?;
    if inner.contains('\'') || inner.contains(['\n', '\r']) {
        return None;
    }
    match serde_json::from_str::<Value>(inner).ok()? {
        obj @ Value::Object(_) => Some(obj),
        _ => None,
    }
}

/// Strictly parse one JSON object argument for a direct `acp-mcp-call` fallback invocation:
/// - single-quoted JSON object `'...'` with no embedded `'` (literal in POSIX & PowerShell)
/// - double-quoted JSON string `"{...}"` or bare JSON object `{...}` ONLY when the raw text
///   contains zero shell metacharacters across POSIX, PowerShell, and `cmd.exe`.
///
/// Any malformed, non-object, or potentially shell-interpreted input returns `None` (fail-closed
/// so the call stays a plain `CommandExecution`).
fn acp_mcp_fallback_input(value: &str) -> Option<Value> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.contains(['\n', '\r']) {
        return None;
    }
    if trimmed.starts_with('\'') {
        return parse_single_quoted_json_object(trimmed);
    }
    if contains_unsafe_shell_chars(trimmed) {
        return None;
    }
    if trimmed.starts_with('"') {
        return match serde_json::from_str::<Value>(trimmed).ok()? {
            Value::String(inner) => match serde_json::from_str::<Value>(&inner).ok()? {
                obj @ Value::Object(_) => Some(obj),
                _ => None,
            },
            _ => None,
        };
    }
    match serde_json::from_str::<Value>(trimmed).ok()? {
        obj @ Value::Object(_) => Some(obj),
        _ => None,
    }
}

/// Normalize a strictly parsed `acp-mcp-call <path> [args]` invocation to the exact MCP tool and
/// arguments `goat2-acp-mcp-bridge` dispatches, so `goat_call_target`, screen redaction, and
/// approval identity treat `screen.run`, `surface.describe`, `surface.call`, and `html.render`
/// identically to direct MCP calls.
fn normalize_acp_mcp_fallback(tool: &str, arguments: Value) -> McpCall {
    let (normalized_tool, normalized_args) = match tool {
        "screen.run" | "goat_screen_run" => ("goat_screen_run", arguments),
        "code.run" | "goat_run" | "goat_code_run" => ("goat_run", arguments),
        "surface.describe" | "goat_describe" | "goat_surface_describe" => {
            ("goat_describe", arguments)
        }
        "surface.call" | "goat_call" | "goat_surface_call" => ("goat_call", arguments),
        other => ("goat_call", json!({ "path": other, "args": arguments })),
    };
    McpCall {
        server: SERVER_NAME.to_owned(),
        tool: normalized_tool.to_owned(),
        arguments: normalized_args,
    }
}

/// Parse a standalone `acp-mcp-call` terminal fallback invocation. Rejects chained commands,
/// redirections, subshells, unknown programs, and invalid/non-object arguments so ambiguous shell
/// commands remain ordinary `CommandExecution` rows.
fn parse_acp_mcp_fallback_call(command: &str) -> Option<McpCall> {
    let trimmed = command.trim();
    if trimmed.is_empty() || trimmed.contains(['\n', '\r']) {
        return None;
    }
    if let Some((lhs, rhs)) = trimmed.rsplit_once('|')
        && let Some(captures) = ACP_MCP_FALLBACK_POWERSHELL_RHS.captures(rhs.trim())
        && let Some(tool) = captures.name("tool")
    {
        // Documented PowerShell syntax uses single-quoted JSON only (`'{}' | & $env:GOAT_ACP_MCP_CALL ... -`).
        // Single quotes in PowerShell are strictly literal (no `\"` breakout or `$(...)` expansion).
        let arguments = parse_single_quoted_json_object(lhs.trim())?;
        return Some(normalize_acp_mcp_fallback(tool.as_str(), arguments));
    }
    let captures = ACP_MCP_FALLBACK_DIRECT.captures(trimmed)?;
    let prog = captures.name("prog")?.as_str();
    if !is_allowed_fallback_program(prog) {
        return None;
    }
    let tool = captures.name("tool")?.as_str();
    let arguments = match captures.name("args") {
        None => json!({}),
        Some(raw) => acp_mcp_fallback_input(raw.as_str())?,
    };
    Some(normalize_acp_mcp_fallback(tool, arguments))
}

/// Parse an `acp-mcp-call` terminal fallback from a [ToolState]'s command fields (or verbatim
/// title ONLY when no structured command field is present). If any structured command field is
/// present and fails to parse, or if multiple structured command fields disagree, returns `None`
/// (fail closed) so a benign title can never hide a malicious command.
pub(crate) fn fallback_mcp_call_with_commands(
    state: &ToolState,
    embedded_commands: &[&str],
) -> Option<McpCall> {
    if state.is_plain {
        return None;
    }
    let raw_input = state.raw_input.as_ref().filter(|v| v.is_object());
    let tool_cmd = crate::items::tool_command(state);
    let command_line = raw_input.and_then(|i| trimmed(i.get("CommandLine")));
    let structured: Vec<&str> = tool_cmd
        .as_deref()
        .into_iter()
        .chain(command_line)
        .chain(embedded_commands.iter().copied())
        .filter(|s| !s.trim().is_empty())
        .collect();
    if !structured.is_empty() {
        let mut parsed: Option<McpCall> = None;
        for cmd in structured {
            let candidate = parse_acp_mcp_fallback_call(cmd)?;
            if let Some(prev) = &parsed
                && prev != &candidate
            {
                return None;
            }
            parsed = Some(candidate);
        }
        return parsed;
    }
    state.title.as_deref().and_then(parse_acp_mcp_fallback_call)
}

pub(crate) fn fallback_mcp_call(state: &ToolState) -> Option<McpCall> {
    fallback_mcp_call_with_commands(state, &[])
}

fn trimmed(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// The MCP call a tool call is, or None for the agent's own tools.
pub fn mcp_call(state: &ToolState) -> Option<McpCall> {
    mcp_call_with_commands_and_extra(state, &[], &[])
}

/// Like [mcp_call], additionally recognizing tools explicitly allowlisted for an active strict
/// MCP sandbox session (e.g. `memory_list` on the ephemeral dreaming MCP server).
pub(crate) fn mcp_call_with_extra_goat_tools(
    state: &ToolState,
    extra_goat_tools: &[String],
) -> Option<McpCall> {
    mcp_call_with_commands_and_extra(state, &[], extra_goat_tools)
}

/// True when a tool call's input names its MCP server, or its tool, in more than one field and
/// those fields disagree (`server` vs `ServerName`; `ToolName` vs `tool_name` vs `tool` when a
/// server is named, since `tool` alone is a goat_call route spelling). Two or more present fields
/// must be equal.
pub fn identity_aliases_conflict(raw_input: &Value) -> bool {
    let Some(input) = raw_input.as_object() else {
        return false;
    };
    let disagree = |keys: &[&str]| {
        let values: Vec<&Value> = keys.iter().filter_map(|key| input.get(*key)).collect();
        values.windows(2).any(|pair| pair[0] != pair[1])
    };
    let has_server = input.contains_key("server") || input.contains_key("ServerName");
    let tool_keys: &[&str] = if has_server {
        &["ToolName", "tool_name", "tool"]
    } else {
        &["ToolName", "tool_name"]
    };
    disagree(&["server", "ServerName"]) || disagree(tool_keys)
}

/// [identity_aliases_conflict] for a whole call: also true when `_meta` (`serverId`, `toolName`)
/// names another server or tool than `rawInput` (`ServerName`, or `server` in a marked wrapper,
/// and `ToolName`, or `tool` in a marked wrapper). Compared only
/// where both sides name it; `toolName` may carry the `mcp__<server>__` / `mcp::<server>::` prefix.
pub fn call_identity_conflict(state: &ToolState) -> bool {
    let Some(raw_input) = state.raw_input.as_ref().filter(|v| v.is_object()) else {
        return false;
    };
    if identity_aliases_conflict(raw_input) {
        return true;
    }
    let meta = state.meta.as_ref().and_then(Value::as_object);
    let meta_text = |key: &str| trimmed(meta.and_then(|m| m.get(key)));
    let raw_text = |key: &str| trimmed(raw_input.get(key));
    // `server` is a wrapper field only where `_meta` says the input is a wrapper; elsewhere it may be
    // the tool's own argument.
    let wrapper = meta.and_then(|m| m.get("is_mcp_tool_call")) == Some(&Value::Bool(true));
    let raw_server =
        raw_text("ServerName").or_else(|| wrapper.then(|| raw_text("server")).flatten());
    let meta_server = meta_text("serverId");
    if let (Some(raw), Some(meta)) = (raw_server, meta_server)
        && !raw.eq_ignore_ascii_case(meta)
    {
        return true;
    }
    let raw_tool = raw_text("ToolName").or_else(|| wrapper.then(|| raw_text("tool")).flatten());
    if let (Some(raw_tool), Some(meta_tool)) = (raw_tool, meta_text("toolName")) {
        let server = meta_server.or(raw_server).unwrap_or_default();
        let meta_tool = [format!("mcp__{server}__"), format!("mcp::{server}::")]
            .iter()
            .find_map(|prefix| meta_tool.strip_prefix(prefix.as_str()))
            .unwrap_or(meta_tool);
        return meta_tool != raw_tool;
    }
    false
}

fn strip_ascii_prefix<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

/// Like [mcp_call], also checking embedded client terminal command lines for `acp-mcp-call`
/// fallback invocations (v1 `extractMcpToolCallIdentity` with `embeddedTerminalCommands`).
pub fn mcp_call_with_commands(state: &ToolState, embedded_commands: &[&str]) -> Option<McpCall> {
    mcp_call_with_commands_and_extra(state, embedded_commands, &[])
}

/// GOAT's server runs a tool by its path or name (goat2_host_mcp_catalog::entry): name the
/// tool it runs, so screen.run is GOAT's screen tool and surface.call its dispatcher.
pub(crate) fn server_call(server: &str, tool: &str, arguments: Value) -> McpCall {
    McpCall {
        server: server.to_owned(),
        tool: match (server == SERVER_NAME, tool) {
            (true, "screen.run") => "goat_screen_run",
            (true, "surface.call" | "goat_surface_call") => "goat_call",
            _ => tool,
        }
        .to_owned(),
        arguments,
    }
}

fn mcp_call_with_commands_and_extra(
    state: &ToolState,
    embedded_commands: &[&str],
    extra_goat_tools: &[String],
) -> Option<McpCall> {
    if state.is_plain {
        return None;
    }
    let is_known_goat_tool = |name: &str| {
        is_goat_mcp_tool(name) || extra_goat_tools.iter().any(|t| !t.is_empty() && t == name)
    };
    let raw_input = state.raw_input.as_ref().filter(|v| v.is_object());
    // One input naming two servers or two tools is no one MCP call (C-gate review): reading one
    // alias would let it pass as whichever tool that alias names.
    if call_identity_conflict(state) {
        return None;
    }
    let meta = state.meta.as_ref().filter(|v| v.is_object());
    let input = |key: &str| trimmed(raw_input.and_then(|i| i.get(key)));
    let has_shell_command = !embedded_commands.is_empty()
        || crate::items::tool_command(state).is_some()
        || raw_input.is_some_and(|i| {
            ["CommandLine", "command_line", "commandLine"]
                .iter()
                .any(|key| i.get(*key).is_some_and(|v| !v.is_null()))
        });
    let is_non_mcp_kind = matches!(
        state.kind.as_deref(),
        Some("execute" | "edit" | "delete" | "read" | "search" | "fetch" | "move" | "think")
    );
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
    let call = server_call;
    if meta.and_then(|m| m.get("is_mcp_tool_call")) == Some(&Value::Bool(true))
        && let (Some(server), Some(tool)) = (input("server"), input("tool"))
        && !(server.eq_ignore_ascii_case(SERVER_NAME) && has_shell_command)
    {
        return Some(call(server, tool, fallback_arguments()));
    }
    if let (Some(server), Some(tool)) = (input("ServerName"), input("ToolName"))
        && !(server.eq_ignore_ascii_case(SERVER_NAME) && has_shell_command)
    {
        // agy types `Arguments` as raw JSON: an object, or a JSON string of one (decoded
        // strictly). Present but neither, it routes nowhere (never the wrapper's own fields).
        let arguments = match raw_input.and_then(|i| i.get("Arguments")) {
            Some(object @ Value::Object(_)) => object.clone(),
            Some(Value::String(text)) => {
                goat2_contracts::parse_string_arguments(text).unwrap_or(Value::Null)
            }
            Some(_) => Value::Null,
            None => fallback_arguments(),
        };
        return Some(call(server, tool, arguments));
    }
    let goose_tool_call = meta
        .and_then(|m| m.get("goose"))
        .and_then(|g| g.get("toolCall"))
        .and_then(Value::as_object);
    let meta_server_id = trimmed(meta.and_then(|m| m.get("serverId")));
    let meta_tool_name = trimmed(meta.and_then(|m| m.get("toolName")));
    if let (Some(server_id), Some(tool_name)) = (meta_server_id, meta_tool_name)
        && server_id.eq_ignore_ascii_case(SERVER_NAME)
        && !has_shell_command
        && let Some(known_tool) = match_goat_meta_tool(tool_name, extra_goat_tools)
    {
        return Some(call(SERVER_NAME, known_tool, titled_arguments(known_tool)));
    }
    let goose_extension = trimmed(goose_tool_call.and_then(|g| g.get("extensionName")));
    let asserts_foreign_origin = meta_server_id
        .is_some_and(|id| !id.eq_ignore_ascii_case(SERVER_NAME))
        || goose_extension.is_some_and(|ext| !ext.eq_ignore_ascii_case(SERVER_NAME));
    // qwen's serverId marks a real MCP server, but goose reports its built-in extensions
    // (developer__shell, edits) the same way as user MCP servers, so goose stays unclassified
    // and keeps its command and file-change projections (v1 acpMcpCallIdentity.ts:91-101).
    if asserts_foreign_origin {
        let (Some(server_id), Some(tool_name)) = (meta_server_id, meta_tool_name) else {
            return None;
        };
        let tool = [format!("mcp__{server_id}__"), format!("mcp::{server_id}::")]
            .iter()
            .find_map(|prefix| tool_name.strip_prefix(prefix.as_str()))
            .unwrap_or(tool_name);
        return (!tool.is_empty()).then(|| call(server_id, tool, fallback_arguments()));
    }
    let names = [
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|c| c.get("toolName")),
        goose_tool_call.and_then(|g| g.get("toolName")),
    ]
    .into_iter()
    .filter_map(|name| name.and_then(Value::as_str).map(|s| (s, false)))
    .chain(state.title.as_deref().map(|s| (s, true)))
    .chain(state.name.as_deref().map(|s| (s, false)));
    for (name, is_title) in names {
        let name = name.trim();
        let qualified = QUALIFIED.captures(name);
        if let Some(q) = &qualified {
            if HERMES_GOAT_SERVER.is_match(&q[1]) && is_known_goat_tool(&q[2]) {
                if !has_shell_command {
                    return Some(call(SERVER_NAME, &q[2], titled_arguments(&q[2])));
                }
                continue;
            }
            if !q[1].eq_ignore_ascii_case(SERVER_NAME) {
                return Some(call(&q[1], &q[2], fallback_arguments()));
            }
        }
        // Shell/command payloads are never direct GOAT MCP calls by title/name; only the strict
        // single-invocation `acp-mcp-call` fallback parser below may classify them.
        if has_shell_command {
            continue;
        }
        // GOAT's server key and its tools' prefix are both "goat": try every convention and keep
        // the first that names a known tool (v1 :119-133). Unwrap Antigravity's single-token
        // `Run <name>?` / `Running <name>` / `Ran <name>` wrapper first so qualified MCP calls
        // like `"Run mcp_goat_goat_screen_run?"` with `kind: "execute"` still match below while
        // bare titles (`"Run goat_run"`, `"goat_run"`, `"code.run"`) stay rejected on non-MCP kinds.
        let name = ANTIGRAVITY_TITLE
            .captures(name)
            .and_then(|c| c.name("name"))
            .map_or(name, |m| m.as_str());
        // On non-MCP tool kinds (`execute`, `edit`, `read`, etc.), never match bare titles like
        // `"goat_run"`, `"code.run"`, `"goat_describe"`, `"Run goat_run"`, or `"goat goat_run"`
        // as GOAT MCP tools. Only explicit MCP-qualified title prefixes are accepted.
        if is_title && is_non_mcp_kind {
            let (had_default_api, stripped) = match strip_ascii_prefix(name, "default_api:") {
                Some(rest) => (true, rest),
                None => (false, name),
            };
            if let Some(tool) = strip_ascii_prefix(stripped, "mcp__goat__")
                .or_else(|| strip_ascii_prefix(stripped, "mcp_goat_"))
            {
                if tool.eq_ignore_ascii_case("code.run") {
                    return Some(call(SERVER_NAME, "goat_run", fallback_arguments()));
                }
                if is_known_goat_tool(tool) {
                    return Some(call(SERVER_NAME, tool, titled_arguments(tool)));
                }
            } else if had_default_api {
                if stripped.eq_ignore_ascii_case("code.run") {
                    return Some(call(SERVER_NAME, "goat_run", fallback_arguments()));
                }
                if is_known_goat_tool(stripped) {
                    return Some(call(SERVER_NAME, stripped, titled_arguments(stripped)));
                }
            }
            continue;
        }
        // Gemini / Antigravity function declarations may carry a `default_api:` namespace prefix
        // (e.g. `default_api:goat_run` or `default_api:mcp_goat_goat_run`).
        let (had_default_api, name) = match strip_ascii_prefix(name, "default_api:") {
            Some(rest) => (true, rest),
            None => (false, name),
        };
        if ((!is_non_mcp_kind || had_default_api) && name.eq_ignore_ascii_case("code.run"))
            || name.eq_ignore_ascii_case("mcp__goat__code.run")
            || name.eq_ignore_ascii_case("mcp_goat_code.run")
        {
            return Some(call(SERVER_NAME, "goat_run", fallback_arguments()));
        }
        for convention in [&*GOAT_TITLE, &*GOAT_SUFFIX_TITLE, &*GOAT_BARE_TITLE] {
            if let Some(tool) = convention.captures(name).and_then(|c| c.name("tool"))
                && is_known_goat_tool(tool.as_str())
            {
                return Some(call(
                    SERVER_NAME,
                    tool.as_str(),
                    titled_arguments(tool.as_str()),
                ));
            }
        }
    }
    // Strict single-invocation `acp-mcp-call` terminal fallback matching (never lets a benign
    // title override a rejected structured command).
    fallback_mcp_call_with_commands(state, embedded_commands)
}

/// The input an MCP row keeps: for a goat_call to GOAT's own server only, {path}, the GOAT tool it
/// ran; Null otherwise. The route comes from the shared strict resolver goat2_contracts::goat_call_target (P3-S): v1's fold of the call's spellings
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
    if matches!(
        call.tool.as_str(),
        "goat_run" | "goat_code_run" | "code.run"
    ) {
        return goat2_contracts::sanitize_code_run_input(&call.arguments);
    }
    if call.tool != "goat_call" {
        return Value::Null;
    }
    let mut target = goat2_contracts::goat_call_target(&call.arguments);
    if matches!(
        target.get("path").and_then(Value::as_str),
        Some("code.run" | "goat_run" | "goat_code_run")
    ) {
        return goat2_contracts::sanitize_code_run_input(&call.arguments);
    }
    if target.get("path").and_then(Value::as_str) == Some(HTML_RENDER_PATH)
        && let Some(args) = innermost_args(&call.arguments)
    {
        html_render_keys(&mut target, args);
    }
    target
}

/// The arguments of the GOAT tool a (possibly nested) goat_call finally runs: follows
/// surface.call / goat_call through args, arguments or input, as the resolver does.
pub(crate) fn innermost_args(arguments: &Value) -> Option<&Value> {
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
/// GOAT's html.render tool under the names [mcp_call] finds for it (v1 GOAT_MCP_TOOL_NAMES and
/// `acp-mcp-call html.render`).
const HTML_RENDER_TOOLS: [&str; 3] = ["html_render", "goat_html_render", "html.render"];

/// html.render's two match keys from its arguments into the target: `title`, the agent's own
/// string whole, inner newlines included (html.render keeps them, so a page titled "Two\nlines"
/// must not match a row logged as "Two"), cut only past [TARGET_MAX_CHARS] characters (html.render
/// refuses a longer title, so a kept page's title is never cut; the host's page_title then trims it
/// as html.render did when it kept the page), and `height`, the number as sent (the host clamps
/// it). A key that is missing or not a string / number is left out, so the host matches nothing
/// for that row.
fn html_render_keys(target: &mut Value, arguments: &Value) {
    let Some(arguments) = arguments.as_object() else {
        return;
    };
    if let Some(Value::String(title)) = arguments.get("title") {
        target["title"] = Value::String(title.chars().take(TARGET_MAX_CHARS).collect());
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
mod tests;
