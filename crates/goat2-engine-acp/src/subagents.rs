//! Agent-native subagents of one ACP session, projected as v1 projects them.
//!
//! v1 (`packages/provider-acp/src/server/adapter.ts@916b5ccc1b2`): `emitSubagent` (:1790-2070),
//! `projectSubagentNotification` (:1646-1669), root tool routing in `emitTool` (:2519-2629),
//! child-session routing and buffering (:3817-3879), `followNativeChild` (:2335-2404),
//! `finishSubagentFromNotice` (:4675-4725), carryover after the turn (:3741-3775, :4833-4851);
//! statuses from `acpSubagentStatus.ts:3-17`.
//!
//! GOAT 2 has no child thread for an agent-native subagent (`child_thread_id` stays None): its
//! progress goes out as [EngineEvent::SubagentUpdate] (the child's latest reply text, or the title
//! of the child's newest tool), and the finished subagent as `ItemCompleted` with
//! [TurnItemBody::Subagent] in the turn that started it. Subagents still running when that turn
//! ends carry over (Copilot background agents finish later); they are written as interrupted when
//! the turn is interrupted or failed, or when the agent process ends.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use goat2_contracts::{
    ItemId, NativeItemRef, NativeRefStrength, SubagentActivity, SubagentOrigin, SubagentStep,
    SubagentStepKind, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
    limits::{
        SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_STEP_TEXT_MAX_UTF16, TOOL_OUTPUT_TRUNCATED_MARKER,
    },
};
use goat2_engine_api::EngineEvent;
use serde_json::{Map, Value, json};

use crate::flavor::{AcpFlavor, SubagentBatch, SubagentSessionEvent, SubagentUpdate};
use crate::items::{
    ReplyPart, ToolState, TurnProjector, content_text, now_ms, reply_parts, rfc3339_ms,
    unfinished_stop_message,
};
use crate::wire::text_field;

/// v1 `adapter.ts:2310`: updates kept for a child session no subagent has claimed yet.
const MAX_PENDING_PER_CHILD: usize = 256;
/// GOAT 2 bound on how many unclaimed child sessions are buffered at once.
const MAX_PENDING_CHILDREN: usize = 64;
/// Bounded live step history kept per ACP native subagent for fallback `read_subagent_detail`.
const MAX_LIVE_STEPS: usize = 128;

#[derive(Debug, Clone)]
struct LiveStep {
    key: Option<String>,
    kind: SubagentStepKind,
    at_ms: i64,
    model: Option<String>,
    text: Option<String>,
    tools: Vec<String>,
    error: bool,
}

#[derive(Debug, Clone)]
struct FinishedSubagentDetail {
    started_ms: i64,
    last_ms: i64,
    title: Option<String>,
    model: Option<String>,
    result: Option<String>,
    steps: Vec<LiveStep>,
    truncated: bool,
}

fn cut_live_step_text(text: &str) -> (String, bool) {
    cut_text(text, SUBAGENT_STEP_TEXT_MAX_UTF16)
}

/// The longest child report kept as a subagent's result, in UTF-16 units (cut after redaction).
const REPORT_MAX_UTF16: usize = 8_000;

/// `text` cut to at most `max` UTF-16 units, the marker included; true when it was cut.
fn cut_text(text: &str, max: usize) -> (String, bool) {
    if text.encode_utf16().count() <= max {
        return (text.to_owned(), false);
    }
    let marker_utf16 = TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let budget = max.saturating_sub(marker_utf16);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = ch.len_utf16();
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(TOOL_OUTPUT_TRUNCATED_MARKER);
    (out, true)
}

fn sanitize_live_name(raw: &str, max_utf16: usize) -> Option<String> {
    let mut cleaned = String::new();
    let mut used = 0usize;
    let mut last_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if cleaned.is_empty() || last_space {
                continue;
            }
            if used + 1 > max_utf16 {
                break;
            }
            cleaned.push(' ');
            used += 1;
            last_space = true;
        } else {
            let w = mapped.len_utf16();
            if used + w > max_utf16 {
                break;
            }
            cleaned.push(mapped);
            used += w;
            last_space = false;
        }
    }
    let trimmed = cleaned.trim().to_owned();
    contract_name(&trimmed, max_utf16).then_some(trimmed)
}

