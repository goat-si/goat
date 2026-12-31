//! Which tool a pending ACP approval is for (P2-B, gap docs/gaps/acp-screen-identity.md).
//!
//! ACP's `session/request_permission` names its tool call by `toolCallId` and may repeat or omit
//! the call's title, kind and `rawInput`; the call itself arrives as `tool_call` /
//! `tool_call_update` session updates before or after the request. ACP has no typed MCP tool
//! call, so the MCP server and tool come from agent-specific shapes ([crate::mcp_tool::mcp_call]).
//!
//! GOAT 1 tied the two together implicitly: it filled the request's omitted fields from the tracked
//! call (`withTrackedPermissionToolCall`, packages/provider-acp/src/server/runtimeModel.ts:1108-1129
//! @916b5ccc1b2), projected the approval by `toolCallId` (adapter.ts:4148-4232), and read the MCP
//! identity from the merged call state (`extractMcpToolCallIdentity`, acpMcpCallIdentity.ts:46-148,
//! used at adapter.ts:1712 and :2722). It never compared the sources, and any engine that listed the
//! screen skill got `screen` (apps/server/src/orchestration-v2/ScreenSkills.ts:107-116).
//!
//! GOAT 2 compares them before an approval is raised. Three sources speak for one call id:
//! - the permission request's own `toolCall`;
//! - [CallRecords]: the driver's record of every `tool_call` / `tool_call_update` for that call,
//!   merged as the agent sent it (before the flavor rewrites an update, so Antigravity's screen
//!   relabelling cannot hide a foreign server), with the first identity it named kept and any later
//!   different identity marked as a conflict;
//! - the projector's tracked call, after flavor normalization (Grok's `use_tool` split only becomes
//!   an MCP call there).
//!
//! The MCP bridge itself cannot add a fourth source: an agent asks permission before it sends the
//! MCP `tools/call`, and the call carries no ACP `toolCallId`.
//!
//! [resolve] refuses (never guesses) when two sources name different tools, when the record saw the
//! call change tools, when a partial source (server without tool, or the reverse) disagrees with a
//! complete one, when a source routes the call to GOAT's server without naming the tool, or when
//! anything marks the call as a screen call without a complete GOAT screen identity. A call no
//! source routes to an MCP tool at all is an ordinary approval: it shows no identity and is never a
//! screen approval. A subagent's call is never matched against the root session's tracked call.

use std::collections::VecDeque;

use serde_json::{Map, Value};

use crate::engine::approval_prompt::{
    CommandDigest, CommandExtraction, command_digest, extract_command_from_input,
};
use crate::items::ToolState;
use crate::mcp::SERVER_NAME;
use crate::mcp_report::is_other_call;
use crate::mcp_tool::{McpCall, goat_call_target, mcp_call_with_extra_goat_tools};
use crate::policy::{ChangedPaths, changed_paths_of_tool_call, merge_changed_paths};
use crate::wire::text_field;

/// Calls the record keeps per session (that session's oldest dropped first), so a busy subagent
/// cannot push out the root session's calls. A dropped call falls back to the other two sources
/// when an approval is raised, and an accept of an approval whose record was dropped is refused.
pub const MAX_RECORDED_CALLS: usize = 256;
/// Calls the record keeps across all sessions (oldest dropped first).
pub const MAX_RECORDED_CALLS_TOTAL: usize = 4 * MAX_RECORDED_CALLS;
/// A recorded `rawInput` larger than this is not kept for later merges; the identity it named is.
const MAX_RECORDED_INPUT_BYTES: usize = 64 * 1024;
/// Longest server, tool, target or call id an approval shows.
const MAX_LABEL_PART_CHARS: usize = 120;
/// Why a call whose input names two different servers or tools is refused.
pub const ALIAS_CONFLICT_REASON: &str = "the tool call's input names more than one server or tool";
/// Why a goat_call whose target GOAT cannot resolve is refused (it could be screen.run, so it is
/// handled as fail closed as a screen call, but it is not one). It names the required field and the
/// call shape that resolves, because a model reads it after leaving `path` out.
pub const UNRESOLVED_GOAT_CALL_REASON: &str = "a goat_call whose target path is missing or conflicting, so it could be any GOAT tool (goat_call requires its \"path\" field; pass path and args only, without name, tool, resource or verb aliases that disagree)";

