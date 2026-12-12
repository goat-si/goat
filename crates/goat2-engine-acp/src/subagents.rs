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

use std::collections::HashMap;

use goat2_contracts::{
    ItemId, NativeItemRef, NativeRefStrength, SubagentActivity, SubagentOrigin, SubagentStep,
    SubagentStepKind, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
    limits::{
        SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_STEP_TEXT_MAX_UTF16, TOOL_OUTPUT_TRUNCATED_MARKER,
    },
};
use goat2_engine_api::EngineEvent;
use serde_json::{Map, Value, json};

use crate::flavor::{AcpFlavor, SubagentSessionEvent, SubagentUpdate};
use crate::items::{
    ToolState, TurnProjector, content_text, now_ms, rfc3339_ms, unfinished_stop_message,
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
            .filter_map(|t| sanitize_live_name(&scrub(t), 200))
            .collect();
        let at = serde_json::from_value(Value::String(rfc3339_ms(step.at_ms))).ok();
        let kept = SubagentStep {
            kind: step.kind.clone(),
            at,
            model: step
                .model
                .as_deref()
                .and_then(|m| sanitize_live_name(m, 200)),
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
        model: model.and_then(|m| sanitize_live_name(m, 200)),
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
    /// Finished subagents' item ids and child sessions, newest last (G25 2C): the child's
    /// transcript stays readable after the subagent itself is dropped. At most
    /// [MAX_FINISHED_CHILDREN].
    finished_children: std::collections::VecDeque<(String, String)>,
    /// Finished subagents' bounded live step snapshots for drivers without a disk transcript.
    finished_details: std::collections::VecDeque<(String, FinishedSubagentDetail)>,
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
    pub step_offset: u64,
    /// The child's record says its parent stopped it ([crate::flavor::ChildIdle::stopped]).
    pub stopped: bool,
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

impl SubagentTracker {
    pub fn configure(&mut self, thread_id: ThreadId, driver: &str, provider_instance_id: &str) {
        self.thread_id = Some(thread_id);
        self.driver = driver.to_owned();
        self.provider_instance_id = provider_instance_id.to_owned();
    }

    pub fn set_session(&mut self, session_id: &str) {
        self.session_id = session_id.to_owned();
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
                self.apply(flavor, subagent, turn, out);
            }
            return ToolRoute::Handled;
        };
        // v1 :2519-2526: a subagent tool without its input yet is not projected.
        if native_children && flavor.is_provisional_subagent_tool(&normalized) {
            self.held_tools.insert(id, merged);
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
            self.apply(flavor, subagent, turn, out);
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

    /// v1 `emitSubagent` (:1790-2070).
    pub fn apply(
        &mut self,
        flavor: &dyn AcpFlavor,
        update: SubagentUpdate,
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
                });
                self.subagents.len() - 1
            }
        };
        let subagent = &mut self.subagents[index];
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
        if let Some(model) = update
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            subagent.model = Some(model.to_owned());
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
            let (state, _) = self.bind(index, child, flavor);
            stashed = state.map(|state| (child.clone(), state));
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

    fn upsert_live_step(subagent: &mut Subagent, step: LiveStep) {
        subagent.last_ms = subagent.last_ms.max(step.at_ms);
        subagent.activity += 1;
        if let Some(key) = step.key.as_deref()
            && let Some(existing) = subagent
                .live_steps
                .iter_mut()
                .rev()
                .find(|s| s.key.as_deref() == Some(key))
        {
            *existing = step;
            return;
        }
        if subagent.live_steps.len() >= MAX_LIVE_STEPS {
            subagent.live_steps.remove(0);
            subagent.live_truncated = true;
        }
        subagent.live_steps.push(step);
    }

    /// Bind a child session; replays what it sent before (v1 :1957-1991). Returns any stashed
    /// child state and whether replayed frames updated visible progress.
    fn bind(
        &mut self,
        index: usize,
        child: &str,
        flavor: &dyn AcpFlavor,
    ) -> (Option<(TurnItemStatus, Option<String>)>, bool) {
        self.subagents[index].child_session_id = Some(child.to_owned());
        let mut had_progress = false;
        for update in self.pending_child.remove(child).unwrap_or_default() {
            match update.get("sessionUpdate").and_then(Value::as_str) {
                Some("agent_message_chunk" | "agent_message")
                    if self.child_message(index, &update).is_some() =>
                {
                    had_progress = true;
                }
                Some("tool_call" | "tool_call_update") => {
                    if let Some(label) = self.record_child_tool(index, flavor, &update) {
                        self.subagents[index].live_progress = nonempty(&label);
                        had_progress = true;
                    }
                }
                _ => {}
            }
        }
        (self.child_states.remove(child), had_progress)
    }

    fn record_child_tool(
        &mut self,
        index: usize,
        flavor: &dyn AcpFlavor,
        update: &Value,
    ) -> Option<String> {
        let id = text_field(update, "toolCallId")?;
        let caller = self.session_id.clone();
        let subagent = &mut self.subagents[index];
        let is_new = !subagent.child_tools.contains_key(&id);
        let prev_label = subagent.child_tools.get(&id).map(child_tool_label);
        let tool = subagent
            .child_tools
            .entry(id.clone())
            .or_insert_with(|| ToolState {
                tool_call_id: id,
                started_ms: now_ms(),
                ..ToolState::default()
            });
        tool.merge(update);
        let normalized = flavor.normalize_tool_call(tool.clone());
        if let Some(report) = flavor.subagent_report(&normalized, &caller) {
            subagent.report = Some(report);
        }
        let label = child_tool_label(&normalized);
        let failed = matches!(normalized.status.as_deref(), Some("failed" | "error"));
        let at_ms = now_ms();
        Self::upsert_live_step(
            subagent,
            LiveStep {
                key: Some(format!("tool:{}", normalized.tool_call_id)),
                kind: SubagentStepKind::ToolOutput,
                at_ms,
                model: None,
                text: None,
                tools: vec![label.clone()],
                error: failed,
            },
        );
        if is_new
            || (prev_label.as_deref() != Some(label.as_str())
                && prev_label
                    .as_deref()
                    .is_some_and(is_generic_child_tool_label))
        {
            Some(label)
        } else {
            None
        }
    }

    fn emit_live(&mut self, index: usize, turn: &Option<TurnRef<'_>>, out: &mut Vec<EngineEvent>) {
        let Some(active) = turn.as_ref() else {
            return;
        };
        let subagent = &self.subagents[index];
        if is_terminal(subagent.status.clone()) || active.turn_id != subagent.owner_turn_id {
            return;
        }
        let progress = subagent
            .live_progress
            .clone()
            .or_else(|| nonempty(&subagent.assistant_text));
        let snapshot = LiveSubagentSnapshot {
            subagent_id: subagent.native_task_id.clone(),
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            prompt: subagent.prompt.clone(),
            progress,
            model: subagent.model.clone(),
        };
        if subagent.last_live.as_ref() == Some(&snapshot) {
            return;
        }
        let item = self.item(subagent, false);
        out.push(EngineEvent::ItemStarted {
            turn_id: subagent.owner_turn_id.clone(),
            item: Box::new(item),
        });
        self.subagents[index].last_live = Some(snapshot);
    }

    fn publish(&mut self, index: usize, turn: &Option<TurnRef<'_>>, out: &mut Vec<EngineEvent>) {
        let active = turn.as_ref().map(|t| t.turn_id.to_owned());
        let subagent = &self.subagents[index];
        let progress =
            nonempty(&subagent.assistant_text).or_else(|| subagent.live_progress.clone());
        out.push(EngineEvent::SubagentUpdate {
            turn_id: active.filter(|t| *t == subagent.owner_turn_id),
            subagent_id: subagent.native_task_id.clone(),
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            progress,
        });
        if is_terminal(subagent.status.clone()) {
            if subagent.written != Some(subagent.status.clone()) && !subagent.quiet {
                let item = self.item(subagent, true);
                out.push(EngineEvent::ItemCompleted {
                    turn_id: subagent.owner_turn_id.clone(),
                    item: Box::new(item),
                    locator: None,
                });
                self.subagents[index].written = Some(self.subagents[index].status.clone());
            }
        } else {
            self.emit_live(index, turn, out);
        }
    }

    fn progress(
        &mut self,
        index: usize,
        progress: String,
        turn: &Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        self.subagents[index].live_progress = nonempty(&progress);
        let subagent = &self.subagents[index];
        let active = turn.as_ref().map(|t| t.turn_id.to_owned());
        out.push(EngineEvent::SubagentUpdate {
            turn_id: active.filter(|t| *t == subagent.owner_turn_id),
            subagent_id: subagent.native_task_id.clone(),
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            progress: Some(progress),
        });
        self.emit_live(index, turn, out);
    }

    fn item(&self, subagent: &Subagent, completed: bool) -> TurnItem {
        let now = now_ms();
        let progress = if completed {
            nonempty(&subagent.assistant_text)
                .or_else(|| subagent.live_progress.clone())
                .filter(|text| subagent.result.as_deref() != Some(text.as_str()))
        } else {
            subagent
                .live_progress
                .clone()
                .or_else(|| nonempty(&subagent.assistant_text))
        };
        TurnItem {
            id: ItemId::new(Self::item_id_of(subagent)),
            thread_id: self.thread_id.clone().unwrap_or_else(|| ThreadId::new("")),
            run_id: None,
            provider_thread_id: Some(self.session_id.clone()),
            provider_turn_id: Some(subagent.owner_turn_id.clone()),
            native_item_ref: Some(NativeItemRef {
                driver: self.driver.clone(),
                native_id: Some(subagent.native_task_id.clone()),
                strength: NativeRefStrength::Strong,
                fingerprint: None,
                ordinal: None,
            }),
            parent_item_id: None,
            ordinal: subagent.ordinal,
            status: subagent.status.clone(),
            title: subagent.title.clone(),
            started_at: Some(rfc3339_ms(subagent.started_ms)),
            completed_at: completed.then(|| rfc3339_ms(now)),
            updated_at: rfc3339_ms(now),
            body: TurnItemBody::Subagent {
                subagent_id: subagent.native_task_id.clone(),
                origin: SubagentOrigin::ProviderNative,
                driver: self.driver.clone(),
                provider_instance_id: self.provider_instance_id.clone(),
                child_thread_id: None,
                // G25 2C (C5-40): the agent's own child session and the child's model, when they
                // fit the contract's one-line bounds; a finished run's length.
                child_session_id: subagent
                    .child_session_id
                    .clone()
                    .filter(|id| contract_name(id, 256)),
                model: subagent.model.clone().filter(|m| contract_name(m, 200)),
                duration_ms: completed
                    .then(|| u64::try_from(now - subagent.started_ms).ok())
                    .flatten(),
                prompt: subagent.prompt.clone(),
                progress,
                result: subagent.result.clone(),
            },
        }
    }

    /// The child's reply text (v1 `projectSubagentNotification` :1646-1669). Returns the new text.
    fn child_message(&mut self, index: usize, update: &Value) -> Option<String> {
        let subagent = &mut self.subagents[index];
        let key = text_field(update, "messageId").unwrap_or_else(|| "result".into());
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_message_chunk") => {
                let text = content_text(update.get("content"))?;
                let message = subagent.messages.entry(key.clone()).or_default();
                message.push_str(&text);
                subagent.assistant_text = message.clone();
            }
            Some("agent_message") => {
                let blocks = update.get("content")?.as_array()?;
                let text = blocks
                    .iter()
                    .filter_map(|block| content_text(Some(block)))
                    .collect::<Vec<_>>()
                    .join("\n");
                subagent.messages.insert(key.clone(), text.clone());
                subagent.assistant_text = text;
            }
            _ => return None,
        }
        subagent.live_progress = nonempty(&subagent.assistant_text);
        let trimmed = subagent.assistant_text.trim();
        if !trimmed.is_empty() {
            let (bounded, cut) = cut_live_step_text(trimmed);
            subagent.live_truncated |= cut;
            let model = subagent.model.clone();
            Self::upsert_live_step(
                subagent,
                LiveStep {
                    key: Some(format!("msg:{key}")),
                    kind: SubagentStepKind::Model,
                    at_ms: now_ms(),
                    model,
                    text: Some(bounded),
                    tools: Vec::new(),
                    error: false,
                },
            );
        }
        Some(subagent.assistant_text.clone())
    }

    /// An update on a session other than the root (v1 :3817-3879, :2335-2404).
    pub fn child_update(
        &mut self,
        flavor: &dyn AcpFlavor,
        native_children: bool,
        session: &str,
        update: &Value,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let index = self.by_child(session);
        let extraction = !flavor.follows_agent_work_state() || native_children;
        if native_children && kind == "state_update" {
            // v1 :2377-2392.
            let idle = update.get("state").and_then(Value::as_str) == Some("idle");
            let stop = update
                .get("stopReason")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let unfinished = if idle {
                unfinished_stop_message(stop)
            } else {
                None
            };
            let status = if !idle {
                TurnItemStatus::Running
            } else if stop == "error" || unfinished.is_some() {
                TurnItemStatus::Failed
            } else if stop == "cancelled" {
                TurnItemStatus::Cancelled
            } else {
                TurnItemStatus::Completed
            };
            let result = idle
                .then(|| {
                    update
                        .get("error")
                        .and_then(|e| text_field(e, "message"))
                        .or_else(|| unfinished.map(str::to_owned))
                })
                .flatten();
            self.child_state(flavor, session, status, result, turn, out);
            return;
        }
        match kind {
            "tool_call" | "tool_call_update" => {
                let Some(index) = index else {
                    if turn.is_some()
                        && (self.pending_child.contains_key(session)
                            || self.pending_child.len() < MAX_PENDING_CHILDREN)
                    {
                        let buffered = self.pending_child.entry(session.to_owned()).or_default();
                        if buffered.len() < MAX_PENDING_PER_CHILD {
                            buffered.push(update.clone());
                        }
                    }
                    return;
                };
                let Some(id) = text_field(update, "toolCallId") else {
                    return;
                };
                let subagent = &mut self.subagents[index];
                let is_new = !subagent.child_tools.contains_key(&id);
                let prev_label = subagent.child_tools.get(&id).map(child_tool_label);
                let tool = subagent
                    .child_tools
                    .entry(id.clone())
                    .or_insert_with(|| ToolState {
                        tool_call_id: id.clone(),
                        started_ms: now_ms(),
                        ..ToolState::default()
                    });
                tool.merge(update);
                let normalized = flavor.normalize_tool_call(tool.clone());
                let native = subagent.native_task_id.clone();
                if let Some(report) = flavor.subagent_report(&normalized, &self.session_id) {
                    subagent.report = Some(report);
                }
                if !normalized.is_screen
                    && !normalized.is_unresolved_goat_call
                    && !normalized.is_code_run
                    && extraction
                    && let Some(report) = flavor.extract_subagent(&normalized)
                {
                    // v1 :3834-3841: the child's own report of the same task.
                    if report.native_task_id == native
                        || report.child_session_id.as_deref() == Some(session)
                    {
                        self.apply(flavor, report, turn, out);
                    }
                    return;
                }
                let label = child_tool_label(&normalized);
                let failed = matches!(normalized.status.as_deref(), Some("failed" | "error"));
                Self::upsert_live_step(
                    subagent,
                    LiveStep {
                        key: Some(format!("tool:{}", normalized.tool_call_id)),
                        kind: SubagentStepKind::ToolOutput,
                        at_ms: now_ms(),
                        model: None,
                        text: None,
                        tools: vec![label.clone()],
                        error: failed,
                    },
                );
                self.note_woken(
                    flavor,
                    &flavor.subagent_message_recipients(&normalized),
                    turn,
                    out,
                );
                let upgraded = prev_label.as_deref() != Some(label.as_str())
                    && prev_label
                        .as_deref()
                        .is_some_and(is_generic_child_tool_label);
                if turn.is_some() && (is_new || upgraded) {
                    self.progress(index, label, turn, out);
                }
            }
            "agent_message_chunk" | "agent_message" => {
                let displayable = match kind {
                    "agent_message_chunk" => content_text(update.get("content")).is_some(),
                    _ => update.get("content").is_some_and(|c| !c.is_null()),
                };
                if !displayable {
                    return;
                }
                // v1 `projectNativeChildFrame` (adapter.ts:2298-2333): after its turn, a child
                // still projects into the subagent its completed turn left running (carryover),
                // so its later end carries the reply (final review finding 8). Children of an
                // interrupted turn the agent kept running (quiet) and unclaimed children are not
                // followed outside a turn.
                if turn.is_none()
                    && !index.is_some_and(|i| {
                        let subagent = &self.subagents[i];
                        !is_terminal(subagent.status.clone()) && !subagent.quiet
                    })
                {
                    return;
                }
                match index {
                    Some(index) => {
                        if let Some(text) = self.child_message(index, update) {
                            self.progress(index, text, turn, out);
                        }
                    }
                    None => {
                        if !self.pending_child.contains_key(session)
                            && self.pending_child.len() >= MAX_PENDING_CHILDREN
                        {
                            return;
                        }
                        let buffered = self.pending_child.entry(session.to_owned()).or_default();
                        if buffered.len() < MAX_PENDING_PER_CHILD {
                            buffered.push(update.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// A child's state (v1 `setNativeChildState` + `publishNativeChildStatus`).
    fn child_state(
        &mut self,
        flavor: &dyn AcpFlavor,
        child: &str,
        status: TurnItemStatus,
        result: Option<String>,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(index) = self.by_child(child) else {
            if self.child_states.len() < MAX_PENDING_CHILDREN
                || self.child_states.contains_key(child)
            {
                self.child_states.insert(child.to_owned(), (status, result));
            }
            return;
        };
        if status == TurnItemStatus::Running {
            return;
        }
        let subagent = &self.subagents[index];
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent.model.clone(),
            status,
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// v1 `extractSubagentSessionEvent` results (`followNativeChild` :2342-2369).
    pub fn session_event(
        &mut self,
        flavor: &dyn AcpFlavor,
        event: SubagentSessionEvent,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        match event {
            SubagentSessionEvent::State {
                child_session_id,
                status,
                result,
                ..
            } => self.child_state(flavor, &child_session_id, status, result, turn, out),
            SubagentSessionEvent::Metadata {
                child_session_id,
                status,
                title,
                result,
                ..
            } => {
                if let Some(new_title) = title
                    && let Some(index) = self.by_child(&child_session_id)
                    && self.subagents[index].title.as_deref() != Some(new_title.as_str())
                {
                    self.subagents[index].title = Some(new_title);
                    if status.is_none() {
                        self.emit_live(index, turn, out);
                    }
                }
                if let Some(status) = status {
                    self.child_state(flavor, &child_session_id, status, result, turn, out);
                }
            }
            SubagentSessionEvent::Delegation {
                child_session_id,
                delegation_id,
                ..
            } => {
                let owner = self
                    .subagents
                    .iter()
                    .position(|s| s.native_task_id == delegation_id);
                match owner {
                    Some(index) if self.subagents[index].child_session_id.is_none() => {
                        let (state, had_progress) = self.bind(index, &child_session_id, flavor);
                        if had_progress {
                            self.emit_live(index, turn, out);
                        }
                        if let Some((status, result)) = state {
                            self.child_state(flavor, &child_session_id, status, result, turn, out);
                        }
                    }
                    Some(_) => {}
                    None => {
                        if self.delegations.len() < MAX_PENDING_CHILDREN {
                            self.delegations.insert(delegation_id, child_session_id);
                        }
                    }
                }
            }
        }
    }

    /// An extension said the child session ended (v1 `finishSubagentFromNotice` :4675-4725).
    pub fn finish(
        &mut self,
        flavor: &dyn AcpFlavor,
        child: &str,
        status: TurnItemStatus,
        result: Option<String>,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(index) = self.by_child(child).or_else(|| {
            self.subagents
                .iter()
                .position(|s| s.native_task_id == child)
        }) else {
            return;
        };
        let subagent = &self.subagents[index];
        if !blocks_settlement(subagent.status.clone()) {
            return;
        }
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent.model.clone(),
            status,
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// v1 `extractSubagentEndNotice` (adapter.ts:3775-3797, 4088-4111): a subagent end the agent
    /// announced in injected user text (xAI `Background subagent <id> ... completed`).
    pub fn injected_user_text(
        &mut self,
        flavor: &dyn AcpFlavor,
        text: &str,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        if let Some(notice) = flavor.subagent_end_notice(text) {
            self.finish(
                flavor,
                &notice.child_session_id,
                notice.status,
                None,
                turn,
                out,
            );
        }
    }

    /// v1 `hasAcpDeferredBackgroundWork` (deferredBackground.ts:13-43): a subagent the turn
    /// started still runs.
    pub fn blocks_turn(&self, turn_id: &str) -> bool {
        self.subagents
            .iter()
            .any(|s| s.owner_turn_id == turn_id && blocks_settlement(s.status.clone()))
    }

    /// A message to a child (agy `send_message` from the parent or a peer) wakes it. Its quiet
    /// window starts again, its earlier report no longer stands for what it does next, and an idle
    /// answer counts only from a record line written after the message (review round 2: agy may
    /// take longer than the quiet window to start the new work, and the record's old `DONE` must
    /// not complete a child that is working again).
    ///
    /// A child the idle watch already completed in its still-running turn reopens, as a Codex
    /// child turn reopens its subagent (v1 `reopen`): running again with its old result cleared,
    /// so its card does not say Completed while it works (final review P1).
    fn note_woken(
        &mut self,
        flavor: &dyn AcpFlavor,
        recipients: &[String],
        turn: &Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        if recipients.is_empty() {
            return;
        }
        let now = now_ms();
        let active = turn.as_ref().map(|t| t.turn_id);
        let mut reopened = Vec::new();
        for (index, subagent) in self.subagents.iter_mut().enumerate() {
            let Some(child) = subagent.child_session_id.as_deref() else {
                continue;
            };
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(child)) {
                continue;
            }
            subagent.last_ms = subagent.last_ms.max(now);
            subagent.activity += 1;
            subagent.report = None;
            subagent.idle_floor = Some(flavor.subagent_child_record_len(child).unwrap_or(u64::MAX));
            if subagent.status == TurnItemStatus::Completed
                && !subagent.quiet
                && active == Some(subagent.owner_turn_id.as_str())
            {
                subagent.status = TurnItemStatus::Running;
                subagent.written = None;
                subagent.result = None;
                subagent.messages.clear();
                subagent.assistant_text.clear();
                subagent.live_progress = None;
                subagent.last_live = None;
                reopened.push(index);
            }
        }
        for index in reopened {
            self.publish(index, turn, out);
        }
    }

    /// The child sessions an idle watch ([crate::flavor::SubagentIdleWatch]) checks now: running
    /// subagents of `turn_id` with a known child session whose own wire activity was quiet for
    /// `quiet_ms`, each with its activity count for [Self::child_idle]. None when the turn has
    /// no running subagent with a known child (the watch ends).
    pub fn idle_watch_due(
        &self,
        turn_id: &str,
        now_ms: i64,
        quiet_ms: i64,
    ) -> Option<Vec<(String, u64)>> {
        let mut watched = false;
        let due = self
            .subagents
            .iter()
            .filter(|s| {
                s.owner_turn_id == turn_id && !s.quiet && blocks_settlement(s.status.clone())
            })
            .filter_map(|s| {
                let child = s.child_session_id.as_ref()?;
                watched = true;
                (now_ms.saturating_sub(s.last_ms) >= quiet_ms).then(|| (child.clone(), s.activity))
            })
            .collect();
        watched.then_some(due)
    }

    /// The child's own record shows it idle (agy 1.5 leaves a finished subagent alive and idle and
    /// never says so on the wire): its running subagent completes, with the child's report to its
    /// caller as the result, else the record's last answer. `scrub` takes the session's own
    /// secrets out of the report (the record's answer comes scrubbed).
    ///
    /// The record was read off the lock ([IdleRead]); a read taken before the child's latest
    /// activity, or for another turn, no longer counts (review P1).
    ///
    /// A child whose record says its parent stopped it ends as stopped (`Cancelled`), with its
    /// report to its caller if it sent one: it never wakes again, so a read taken before its
    /// latest activity still holds, and its own transcript (which may end in a line cut off by
    /// the stop) gives no answer and no error.
    pub fn child_idle(
        &mut self,
        flavor: &dyn AcpFlavor,
        read: IdleRead<'_>,
        scrub: &dyn Fn(&str) -> String,
        turn: &mut Option<TurnRef<'_>>,
        out: &mut Vec<EngineEvent>,
    ) {
        let IdleRead {
            turn_id,
            child,
            seen_activity,
            final_response,
            step_offset,
            stopped,
        } = read;
        let Some(index) = self.by_child(child) else {
            return;
        };
        let subagent = &self.subagents[index];
        if subagent.quiet
            || !blocks_settlement(subagent.status.clone())
            || subagent.owner_turn_id != turn_id
            || (!stopped
                && (subagent.activity != seen_activity
                    || subagent.idle_floor.is_some_and(|floor| step_offset < floor)))
        {
            return;
        }
        // Redacted whole, then cut: a secret across the cut would keep its prefix (final review P1).
        let result = subagent
            .report
            .as_deref()
            .map(|report| {
                cut_text(
                    &scrub(&goat2_secret_redaction::redact_text(report)),
                    REPORT_MAX_UTF16,
                )
                .0
            })
            .or(final_response);
        let update = SubagentUpdate {
            native_task_id: subagent.native_task_id.clone(),
            child_session_id: Some(child.to_owned()),
            prompt: subagent.prompt.clone(),
            title: subagent.title.clone(),
            model: subagent.model.clone(),
            status: if stopped {
                TurnItemStatus::Cancelled
            } else {
                TurnItemStatus::Completed
            },
            result,
        };
        self.apply(flavor, update, turn, out);
    }

    /// The child sessions of `turn_id`'s running subagents, whose records a look measures
    /// ([Self::note_child_record_lengths]).
    pub fn running_children(&self, turn_id: &str) -> Vec<String> {
        self.subagents
            .iter()
            .filter(|s| {
                s.owner_turn_id == turn_id && !s.quiet && blocks_settlement(s.status.clone())
            })
            .filter_map(|s| s.child_session_id.clone())
            .collect()
    }

    /// Record lengths measured off the lock ([AcpFlavor::subagent_child_record_len]) for
    /// `turn_id`'s children: true when the record of a child still running in that turn grew
    /// since its previous measure, so it works even where the wire shows nothing. The first
    /// measure of a child only sets its baseline; a length that could not be told, or one for a
    /// child that finished or belongs to another turn by now, is ignored.
    pub fn note_child_record_lengths(
        &mut self,
        turn_id: &str,
        lengths: &[(String, Option<u64>)],
    ) -> bool {
        let mut grew = false;
        for (child, len) in lengths {
            let Some(len) = *len else {
                continue;
            };
            let Some(subagent) = self.subagents.iter_mut().find(|s| {
                s.child_session_id.as_deref() == Some(child.as_str())
                    && s.owner_turn_id == turn_id
                    && !s.quiet
                    && blocks_settlement(s.status.clone())
            }) else {
                continue;
            };
            grew |= subagent.record_len_seen.is_some_and(|seen| len > seen);
            subagent.record_len_seen = Some(len);
        }
        grew
    }

    /// True while any tracked subagent (including carried-over background subagents after their
    /// parent turn settled) is still non-terminal.
    pub fn has_running(&self) -> bool {
        self.subagents
            .iter()
            .any(|s| !is_terminal(s.status.clone()))
    }

    /// Before the turn's projector finishes: held tools that never became subagents are tools.
    /// The turn's launch ids end with it (v1 `suppressNormalTool` is per turn).
    pub fn release_held_tools(&mut self, projector: &mut TurnProjector) {
        let held = std::mem::take(&mut self.held_tools);
        let launches = std::mem::take(&mut self.launch_tools);
        for (id, tool) in held {
            if !launches.contains(&id) && projector.tool(&id).is_none() {
                projector.observe_tool_call(&tool_json(&tool));
            }
        }
    }

    /// The turn ended. An interrupted or failed turn interrupts its running subagents
    /// (v1 `terminalizeCarryoverSubagents` :4833-4851); after a completed turn they carry over.
    /// `kept_running`: the turn was interrupted after its prompt answered and the agent was left
    /// running (v1 `preserveRuntimeOnSettledInterrupt`, :7874-7900, 6544-6556): its subagents are
    /// written as interrupted with the turn but keep running, and their later ends only update
    /// their status.
    pub fn turn_settled(
        &mut self,
        flavor: &dyn AcpFlavor,
        turn_id: &str,
        completed: bool,
        kept_running: bool,
        out: &mut Vec<EngineEvent>,
    ) {
        if completed {
            // v1 `subagentsIdleOnTurnCompletion` (`AntigravityAdapterV2.ts:257`,
            // `adapter.ts:6394-6407`): flavors whose subagents do not emit explicit completion
            // frames settle remaining running subagents to `Completed` when their turn finishes
            // so host, thread-store, and web UI all observe a terminal status and prune state.
            if flavor.subagents_complete_on_turn_completion() {
                for index in 0..self.subagents.len() {
                    if self.subagents[index].owner_turn_id == turn_id
                        && !is_terminal(self.subagents[index].status.clone())
                    {
                        self.subagents[index].status = TurnItemStatus::Completed;
                        self.publish(index, &None, out);
                    }
                }
            }
            self.prune();
            if self.subagents.is_empty() || flavor.subagents_complete_on_turn_completion() {
                self.pending_child.clear();
            }
            return;
        }
        if kept_running {
            for index in 0..self.subagents.len() {
                let subagent = &self.subagents[index];
                if subagent.owner_turn_id != turn_id || is_terminal(subagent.status.clone()) {
                    continue;
                }
                let mut item = self.item(subagent, true);
                item.status = TurnItemStatus::Interrupted;
                out.push(EngineEvent::ItemCompleted {
                    turn_id: turn_id.to_owned(),
                    item: Box::new(item),
                    locator: None,
                });
                self.subagents[index].written = Some(TurnItemStatus::Interrupted);
                self.subagents[index].quiet = true;
            }
            self.prune();
            if self.subagents.is_empty() {
                self.pending_child.clear();
            }
            return;
        }
        self.interrupt_where(|s| s.owner_turn_id == turn_id, out);
        self.prune();
        if self.subagents.is_empty() {
            self.pending_child.clear();
        }
    }

    /// The agent process ended: every subagent still running is interrupted.
    pub fn exited(&mut self, out: &mut Vec<EngineEvent>) {
        self.interrupt_all(out);
    }

    /// Interrupt every non-terminal subagent (including carryover subagents from earlier turns)
    /// and clear all pending child/delegation/held-tool buffers (T3Code #49409).
    pub fn interrupt_all(&mut self, out: &mut Vec<EngineEvent>) {
        self.interrupt_where(|_| true, out);
        self.prune();
        self.pending_child.clear();
        self.child_states.clear();
        self.delegations.clear();
        self.held_tools.clear();
        self.launch_tools.clear();
    }

    fn interrupt_where(&mut self, matches: impl Fn(&Subagent) -> bool, out: &mut Vec<EngineEvent>) {
        for index in 0..self.subagents.len() {
            if matches(&self.subagents[index]) && !is_terminal(self.subagents[index].status.clone())
            {
                self.subagents[index].status = TurnItemStatus::Interrupted;
                self.publish(index, &None, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flavor::LaunchCommand;
    use crate::registry::RegistryAgentFlavor;

    fn tracker() -> SubagentTracker {
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("thread-1"), "acpRegistry", "registry");
        tracker.set_session("root");
        tracker
    }

    fn flavor(agent: &str) -> RegistryAgentFlavor {
        RegistryAgentFlavor::new(
            agent,
            LaunchCommand::new("agent", Vec::<String>::new()),
            false,
        )
    }

    fn projector() -> TurnProjector {
        TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "root",
            "turn-1",
            0,
        )
    }

    fn subagent_items(out: &[EngineEvent]) -> Vec<(String, TurnItem)> {
        out.iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { turn_id, item, .. }
                    if matches!(item.body, TurnItemBody::Subagent { .. }) =>
                {
                    Some((turn_id.clone(), (**item).clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn result_of(item: &TurnItem) -> Option<String> {
        match &item.body {
            TurnItemBody::Subagent { result, .. } => result.clone(),
            _ => None,
        }
    }

    /// v1 claudeAcp.ts + adapter.ts:2335-2404, 2519-2526 (negotiated ACP v2).
    #[test]
    fn claude_v2_child_sessions_drive_the_subagent() {
        let flavor = flavor("claude-acp");
        let mut tracker = tracker();
        let mut projector = projector();
        let mut out = Vec::new();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let pending = json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "status": "pending"});
        assert_eq!(
            tracker.root_tool(&flavor, true, &pending, &mut turn, &mut out),
            ToolRoute::Handled
        );
        assert!(out.is_empty(), "a provisional Agent call is held");
        let input = json!({"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "in_progress", "rawInput": {"prompt": "find bugs", "description": "Bug hunt"}});
        assert_eq!(
            tracker.root_tool(&flavor, true, &input, &mut turn, &mut out),
            ToolRoute::Handled
        );
        assert!(
            matches!(
                &out[..],
                [
                    EngineEvent::SubagentUpdate {
                        subagent_id,
                        status: TurnItemStatus::Running,
                        turn_id: Some(t),
                        ..
                    },
                    EngineEvent::ItemStarted { turn_id, item }
                ] if subagent_id == "toolu_1"
                    && t == "turn-1"
                    && turn_id == "turn-1"
                    && item.status == TurnItemStatus::Running
                    && item.completed_at.is_none()
                    && matches!(&item.body, TurnItemBody::Subagent { subagent_id, .. } if subagent_id == "toolu_1")
            ),
            "{out:?}"
        );
        // The child replies before its delegation names it: buffered, then replayed on binding.
        let reply = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "found 2 bugs"}});
        tracker.child_update(&flavor, true, "child-s", &reply, &mut turn, &mut out);
        let delegation = json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "root", "content": [{"type": "text", "text": "find bugs"}]}});
        let event = flavor.extract_subagent_session_event(&delegation).unwrap();
        tracker.session_event(&flavor, event, &mut turn, &mut out);
        let idle = json!({"sessionId": "root", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}});
        let event = flavor.extract_subagent_session_event(&idle).unwrap();
        tracker.session_event(&flavor, event, &mut turn, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, "turn-1");
        assert_eq!(written[0].1.status, TurnItemStatus::Completed);
        assert_eq!(result_of(&written[0].1).as_deref(), Some("found 2 bugs"));
        // G25 2C: the item carries the agent's child session and the run's length, and the
        // session can name the child for a transcript read (child id never taken from the item).
        assert!(
            matches!(&written[0].1.body, TurnItemBody::Subagent { child_session_id: Some(child), duration_ms: Some(_), .. } if child == "child-s"),
            "{:?}",
            written[0].1.body
        );
        assert_eq!(
            tracker
                .child_session_of_item(written[0].1.id.as_str())
                .as_deref(),
            Some("child-s")
        );
        // The tool's own completion repeats the same status: nothing new is written.
        let done = json!({"sessionUpdate": "tool_call_update", "toolCallId": "toolu_1", "status": "completed"});
        assert_eq!(
            tracker.root_tool(&flavor, true, &done, &mut turn, &mut out),
            ToolRoute::Handled
        );
        assert_eq!(subagent_items(&out).len(), 1);
        // Pruned once written: the finished child stays nameable for its transcript.
        assert_eq!(
            tracker
                .child_session_of_item("turn-1:subagent:toolu_1")
                .as_deref(),
            Some("child-s")
        );

        // On ACP v1 the same call is an ordinary tool (v1 adapter.ts:465-468).
        let mut v1 = SubagentTracker::default();
        let mut v1_projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "root",
            "turn-1",
            0,
        );
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut v1_projector,
        });
        assert!(matches!(
            v1.root_tool(&flavor, false, &input, &mut turn, &mut out),
            ToolRoute::Project(_)
        ));
    }

    /// v1 adapter.ts:3741-3775, 4675-4725, 4833-4851.
    #[test]
    fn background_subagents_outlive_a_completed_turn_only() {
        let flavor = flavor("github-copilot-cli");
        let launch = |id: &str| {
            json!({"sessionUpdate": "tool_call", "toolCallId": id, "status": "completed",
            "rawInput": {"agent_type": "explore", "prompt": "map", "mode": "background"}})
        };
        let mut tracker = tracker();
        let mut out = Vec::new();
        let mut projector = projector();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            tracker.root_tool(&flavor, false, &launch("task-1"), &mut turn, &mut out);
        }
        out.clear();
        tracker.release_held_tools(&mut projector);
        assert!(
            projector.tool("task-1").is_none(),
            "the launch never becomes a tool"
        );
        tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
        assert!(
            out.is_empty(),
            "a completed turn leaves background agents running"
        );
        tracker.finish(
            &flavor,
            "copilot-task:task-1",
            TurnItemStatus::Completed,
            Some("mapped".into()),
            &mut None,
            &mut out,
        );
        assert!(matches!(
            &out[0],
            EngineEvent::SubagentUpdate {
                turn_id: None,
                status: TurnItemStatus::Completed,
                ..
            }
        ));
        let written = subagent_items(&out);
        assert_eq!(
            written[0].0, "turn-1",
            "written into the turn that started it"
        );
        assert_eq!(result_of(&written[0].1).as_deref(), Some("mapped"));
        // A second finish of a finished subagent changes nothing.
        out.clear();
        tracker.finish(
            &flavor,
            "copilot-task:task-1",
            TurnItemStatus::Failed,
            None,
            &mut None,
            &mut out,
        );
        assert!(out.is_empty());

        // An interrupted turn interrupts its running subagents; the process end interrupts the rest.
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "root",
            "turn-2",
            5,
        );
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-2",
                projector: &mut projector,
            });
            tracker.root_tool(&flavor, false, &launch("task-2"), &mut turn, &mut out);
        }
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "root",
            "turn-3",
            9,
        );
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-3",
                projector: &mut projector,
            });
            tracker.root_tool(&flavor, false, &launch("task-3"), &mut turn, &mut out);
        }
        out.clear();
        tracker.turn_settled(&flavor, "turn-2", false, false, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(
            (written[0].0.as_str(), written[0].1.status.clone()),
            ("turn-2", TurnItemStatus::Interrupted)
        );
        out.clear();
        tracker.exited(&mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(
            (written[0].0.as_str(), written[0].1.status.clone()),
            ("turn-3", TurnItemStatus::Interrupted)
        );
    }

    /// v1 adapter.ts:6544-6556, 4640-4670, 7874-7900 (Grok `preserveRuntimeOnSettledInterrupt`): a
    /// turn interrupted while the agent keeps running writes its subagents as interrupted, and their
    /// later end only updates their status.
    #[test]
    fn subagents_of_a_kept_running_turn_end_quietly() {
        let flavor = crate::agents::grok::Grok::default();
        let mut tracker = tracker();
        let mut projector = projector();
        let mut out = Vec::new();
        let child = "11111111-2222-3333-4444-555555555555";
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let spawn = json!({"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Task",
                "status": "completed", "rawInput": {"prompt": "Count the files", "description": "File counter"},
                "rawOutput": {"text": format!("Subagent started in background.\nsubagent_id: {child}")}});
            assert_eq!(
                tracker.root_tool(&flavor, false, &spawn, &mut turn, &mut out),
                ToolRoute::Handled
            );
        }
        assert!(tracker.blocks_turn("turn-1"));
        out.clear();
        tracker.turn_settled(&flavor, "turn-1", false, true, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].1.status, TurnItemStatus::Interrupted);
        out.clear();
        tracker.injected_user_text(
            &flavor,
            &format!("Background subagent {child} (File counter) completed successfully"),
            &mut None,
            &mut out,
        );
        assert!(matches!(
            &out[..],
            [EngineEvent::SubagentUpdate {
                turn_id: None,
                status: TurnItemStatus::Completed,
                ..
            }]
        ));
        out.clear();
        tracker.exited(&mut out);
        assert!(out.is_empty(), "an ended subagent is not interrupted again");
    }

    fn devin_tool(id: &str, key: &str, agent: &str) -> Value {
        json!({"sessionUpdate": "tool_call", "toolCallId": id, "status": "completed",
            "_meta": {key: {"agentId": agent, "task": "look", "title": "Look", "summary": "done"}}})
    }

    /// Start a Devin subagent `a1` on tool `start-1` in turn-1 and settle the turn.
    fn devin_turn_one(
        tracker: &mut SubagentTracker,
        flavor: &RegistryAgentFlavor,
        completed: bool,
        out: &mut Vec<EngineEvent>,
    ) {
        let mut projector = projector();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let start = devin_tool("start-1", "cognition.ai/subagent_started", "a1");
            tracker.root_tool(flavor, false, &start, &mut turn, out);
        }
        tracker.release_held_tools(&mut projector);
        tracker.turn_settled(flavor, "turn-1", completed, false, out);
    }

    /// P3-R running tool rows: a held provisional tool (v1 adapter.ts:2519-2526 projects nothing
    /// for it) never shows as running; released when its turn ends, it is written with the
    /// turn's status under its tool id only.
    #[test]
    fn a_held_tool_never_starts_and_closes_with_its_turn() {
        let flavor = flavor("claude-acp");
        let mut tracker = tracker();
        let mut projector = projector();
        let mut out = Vec::new();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let pending = json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_9", "name": "Agent", "status": "pending"});
            assert_eq!(
                tracker.root_tool(&flavor, true, &pending, &mut turn, &mut out),
                ToolRoute::Handled
            );
        }
        tracker.release_held_tools(&mut projector);
        projector.finish(TurnItemStatus::Interrupted, &mut out);
        assert!(
            !out.iter()
                .any(|e| matches!(e, EngineEvent::ItemStarted { .. })),
            "{out:?}"
        );
        let closed: Vec<_> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => Some((item.id.as_str(), &item.status)),
                _ => None,
            })
            .collect();
        assert_eq!(
            closed,
            vec![("turn-1:tool:toolu_9", &TurnItemStatus::Interrupted)]
        );
    }

    /// v1 adapter.ts:3741-3775 only updates a carried-over subagent's status after the turn; the
    /// report's tool never reaches a later turn (round 7 part 3.1).
    #[test]
    fn a_report_between_turns_is_not_a_tool_of_the_next_turn() {
        let flavor = flavor("devin");
        let mut tracker = tracker();
        let mut out = Vec::new();
        devin_turn_one(&mut tracker, &flavor, true, &mut out);
        for (tool, agent) in [("done-1", "a1"), ("done-2", "ghost")] {
            let done = devin_tool(tool, "cognition.ai/subagent_completed", agent);
            assert_eq!(
                tracker.root_tool(&flavor, false, &done, &mut None, &mut out),
                ToolRoute::Handled
            );
        }
        let mut next = TurnProjector::new(
            ThreadId::new("thread-1"),
            "acpRegistry",
            "root",
            "turn-2",
            3,
        );
        tracker.release_held_tools(&mut next);
        assert!(next.tool("done-1").is_none(), "turn-2 got tool done-1");
        assert!(next.tool("done-2").is_none(), "turn-2 got tool done-2");
    }

    /// v1 updateCarryoverSubagentStatus (adapter.ts:4664-4666) refuses a change once the status
    /// is no longer running or pending: a late completion does not rewrite an interrupted
    /// subagent (round 7 part 3.2).
    #[test]
    fn a_late_report_does_not_rewrite_an_interrupted_subagent() {
        let flavor = flavor("devin");
        let mut tracker = tracker();
        let mut out = Vec::new();
        devin_turn_one(&mut tracker, &flavor, false, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].1.status, TurnItemStatus::Interrupted);
        out.clear();
        let done = devin_tool("done-1", "cognition.ai/subagent_completed", "a1");
        tracker.root_tool(&flavor, false, &done, &mut None, &mut out);
        assert!(
            subagent_items(&out).is_empty(),
            "a late completion rewrote the interrupted subagent: {out:?}"
        );
    }

    /// Ended and written subagents and the turn's launch ids are forgotten once their turn has
    /// settled; a carried-over subagent stays until it ends (round 7 part 3.5).
    #[test]
    fn ended_subagents_are_forgotten_after_their_turn() {
        let flavor = flavor("devin");
        let mut tracker = tracker();
        let mut out = Vec::new();
        devin_turn_one(&mut tracker, &flavor, true, &mut out);
        assert_eq!(
            tracker.subagents.len(),
            1,
            "the running subagent carries over"
        );
        assert!(tracker.launch_tools.is_empty());
        let done = devin_tool("done-1", "cognition.ai/subagent_completed", "a1");
        tracker.root_tool(&flavor, false, &done, &mut None, &mut out);
        assert_eq!(subagent_items(&out).len(), 1);
        assert!(tracker.subagents.is_empty());
        assert!(tracker.held_tools.is_empty());
    }

    /// v1 adapter.ts:1816-1822: hydration without a known launch does not create a subagent.
    #[test]
    fn hydration_only_reports_are_ignored() {
        let flavor = flavor("devin");
        let mut tracker = tracker();
        let mut projector = projector();
        let mut out = Vec::new();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        let completed = json!({"sessionUpdate": "tool_call", "toolCallId": "x", "status": "completed",
            "_meta": {"cognition.ai/subagent_completed": {"agentId": "ghost", "summary": "?"}}});
        assert_eq!(
            tracker.root_tool(&flavor, false, &completed, &mut turn, &mut out),
            ToolRoute::Handled
        );
        assert!(out.is_empty());
    }

    /// Final review finding 8 (v1 adapter.ts:2298-2333): a carried-over subagent's reply that
    /// arrives after its turn completed is kept, so its later end carries the reply.
    #[test]
    fn carryover_child_reply_after_the_turn_is_kept() {
        let flavor = flavor("claude-acp");
        let mut tracker = tracker();
        let mut projector = projector();
        let mut out = Vec::new();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let launch = json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "status": "in_progress", "rawInput": {"prompt": "find bugs", "description": "Bug hunt"}});
            tracker.root_tool(&flavor, true, &launch, &mut turn, &mut out);
            let delegation = json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "root", "content": [{"type": "text", "text": "find bugs"}]}});
            let event = flavor.extract_subagent_session_event(&delegation).unwrap();
            tracker.session_event(&flavor, event, &mut turn, &mut out);
        }
        tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
        out.clear();
        let reply = json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "found 2 bugs"}});
        tracker.child_update(&flavor, true, "child-s", &reply, &mut None, &mut out);
        let idle = json!({"sessionId": "root", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}});
        let event = flavor.extract_subagent_session_event(&idle).unwrap();
        tracker.session_event(&flavor, event, &mut None, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, "turn-1");
        assert_eq!(written[0].1.status, TurnItemStatus::Completed);
        assert_eq!(result_of(&written[0].1).as_deref(), Some("found 2 bugs"));
    }

    fn started_subagent_items(out: &[EngineEvent]) -> Vec<(String, TurnItem)> {
        out.iter()
            .filter_map(|e| match e {
                EngineEvent::ItemStarted { turn_id, item }
                    if matches!(item.body, TurnItemBody::Subagent { .. }) =>
                {
                    Some((turn_id.clone(), (**item).clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn progress_of(item: &TurnItem) -> Option<String> {
        match &item.body {
            TurnItemBody::Subagent { progress, .. } => progress.clone(),
            _ => None,
        }
    }

    #[test]
    fn antigravity_subagents_emit_live_item_started_deduped_and_complete_on_turn_completion() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        assert!(flavor.subagents_complete_on_turn_completion());
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
        tracker.set_session("root");
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let mut out = Vec::new();
        let child_uuid = "f35081eb-9caf-4a72-97e3-0b8a33c7f023";
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let launch = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_sub_1",
                "title": "Run invoke_subagent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"Role": "researcher", "Prompt": "Inspect scripts"}
            });
            assert_eq!(
                tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
                ToolRoute::Handled
            );
            let started = started_subagent_items(&out);
            assert_eq!(started.len(), 1);
            assert_eq!(started[0].0, "turn-1");
            assert_eq!(started[0].1.status, TurnItemStatus::Running);
            assert!(started[0].1.completed_at.is_none());
            assert_eq!(started[0].1.title.as_deref(), Some("researcher"));
            assert_eq!(progress_of(&started[0].1), None);

            // Dispatch completes with camelCase conversationId, same visible fields -> no duplicate ItemStarted!
            let dispatched = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_sub_1",
                "status": "completed",
                "rawOutput": format!(
                    "Created the following subagent:\n{{\n  \"conversationId\": \"{child_uuid}\"\n}}"
                )
            });
            assert_eq!(
                tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out),
                ToolRoute::Handled
            );
            assert_eq!(
                started_subagent_items(&out).len(),
                1,
                "identical running snapshot must not spam duplicate ItemStarted"
            );
            assert!(subagent_items(&out).is_empty());

            // Child tool update updates live progress and re-emits ItemStarted.
            let child_cmd = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{child_uuid}:call_child_1"),
                "title": "run_command",
                "kind": "execute",
                "status": "in_progress",
                "rawInput": {"command": "ls -la .../scripts"}
            });
            tracker.child_update(&flavor, false, child_uuid, &child_cmd, &mut turn, &mut out);
            let started = started_subagent_items(&out);
            assert_eq!(started.len(), 2);
            assert_eq!(
                progress_of(&started[1].1).as_deref(),
                Some("ls -la .../scripts")
            );
            assert!(started[1].1.completed_at.is_none());
            assert_eq!(started[1].1.id, started[0].1.id);

            // Duplicate tool_call_update with unchanged label does not spam ItemStarted.
            let child_done = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": format!("{child_uuid}:call_child_1"),
                "status": "completed"
            });
            tracker.child_update(&flavor, false, child_uuid, &child_done, &mut turn, &mut out);
            assert_eq!(started_subagent_items(&out).len(), 2);
        }

        // Turn completion transitions remaining Antigravity running subagents to Completed and writes ItemCompleted.
        out.clear();
        tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
        assert!(matches!(
            &out[0],
            EngineEvent::SubagentUpdate {
                subagent_id,
                status: TurnItemStatus::Completed,
                ..
            } if subagent_id == "call_sub_1"
        ));
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, "turn-1");
        assert_eq!(written[0].1.status, TurnItemStatus::Completed);
        assert!(written[0].1.completed_at.is_some());
        assert_eq!(
            progress_of(&written[0].1).as_deref(),
            Some("ls -la .../scripts")
        );
        assert!(
            tracker.subagents.is_empty(),
            "settled Completed subagents must be pruned"
        );

        // Non-Done turn settlement still marks remaining Antigravity running subagents Interrupted.
        let mut projector_2 = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-2",
            2,
        );
        out.clear();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-2",
                projector: &mut projector_2,
            });
            let launch = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_sub_2",
                "title": "Run invoke_subagent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"Role": "reviewer", "Prompt": "Check diff"}
            });
            assert_eq!(
                tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
                ToolRoute::Handled
            );
        }
        out.clear();
        tracker.turn_settled(&flavor, "turn-2", false, false, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].0, "turn-2");
        assert_eq!(written[0].1.status, TurnItemStatus::Interrupted);
        assert!(tracker.subagents.is_empty());
    }

    #[test]
    fn early_child_tool_is_buffered_until_conversation_id_binds() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
        tracker.set_session("root");
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let mut out = Vec::new();
        let child_uuid_upper = "BCCF2EF6-9CAF-4A72-97E3-0B8A33C7F023";
        let child_uuid_lower = "bccf2ef6-9caf-4a72-97e3-0b8a33c7f023";
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let launch = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_early_1",
                "title": "Run invoke_subagent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"Role": "explorer", "Prompt": "List files"}
            });
            assert_eq!(
                tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out),
                ToolRoute::Handled
            );
            // Child tool arrives before invoke_subagent completes, with uppercase UUID normalized
            // via `subagent_tool_session`.
            let early_tool = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{child_uuid_upper}:call_99"),
                "title": "ls -la .../scripts",
                "kind": "execute",
                "status": "in_progress"
            });
            let child_session = flavor.subagent_tool_session(&early_tool).unwrap();
            assert_eq!(child_session, child_uuid_lower);
            tracker.child_update(
                &flavor,
                false,
                &child_session,
                &early_tool,
                &mut turn,
                &mut out,
            );
            assert_eq!(started_subagent_items(&out).len(), 1);

            // Unknown child tool never produces any event.
            let unknown_uuid = "11111111-2222-3333-4444-555555555555";
            let unknown_tool = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{unknown_uuid}:call_ghost"),
                "title": "echo ghost",
                "kind": "execute",
                "status": "in_progress"
            });
            tracker.child_update(
                &flavor,
                false,
                unknown_uuid,
                &unknown_tool,
                &mut turn,
                &mut out,
            );
            assert_eq!(started_subagent_items(&out).len(), 1);

            // Now invoke_subagent completes with mixed-case conversationId -> matches lowercase
            // pending_child entry and replays buffered child tool!
            let dispatched = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_early_1",
                "status": "completed",
                "content": [{
                    "type": "content",
                    "content": {
                        "type": "text",
                        "text": format!("Created the following subagent:\n{{\"conversationId\": \"{child_uuid_upper}\"}}")
                    }
                }]
            });
            assert_eq!(
                tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out),
                ToolRoute::Handled
            );
            let started = started_subagent_items(&out);
            assert_eq!(started.len(), 2);
            assert_eq!(
                progress_of(&started[1].1).as_deref(),
                Some("ls -la .../scripts")
            );
        }
        out.clear();
        tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
        let written = subagent_items(&out);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].1.status, TurnItemStatus::Completed);
        assert_eq!(
            progress_of(&written[0].1).as_deref(),
            Some("ls -la .../scripts")
        );
        assert!(
            tracker.pending_child.is_empty(),
            "unclaimed pending_child entries must be cleared on turn_settled"
        );
    }

    #[test]
    fn unclaimed_pending_child_cleared_on_turn_settled_does_not_starve_future_turns() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
        tracker.set_session("root");
        let mut out = Vec::new();

        // Fill pending_child up to MAX_PENDING_CHILDREN with unclaimed UUIDs in turn-1.
        let mut projector_1 = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector_1,
            });
            for i in 0..MAX_PENDING_CHILDREN {
                let uuid = format!("{i:08x}-2222-3333-4444-555555555555");
                let update = json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": format!("{uuid}:call_{i}"),
                    "title": format!("orphan {i}"),
                    "kind": "execute",
                    "status": "in_progress"
                });
                tracker.child_update(&flavor, false, &uuid, &update, &mut turn, &mut out);
            }
            assert_eq!(tracker.pending_child.len(), MAX_PENDING_CHILDREN);
        }
        tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
        assert!(
            tracker.pending_child.is_empty(),
            "turn_settled must clear unclaimed pending_child entries"
        );

        // Turn-2 can still buffer an early child tool and replay it upon binding.
        let mut projector_2 = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-2",
            1,
        );
        out.clear();
        let turn2_uuid = "99999999-2222-3333-4444-555555555555";
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-2",
                projector: &mut projector_2,
            });
            let launch = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_turn2_sub",
                "title": "Run invoke_subagent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"Role": "worker", "Prompt": "Run turn-2 task"}
            });
            tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out);
            let early = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": format!("{turn2_uuid}:call_1"),
                "title": "turn-2 child tool",
                "kind": "execute",
                "status": "in_progress"
            });
            tracker.child_update(&flavor, false, turn2_uuid, &early, &mut turn, &mut out);
            let dispatched = json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_turn2_sub",
                "status": "completed",
                "rawOutput": {"conversationId": turn2_uuid}
            });
            tracker.root_tool(&flavor, false, &dispatched, &mut turn, &mut out);
            let started = started_subagent_items(&out);
            assert_eq!(started.len(), 2);
            assert_eq!(
                progress_of(&started[1].1).as_deref(),
                Some("turn-2 child tool")
            );
        }
    }

    #[test]
    fn exited_clears_held_and_launch_tools() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
        tracker.set_session("root");
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let mut out = Vec::new();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            let launch = json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call_sub_1",
                "title": "Run invoke_subagent",
                "kind": "other",
                "status": "in_progress",
                "rawInput": {"Role": "worker", "Prompt": "Do work"}
            });
            tracker.root_tool(&flavor, false, &launch, &mut turn, &mut out);
        }
        tracker.held_tools.insert(
            "held-1".into(),
            ToolState {
                tool_call_id: "held-1".into(),
                title: Some("Pending tool".into()),
                status: Some("in_progress".into()),
                ..Default::default()
            },
        );
        tracker.launch_tools.insert("call_sub_1".into());
        tracker.exited(&mut out);
        assert!(
            tracker.held_tools.is_empty(),
            "held_tools must be cleared on exit"
        );
        assert!(
            tracker.launch_tools.is_empty(),
            "launch_tools must be cleared on exit"
        );
    }

    #[test]
    fn detail_for_item_captures_live_and_finished_steps_with_redaction() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("t-acp"), "antigravity", "antigravity");
        tracker.set_session("root-1");
        let mut projector =
            TurnProjector::new(ThreadId::new("t-acp"), "antigravity", "root-1", "turn-1", 0);
        let mut out = Vec::new();
        {
            let mut turn = Some(TurnRef {
                turn_id: "turn-1",
                projector: &mut projector,
            });
            tracker.apply(
                &flavor,
                SubagentUpdate {
                    native_task_id: "task-1".into(),
                    child_session_id: Some("child-sess-1".into()),
                    prompt: "Audit secret-token-abc".into(),
                    title: Some("Auditor".into()),
                    model: Some("gemini-3-pro".into()),
                    status: TurnItemStatus::Running,
                    result: None,
                },
                &mut turn,
                &mut out,
            );
            tracker.child_update(
                &flavor,
                true,
                "child-sess-1",
                &json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc-1",
                    "title": "Read README.md",
                    "status": "completed"
                }),
                &mut turn,
                &mut out,
            );
            tracker.child_update(
                &flavor,
                true,
                "child-sess-1",
                &json!({
                    "sessionUpdate": "agent_message_chunk",
                    "messageId": "m-1",
                    "content": { "type": "text", "text": "Checked secret-token-abc safely." }
                }),
                &mut turn,
                &mut out,
            );
        }
        let item_id = "turn-1:subagent:task-1";
        let live_detail = tracker
            .detail_for_item(item_id, &|s| s.replace("secret-token-abc", "[REDACTED]"))
            .expect("live fallback detail");
        assert_eq!(live_detail.model.as_deref(), Some("gemini-3-pro"));
        assert_eq!(live_detail.activity.steps.len(), 3);
        assert!(
            live_detail.activity.steps[0]
                .text
                .as_deref()
                .unwrap()
                .contains("[REDACTED]")
        );
        assert_eq!(
            live_detail.activity.steps[1].tools.as_deref(),
            Some(&["Read README.md".to_string()][..])
        );
        assert!(
            live_detail.activity.steps[2]
                .text
                .as_deref()
                .unwrap()
                .contains("[REDACTED]")
        );
        // Settle and prune: finished_details still serves the detail.
        let mut no_turn: Option<TurnRef<'_>> = None;
        tracker.child_state(
            &flavor,
            "child-sess-1",
            TurnItemStatus::Completed,
            Some("Done".into()),
            &mut no_turn,
            &mut out,
        );
        let settled = tracker
            .detail_for_item(item_id, &|s| s.replace("secret-token-abc", "[REDACTED]"))
            .expect("finished fallback detail");
        assert_eq!(settled.result.as_deref(), Some("Done"));
        assert_eq!(settled.activity.steps.len(), 3);
    }
    fn agy_tracker() -> SubagentTracker {
        let mut tracker = SubagentTracker::default();
        tracker.configure(ThreadId::new("thread-1"), "antigravity", "antigravity");
        tracker.set_session(AGY_ROOT);
        tracker
    }

    const AGY_ROOT: &str = "7c1d5a3e-2b4f-4c6d-8e9f-0a1b2c3d4e5f";

    /// Launch an agy subagent and bind its child session in turn-1.
    fn agy_launch(
        flavor: &dyn AcpFlavor,
        tracker: &mut SubagentTracker,
        turn: &mut Option<TurnRef<'_>>,
        call: &str,
        child: &str,
    ) {
        let mut out = Vec::new();
        for update in [
            json!({"sessionUpdate": "tool_call", "toolCallId": call, "title": "Run invoke_subagent", "kind": "other",
                "status": "in_progress", "rawInput": {"Role": "auditor", "Prompt": "Audit"}}),
            json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "completed",
                "rawOutput": {"conversationId": child}}),
        ] {
            tracker.root_tool(flavor, false, &update, turn, &mut out);
        }
    }

    fn agy_report(child: &str, message: &str) -> Value {
        json!({"sessionUpdate": "tool_call", "toolCallId": format!("{child}:call_send"), "title": "Run send_message",
            "kind": "other", "status": "completed", "rawInput": {"Recipient": AGY_ROOT, "Message": message}})
    }

    fn agy_wake(child: &str) -> Value {
        json!({"sessionUpdate": "tool_call", "toolCallId": "call_wake", "title": "Run send_message", "kind": "other",
            "status": "in_progress", "rawInput": {"Recipient": child.to_ascii_uppercase(), "Message": "One more check"}})
    }

    fn the_due(tracker: &SubagentTracker) -> (String, u64) {
        let due = tracker
            .idle_watch_due("turn-1", i64::MAX, 0)
            .expect("a running child is watched");
        assert_eq!(due.len(), 1, "{due:?}");
        due[0].clone()
    }

    /// Review P1 (2026-12-11): the idle watch reads a child's record off the lock; a read taken
    /// before the child's next wire step or for another turn is stale and never completes the
    /// subagent. A fresh read completes it with its report as the result.
    #[test]
    fn a_stale_idle_read_never_completes_an_antigravity_child() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = agy_tracker();
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
        let keep = |text: &str| text.to_owned();
        let mut out = Vec::new();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
        tracker.child_update(
            &flavor,
            false,
            child,
            &agy_report(child, "Audit complete."),
            &mut turn,
            &mut out,
        );
        let (picked, seen) = the_due(&tracker);
        assert_eq!(picked, child);
        let read = |turn_id, seen_activity| IdleRead {
            turn_id,
            child,
            seen_activity,
            final_response: Some("last answer".into()),
            step_offset: 0,
            stopped: false,
        };

        // The child acts again after the read was taken: that read is stale.
        let step = json!({"sessionUpdate": "tool_call", "toolCallId": format!("{child}:call_more"), "title": "view_file",
            "kind": "read", "status": "in_progress"});
        tracker.child_update(&flavor, false, child, &step, &mut turn, &mut out);
        out.clear();
        tracker.child_idle(&flavor, read("turn-1", seen), &keep, &mut turn, &mut out);
        assert!(subagent_items(&out).is_empty(), "{out:?}");

        // A read for another turn does not apply; a fresh one completes it with its report.
        let (_, seen) = the_due(&tracker);
        tracker.child_idle(&flavor, read("turn-2", seen), &keep, &mut turn, &mut out);
        assert!(subagent_items(&out).is_empty(), "{out:?}");
        tracker.child_idle(&flavor, read("turn-1", seen), &keep, &mut turn, &mut out);
        let finished = subagent_items(&out);
        assert_eq!(finished.len(), 1, "{out:?}");
        assert_eq!(finished[0].0, "turn-1");
        assert_eq!(finished[0].1.status, TurnItemStatus::Completed);
        assert_eq!(
            result_of(&finished[0].1).as_deref(),
            Some("Audit complete.")
        );
        assert!(!tracker.blocks_turn("turn-1"));
        assert_eq!(tracker.idle_watch_due("turn-1", i64::MAX, 0), None);
    }

    /// A child its parent stopped never wakes again: a read saying so ends it as stopped
    /// (`Cancelled`) with its report, even when the child acted after the read was taken, and it
    /// no longer holds the turn. Only a read for its own turn applies.
    #[test]
    fn a_stopped_antigravity_child_ends_as_stopped_with_its_report() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = agy_tracker();
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
        let keep = |text: &str| text.to_owned();
        let mut out = Vec::new();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
        tracker.child_update(
            &flavor,
            false,
            child,
            &agy_report(child, "Partial findings."),
            &mut turn,
            &mut out,
        );
        let (_, seen) = the_due(&tracker);
        let step = json!({"sessionUpdate": "tool_call", "toolCallId": format!("{child}:call_more"), "title": "view_file",
            "kind": "read", "status": "in_progress"});
        tracker.child_update(&flavor, false, child, &step, &mut turn, &mut out);
        let read = |turn_id| IdleRead {
            turn_id,
            child,
            seen_activity: seen,
            final_response: None,
            step_offset: u64::MAX,
            stopped: true,
        };
        out.clear();
        tracker.child_idle(&flavor, read("turn-2"), &keep, &mut turn, &mut out);
        assert!(subagent_items(&out).is_empty(), "{out:?}");
        tracker.child_idle(&flavor, read("turn-1"), &keep, &mut turn, &mut out);
        let finished = subagent_items(&out);
        assert_eq!(finished.len(), 1, "{out:?}");
        assert_eq!(finished[0].1.status, TurnItemStatus::Cancelled);
        assert_eq!(
            result_of(&finished[0].1).as_deref(),
            Some("Partial findings.")
        );
        assert!(!tracker.blocks_turn("turn-1"));
    }

    /// Review round 2 (2026-12-11): a message that wakes an agy child must not let the record's
    /// old DONE complete it, however long agy takes to start the new work. Only a DONE line written
    /// after the wake counts, the report from before the wake is dropped, and a child whose record
    /// length cannot be told waits for the turn's end.
    #[cfg(unix)]
    #[test]
    fn a_woken_antigravity_child_completes_only_from_a_record_line_written_after_the_wake() {
        use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
        use crate::agents::antigravity_auth::AntigravityProfile;
        let dir = tempfile::tempdir().unwrap();
        let flavor = Antigravity {
            launch: Some(AntigravityLaunch {
                installation: AntigravityInstallation {
                    executable_path: "agy".into(),
                    harness_path: None,
                    version: Some("1.5.28".into()),
                    managed: false,
                },
                profile: AntigravityProfile::new(dir.path(), "true".into()),
                runtime_temp_directory: None,
                base_env: Some(HashMap::new()),
            }),
            ..Default::default()
        };
        let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
        let logs = dir.path().join(format!(
            "antigravity-acp/brain/{child}/.system_generated/logs"
        ));
        std::fs::create_dir_all(&logs).unwrap();
        let record = logs.join("transcript.jsonl");
        let append = |steps: &[Value]| {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&record)
                .unwrap();
            for step in steps {
                writeln!(file, "{step}").unwrap();
            }
        };
        let done = |text: &str| json!({"type": "PLANNER_RESPONSE", "status": "DONE", "content": text, "tool_calls": []});
        append(&[
            json!({"type": "USER_INPUT", "status": "DONE", "content": "Audit"}),
            done("First answer."),
        ]);

        let mut tracker = agy_tracker();
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let keep = |text: &str| text.to_owned();
        let mut out = Vec::new();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
        tracker.child_update(
            &flavor,
            false,
            child,
            &agy_report(child, "First report."),
            &mut turn,
            &mut out,
        );
        // The parent wakes the child before the watch completed it; agy has not written the new
        // input yet, and the quiet window has long passed when the watch reads.
        tracker.root_tool(&flavor, false, &agy_wake(child), &mut turn, &mut out);
        let mut complete = |tracker: &mut SubagentTracker, out: &mut Vec<EngineEvent>| {
            let (picked, seen_activity) = the_due(tracker);
            let idle = flavor
                .subagent_child_idle("root", &picked, &keep)
                .expect("the record's last line is a DONE answer");
            tracker.child_idle(
                &flavor,
                IdleRead {
                    turn_id: "turn-1",
                    child,
                    seen_activity,
                    final_response: idle.final_response,
                    step_offset: idle.step_offset,
                    stopped: false,
                },
                &keep,
                &mut turn,
                out,
            );
        };
        out.clear();
        complete(&mut tracker, &mut out);
        assert!(
            subagent_items(&out).is_empty(),
            "the old DONE completed a woken child: {out:?}"
        );

        // The child takes the message, works and answers again: that DONE counts.
        append(&[
            json!({"type": "USER_INPUT", "status": "DONE", "content": "One more check"}),
            done("Second answer."),
        ]);
        complete(&mut tracker, &mut out);
        let finished = subagent_items(&out);
        assert_eq!(finished.len(), 1, "{out:?}");
        assert_eq!(finished[0].1.status, TurnItemStatus::Completed);
        assert_eq!(result_of(&finished[0].1).as_deref(), Some("Second answer."));

        // Without a readable record length the woken child is left to the turn's end.
        let other = "b2c3d4e5-f6a7-4b8c-9d0e-1f2a3b4c5d6e";
        let unknown = crate::agents::antigravity::Antigravity::default();
        agy_launch(&unknown, &mut tracker, &mut turn, "call_inv_2", other);
        tracker.root_tool(&unknown, false, &agy_wake(other), &mut turn, &mut out);
        out.clear();
        let (_, seen_activity) = the_due(&tracker);
        tracker.child_idle(
            &unknown,
            IdleRead {
                turn_id: "turn-1",
                child: other,
                seen_activity,
                final_response: None,
                step_offset: u64::MAX - 1,
                stopped: false,
            },
            &keep,
            &mut turn,
            &mut out,
        );
        assert!(subagent_items(&out).is_empty(), "{out:?}");
        tracker.turn_settled(&unknown, "turn-1", true, false, &mut out);
        assert_eq!(
            subagent_items(&out)
                .iter()
                .map(|(_, item)| item.status.clone())
                .collect::<Vec<_>>(),
            vec![TurnItemStatus::Completed]
        );
    }
    /// Final review P1s (2026-12-11): a child's report is redacted whole before it is cut, so a
    /// secret across the cut leaves no prefix; and a child the watch completed reopens (running,
    /// result cleared, live again) when the parent wakes it in the same turn, then ends again.
    #[test]
    fn an_agy_report_is_redacted_before_its_cut_and_a_woken_completed_child_reopens() {
        let flavor = crate::agents::antigravity::Antigravity::default();
        let mut tracker = agy_tracker();
        let mut projector = TurnProjector::new(
            ThreadId::new("thread-1"),
            "antigravity",
            "root",
            "turn-1",
            0,
        );
        let child = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
        let keep = |text: &str| text.to_owned();
        let mut out = Vec::new();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        agy_launch(&flavor, &mut tracker, &mut turn, "call_inv", child);
        // A GitHub token that starts 15 units before the cut: cut first, its prefix would stay.
        let budget = REPORT_MAX_UTF16 - TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
        let report = format!("{} github_pat_{}", "x".repeat(budget - 15), "A".repeat(30));
        tracker.child_update(
            &flavor,
            false,
            child,
            &agy_report(child, &report),
            &mut turn,
            &mut out,
        );
        let (_, seen_activity) = the_due(&tracker);
        let read = |seen_activity| IdleRead {
            turn_id: "turn-1",
            child,
            seen_activity,
            final_response: None,
            step_offset: 0,
            stopped: false,
        };
        out.clear();
        tracker.child_idle(&flavor, read(seen_activity), &keep, &mut turn, &mut out);
        let finished = subagent_items(&out);
        assert_eq!(finished.len(), 1, "{out:?}");
        let result = result_of(&finished[0].1).expect("the report is the result");
        assert!(
            !result.contains("github_pat_"),
            "a token prefix survived the cut"
        );
        assert!(result.encode_utf16().count() <= REPORT_MAX_UTF16);
        let item_id = finished[0].1.id.clone();

        // The parent wakes the completed child: it runs again, live, without its old result.
        out.clear();
        tracker.root_tool(&flavor, false, &agy_wake(child), &mut turn, &mut out);
        assert!(out.iter().any(|e| matches!(e,
            EngineEvent::SubagentUpdate { subagent_id, status: TurnItemStatus::Running, .. } if subagent_id == "call_inv")));
        let restarted = started_subagent_items(&out);
        assert_eq!(restarted.len(), 1, "{out:?}");
        assert_eq!(restarted[0].1.id, item_id);
        assert_eq!(restarted[0].1.status, TurnItemStatus::Running);
        assert_eq!(result_of(&restarted[0].1), None);
        assert!(tracker.blocks_turn("turn-1"));
        // Its record length is unknown here, so no idle read completes it; the turn's end does.
        let (_, seen_activity) = the_due(&tracker);
        out.clear();
        tracker.child_idle(&flavor, read(seen_activity), &keep, &mut turn, &mut out);
        assert!(subagent_items(&out).is_empty(), "{out:?}");
        tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
        let ended = subagent_items(&out);
        assert_eq!(ended.len(), 1, "{out:?}");
        assert_eq!(ended[0].1.id, item_id);
        assert_eq!(ended[0].1.status, TurnItemStatus::Completed);
    }
}