fn clean_live_name(raw: &str, max_utf16: usize, scrub: &dyn Fn(&str) -> String) -> Option<String> {
    let redacted = scrub(&goat2_secret_redaction::redact_text(raw));
    sanitize_live_name(&redacted, max_utf16)
}

fn build_live_detail(
    started_ms: i64,
    last_ms: i64,
    model: Option<&str>,
    result: Option<&str>,
    raw_steps: &[LiveStep],
    was_truncated: bool,
    scrub: &dyn Fn(&str) -> String,
) -> goat2_engine_api::SubagentDetail {
    let mut total = 32usize;
    let mut steps = Vec::new();
    let mut truncated = was_truncated;
    for step in raw_steps.iter().rev() {
        let text = step.text.as_deref().map(|t| {
            let s = scrub(t);
            let (bounded, cut) = cut_live_step_text(&s);
            if cut {
                truncated = true;
            }
            bounded
        });
        let tools: Vec<String> = step
            .tools
            .iter()
            .take(16)
            .filter_map(|t| clean_live_name(t, 200, scrub))
            .collect();
        let at = serde_json::from_value(Value::String(rfc3339_ms(step.at_ms))).ok();
        let kept = SubagentStep {
            kind: step.kind.clone(),
            at,
            model: step
                .model
                .as_deref()
                .and_then(|m| clean_live_name(m, 200, scrub)),
            text,
            tools: (!tools.is_empty()).then_some(tools),
            error: step.error.then_some(true),
        };
        let Ok(bytes) = serde_json::to_vec(&kept) else {
            truncated = true;
            continue;
        };
        if total + bytes.len() + 1 > SUBAGENT_ACTIVITY_MAX_BYTES {
            truncated = true;
            break;
        }
        total += bytes.len() + 1;
        steps.push(kept);
    }
    if steps.len() < raw_steps.len() {
        truncated = true;
    }
    steps.reverse();
    let duration_ms = (last_ms > started_ms).then(|| (last_ms - started_ms) as u64);
    goat2_engine_api::SubagentDetail {
        activity: SubagentActivity { steps, truncated },
        result: result.map(scrub),
        model: model.and_then(|m| clean_live_name(m, 200, scrub)),
        duration_ms,
    }
}

/// v1 `acpSubagentStatusIsTerminal`.
pub fn is_terminal(status: TurnItemStatus) -> bool {
    matches!(
        status,
        TurnItemStatus::Completed
            | TurnItemStatus::Failed
            | TurnItemStatus::Interrupted
            | TurnItemStatus::Cancelled
            | TurnItemStatus::Idle
    )
}

/// v1 `acpSubagentStatusBlocksTurnSettlement`.
pub fn blocks_settlement(status: TurnItemStatus) -> bool {
    matches!(status, TurnItemStatus::Running | TurnItemStatus::Pending)
}