/// The MCP tool an approval is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolIdentity {
    pub server: String,
    pub tool: String,
    /// The GOAT tool a goat_call routes to (`screen.run`), when it resolves.
    pub target: Option<String>,
    pub call_id: String,
}

impl ToolIdentity {
    /// GOAT's screen tool, called directly or through goat_call.
    pub fn is_screen(&self) -> bool {
        self.server == SERVER_NAME
            && (self.tool == "goat_screen_run"
                || (self.tool == "goat_call" && self.target.as_deref() == Some("screen.run")))
    }

    /// GOAT's Universal Code Mode outer runner (`goat_run`), called directly or through `goat_call`.
    /// The outer runner is sandboxed and every gated `goat_call` inside the cell enforces policy
    /// individually, so `goat_run` is auto-allowed across all runtime modes once identity resolves.
    pub fn is_code_run(&self) -> bool {
        self.server == SERVER_NAME
            && (matches!(
                self.tool.as_str(),
                "goat_run" | "goat_code_run" | "code.run"
            ) || (self.tool == "goat_call"
                && matches!(
                    self.target.as_deref(),
                    Some("code.run" | "goat_run" | "goat_code_run")
                )))
    }

    /// GOAT's strictly read-only catalog lookup (`goat_describe`), direct or through `goat_call`.
    pub fn is_describe(&self) -> bool {
        self.server == SERVER_NAME
            && (matches!(
                self.tool.as_str(),
                "goat_describe" | "goat_surface_describe"
            ) || (self.tool == "goat_call"
                && matches!(
                    self.target.as_deref(),
                    Some("surface.describe" | "goat_describe" | "goat_surface_describe")
                )))
    }

    /// True when this identity is either GOAT's screen runner or GOAT's Code Mode runner (both
    /// carry code payloads gated by `goat2_contracts::is_cell_tool_call`).
    pub fn is_redacted_code_tool(&self) -> bool {
        self.is_screen() || self.is_code_run()
    }

    /// True when session-wide / persistent approval caching (`allow_always`) must be suppressed:
    /// GOAT's screen runner, Code Mode runner, or generic GOAT dispatcher (`goat_call` /
    /// `surface.call` / `goat_surface_call`), because caching a generic dispatcher or screen cell
    /// would silently allow later `screen.run` calls without prompting outside full access.
    pub fn is_non_cacheable_goat(&self) -> bool {
        self.is_screen()
            || self.is_code_run()
            || (self.server == SERVER_NAME
                && matches!(
                    self.tool.as_str(),
                    "goat_call" | "surface.call" | "goat_surface_call"
                ))
    }

    pub(crate) fn named(&self) -> (String, String, Option<String>) {
        (self.server.clone(), self.tool.clone(), self.target.clone())
    }

    /// The line the approval shows: `Tool: goat.goat_call (screen.run); call c1`. `doubtful`
    /// marks a GOAT tool that is not confirmed ([crate::mcp_report]).
    pub fn label(&self, doubtful: bool) -> String {
        let target = self
            .target
            .as_deref()
            .map(|t| format!(" ({})", label_part(t)))
            .unwrap_or_default();
        format!(
            "{}: {}.{}{target}; call {}",
            if doubtful {
                "Unconfirmed tool name"
            } else {
                "Tool"
            },
            label_part(&self.server),
            label_part(&self.tool),
            label_part(&self.call_id)
        )
    }
}

fn label_part(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim();
    if clean.chars().count() > MAX_LABEL_PART_CHARS {
        let cut: String = clean.chars().take(MAX_LABEL_PART_CHARS).collect();
        format!("{cut}...")
    } else {
        clean.to_owned()
    }
}

/// What one source says about a call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claim {
    /// The complete identity (server, tool, resolved target) it names.
    pub full: Option<(String, String, Option<String>)>,
    /// A server or tool named without the other.
    pub partial: Option<(Option<String>, Option<String>)>,
    /// Something marks the call as a screen call (fail closed, as redaction does).
    pub screen: bool,
    /// Something marks the call as a goat_call whose target does not resolve
    /// ([goat2_contracts::is_unresolved_goat_call]). Always refused with
    /// [UNRESOLVED_GOAT_CALL_REASON], whatever identity another source names.
    pub unresolved: bool,
    /// The input names its server or tool in two fields that disagree
    /// ([crate::mcp_tool::call_identity_conflict], judged before and after flavor normalization).
    /// Always refused.
    pub alias_conflict: bool,
}

