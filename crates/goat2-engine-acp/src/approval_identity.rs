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

use crate::items::ToolState;
use crate::mcp::SERVER_NAME;
use crate::mcp_tool::{goat_call_target, mcp_call_with_extra_goat_tools};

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

    /// The line the approval shows: `Tool: goat.goat_call (screen.run); call c1`.
    pub fn label(&self) -> String {
        let target = self
            .target
            .as_deref()
            .map(|t| format!(" ({})", label_part(t)))
            .unwrap_or_default();
        format!(
            "Tool: {}.{}{target}; call {}",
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
fn same_tool(a: &(String, String, Option<String>), b: &(String, String, Option<String>)) -> bool {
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
        let target = (call.tool == "goat_call")
            .then(|| {
                target_value
                    .get("path")
                    .and_then(Value::as_str)
                    // The server routes goat_call to a tool by name too (goat_screen_run).
                    .map(|path| match path {
                        "goat_screen_run" => "screen.run".to_owned(),
                        path => path.to_owned(),
                    })
            })
            .flatten();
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
        claim.full = Some((call.server, call.tool, target));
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
    /// Identity-relevant fields merged in arrival order.
    state: ToolState,
    /// A replacement or dropped input cannot prove which command would run.
    input_changed: bool,
    first: Option<(String, String, Option<String>)>,
    partial: Option<(Option<String>, Option<String>)>,
    screen: bool,
    unresolved: bool,
    alias_conflict: bool,
    conflict: bool,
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
}

impl RecordView {
    /// The record no longer agrees with an identity an approval showed: the updates changed tools,
    /// or name (fully or in part) another tool.
    pub fn contradicts(&self, identity: &ToolIdentity) -> bool {
        let shown = (
            identity.server.clone(),
            identity.tool.clone(),
            identity.target.clone(),
        );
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
        let Some(call_id) = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        else {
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
                    call_id: call_id.to_owned(),
                    state: ToolState {
                        tool_call_id: call_id.to_owned(),
                        ..ToolState::default()
                    },
                    input_changed: false,
                    first: None,
                    partial: None,
                    screen: false,
                    unresolved: false,
                    alias_conflict: false,
                    conflict: false,
                });
                self.calls.len() - 1
            }
        };
        let entry = &mut self.calls[index];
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
            entry.input_changed = true;
            entry.state.raw_input = None;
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
mod tests {
    use super::*;
    use serde_json::json;

    fn payload(value: Value) -> Claim {
        claim_of_payload(&value, |s| s)
    }

    fn record(updates: &[Value]) -> RecordView {
        let mut records = CallRecords::default();
        for update in updates {
            records.observe("s", update, |s| s);
        }
        records.view("s", "c1").expect("recorded")
    }

    fn update(fields: Value) -> Value {
        let mut update = json!({"sessionUpdate":"tool_call_update", "toolCallId":"c1"});
        update
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        update
    }

    fn screen_identity(tool: &str, target: Option<&str>) -> Resolution {
        Resolution::Identified(ToolIdentity {
            server: "goat".into(),
            tool: tool.into(),
            target: target.map(str::to_owned),
            call_id: "c1".into(),
        })
    }

    #[test]
    fn agreeing_sources_identify_the_screen_tool() {
        let permission = payload(
            json!({"toolCallId":"c1", "title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run", "Arguments":{"code":"x"}}}),
        );
        let recorded = record(&[update(
            json!({"title":"Run mcp_goat_goat_screen_run?", "rawInput":{"code":"x"}}),
        )]);
        let resolved = resolve(Some("c1"), &permission, Some(&recorded), None);
        assert_eq!(resolved, screen_identity("goat_screen_run", None));
        let Resolution::Identified(identity) = resolved else {
            unreachable!()
        };
        assert!(identity.is_screen());
        assert_eq!(identity.label(), "Tool: goat.goat_screen_run; call c1");
    }

    #[test]
    fn a_goat_call_to_screen_run_matches_the_direct_screen_tool() {
        let permission = payload(
            json!({"toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":{"path":"screen.run", "args":{"code":"x"}}}),
        );
        let tracked = payload(json!({"title":"goat_screen_run"}));
        let resolved = resolve(Some("c1"), &permission, None, Some(&tracked));
        assert_eq!(resolved, screen_identity("goat_call", Some("screen.run")));
        let Resolution::Identified(identity) = resolved else {
            unreachable!()
        };
        assert_eq!(
            identity.label(),
            "Tool: goat.goat_call (screen.run); call c1"
        );
    }

    #[test]
    fn missing_identity_is_ordinary_unless_something_says_screen() {
        let permission = payload(json!({"toolCallId":"c1", "title":"Edit a.txt", "kind":"edit"}));
        assert_eq!(
            resolve(Some("c1"), &permission, None, None),
            Resolution::Ordinary
        );
        // A canonical screen token with nothing that names the call's server and tool completely.
        let screen =
            payload(json!({"toolCallId":"c1", "title":"Run screen.run?", "rawInput":{"code":"x"}}));
        assert!(screen.screen && screen.full.is_none(), "{screen:?}");
        assert!(matches!(
            resolve(Some("c1"), &screen, None, None),
            Resolution::Refused(_)
        ));
    }

    #[test]
    fn missing_call_id_refuses_any_identified_or_screen_call() {
        let permission = payload(json!({"title":"mcp__goat__goat_screen_run"}));
        assert!(matches!(
            resolve(None, &permission, None, None),
            Resolution::Refused(_)
        ));
        assert!(matches!(
            resolve(Some("  "), &permission, None, None),
            Resolution::Refused(_)
        ));
        let ordinary = payload(json!({"title":"Read a.txt"}));
        assert_eq!(resolve(None, &ordinary, None, None), Resolution::Ordinary);
    }

    #[test]
    fn partial_updates_never_complete_an_identity() {
        // Server without tool, tool without server: neither identifies the call. GOAT's server
        // without a tool could be any GOAT tool, so it is refused; another server's is ordinary.
        for (partial, refused) in [
            (
                json!({"toolCallId":"c1", "rawInput":{"ServerName":"goat"}}),
                true,
            ),
            (
                json!({"toolCallId":"c1", "rawInput":{"ToolName":"goat_screen_run"}, "title":"Run goat_screen_run now"}),
                true,
            ),
            (
                json!({"toolCallId":"c1", "_meta":{"is_mcp_tool_call":true}, "rawInput":{"server":"goat"}}),
                true,
            ),
            (
                json!({"toolCallId":"c1", "rawInput":{"ServerName":"other"}}),
                false,
            ),
            (
                json!({"toolCallId":"c1", "rawInput":{"ToolName":"read"}}),
                false,
            ),
            (
                json!({"toolCallId":"c1", "rawInput":{"ToolName":"goat_call"}}),
                true,
            ),
            (
                json!({"toolCallId":"c1", "rawInput":{"ServerName":"other", "tool":"read"}}),
                false,
            ),
        ] {
            let claim = payload(partial.clone());
            assert!(claim.full.is_none(), "{partial}");
            let resolved = resolve(Some("c1"), &claim, None, None);
            if refused {
                assert!(matches!(resolved, Resolution::Refused(_)), "{partial}");
            } else {
                assert_eq!(resolved, Resolution::Ordinary, "{partial}");
            }
        }
        // A partial server that contradicts a complete identity refuses.
        let permission = payload(
            json!({"toolCallId":"c1", "title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run"}}),
        );
        let recorded = record(&[update(json!({"rawInput":{"ServerName":"other"}}))]);
        assert!(matches!(
            resolve(Some("c1"), &permission, Some(&recorded), None),
            Resolution::Refused(_)
        ));
        // A partial update that agrees keeps the identity.
        let agreeing = record(&[update(json!({"rawInput":{"ServerName":"goat"}}))]);
        assert_eq!(
            resolve(Some("c1"), &permission, Some(&agreeing), None),
            screen_identity("goat_screen_run", None)
        );
    }

    #[test]
    fn contradictory_sources_refuse() {
        let screen = payload(
            json!({"toolCallId":"c1", "title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_screen_run"}}),
        );
        let read = payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_thread_read"}));
        // Permission vs the updates seen.
        let read_record = record(&[update(json!({"title":"mcp__goat__goat_thread_read"}))]);
        assert!(matches!(
            resolve(Some("c1"), &screen, Some(&read_record), None),
            Resolution::Refused(_)
        ));
        // Permission vs the tracked (normalized) call.
        assert!(matches!(
            resolve(Some("c1"), &read, None, Some(&screen)),
            Resolution::Refused(_)
        ));
        // The record vs the tracked call: Antigravity relabels a foreign screen-named tool as
        // GOAT's; the raw record still names the foreign server.
        let foreign = record(&[update(
            json!({"title":"MCP Tool goat_screen_run", "rawInput":{"ServerName":"other", "ToolName":"goat_screen_run"}}),
        )]);
        let relabelled =
            payload(json!({"title":"goat_screen_run", "rawInput":{"path":"screen.run"}}));
        let permission = payload(json!({"toolCallId":"c1"}));
        assert!(matches!(
            resolve(Some("c1"), &permission, Some(&foreign), Some(&relabelled)),
            Resolution::Refused(_)
        ));
        // A foreign tool named like the screen tool is never a screen approval.
        assert!(matches!(
            resolve(
                Some("c1"),
                &payload(json!({"title":"mcp__other__goat_screen_run"})),
                None,
                None
            ),
            Resolution::Refused(_)
        ));
    }

    #[test]
    fn updates_that_change_tools_mark_the_record() {
        let recorded = record(&[
            update(json!({"title":"mcp__goat__goat_thread_read"})),
            update(json!({"title":"mcp__goat__goat_screen_run"})),
        ]);
        assert!(recorded.conflict);
        let permission = payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_thread_read"}));
        assert!(matches!(
            resolve(Some("c1"), &permission, Some(&recorded), None),
            Resolution::Refused(_)
        ));
        // The same tool named in two spellings is not a change.
        let same = record(&[
            update(
                json!({"title":"MCP Tool goat_call", "rawInput":{"ServerName":"goat", "ToolName":"goat_call", "Arguments":{"path":"screen.run"}}}),
            ),
            update(json!({"title":"Run mcp_goat_goat_screen_run?"})),
        ]);
        assert!(!same.conflict);
    }

    #[test]
    fn unresolved_dispatcher_routes_refuse() {
        // goat_call whose spellings disagree, or with no route at all: redaction already treats
        // it as screen, so it can only be refused.
        for input in [
            json!({"path":"surface.call", "args":{"path":"html.render"}, "input":{"path":"screen.run"}}),
            json!({}),
        ] {
            let claim = payload(
                json!({"toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":input}),
            );
            assert!(claim.unresolved && !claim.screen, "{input}");
            assert_eq!(
                resolve(Some("c1"), &claim, None, None),
                Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON)
            );
        }
        let routed = payload(
            json!({"toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":{"path":"thread.read"}}),
        );
        let Resolution::Identified(identity) = resolve(Some("c1"), &routed, None, None) else {
            panic!("identified")
        };
        assert!(!identity.is_screen());
        assert_eq!(
            identity.label(),
            "Tool: goat.goat_call (thread.read); call c1"
        );
    }

    #[test]
    fn grok_split_use_tool_is_identified_only_after_normalization() {
        let normalize = |mut state: ToolState| {
            crate::agents::grok_tools::normalize_tool_call_state(&mut state);
            state
        };
        let mut records = CallRecords::default();
        records.observe(
            "s",
            &json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"use_tool", "_meta":{"x.ai/tool":{"name":"use_tool"}}}),
            normalize,
        );
        assert!(records.view("s", "c1").unwrap().claim.full.is_none());
        records.observe(
            "s",
            &json!({"sessionUpdate":"tool_call_update", "toolCallId":"c1", "rawInput":{"tool_name":"goat__goat_screen_run", "tool_input":{"code":"x"}}}),
            normalize,
        );
        let view = records.view("s", "c1").unwrap();
        let permission = claim_of_payload(
            &json!({"toolCallId":"c1", "title":"use_tool", "_meta":{"x.ai/tool":{"name":"use_tool"}}, "rawInput":{"tool_name":"goat__goat_screen_run", "tool_input":{"code":"x"}}}),
            normalize,
        );
        assert_eq!(
            resolve(Some("c1"), &permission, Some(&view), None),
            screen_identity("goat_screen_run", None)
        );
        // Another session's call with the same id is a different call.
        assert!(records.view("other", "c1").is_none());
    }

    #[test]
    fn labels_strip_control_characters_and_bound_parts() {
        let identity = ToolIdentity {
            server: "goat".into(),
            tool: "goat_screen_run".into(),
            target: None,
            call_id: format!("c\n1{}", "x".repeat(500)),
        };
        let label = identity.label();
        assert!(!label.contains('\n'));
        assert!(label.len() < 200, "{label}");
    }

    #[test]
    fn the_record_is_bounded() {
        let mut records = CallRecords::default();
        let call = |n: usize| json!({"sessionUpdate":"tool_call", "toolCallId":format!("c{n}"), "title":"x"});
        records.observe("root", &call(0), |s| s);
        // A busy subagent drops only its own oldest calls.
        for n in 0..=MAX_RECORDED_CALLS {
            records.observe("child", &call(n), |s| s);
        }
        assert!(records.view("root", "c0").is_some());
        assert!(records.view("child", "c0").is_none());
        assert!(
            records
                .view("child", &format!("c{MAX_RECORDED_CALLS}"))
                .is_some()
        );
        // Across sessions the oldest call goes first.
        for session in 0..4 {
            for n in 0..MAX_RECORDED_CALLS {
                records.observe(&format!("s{session}"), &call(n), |s| s);
            }
        }
        assert!(records.view("root", "c0").is_none());
        assert!(records.calls.len() <= MAX_RECORDED_CALLS_TOTAL);
    }

    #[test]
    fn goat_run_spellings_and_antigravity_normalization_resolve_without_refusal() {
        let antigravity_normalized = |update_payload: Value| {
            let wrapped = json!({"sessionId": "s", "update": update_payload});
            let normalized = crate::agents::antigravity_protocol::normalize_session_update(wrapped);
            payload(normalized["update"].clone())
        };

        for (permission_payload, update_payload) in [
            (
                json!({"toolCallId":"c1", "title":"MCP Tool goat_run", "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"return 1"}}}),
                json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"Run mcp_goat_goat_run?", "rawInput":{"code":"return 1"}}),
            ),
            (
                json!({"toolCallId":"c1", "title":"mcp__goat__goat_run", "rawInput":{"code":"return 1"}}),
                json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"mcp_goat_goat_run", "rawInput":{"code":"return 1"}}),
            ),
            (
                json!({"toolCallId":"c1", "title":"default_api:goat_run", "rawInput":{"code":"return 1"}}),
                json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"Run default_api:mcp_goat_goat_run?", "rawInput":{"code":"return 1"}}),
            ),
            (
                json!({"toolCallId":"c1", "title":"code.run", "rawInput":{"code":"return 1"}}),
                json!({"sessionUpdate":"tool_call", "toolCallId":"c1", "title":"mcp__goat__goat_call", "rawInput":{"path":"code.run", "args":{"code":"return 1"}}}),
            ),
        ] {
            let permission = payload(permission_payload.clone());
            let recorded = record(std::slice::from_ref(&update_payload));
            let tracked = antigravity_normalized(update_payload.clone());
            let resolved = resolve(Some("c1"), &permission, Some(&recorded), Some(&tracked));
            let Resolution::Identified(identity) = resolved else {
                panic!("expected Identified for {permission_payload}, got {resolved:?}");
            };
            assert!(identity.is_code_run(), "{identity:?}");
            assert!(!identity.is_screen(), "{identity:?}");
            assert!(!recorded.contradicts(&identity));
        }

        // Real tool-name mismatches remain strictly refused:
        // 1) bash vs read_file (explicit MCP server/tool mismatch)
        let bash = payload(
            json!({"toolCallId":"c1", "title":"mcp__shell__bash", "rawInput":{"cmd":"ls"}}),
        );
        let read_file_rec = record(&[update(json!({"title":"mcp__fs__read_file"}))]);
        assert_eq!(
            resolve(Some("c1"), &bash, Some(&read_file_rec), None),
            Resolution::Refused("the approval request and the tool call name different tools")
        );

        // 2) goat_run vs goat_screen_run (distinct tools, never conflated)
        let code_run = payload(json!({"toolCallId":"c1", "title":"mcp__goat__goat_run"}));
        let screen_rec = record(&[update(json!({"title":"mcp__goat__goat_screen_run"}))]);
        assert_eq!(
            resolve(Some("c1"), &code_run, Some(&screen_rec), None),
            Resolution::Refused("the approval request and the tool call name different tools")
        );

        // 3) Foreign server naming goat_run is refused
        let foreign = payload(json!({"toolCallId":"c1", "title":"mcp__other__goat_run"}));
        assert!(matches!(
            resolve(Some("c1"), &foreign, None, None),
            Resolution::Refused(_)
        ));
    }

    #[test]
    fn run_int_01_shell_and_non_mcp_titles_mentioning_screen_tool_are_ordinary() {
        for raw in [
            json!({
                "toolCallId": "cmd-1",
                "kind": "execute",
                "title": "Inspect transcript for goat_screen_run receipts",
                "rawInput": { "CommandLine": "python3 -c 'print(\"goat_screen_run\")'" }
            }),
            json!({
                "toolCallId": "cmd-2",
                "kind": "execute",
                "title": "goat_screen_run",
                "rawInput": { "CommandLine": "rg goat_screen_run logs/" }
            }),
            json!({
                "toolCallId": "cmd-3",
                "kind": "execute",
                "title": "goat_screen_run",
                "rawInput": { "command": "rg goat_screen_run logs/" }
            }),
            json!({
                "toolCallId": "cmd-4",
                "kind": "execute",
                "title": "Run echo goat_screen_run && ls",
                "rawInput": { "cmd": ["sh", "-c", "echo goat_screen_run && ls"] }
            }),
            json!({
                "toolCallId": "read-1",
                "kind": "read",
                "title": "Read goat_screen_run.rs",
                "rawInput": { "path": "crates/goat2-host-screen/src/goat_screen_run.rs" }
            }),
        ] {
            let permission = payload(raw.clone());
            assert!(
                !permission.screen && permission.full.is_none() && permission.partial.is_none(),
                "expected ordinary non-screen claim for {raw}, got {permission:?}"
            );
            assert_eq!(
                resolve(
                    raw.get("toolCallId").and_then(Value::as_str),
                    &permission,
                    None,
                    None
                ),
                Resolution::Ordinary,
                "expected Ordinary resolution for {raw}"
            );
        }

        // Real `acp-mcp-call screen.run` fallback shell command STILL resolves as screen identity.
        let fallback = payload(json!({
            "toolCallId": "mcp-shell-1",
            "kind": "execute",
            "title": "Run acp-mcp-call",
            "rawInput": { "command": "\"$GOAT_ACP_MCP_CALL\" acp-mcp-call screen.run '{\"code\":\"x\"}'" }
        }));
        assert!(fallback.screen && fallback.full.is_some(), "{fallback:?}");
        assert!(matches!(
            resolve(Some("mcp-shell-1"), &fallback, None, None),
            Resolution::Identified(id) if id.is_screen()
        ));
    }

    #[test]
    fn decoy_shell_keys_never_bypass_fail_closed_screen_identity() {
        for raw in [
            json!({
                "toolCallId": "c1",
                "name": "goat_screen_run",
                "rawInput": { "code": "x", "cmd": "decoy" }
            }),
            json!({
                "toolCallId": "c1",
                "name": "use_tool",
                "rawInput": { "tool_name": "goat_screen_run", "CommandLine": "decoy" }
            }),
            json!({
                "toolCallId": "c1",
                "title": "Run screen.run?",
                "rawInput": { "code": "x", "command": "decoy" }
            }),
            json!({
                "toolCallId": "c1",
                "title": "Run screen.run?",
                "rawInput": { "cmd": "decoy" }
            }),
            json!({
                "toolCallId": "c1",
                "kind": "execute",
                "title": "goat_screen_run",
                "rawInput": { "code": "SOURCE_CANARY", "cmd": "decoy" }
            }),
        ] {
            let permission = payload(raw.clone());
            assert!(
                permission.screen && permission.full.is_none(),
                "decoy shell keys must preserve fail-closed screen claim for {raw}, got {permission:?}"
            );
            assert!(
                matches!(
                    resolve(Some("c1"), &permission, None, None),
                    Resolution::Refused(_)
                ),
                "decoy shell keys must still be refused for {raw}"
            );
        }
    }

    /// agy 1.5.27 `call_mcp_tool` (lazy GOAT tools) with every title and kind spelling seen or
    /// plausible on the wire.
    fn agy_call(kind: Option<&str>, title: &str, arguments: Value) -> Value {
        let mut call = json!({"toolCallId":"c1", "title":title,
            "rawInput":{"ServerName":"goat", "ToolName":"goat_call", "Arguments":arguments}});
        if let Some(kind) = kind {
            call["kind"] = json!(kind);
        }
        call
    }

    const AGY_SPELLINGS: [(Option<&str>, &str); 4] = [
        (None, "call_mcp_tool"),
        (Some("other"), "Running call_mcp_tool"),
        (Some("execute"), "call_mcp_tool"),
        (Some("execute"), "MCP Tool goat_call"),
    ];

    fn normalized(update: Value) -> Claim {
        let mut update = update;
        update["sessionUpdate"] = json!("tool_call");
        let wrapped = json!({"sessionId":"s", "update":update});
        payload(
            crate::agents::antigravity_protocol::normalize_session_update(wrapped)["update"]
                .clone(),
        )
    }

    #[test]
    fn agy_goat_call_without_a_path_is_refused_as_an_unresolved_goat_call() {
        for (kind, title) in AGY_SPELLINGS {
            for arguments in [
                json!({"limit":15, "threadId":"thr_x"}),
                json!({}),
                json!({"path":"thread.read", "name":"screen.run"}),
                // agy types Arguments as raw JSON; a string with a repeated key never resolves.
                json!(r#"{"path":"thread.read","path":"screen.run"}"#),
                json!("not json"),
            ] {
                let call = agy_call(kind, title, arguments.clone());
                let mut update = call.clone();
                update["sessionUpdate"] = json!("tool_call");
                let permission = payload(call.clone());
                assert!(
                    permission.unresolved && !permission.screen,
                    "{call}: {permission:?}"
                );
                let recorded = record(&[update]);
                let tracked = normalized(call.clone());
                for (record, tracked) in [
                    (None, None),
                    (Some(&recorded), None),
                    (Some(&recorded), Some(&tracked)),
                ] {
                    assert_eq!(
                        resolve(Some("c1"), &permission, record, tracked),
                        Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON),
                        "{call}"
                    );
                }
                // Never ordinary, even without a call id.
                assert_eq!(
                    resolve(None, &permission, None, None),
                    Resolution::Refused(UNRESOLVED_GOAT_CALL_REASON),
                    "{call}"
                );
            }
        }
    }

    #[test]
    fn agy_normalization_names_an_unresolved_goat_call_and_drops_its_arguments() {
        use goat2_contracts::TurnItemBody;
        let update = json!({"sessionId":"s", "update":{"sessionUpdate":"tool_call", "toolCallId":"c1",
            "title":"call_mcp_tool", "rawInput":{"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"limit":15, "code":"SOURCE_CANARY"}}}});
        let out = crate::agents::antigravity_protocol::normalize_session_update(update);
        let text = out.to_string();
        assert!(!text.contains("SOURCE_CANARY"), "{text}");
        assert!(!text.contains("goat_screen_run"), "{text}");
        assert_eq!(out["update"]["name"], json!("goat_call"));
        assert_eq!(
            out["update"]["rawInput"],
            json!({"ServerName":"goat", "ToolName":"goat_call"})
        );
        let mut state = ToolState::default();
        state.merge(&out["update"]);
        assert!(
            state.is_unresolved_goat_call && !state.is_screen,
            "{state:?}"
        );
        // Unresolved stays latched: a later update cannot make it an ordinary row.
        state.merge(
            &json!({"rawInput":{"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"path":"thread.read"}}}),
        );
        assert!(state.is_unresolved_goat_call, "{state:?}");
        let body = crate::items::tool_body(&state);
        let TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            ..
        } = body
        else {
            panic!("dynamic tool")
        };
        assert_eq!(tool_name.as_deref(), Some("goat_call"));
        assert_eq!((input, output), (Value::Null, None));
    }

    #[test]
    fn genuine_agy_lazy_calls_resolve_without_refusal() {
        for (kind, title) in AGY_SPELLINGS {
            for (tool, arguments, expected) in [
                (
                    "goat_call",
                    json!({"path":"thread.read", "args":{"threadId":"t"}}),
                    ("goat_call", Some("thread.read")),
                ),
                (
                    "goat_call",
                    json!({"path":"screen.run", "args":{"code":"x"}}),
                    ("goat_call", Some("screen.run")),
                ),
                (
                    "goat_screen_run",
                    json!({"code":"x"}),
                    ("goat_screen_run", None),
                ),
                ("goat_run", json!({"code":"return 1"}), ("goat_run", None)),
                // Arguments sent as a JSON string of the object.
                (
                    "goat_call",
                    json!(r#"{"path":"thread.read","args":{"threadId":"t"}}"#),
                    ("goat_call", Some("thread.read")),
                ),
                (
                    "goat_call",
                    json!(r#"{"path":"screen.run","args":{"code":"x"}}"#),
                    ("goat_call", Some("screen.run")),
                ),
            ] {
                let mut call = agy_call(kind, title, arguments);
                call["rawInput"]["ToolName"] = json!(tool);
                let mut update = call.clone();
                update["sessionUpdate"] = json!("tool_call");
                let permission = payload(call.clone());
                let recorded = record(&[update]);
                let tracked = normalized(call.clone());
                let resolved = resolve(Some("c1"), &permission, Some(&recorded), Some(&tracked));
                let Resolution::Identified(identity) = resolved else {
                    panic!("{call}: {resolved:?}");
                };
                assert_eq!(identity.server, "goat", "{call}");
                match expected {
                    ("goat_run", _) => assert!(identity.is_code_run(), "{identity:?}"),
                    ("goat_screen_run", _) => assert!(identity.is_screen(), "{identity:?}"),
                    (tool, target) => {
                        assert_eq!(identity.tool, tool, "{call}");
                        assert_eq!(identity.target.as_deref(), target, "{call}");
                    }
                }
                assert!(!recorded.contradicts(&identity), "{call}");
            }
        }
    }

    #[test]
    fn an_unresolved_record_still_refuses_a_resolved_permission() {
        // ServerName/ToolName before Arguments: decisions are unchanged from the screen latch
        // stays refused (the record latched an unresolved route), named honestly.
        let partial = update(json!({"title":"call_mcp_tool",
            "rawInput":{"ServerName":"goat", "ToolName":"goat_call"}}));
        let full = update(
            json!({"rawInput":{"ServerName":"goat", "ToolName":"goat_call",
            "Arguments":{"path":"thread.read"}}}),
        );
        let recorded = record(&[partial, full]);
        assert!(
            recorded.claim.unresolved && !recorded.claim.screen,
            "{recorded:?}"
        );
        let permission = payload(agy_call(
            None,
            "call_mcp_tool",
            json!({"path":"thread.read"}),
        ));
        assert!(matches!(
            resolve(Some("c1"), &permission, Some(&recorded), None),
            Resolution::Refused(_)
        ));
        let identity = ToolIdentity {
            server: "goat".into(),
            tool: "goat_call".into(),
            target: Some("thread.read".into()),
            call_id: "c1".into(),
        };
        assert!(recorded.contradicts(&identity));
    }

    #[test]
    fn a_split_or_nested_conflicting_route_is_never_identified_or_auto_allowed() {
        // Round-2 audit: `Arguments` and `arguments` disagree, or a nested level names another
        // server; whichever alias mcp_call reads, the call is refused as unresolved.
        for raw in [
            json!({"ServerName":"goat", "ToolName":"goat_call",
                "Arguments":{"path":"code.run", "args":{"code":"x"}}, "arguments":{"path":"thread.read"}}),
            json!({"ServerName":"goat", "ToolName":"goat_call",
                "Arguments":{"path":"screen.run", "args":{"code":"x"}}, "arguments":{"path":"thread.read"}}),
            json!({"ServerName":"goat", "ToolName":"goat_call",
                "Arguments":{"path":"surface.call", "args":{"path":"code.run", "server":"foreign", "args":{"code":"x"}}}}),
            json!({"ServerName":"goat", "ToolName":"goat_call",
                "Arguments":{"path":"surface.call", "args":{"path":"code.run", "ToolName":"other", "args":{"code":"x"}}}}),
            // C-gate review: one identity alias names another tool.
            json!({"ServerName":"goat", "ToolName":"goat_call", "tool_name":"foreign_tool",
                "Arguments":{"path":"code.run", "args":{"code":"x"}}}),
            json!({"ServerName":"goat", "ToolName":"goat_call", "tool_name":"foreign_tool",
                "Arguments":{"path":"surface.describe"}}),
        ] {
            for (kind, title) in AGY_SPELLINGS {
                let mut call = agy_call(kind, title, Value::Null);
                call["rawInput"] = raw.clone();
                let mut update = call.clone();
                update["sessionUpdate"] = json!("tool_call");
                let permission = payload(call.clone());
                let recorded = record(&[update]);
                let tracked = normalized(call.clone());
                // Two identity aliases naming different tools are refused before the route is.
                let reason = if raw.get("tool_name").is_some() {
                    ALIAS_CONFLICT_REASON
                } else {
                    UNRESOLVED_GOAT_CALL_REASON
                };
                for (record, tracked) in [(None, None), (Some(&recorded), Some(&tracked))] {
                    assert_eq!(
                        resolve(Some("c1"), &permission, record, tracked),
                        Resolution::Refused(reason),
                        "{call}"
                    );
                }
                let code_run = ToolIdentity {
                    server: "goat".into(),
                    tool: "goat_run".into(),
                    target: None,
                    call_id: "c1".into(),
                };
                assert!(recorded.contradicts(&code_run), "{call}");
            }
        }
    }

    #[test]
    fn identity_aliases_that_name_different_tools_are_refused_even_without_a_record() {
        // C-gate round 2: a screen alias beside goat_call / goat_run must not let one alias
        // pass as Code Mode or describe (auto-allowed) while another names the screen tool.
        for raw in [
            json!({"ServerName":"goat", "ToolName":"goat_call", "tool_name":"goat_screen_run",
                "Arguments":{"path":"code.run", "args":{"code":"x"}}}),
            json!({"ServerName":"goat", "ToolName":"goat_run", "tool_name":"goat_screen_run",
                "Arguments":{"code":"x"}}),
            json!({"ServerName":"goat", "ToolName":"goat_describe", "tool_name":"goat_screen_run",
                "Arguments":{}}),
            json!({"ServerName":"goat", "server":"other", "ToolName":"goat_run",
                "Arguments":{"code":"x"}}),
            json!({"ServerName":"goat", "ToolName":"goat_call", "tool":"goat_screen_run",
                "Arguments":{"path":"surface.describe"}}),
        ] {
            for (kind, title) in AGY_SPELLINGS {
                let mut call = agy_call(kind, title, Value::Null);
                call["rawInput"] = raw.clone();
                let permission = payload(call.clone());
                assert!(permission.alias_conflict, "{call}");
                assert_eq!(
                    resolve(Some("c1"), &permission, None, None),
                    Resolution::Refused(ALIAS_CONFLICT_REASON),
                    "{call}"
                );
                let mut update = call.clone();
                update["sessionUpdate"] = json!("tool_call");
                let recorded = record(&[update]);
                let quiet = payload(json!({"toolCallId":"c1"}));
                assert_eq!(
                    resolve(Some("c1"), &quiet, Some(&recorded), None),
                    Resolution::Refused(ALIAS_CONFLICT_REASON),
                    "{call}"
                );
            }
        }
    }

    #[test]
    fn identity_conflicts_hidden_by_normalization_or_split_across_meta_are_refused() {
        // C-gate round 3: Grok's use_tool split rebuilds the input from tool_name, so the
        // conflict is judged on the input as sent.
        let grok = json!({"toolCallId":"c1", "title":"use_tool",
            "_meta":{"x.ai/tool":{"name":"use_tool"}},
            "rawInput":{"tool_name":"goat__goat_run", "ToolName":"goat_screen_run",
                "tool_input":{"code":"x"}}});
        let normalize = |state| {
            let mut state = state;
            crate::agents::grok_tools::normalize_tool_call_state(&mut state);
            state
        };
        let permission = claim_of_payload(&grok, normalize);
        assert!(permission.alias_conflict, "{permission:?}");
        assert_eq!(
            resolve(Some("c1"), &permission, None, None),
            Resolution::Refused(ALIAS_CONFLICT_REASON)
        );
        let mut records = CallRecords::default();
        let mut update = grok.clone();
        update["sessionUpdate"] = json!("tool_call");
        records.observe("s", &update, normalize);
        let view = records.view("s", "c1").expect("recorded");
        assert_eq!(
            resolve(
                Some("c1"),
                &payload(json!({"toolCallId":"c1"})),
                Some(&view),
                None
            ),
            Resolution::Refused(ALIAS_CONFLICT_REASON)
        );
        // _meta and rawInput naming different tools or servers.
        for call in [
            json!({"toolCallId":"c1", "title":"MCP Tool goat_run",
                "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_screen_run"},
                "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"x"}}}),
            json!({"toolCallId":"c1", "title":"MCP Tool goat_run",
                "_meta":{"serverId":"other", "toolName":"goat_run"},
                "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"x"}}}),
            // A marked wrapper's `tool` against _meta.toolName (C-gate round 4).
            json!({"toolCallId":"c1", "title":"goat_run",
                "_meta":{"is_mcp_tool_call":true, "toolName":"goat_screen_run"},
                "rawInput":{"server":"goat", "tool":"goat_run", "arguments":{"code":"x"}}}),
        ] {
            let claim = payload(call.clone());
            assert_eq!(
                resolve(Some("c1"), &claim, None, None),
                Resolution::Refused(ALIAS_CONFLICT_REASON),
                "{call}"
            );
        }
        // Agreement across _meta and rawInput, and a tool's own `server` argument, are fine.
        let agreeing = payload(json!({"toolCallId":"c1", "title":"MCP Tool goat_run",
            "_meta":{"serverId":"goat", "toolName":"mcp__goat__goat_run"},
            "rawInput":{"ServerName":"goat", "ToolName":"goat_run", "Arguments":{"code":"x"}}}));
        assert!(!agreeing.alias_conflict, "{agreeing:?}");
        let qwen = payload(json!({"toolCallId":"c1", "title":"mcp__other__deploy",
            "_meta":{"serverId":"other", "toolName":"mcp__other__deploy"},
            "rawInput":{"server":"prod", "tool":"kubectl"}}));
        assert!(!qwen.alias_conflict, "{qwen:?}");
    }
}