/// The JSON of a merged tool call, for handing a held tool to the projector.
pub fn tool_json(tool: &ToolState) -> Value {
    let mut map = Map::new();
    map.insert("toolCallId".into(), json!(tool.tool_call_id));
    for (key, value) in [
        ("title", &tool.title),
        ("kind", &tool.kind),
        ("status", &tool.status),
        ("name", &tool.name),
    ] {
        if let Some(value) = value {
            map.insert(key.into(), json!(value));
        }
    }
    for (key, value) in [
        ("rawInput", &tool.raw_input),
        ("rawOutput", &tool.raw_output),
        ("content", &tool.content),
        ("locations", &tool.locations),
        ("_meta", &tool.meta),
    ] {
        if let Some(value) = value {
            map.insert(key.into(), value.clone());
        }
    }
    Value::Object(map)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveSubagentSnapshot {
    subagent_id: String,
    status: TurnItemStatus,
    title: Option<String>,
    prompt: String,
    progress: Option<String>,
    model: Option<String>,
}

#[derive(Debug)]
struct Subagent {
    batch: Option<SubagentBatch>,
    native_task_id: String,
    owner_turn_id: String,
    child_session_id: Option<String>,
    prompt: String,
    title: Option<String>,
    model: Option<String>,
    status: TurnItemStatus,
    result: Option<String>,
    /// Reply text by child message id (v1 `assistantMessages`), and the latest one.
    messages: HashMap<String, String>,
    assistant_text: String,
    /// Latest live progress line (the child's newest reply text or tool label).
    live_progress: Option<String>,
    /// The child's last report to its caller ([AcpFlavor::subagent_report]); its result when it
    /// goes idle.
    report: Option<String>,
    child_tools: HashMap<String, ToolState>,
    images: images::ChildImages,
    /// Bounded live activity steps for fallback `read_subagent_detail` across all ACP drivers.
    live_steps: Vec<LiveStep>,
    live_truncated: bool,
    ordinal: u32,
    started_ms: i64,
    last_ms: i64,
    /// Bumped by every child step and every message that wakes the child: an idle read taken
    /// before a bump is stale ([SubagentTracker::child_idle]).
    activity: u64,
    /// The child's record length when a message last woke it: an idle answer counts only from a
    /// line that starts at or after it (u64::MAX when the length could not be told).
    idle_floor: Option<u64>,
    /// The child's record length at the last progress sample ([SubagentTracker::child_records_grew]).
    record_len_seen: Option<u64>,
    /// The terminal status last written as an item (v1 `terminalStatusProjected`).
    written: Option<TurnItemStatus>,
    /// Last live `ItemStarted` payload emitted for this subagent, so visible changes re-emit
    /// without spamming identical `ItemStarted` events.
    last_live: Option<LiveSubagentSnapshot>,
    /// Its turn was interrupted while the agent kept it running (v1 settled soft interrupt): the
    /// item was written as interrupted, and later reports update its status without writing it
    /// again (v1 carryover with `projectsLateTerminals: false`, adapter.ts:4640-4670, 6544-6556).
    quiet: bool,
    /// Its session was cancelled for the person: the end that follows is a stop.
    stop_requested: bool,
}

/// The running turn, as the tracker needs it.
pub struct TurnRef<'a> {
    pub turn_id: &'a str,
    pub projector: &'a mut TurnProjector,
}

/// What the driver does with a root-session tool update.
#[derive(Debug, PartialEq)]
pub enum ToolRoute {
    /// The tracker took it (a subagent, or a tool held until its input arrives).
    Handled,
    /// Project this update as a tool.
    Project(Value),
}

/// Agent-native subagents of one session (v1 `context.subagents` plus carryover).
#[derive(Debug, Default)]
pub struct SubagentTracker {
    thread_id: Option<ThreadId>,
    driver: String,
    provider_instance_id: String,
    session_id: String,
    redaction: Option<Arc<crate::tool_redaction::ToolRedaction>>,
    subagents: Vec<Subagent>,
    /// Root tool calls the projector must not see (subagent launches, provisional tools).
    held_tools: HashMap<String, ToolState>,
    /// Root tool calls that launched a subagent (v1 `suppressNormalTool`).
    launch_tools: std::collections::HashSet<String>,
    /// Displayable updates of child sessions no subagent has claimed yet.
    pending_child: HashMap<String, Vec<Value>>,
    /// Child states reported before the child was bound (v1 `nativeChildren`).
    child_states: HashMap<String, (TurnItemStatus, Option<String>)>,
    /// Delegations seen before their Agent/Task tool: tool id -> child session.
    delegations: HashMap<String, String>,
    /// Child session ids already present on disk before a turn started (snapshotted at turn start
    /// so an unbound subagent in a new or resumed turn never binds a stale prior-turn descriptor).
    preexisting_children: HashSet<String>,
    /// Wake signals (`send_message`) naming a child session before its disk descriptor was bound
    /// (`child_id_lower -> (wake_ms, record_len_floor)`), bounded to [MAX_PENDING_CHILDREN].
    pending_wakes: HashMap<String, (i64, u64)>,
    /// Finished subagents' item ids and child sessions, newest last (G25 2C): the child's
    /// transcript stays readable after the subagent itself is dropped. At most
    /// [MAX_FINISHED_CHILDREN].
    finished_children: std::collections::VecDeque<(String, String)>,
    /// Finished subagents' bounded live step snapshots for drivers without a disk transcript.
    finished_details: std::collections::VecDeque<(String, FinishedSubagentDetail)>,
    /// Sequence number when each child session first saw a `subagent_update` (for v2 rewind pruning).
    child_first_seq: HashMap<String, u64>,
    /// Parent session id for each child session (for transitive descendant rewind pruning).
    child_parents: HashMap<String, String>,
    /// Backfilled subagent working directories (e.g. from `thread/read`).
    subagent_cwds: HashMap<String, String>,
    /// Preserved subagent reasoning effort (never clobbered by `thread/read` cwd backfill).
    subagent_reasoning_efforts: HashMap<String, String>,
}