/// Two complete identities are the same tool when both are GOAT's screen tool (directly or
/// through goat_call), when both are GOAT's Code Mode runner (`goat_run` / `code.run`), or when
/// server, tool and target all match.
pub(crate) fn same_tool(
    a: &(String, String, Option<String>),
    b: &(String, String, Option<String>),
) -> bool {
    let screen = |(server, tool, target): &(String, String, Option<String>)| {
        server == SERVER_NAME
            && (tool == "goat_screen_run"
                || (tool == "goat_call" && target.as_deref() == Some("screen.run")))
    };
    if screen(a) || screen(b) {
        return screen(a) && screen(b);
    }
    let code_run = |(server, tool, target): &(String, String, Option<String>)| {
        server == SERVER_NAME
            && (matches!(tool.as_str(), "goat_run" | "goat_code_run" | "code.run")
                || (tool == "goat_call"
                    && matches!(
                        target.as_deref(),
                        Some("code.run" | "goat_run" | "goat_code_run")
                    )))
    };
    if code_run(a) || code_run(b) {
        return code_run(a) && code_run(b);
    }
    a == b
}

fn text<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    object
        .and_then(|o| o.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn is_non_mcp_tool_kind(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some("execute" | "edit" | "delete" | "read" | "search" | "fetch" | "move" | "think")
    )
}

pub(crate) fn is_qualified_goat_tool_name(raw: &str) -> bool {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix("Running ")
        .or_else(|| trimmed.strip_prefix("Ran "))
        .or_else(|| trimmed.strip_prefix("Run "))
        .or_else(|| trimmed.strip_prefix("MCP Tool: "))
        .or_else(|| trimmed.strip_prefix("MCP Tool "))
        .unwrap_or(trimmed)
        .trim();
    let inner = inner.strip_suffix('?').unwrap_or(inner);
    let lower = inner.to_ascii_lowercase();
    lower.starts_with("default_api:")
        || lower.starts_with("mcp__goat__")
        || lower.starts_with("mcp_goat_")
        || lower.starts_with("goat__")
        || lower.starts_with("goat/")
        || lower.starts_with("goat.")
        || lower.starts_with("goat:")
        || lower.starts_with("@goat/")
}

/// True when display `title` fallback should be suppressed because the call is a genuine native
/// non-MCP / shell tool (non-MCP `kind`, no `server: "goat"`, no qualified GOAT prefix, and either
/// inputless or a pure shell command payload lacking cell/MCP routing fields).
pub(crate) fn suppress_title_screen_fallback(
    kind: Option<&str>,
    title: &str,
    raw_input: Option<&Value>,
) -> bool {
    if !is_non_mcp_tool_kind(kind) || is_qualified_goat_tool_name(title) {
        return false;
    }
    let has_goat_server = raw_input.and_then(Value::as_object).is_some_and(|o| {
        o.get("server").and_then(Value::as_str) == Some(SERVER_NAME)
            || o.get("ServerName").and_then(Value::as_str) == Some(SERVER_NAME)
    });
    if has_goat_server {
        return false;
    }
    raw_input.is_none() || raw_input.is_some_and(goat2_contracts::is_pure_shell_command_input)
}

/// True when a tool call carries a genuine GOAT screen or Code Mode (`goat_run` / `code.run`)
/// identity signal.
///
/// Structured `name` fields and explicit MCP proxy routing fields in `rawInput` always classify
/// fail-closed (even when decoy shell keys are present). Display `title` fallback is suppressed
/// only for genuine native non-MCP / pure shell command calls.
pub(crate) fn has_screen_or_cell_signal(
    kind: Option<&str>,
    name: Option<&str>,
    title: Option<&str>,
    raw_input: Option<&Value>,
) -> bool {
    cell_signal(
        kind,
        name,
        title,
        raw_input,
        goat2_contracts::is_cell_tool_call,
    )
}

/// [has_screen_or_cell_signal] without the unresolved-goat_call part: a real screen or Code Mode
/// signal.
fn has_definite_cell_signal(
    kind: Option<&str>,
    name: Option<&str>,
    title: Option<&str>,
    raw_input: Option<&Value>,
) -> bool {
    cell_signal(kind, name, title, raw_input, |name, input| {
        goat2_contracts::is_cell_tool_call(name, input)
            && !goat2_contracts::is_unresolved_goat_call(name, input)
    })
}