/// What [SubagentTracker::idle_watch_due] hands to the off-lock idle watch loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdleWatchDue {
    /// Already-bound children of the active turn quiet long enough to probe for idleness.
    pub bound: Vec<(String, u64)>,
    /// Unbound running subagents of the active turn whose child session can be resolved from disk.
    pub unbound: Vec<crate::flavor::UnboundSubagent>,
    /// Child session ids already owned by prior turns or other subagents in this session.
    pub excluded_children: HashSet<String>,
}

/// A child's record read off the lock as idle ([SubagentTracker::child_idle]).
pub struct IdleRead<'a> {
    /// The turn and child [SubagentTracker::idle_watch_due] picked, and the child's activity
    /// count then: any wire step of the child or message that woke it since moved the count.
    pub turn_id: &'a str,
    pub child: &'a str,
    pub seen_activity: u64,
    /// The record's last answer, scrubbed, and where its line starts in the record.
    pub final_response: Option<String>,
    /// The model reported on the child's final step, if valid and secret-free.
    pub model: Option<String>,
    pub step_offset: u64,
    /// The child's record says its parent stopped it ([crate::flavor::ChildIdle::stopped]).
    pub stopped: bool,
    /// Permanent kill (`SUBAGENT_STATE_KILLED`): supersedes concurrent activity and wake floors.
    pub permanent_stop: bool,
}

/// Finished subagents whose child session a session keeps for transcript reads.
pub const MAX_FINISHED_CHILDREN: usize = 256;

fn nonempty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

/// The contract's rule for a subagent's one-line names (C5-40 `valid_name`): nonblank, at most
/// `max` UTF-16 units, no control or line-separator characters.
fn contract_name(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.encode_utf16().count() <= max
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn is_generic_child_tool_label(label: &str) -> bool {
    matches!(
        label,
        "Tool"
            | "execute"
            | "read"
            | "edit"
            | "search"
            | "other"
            | "run_command"
            | "Running run_command"
            | "Run run_command"
            | "Run command"
    )
}

fn child_tool_label(tool: &ToolState) -> String {
    if crate::mcp_tool::mcp_call(tool)
        .is_some_and(|call| goat2_contracts::is_vault_call(Some(&call.tool), &call.arguments))
    {
        return goat2_contracts::VAULT_STORE_REDACTED.into();
    }
    if tool.is_screen {
        return "Screen tool".into();
    }
    if tool.is_unresolved_goat_call {
        return goat2_contracts::UNRESOLVED_GOAT_CALL_TITLE.into();
    }
    if tool.is_code_run
        || tool.raw_input.as_ref().is_some_and(|input| {
            goat2_contracts::is_code_run_tool_call(tool.name.as_deref(), input)
                || goat2_contracts::is_code_run_tool_call(tool.title.as_deref(), input)
        })
    {
        return "Code mode".into();
    }
    let command = tool
        .raw_input
        .as_ref()
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|c| !c.is_empty());
    if command
        .into_iter()
        .chain(tool.title.as_deref())
        .any(|label| {
            label.contains("acp-mcp-call")
                && goat2_contracts::redact_vault_call_text(&mut label.to_owned())
        })
    {
        return goat2_contracts::VAULT_STORE_REDACTED.into();
    }
    if let Some(command) = command
        && tool.title.as_deref().is_none_or(|t| {
            t.eq_ignore_ascii_case("run_command")
                || t.eq_ignore_ascii_case("Running run_command")
                || t.eq_ignore_ascii_case("Run run_command")
                || t.eq_ignore_ascii_case("Run command")
        })
    {
        return command.to_owned();
    }
    tool.title
        .clone()
        .or_else(|| command.map(str::to_owned))
        .or_else(|| tool.kind.clone())
        .unwrap_or_else(|| "Tool".into())
}

#[test]
fn child_bridge_never_names_a_vault_argument() {
    let mut state = ToolState::default();
    state.merge(&json!({"title":"Run command", "rawInput":{"command":"bridge acp-mcp-call secret.set ink"}}));
    assert_eq!(
        child_tool_label(&state),
        goat2_contracts::VAULT_STORE_REDACTED
    );
}

impl SubagentTracker {
    pub fn configure(&mut self, thread_id: ThreadId, driver: &str, provider_instance_id: &str) {
        self.thread_id = Some(thread_id);
        self.driver = driver.to_owned();
        self.provider_instance_id = provider_instance_id.to_owned();
    }

    pub fn set_session(&mut self, session_id: &str) {
        self.session_id = session_id.to_owned();
    }

    pub fn set_redaction(&mut self, redaction: Arc<crate::tool_redaction::ToolRedaction>) {
        self.redaction = Some(redaction);
    }

    fn clean_model(&self, raw: &str) -> Option<String> {
        let shared = goat2_secret_redaction::redact_text(raw);
        let scrubbed = match self.redaction.as_deref() {
            Some(redaction) => redaction.replace_all(&shared),
            None => shared,
        };
        sanitize_live_name(&scrubbed, 200)
    }

    fn by_native_or_child(&self, native: &str, child: Option<&str>) -> Option<usize> {
        self.subagents
            .iter()
            .position(|s| s.native_task_id == native)
            .or_else(|| child.and_then(|c| self.by_child(c)))
    }

    fn by_child(&self, child: &str) -> Option<usize> {
        self.subagents
            .iter()
            .position(|s| s.child_session_id.as_deref() == Some(child))
    }

    /// A `tool_call` / `tool_call_update` on the root session (v1 `emitTool` :2474-2629).
    pub fn root_tool(
        &mut self,
        flavor: &dyn AcpFlavor,
        native_children: bool,
        update: &Value,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) -> ToolRoute {
        let Some(id) = text_field(update, "toolCallId") else {
            return ToolRoute::Project(update.clone());
        };
        let mut merged = self
            .held_tools
            .get(&id)
            .cloned()
            .or_else(|| turn.as_ref().and_then(|t| t.projector.tool(&id).cloned()))
            .unwrap_or_else(|| ToolState {
                tool_call_id: id.clone(),
                started_ms: now_ms(),
                ..ToolState::default()
            });
        merged.merge(update);
        if crate::items::is_plain_driver(&self.driver) {
            (merged.is_screen, merged.is_code_run) = (false, false);
            merged.is_unresolved_goat_call = false;
        }
        if merged.is_screen || merged.is_unresolved_goat_call {
            self.held_tools.remove(&id);
            let mut projected = update.clone();
            if let Some(projected) = projected.as_object_mut() {
                let name = if merged.is_screen {
                    "goat_screen_run"
                } else {
                    "goat_call"
                };
                projected.insert("name".into(), json!(name));
            }
            return ToolRoute::Project(projected);
        }
        if merged.is_code_run {
            self.held_tools.remove(&id);
            let mut projected = update.clone();
            if let Some(projected) = projected.as_object_mut() {
                projected.insert("name".into(), json!("goat_run"));
            }
            return ToolRoute::Project(projected);
        }
        let normalized = flavor.normalize_tool_call(merged.clone());
        self.note_woken(
            flavor,
            &flavor.subagent_message_recipients(&normalized),
            turn,
            out,
        );
        // v1 :465-468: flavors that report child sessions extract subagents only while following
        // the agent's work state.
        let extraction = !flavor.follows_agent_work_state() || native_children;
        let Some(active) = turn.as_mut() else {
            // v1 :3741-3775: after the turn only terminal reports of known subagents apply, as a
            // status update. The report's tool is not kept: v1 has no turn to hold it in, so it
            // never reaches a later turn (round 7 part 3.1).
            if extraction
                && let Some(subagent) = flavor.extract_subagent(&normalized)
                && is_terminal(subagent.status.clone())
            {
                self.apply_launch(flavor, &normalized, subagent, turn, out);
            }
            return ToolRoute::Handled;
        };
        // v1 :2519-2526: a subagent tool without its input yet is not projected.
        if extraction && flavor.is_provisional_subagent_tool(&normalized) {
            // A replayed partial notification must not replace an expanded launch's input.
            if !self.subagents.iter().any(|s| {
                s.batch
                    .as_ref()
                    .is_some_and(|batch| batch.tool_call_id == id)
            }) {
                self.held_tools.insert(id, merged);
            }
            return ToolRoute::Handled;
        }
        // v1 :2618-2621: a poll of a background task this turn registered resembles subagent
        // hydration; it is a tool.
        let background_report = active
            .projector
            .reports_on_registered_background_task(flavor, &normalized);
        let prior_launch_title = self
            .launch_tools
            .contains(&id)
            .then(|| self.held_tools.get(&id).and_then(|t| t.title.clone()))
            .flatten();
        if extraction
            && !background_report
            && let Some(subagent) = flavor.extract_subagent(&normalized).or_else(|| {
                let saved_title = prior_launch_title.as_ref()?;
                let mut restored = normalized.clone();
                restored.title = Some(saved_title.clone());
                flavor.extract_subagent(&restored)
            })
        {
            self.launch_tools.insert(id.clone());
            self.held_tools.insert(id, merged);
            self.apply_launch(flavor, &normalized, subagent, turn, out);
            return ToolRoute::Handled;
        }
        if self.launch_tools.contains(&id) {
            self.held_tools.insert(id, merged);
            return ToolRoute::Handled;
        }
        if self.held_tools.remove(&id).is_some() {
            // A held tool that is not a subagent after all is a tool with what it has so far.
            active.projector.observe_tool_call(&tool_json(&normalized));
        }
        // The projector merges and normalizes the update itself (v1 keeps the normalized state).
        ToolRoute::Project(update.clone())
    }