fn cell_signal(
    kind: Option<&str>,
    name: Option<&str>,
    title: Option<&str>,
    raw_input: Option<&Value>,
    is_cell: impl Fn(Option<&str>, &Value) -> bool,
) -> bool {
    let input = raw_input.unwrap_or(&Value::Null);
    if is_cell(name, input) {
        return true;
    }
    if raw_input.is_some_and(|i| is_cell(None, i)) {
        return true;
    }
    title.is_some_and(|t| {
        !suppress_title_screen_fallback(kind, t, raw_input) && is_cell(Some(t), input)
    })
}

/// The server and tool of `call`, and what a goat_call routes to.
pub(crate) fn full_identity(call: &McpCall) -> (String, String, Option<String>) {
    let route = (call.tool == "goat_call").then(|| goat_call_target(call));
    let target = route.as_ref().and_then(|route| route["path"].as_str());
    // The server routes goat_call to a tool by name too (goat_screen_run).
    let target = target.map(|path| match path {
        "goat_screen_run" => "screen.run".to_owned(),
        path => path.to_owned(),
    });
    (call.server.clone(), call.tool.clone(), target)
}

/// What a (merged, normalized) tool state says about its identity.
pub fn claim_of(state: &ToolState) -> Claim {
    claim_of_with_extra_goat_tools(state, &[])
}

pub(crate) fn claim_of_with_extra_goat_tools(
    state: &ToolState,
    extra_goat_tools: &[String],
) -> Claim {
    let mut claim = Claim {
        screen: state.is_screen || state.is_code_run,
        unresolved: state.is_unresolved_goat_call,
        alias_conflict: crate::mcp_tool::call_identity_conflict(state),
        ..Claim::default()
    };
    if let Some(call) = mcp_call_with_extra_goat_tools(state, extra_goat_tools) {
        let target_value = goat_call_target(&call);
        let classified = if call.tool == "goat_call" {
            &target_value
        } else {
            &call.arguments
        };
        let direct = matches!(
            call.tool.as_str(),
            "goat_screen_run" | "goat_run" | "goat_code_run"
        );
        if !direct && goat2_contracts::is_unresolved_goat_call(Some(&call.tool_name()), classified)
        {
            claim.unresolved = true;
        } else {
            claim.screen |=
                direct || goat2_contracts::is_cell_tool_call(Some(&call.tool_name()), classified);
        }
        claim.full = Some(full_identity(&call));
        return claim;
    }
    let input = state.raw_input.as_ref().and_then(Value::as_object);
    let meta = state.meta.as_ref().and_then(Value::as_object);
    let goose = meta
        .and_then(|m| m.get("goose"))
        .and_then(Value::as_object)
        .and_then(|g| g.get("toolCall"))
        .and_then(Value::as_object);
    let goose_goat_server =
        text(goose, "extensionName").filter(|ext| ext.eq_ignore_ascii_case(SERVER_NAME));
    let server = text(input, "server")
        .or_else(|| text(input, "ServerName"))
        .or_else(|| text(meta, "serverId"))
        .or(goose_goat_server);
    let tool = text(input, "tool")
        .or_else(|| text(input, "ToolName"))
        .or_else(|| text(meta, "toolName"))
        .or_else(|| goose_goat_server.and_then(|_| text(goose, "toolName")));
    if server.is_some() || tool.is_some() {
        claim.partial = Some((server.map(str::to_owned), tool.map(str::to_owned)));
    }
    if let Some(input) = state.raw_input.as_ref() {
        let kind = state.kind.as_deref();
        let name = state.name.as_deref();
        let title = state.title.as_deref();
        if has_definite_cell_signal(kind, name, title, Some(input)) {
            claim.screen = true;
        } else if has_screen_or_cell_signal(kind, name, title, Some(input)) {
            claim.unresolved = true;
        }
    }
    claim
}

/// The claim of a lone `toolCall` / update payload, normalized as the flavor normalizes a call.
pub fn claim_of_payload(payload: &Value, normalize: impl FnOnce(ToolState) -> ToolState) -> Claim {
    claim_of_payload_with_extra_goat_tools(payload, &[], normalize)
}

pub(crate) fn claim_of_payload_with_extra_goat_tools(
    payload: &Value,
    extra_goat_tools: &[String],
    normalize: impl FnOnce(ToolState) -> ToolState,
) -> Claim {
    let mut state = ToolState::default();
    state.merge(payload);
    // A flavor may rebuild the input (Grok's use_tool split): judge the aliases as the agent sent
    // them too.
    let sent_conflict = crate::mcp_tool::call_identity_conflict(&state);
    let mut claim = claim_of_with_extra_goat_tools(&normalize(state), extra_goat_tools);
    claim.alias_conflict |= sent_conflict;
    claim
}

struct Recorded {
    session: String,
    call_id: String,
    /// Identity-relevant fields merged in arrival order (pre-normalization).
    state: ToolState,
    /// A replacement or dropped input cannot prove which command would run.
    input_changed: bool,
    /// `rawInput` exceeded `MAX_RECORDED_INPUT_BYTES` and was evicted to bound memory.
    dropped_for_size: bool,
    /// Constant-size digest of the latest shell command observed in raw updates (updated as
    /// engines stream incremental pre-approval updates; post-display TOCTOU checks both the
    /// digest and `command_mutation_seq`).
    latest_command_digest: Option<CommandDigest>,
    /// True when the latest command-bearing raw update had a malformed command / `args` field.
    latest_command_malformed: bool,
    /// Latched true when any raw update had an intra-payload conflicting command alias.
    intra_command_conflict: bool,
    /// Monotonic counter incremented whenever a raw update changes the recorded command, submits
    /// a malformed/conflicting command, or triggers `dropped_for_size`.
    command_mutation_seq: u64,
    /// Bounded pre-normalization `locations` / `content` and merged changed paths for file ops.
    locations: Option<Value>,
    content: Option<Value>,
    changed_paths: Option<ChangedPaths>,
    first: Option<(String, String, Option<String>)>,
    partial: Option<(Option<String>, Option<String>)>,
    screen: bool,
    unresolved: bool,
    alias_conflict: bool,
    conflict: bool,
    other_call: bool,
}

/// Pre-normalization snapshot of a call's recorded updates for approval presentation.
#[derive(Debug, Clone)]
pub(crate) struct RecordedApprovalSnapshot {
    pub title: Option<String>,
    pub kind: Option<String>,
    pub raw_input: Option<Value>,
    pub locations: Option<Value>,
    pub content: Option<Value>,
    pub changed_paths: Option<ChangedPaths>,
    pub latest_command_digest: Option<CommandDigest>,
    pub latest_command_malformed: bool,
    pub intra_command_conflict: bool,
    pub dropped_for_size: bool,
    pub command_mutation_seq: u64,
}

/// The driver's record of each call's updates (see the module docs).
#[derive(Default)]
pub struct CallRecords {
    calls: VecDeque<Recorded>,
}

/// What the record holds for one call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordView {
    pub claim: Claim,
    /// The updates named two different tools.
    pub conflict: bool,
    /// An update was another kind of call, or the updates changed the kind ([crate::mcp_report]).
    pub other_call: bool,
}

impl RecordView {
    /// The record no longer agrees with an identity an approval showed: the updates changed tools,
    /// or name (fully or in part) another tool.
    pub fn contradicts(&self, identity: &ToolIdentity) -> bool {
        let shown = identity.named();
        self.conflict
            || self
                .claim
                .full
                .as_ref()
                .is_some_and(|full| !same_tool(full, &shown))
            || self.claim.partial.as_ref().is_some_and(|(server, tool)| {
                server.as_ref().is_some_and(|s| *s != identity.server)
                    || tool.as_ref().is_some_and(|t| *t != identity.tool)
            })
            || self.claim.unresolved
            || self.claim.alias_conflict
            || (self.claim.screen && !identity.is_redacted_code_tool())
    }
}

impl CallRecords {
    /// Record one raw `tool_call` / `tool_call_update` (`update` is the params' `update`).
    pub fn observe(
        &mut self,
        session: &str,
        update: &Value,
        normalize: impl FnOnce(ToolState) -> ToolState,
    ) {
        self.observe_with_extra_goat_tools(session, update, &[], normalize);
    }