    fn apply_launch(
        &mut self,
        flavor: &dyn AcpFlavor,
        tool: &ToolState,
        update: SubagentUpdate,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        if let Some((batch, workers)) = flavor.subagent_batch(tool, &update) {
            for worker in workers {
                self.apply_update(flavor, worker, Some(&batch), turn, out);
            }
        } else {
            self.apply(flavor, update, turn, out);
        }
    }

    /// v1 `emitSubagent` (:1790-2070).
    pub fn apply(
        &mut self,
        flavor: &dyn AcpFlavor,
        update: SubagentUpdate,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        self.apply_update(flavor, update, None, turn, out);
    }

    fn apply_update(
        &mut self,
        flavor: &dyn AcpFlavor,
        update: SubagentUpdate,
        batch: Option<&SubagentBatch>,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let terminal = is_terminal(update.status.clone());
        let index = match self
            .by_native_or_child(&update.native_task_id, update.child_session_id.as_deref())
        {
            Some(index) => {
                let existing = &self.subagents[index];
                if is_terminal(existing.status.clone()) && !terminal {
                    return;
                }
                if terminal && existing.written == Some(update.status.clone()) {
                    return;
                }
                // v1 updateCarryoverSubagentStatus (adapter.ts:4664-4666) refuses once the status
                // left running/pending; one terminal status replaces another only inside the
                // owning turn, in emitSubagent (:1800-1813) (round 7 part 3.2).
                let owner_active = turn
                    .as_ref()
                    .is_some_and(|t| t.turn_id == existing.owner_turn_id);
                if is_terminal(existing.status.clone())
                    && existing.status != update.status
                    && !owner_active
                {
                    return;
                }
                index
            }
            None => {
                // Hydration without a known launch cannot create a subagent (v1 :1816-1822).
                if update.prompt.is_empty() && update.title.is_none() {
                    return;
                }
                let Some(active) = turn.as_mut() else {
                    return;
                };
                active.projector.close_segments(out);
                let ordinal = active.projector.take_ordinal();
                let started_ms = now_ms();
                let mut live_steps = Vec::new();
                let mut live_truncated = false;
                if !update.prompt.trim().is_empty() {
                    let (text, cut) = cut_live_step_text(&update.prompt);
                    live_truncated |= cut;
                    live_steps.push(LiveStep {
                        key: Some("prompt".into()),
                        kind: SubagentStepKind::Input,
                        at_ms: started_ms,
                        model: None,
                        text: Some(text),
                        tools: Vec::new(),
                        error: false,
                    });
                }
                self.subagents.push(Subagent {
                    batch: None,
                    native_task_id: update.native_task_id.clone(),
                    owner_turn_id: active.turn_id.to_owned(),
                    child_session_id: None,
                    prompt: update.prompt.clone(),
                    title: update.title.clone(),
                    model: None,
                    status: TurnItemStatus::Pending,
                    result: None,
                    messages: HashMap::new(),
                    assistant_text: String::new(),
                    live_progress: None,
                    report: None,
                    child_tools: HashMap::new(),
                    images: Default::default(),
                    live_steps,
                    live_truncated,
                    ordinal,
                    started_ms,
                    last_ms: started_ms,
                    activity: 0,
                    idle_floor: None,
                    record_len_seen: None,
                    written: None,
                    last_live: None,
                    quiet: false,
                    stop_requested: false,
                });
                self.subagents.len() - 1
            }
        };
        let cleaned_model = update.model.as_deref().and_then(|m| self.clean_model(m));
        let subagent = &mut self.subagents[index];
        if let Some(batch) = batch {
            subagent.batch = Some(batch.clone());
        }
        if let Some(title) = update
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            subagent.title = Some(title.to_owned());
        }
        if !update.prompt.trim().is_empty() {
            subagent.prompt = update.prompt.clone();
        }
        if let Some(model) = cleaned_model {
            subagent.model = Some(model);
        }
        subagent.status = update.status.clone();
        // v1 :1999-2008: a finished child's reported result stands in for a reply it never streamed.
        if terminal
            && update.status != TurnItemStatus::Failed
            && subagent.assistant_text.is_empty()
            && let Some(result) = &update.result
        {
            subagent.assistant_text = result.clone();
        }
        subagent.result = update
            .result
            .clone()
            .or_else(|| subagent.result.take())
            .or_else(|| nonempty(&subagent.assistant_text));
        let native = subagent.native_task_id.clone();
        let child = update
            .child_session_id
            .clone()
            .or_else(|| self.delegations.remove(&native));
        let mut stashed = None;
        if let Some(child) = &child
            && self.subagents[index].child_session_id.is_none()
        {
            let outcome = self.bind(index, child, flavor);
            self.show_images(index, turn, out);
            stashed = outcome.stashed_state.map(|state| (child.clone(), state));
        }
        self.publish(index, turn, out);
        if let Some((child, (status, result))) = stashed {
            self.child_state(flavor, &child, status, result, turn, out);
        }
        if turn.is_none() {
            self.prune();
        }
    }

    /// Forget subagents that ended and were written, once no turn owns them (v1's
    /// `context.subagents` belongs to one turn and its carryover is replaced, round 7 part 3.5).
    /// Only called with no turn running.
    fn prune(&mut self) {
        let mut kept = Vec::with_capacity(self.subagents.len());
        for s in std::mem::take(&mut self.subagents) {
            let done =
                is_terminal(s.status.clone()) && (s.written == Some(s.status.clone()) || s.quiet);
            if !done {
                kept.push(s);
                continue;
            }
            let item = Self::item_id_of(&s);
            if let Some(child) = s.child_session_id.clone() {
                self.finished_children.retain(|(id, _)| *id != item);
                if self.finished_children.len() >= MAX_FINISHED_CHILDREN {
                    self.finished_children.pop_front();
                }
                self.finished_children.push_back((item.clone(), child));
            }
            if !s.live_steps.is_empty() || s.result.is_some() || s.model.is_some() {
                self.finished_details.retain(|(id, _)| *id != item);
                if self.finished_details.len() >= MAX_FINISHED_CHILDREN {
                    self.finished_details.pop_front();
                }
                self.finished_details.push_back((
                    item,
                    FinishedSubagentDetail {
                        started_ms: s.started_ms,
                        last_ms: s.last_ms,
                        title: s.title,
                        model: s.model,
                        result: s.result,
                        steps: s.live_steps,
                        truncated: s.live_truncated,
                    },
                ));
            }
        }
        self.subagents = kept;
    }

    fn item_id_of(subagent: &Subagent) -> String {
        format!(
            "{}:subagent:{}",
            subagent.owner_turn_id, subagent.native_task_id
        )
    }

    /// The item and child session of the running subagent `id`, for stopping it alone.
    pub fn stop_target(&self, id: &str) -> Option<(String, Option<String>)> {
        self.subagents
            .iter()
            .find(|s| s.native_task_id == id && !is_terminal(s.status.clone()))
            .map(|s| (Self::item_id_of(s), s.child_session_id.clone()))
    }

    pub fn note_stop_requested(&mut self, id: &str) {
        for subagent in &mut self.subagents {
            subagent.stop_requested |= subagent.native_task_id == id;
        }
    }

    /// The child session of the subagent item `item_id` (running or finished), as this session saw
    /// it: never taken from a stored item (G25 2C).
    pub fn child_session_of_item(&self, item_id: &str) -> Option<String> {
        self.subagents
            .iter()
            .find(|s| Self::item_id_of(s) == item_id)
            .and_then(|s| s.child_session_id.clone())
            .or_else(|| {
                self.finished_children
                    .iter()
                    .rev()
                    .find(|(id, _)| id == item_id)
                    .map(|(_, child)| child.clone())
            })
    }

    /// Exact lookup context for an unbound active subagent item (for `read_subagent_detail`).
    ///
    /// Returns `(target_native_task_id, all_unbound_siblings_in_turn, excluded_children)` so the
    /// resolver sees sibling ambiguity (for instance, two same-role launches where only one
    /// descriptor has flushed so far) and refuses to attribute sibling B's transcript to A.
    pub fn unbound_lookup_for_item(
        &self,
        item_id: &str,
    ) -> Option<(String, Vec<crate::flavor::UnboundSubagent>, HashSet<String>)> {
        let target = self
            .subagents
            .iter()
            .find(|s| Self::item_id_of(s) == item_id && s.child_session_id.is_none())?;
        let target_native_id = target.native_task_id.clone();
        let owner_turn = target.owner_turn_id.as_str();
        let mut siblings = Vec::new();
        for s in self.subagents.iter() {
            let is_target = s.native_task_id == target_native_id;
            let active_sibling = s.owner_turn_id == owner_turn
                && s.child_session_id.is_none()
                && !s.quiet
                && blocks_settlement(s.status.clone());
            if is_target || active_sibling {
                siblings.push(crate::flavor::UnboundSubagent {
                    batch: s.batch.clone(),
                    native_task_id: s.native_task_id.clone(),
                    role: s.title.clone().unwrap_or_default(),
                    prompt: s.prompt.clone(),
                    seen_activity: s.activity,
                    quiet_ready: false,
                });
            }
        }
        Some((target_native_id, siblings, self.excluded_children()))
    }

    /// The subagent's display title/role for `item_id` (running or finished), used as a fallback
    /// lookup key when disk subagent metadata exists before `child_session_id` was bound on wire.
    pub fn title_of_item(&self, item_id: &str) -> Option<String> {
        self.subagents
            .iter()
            .find(|s| Self::item_id_of(s) == item_id)
            .and_then(|s| s.title.clone())
            .or_else(|| {
                self.finished_details
                    .iter()
                    .rev()
                    .find(|(id, _)| id == item_id)
                    .and_then(|(_, detail)| detail.title.clone())
            })
    }

    /// Fallback live/finished subagent detail for ACP drivers without a disk transcript (or before
    /// the transcript file flushes on disk).
    pub fn detail_for_item(
        &self,
        item_id: &str,
        scrub: &dyn Fn(&str) -> String,
    ) -> Option<goat2_engine_api::SubagentDetail> {
        if let Some(subagent) = self
            .subagents
            .iter()
            .find(|s| Self::item_id_of(s) == item_id)
        {
            return Some(build_live_detail(
                subagent.started_ms,
                subagent.last_ms,
                subagent.model.as_deref(),
                subagent.result.as_deref(),
                &subagent.live_steps,
                subagent.live_truncated,
                scrub,
            ));
        }
        self.finished_details
            .iter()
            .rev()
            .find(|(id, _)| id == item_id)
            .map(|(_, detail)| {
                build_live_detail(
                    detail.started_ms,
                    detail.last_ms,
                    detail.model.as_deref(),
                    detail.result.as_deref(),
                    &detail.steps,
                    detail.truncated,
                    scrub,
                )
            })
    }
}

mod events;
mod idle;
mod images;
mod rewind;
#[cfg(test)]
mod tests;