    pub(crate) fn observe_with_extra_goat_tools(
        &mut self,
        session: &str,
        update: &Value,
        extra_goat_tools: &[String],
        normalize: impl FnOnce(ToolState) -> ToolState,
    ) {
        if !matches!(
            update.get("sessionUpdate").and_then(Value::as_str),
            Some("tool_call" | "tool_call_update")
        ) {
            return;
        }
        // Trimmed as the approval's own id is, or the two name different calls.
        let Some(call_id) = text_field(update, "toolCallId") else {
            return;
        };
        let index = match self
            .calls
            .iter()
            .position(|c| c.session == session && c.call_id == call_id)
        {
            Some(index) => index,
            None => {
                if self.calls.iter().filter(|c| c.session == session).count() >= MAX_RECORDED_CALLS
                    && let Some(oldest) = self.calls.iter().position(|c| c.session == session)
                {
                    self.calls.remove(oldest);
                }
                if self.calls.len() >= MAX_RECORDED_CALLS_TOTAL {
                    self.calls.pop_front();
                }
                self.calls.push_back(Recorded {
                    session: session.to_owned(),
                    call_id: call_id.clone(),
                    state: ToolState {
                        tool_call_id: call_id,
                        ..ToolState::default()
                    },
                    input_changed: false,
                    dropped_for_size: false,
                    latest_command_digest: None,
                    latest_command_malformed: false,
                    intra_command_conflict: false,
                    command_mutation_seq: 0,
                    locations: None,
                    content: None,
                    changed_paths: None,
                    first: None,
                    partial: None,
                    screen: false,
                    unresolved: false,
                    alias_conflict: false,
                    conflict: false,
                    other_call: false,
                });
                self.calls.len() - 1
            }
        };
        let entry = &mut self.calls[index];
        // Track latest shell command digest, intra-payload alias conflicts, and mutation sequence
        // BEFORE any size eviction or normalization (Design P2-2: allows pre-approval incremental
        // command streaming while keeping post-display TOCTOU airtight).
        if let Some(raw_in) = update.get("rawInput") {
            match extract_command_from_input(raw_in) {
                CommandExtraction::Extracted(cmd) => {
                    let digest = command_digest(&cmd);
                    if entry.latest_command_digest != Some(digest) || entry.latest_command_malformed
                    {
                        entry.command_mutation_seq = entry.command_mutation_seq.saturating_add(1);
                    }
                    entry.latest_command_digest = Some(digest);
                    entry.latest_command_malformed = false;
                }
                CommandExtraction::Conflict(_) => {
                    entry.intra_command_conflict = true;
                    entry.command_mutation_seq = entry.command_mutation_seq.saturating_add(1);
                }
                CommandExtraction::Malformed(_) => {
                    entry.latest_command_malformed = true;
                    entry.latest_command_digest = None;
                    entry.command_mutation_seq = entry.command_mutation_seq.saturating_add(1);
                }
                CommandExtraction::Absent => {}
            }
        }
        // Track changed paths and bounded locations/content for file approvals (including subagents).
        // `changed_paths_of_tool_call` already extracts bounded paths (up to MAX_ACP_CHANGED_PATHS)
        // from the full update, so dropping oversized raw locations/content does not clobber it.
        entry.changed_paths = merge_changed_paths(
            entry.changed_paths.take(),
            changed_paths_of_tool_call(update),
        );
        if let Some(loc) = update.get("locations") {
            if loc.is_null() || loc.to_string().len() > MAX_RECORDED_INPUT_BYTES {
                entry.locations = None;
            } else {
                entry.locations = Some(loc.clone());
            }
        }
        if let Some(cnt) = update.get("content") {
            if cnt.is_null() || cnt.to_string().len() > MAX_RECORDED_INPUT_BYTES {
                entry.content = None;
            } else {
                entry.content = Some(cnt.clone());
            }
        }
        let mut sent = ToolState::default();
        sent.merge(update);
        entry.other_call |= is_other_call(&sent)
            || (entry.state.kind.is_some() && sent.kind.is_some() && entry.state.kind != sent.kind);
        let mut relevant = Map::new();
        for key in ["title", "name", "kind", "rawInput", "_meta"] {
            if let Some(value) = update.get(key) {
                relevant.insert(key.to_owned(), value.clone());
            }
        }
        if let (Some(previous), Some(next)) = (&entry.state.raw_input, relevant.get("rawInput")) {
            entry.input_changed |= previous != next;
        }
        entry.state.merge(&Value::Object(relevant));
        let sent_conflict = crate::mcp_tool::call_identity_conflict(&entry.state);
        let mut claim =
            claim_of_with_extra_goat_tools(&normalize(entry.state.clone()), extra_goat_tools);
        claim.alias_conflict |= sent_conflict;
        entry.screen |= claim.screen;
        entry.unresolved |= claim.unresolved;
        entry.alias_conflict |= claim.alias_conflict;
        if let Some(full) = claim.full {
            match &entry.first {
                None => entry.first = Some(full),
                Some(first) if !same_tool(first, &full) => entry.conflict = true,
                Some(_) => {}
            }
        } else if let Some(partial) = claim.partial {
            entry.partial = Some(partial);
        }
        if entry
            .state
            .raw_input
            .as_ref()
            .is_some_and(|input| input.to_string().len() > MAX_RECORDED_INPUT_BYTES)
        {
            if !entry.dropped_for_size {
                entry.command_mutation_seq = entry.command_mutation_seq.saturating_add(1);
            }
            entry.input_changed = true;
            entry.dropped_for_size = true;
            entry.state.raw_input = None;
        }
    }

    /// The call as its updates sent it, before any flavor normalization.
    pub(crate) fn sent(&self, session: &str, call_id: &str) -> Option<ToolState> {
        let mut calls = self.calls.iter();
        let call = calls.find(|c| c.session == session && c.call_id == call_id)?;
        Some(ToolState {
            locations: call.locations.clone(),
            content: call.content.clone(),
            ..call.state.clone()
        })
    }

    pub(crate) fn approval_snapshot(
        &self,
        session: &str,
        call_id: &str,
    ) -> Option<RecordedApprovalSnapshot> {
        self.calls
            .iter()
            .find(|c| c.session == session && c.call_id == call_id)
            .map(|c| RecordedApprovalSnapshot {
                title: c.state.title.clone(),
                kind: c.state.kind.clone(),
                raw_input: c.state.raw_input.clone(),
                locations: c.locations.clone(),
                content: c.content.clone(),
                changed_paths: c.changed_paths.clone(),
                latest_command_digest: c.latest_command_digest,
                latest_command_malformed: c.latest_command_malformed,
                intra_command_conflict: c.intra_command_conflict,
                dropped_for_size: c.dropped_for_size,
                command_mutation_seq: c.command_mutation_seq,
            })
    }

    /// Post-display TOCTOU check for command approvals: true when updates arriving after the
    /// approval opened mutate the command (including A -> B -> A flip-flops via
    /// `command_mutation_seq`), introduce an intra-payload conflict or malformed command update,
    /// drop an input for size that was not already dropped when opened, or evict a previously
    /// recorded call.
    pub(crate) fn command_contradicts(
        &self,
        session: &str,
        call_id: &str,
        expected_digest: Option<CommandDigest>,
        was_recorded: bool,
        was_dropped_for_size: bool,
        opened_mutation_seq: u64,
    ) -> bool {
        let Some(call) = self
            .calls
            .iter()
            .find(|c| c.session == session && c.call_id == call_id)
        else {
            return was_recorded;
        };
        call.intra_command_conflict
            || (!was_dropped_for_size && call.dropped_for_size)
            || (was_recorded && call.command_mutation_seq != opened_mutation_seq)
            || (expected_digest.is_some() && call.latest_command_malformed)
            || match (expected_digest, call.latest_command_digest) {
                (Some(expected), Some(actual)) => expected != actual,
                (None, Some(_)) => true,
                _ => false,
            }
    }

    /// Child sessions have no root projector entry. Compare their original input under the
    /// same session and call id, including updates received since identity resolution.
    pub(crate) fn agrees_with_shell(
        &self,
        session: &str,
        call_id: &str,
        input: &Value,
        was_recorded: bool,
    ) -> bool {
        let Some(call) = self
            .calls
            .iter()
            .find(|c| c.session == session && c.call_id == call_id)
        else {
            return !was_recorded;
        };
        !call.input_changed
            && call.state.raw_input.as_ref() == Some(input)
            && call.state.kind.as_deref().is_none_or(|k| k == "execute")
            && call
                .state
                .name
                .as_deref()
                .is_none_or(|n| n == "run_command")
            && call.state.meta.is_none()
    }

    pub fn view(&self, session: &str, call_id: &str) -> Option<RecordView> {
        self.calls
            .iter()
            .find(|c| c.session == session && c.call_id == call_id)
            .map(|c| RecordView {
                claim: Claim {
                    full: c.first.clone(),
                    partial: c.partial.clone(),
                    screen: c.screen,
                    unresolved: c.unresolved,
                    alias_conflict: c.alias_conflict,
                },
                conflict: c.conflict,
                other_call: c.other_call,
            })
    }
}

/// How an approval request is raised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// No source names an MCP tool and nothing marks a screen call: an ordinary approval with no
    /// identity, never a screen approval.
    Ordinary,
    /// Every source that names the tool agrees.
    Identified(ToolIdentity),
    /// Refused; the reason is shown to the person.
    Refused(&'static str),
}

/// Resolve the identity of the approval for `call_id` from the permission's claim, the record and
/// the tracked (normalized) call. See the module docs for the rules.
pub fn resolve(
    call_id: Option<&str>,
    permission: &Claim,
    record: Option<&RecordView>,
    tracked: Option<&Claim>,
) -> Resolution {
    resolve_with_extra_goat_tools(call_id, permission, record, tracked, &[])
}

pub(crate) fn resolve_with_extra_goat_tools(
    call_id: Option<&str>,
    permission: &Claim,
    record: Option<&RecordView>,
    tracked: Option<&Claim>,
    extra_goat_tools: &[String],
) -> Resolution {
    let record_claim = record.map(|r| &r.claim);
    let claims: Vec<&Claim> = [Some(permission), record_claim, tracked]
        .into_iter()
        .flatten()
        .collect();
    let screen = claims.iter().any(|c| c.screen);
    // A goat_call whose route does not resolve is refused whatever identity a source names: its
    // own payload disagrees with itself (missing, split or conflicting route), so no single source
    // can be trusted to say which GOAT tool it runs.
    if claims.iter().any(|c| c.alias_conflict) {
        return Resolution::Refused(ALIAS_CONFLICT_REASON);
    }
    if claims.iter().any(|c| c.unresolved) {
        return Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON);
    }
    if record.is_some_and(|r| r.conflict) {
        return Resolution::Refused("the agent's updates for this call named different tools");
    }
    let fulls: Vec<&(String, String, Option<String>)> =
        claims.iter().filter_map(|c| c.full.as_ref()).collect();
    if fulls.windows(2).any(|pair| !same_tool(pair[0], pair[1])) {
        return Resolution::Refused("the approval request and the tool call name different tools");
    }
    for (server, tool) in claims.iter().filter_map(|c| c.partial.as_ref()) {
        for (full_server, full_tool, _) in &fulls {
            if server.as_ref().is_some_and(|s| s != full_server)
                || tool.as_ref().is_some_and(|t| t != full_tool)
            {
                return Resolution::Refused("a partial update names a different tool");
            }
        }
    }
    let Some(call_id) = call_id.filter(|id| !id.trim().is_empty()) else {
        return if screen || !fulls.is_empty() {
            Resolution::Refused("the approval request names no tool call")
        } else {
            Resolution::Ordinary
        };
    };
    let Some((server, tool, target)) = fulls.first().map(|f| (*f).clone()) else {
        if screen {
            return Resolution::Refused("a screen call without a complete tool identity");
        }
        // A call that some source routes to GOAT's own server but none names completely could be
        // any GOAT tool, the screen tool included (review P2).
        // A GOAT tool named without its server is the same: a goat_call whose target no source
        // shows could be screen.run (review P3).
        let goat_partial =
            claims
                .iter()
                .filter_map(|c| c.partial.as_ref())
                .any(|(server, tool)| {
                    server
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case(SERVER_NAME))
                        || (server.is_none()
                            && tool.as_deref().is_some_and(|t| {
                                crate::agents::antigravity_goat_tools::is_goat_mcp_tool(t)
                                    || extra_goat_tools
                                        .iter()
                                        .any(|extra| !extra.is_empty() && extra == t)
                            }))
                });
        return if goat_partial {
            Resolution::Refused("a GOAT tool call without a complete tool identity")
        } else {
            Resolution::Ordinary
        };
    };
    let identity = ToolIdentity {
        server,
        tool,
        target,
        call_id: call_id.to_owned(),
    };
    if screen && !identity.is_redacted_code_tool() {
        return Resolution::Refused("a screen call whose identity is not GOAT's screen tool");
    }
    Resolution::Identified(identity)
}

#[cfg(test)]
mod tests;
