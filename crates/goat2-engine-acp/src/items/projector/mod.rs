#[cfg(test)]
mod auto_review_tests;
mod background;
mod boundary;
mod plans;
mod reply;
#[cfg(test)]
mod steer_boundary_tests;
mod updates;

pub(crate) use reply::image_row;
pub(crate) use updates::content_block_text;
pub use updates::{content_text, unfinished_stop_message, user_message_text};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{
    AssistantMessagePhase, AutoReviewDecision, EngineDriver, ItemId, MessageId, NativeItemRef,
    NativeRefStrength, PlanId, PlanStep, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::{EngineEvent, tool_media, tool_redaction::scrub_unified_patch_with};
use serde_json::{Value, json};

use super::body::{
    append_tool_images, drop_read_note, inline_result_images, started_tool_body, tool_body,
    tool_status, workspace_read_image,
};
use super::diff::FILE_CHANGE_PATCH_MAX_BYTES;
use super::segments::{HOLD_MAX_BYTES, MarkdownScan, Segment};
use super::tool_text::{TOOL_OUTPUT_READ_MAX_BYTES, value_text_within};
use super::{ToolState, now_ms, rfc3339_ms};
use crate::flavor::AcpFlavor;
use crate::policy::{ChangedPaths, merge_changed_paths};
use crate::wire::text_field;

/// The flavor hooks the projector calls.
#[derive(Clone)]
struct Hooks(Arc<dyn AcpFlavor>);

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.driver())
    }
}

/// [TurnProjector::last_reply] stops growing past this.
const LAST_MESSAGE_BYTES: usize = 1024;

fn running_status(status: Option<&str>) -> bool {
    !matches!(status, Some("completed" | "failed"))
}

/// v1 `setToolOutputText` / `appendToolContentText` (toolOutputText.ts) on GOAT 2's tool state.
pub(super) fn put_tool_output(tool: &mut ToolState, text: &str, append: bool) {
    let mut content = match (&tool.content, append) {
        (Some(Value::Array(list)), true) => list.clone(),
        _ => Vec::new(),
    };
    let extended = content.last_mut().is_some_and(|last| {
        if last.get("type").and_then(Value::as_str) != Some("content") {
            return false;
        }
        match last.get_mut("content") {
            Some(inner) if inner.get("type").and_then(Value::as_str) == Some("text") => {
                let previous = inner
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                inner["text"] = json!(format!("{previous}{text}"));
                true
            }
            _ => false,
        }
    });
    if !extended {
        content.push(json!({"type": "content", "content": {"type": "text", "text": text}}));
    }
    tool.content = Some(Value::Array(content));
    tool.output_put = true;
}

/// Turns one prompt's session updates into engine events.
#[derive(Debug)]
pub struct TurnProjector {
    pub thread_id: ThreadId,
    pub driver: String,
    pub session_id: String,
    pub turn_id: String,
    ordinal: u32,
    counter: u32,
    assistant: Option<Segment>,
    reasoning: Option<Segment>,
    tools: Vec<ToolState>,
    written_tools: Vec<String>,
    /// The todo lists the agent has not removed. The last one is the current one.
    plans: Vec<(PlanId, Vec<PlanStep>)>,
    /// The todo lists written so far: the ordinal each keeps and the steps it was last written with.
    written_plans: HashMap<PlanId, (u32, Vec<PlanStep>)>,
    /// The current list is to be written: it changed, or another list was written after it.
    plan_changed: bool,
    /// Text of every finished assistant segment (the turn's answer, for diagnostics and tests).
    pub answer: String,
    /// Monotonic counter incremented whenever non-whitespace assistant text is appended in this
    /// turn, used to tell whether the agent produced an actual reply after a refused/declined tool
    /// permission.
    assistant_text_seq: u64,
    /// The agent's latest output in this turn is assistant text: set by visible assistant text,
    /// cleared by a newly projected tool call. A model step that ends (ACP `usage_update`) with
    /// this set ended on its reply.
    reply_ends_in_text: bool,
    /// The start of the latest assistant message on the wire, also when it was merged into a
    /// longer reply.
    last_message: String,
    /// The model step that wrote the open text has ended (a `usage_update` on a flavor that ends
    /// steps with it, and no text since).
    step_ended: bool,
    /// A prompt boundary left the open segment open because the agent was still writing it.
    boundary_pending: bool,
    /// The echo guard holds back the end of the open reply.
    text_withheld: bool,
    /// [Self::set_turn_timers].
    turn_timers: HashSet<String>,
    hooks: Option<Hooks>,
    launch_env: Vec<(String, String)>,
    /// v1 `toolCallIdsByBackgroundTaskId`.
    background_tasks: Vec<(String, String)>,
    /// v1 `persistentBackgroundTaskIds`.
    persistent_tasks: HashSet<String>,
    /// v1 `endedBackgroundTaskIds`: tasks a structured end closed.
    ended_tasks: HashSet<String>,
    /// v1 `awaitingBackgroundHydration`.
    awaiting_hydration: HashSet<String>,
    /// v1 `lastCapturedProposedPlan` for this turn: (item id, plan id, ordinal, markdown).
    proposed: Option<(ItemId, PlanId, u32, String)>,
    /// Paths content chunks named for calls this turn has no update of (v1 `trackChunkPaths`).
    chunk_paths: HashMap<String, ChangedPaths>,
    /// More calls than that map holds had such chunks: every call's paths are unknown.
    chunk_paths_overflow: bool,
    /// Ordinals of tools shown running ([EngineEvent::ItemStarted]), kept for their completion
    /// (v1 `context.itemOrdinals` / `resolveItemOrdinal`, adapter.ts:1115-1122).
    tool_ordinals: HashMap<String, u32>,
    /// The session's GOAT MCP token and private home, kept out of MCP rows.
    redaction: Arc<crate::tool_redaction::ToolRedaction>,
    /// The thread's workspace (the session's `cwd`) as written and its canonical form pinned when
    /// the session started: the only folder a read row's image is read from
    /// ([workspace_read_image]).
    workspace: Option<(PathBuf, tool_media::PinnedRoot)>,
    /// [TOOL_OUTPUT_READ_MAX_BYTES]; tests set a smaller one to keep their memory small.
    output_read_max_bytes: usize,
}

impl TurnProjector {
    pub fn new(
        thread_id: ThreadId,
        driver: impl Into<String>,
        session_id: impl Into<String>,
        turn_id: impl Into<String>,
        first_ordinal: u32,
    ) -> Self {
        Self {
            thread_id,
            driver: driver.into(),
            session_id: session_id.into(),
            turn_id: turn_id.into(),
            ordinal: first_ordinal,
            counter: 0,
            assistant: None,
            reasoning: None,
            tools: Vec::new(),
            written_tools: Vec::new(),
            plans: Vec::new(),
            written_plans: HashMap::new(),
            plan_changed: false,
            answer: String::new(),
            assistant_text_seq: 0,
            reply_ends_in_text: false,
            last_message: String::new(),
            step_ended: false,
            boundary_pending: false,
            text_withheld: false,
            turn_timers: HashSet::new(),
            hooks: None,
            launch_env: Vec::new(),
            background_tasks: Vec::new(),
            persistent_tasks: HashSet::new(),
            ended_tasks: HashSet::new(),
            awaiting_hydration: HashSet::new(),
            proposed: None,
            chunk_paths: HashMap::new(),
            chunk_paths_overflow: false,
            tool_ordinals: HashMap::new(),
            redaction: Arc::default(),
            workspace: None,
            output_read_max_bytes: TOOL_OUTPUT_READ_MAX_BYTES,
        }
    }

    /// The output bound under test (memory: the real bound is 64 MiB).
    #[cfg(test)]
    pub(crate) fn with_output_read_max_bytes(mut self, bound: usize) -> Self {
        self.output_read_max_bytes = bound;
        self
    }

    /// The secrets MCP rows must not show (the credential ruleset applies without them too).
    pub fn with_redaction(mut self, redaction: Arc<crate::tool_redaction::ToolRedaction>) -> Self {
        self.redaction = redaction;
        self
    }

    /// The thread's workspace as written and its canonical form pinned at session start, whose
    /// images a finished read row may show ([workspace_read_image]). No canonical form, no reads.
    pub fn with_workspace(
        mut self,
        written: impl Into<PathBuf>,
        root: Option<tool_media::PinnedRoot>,
    ) -> Self {
        let written = written.into();
        self.workspace = root.filter(|_| written.is_absolute()).map(|r| (written, r));
        self
    }

    /// A tool's body with an MCP row's kept parts and any tool's output through
    /// [crate::tool_redaction] (the whole text), then kept whole up to the projector's output bound
    /// ([TOOL_OUTPUT_READ_MAX_BYTES]) or, over it, omitted (`outputOmitted: true`), never cut.
    fn scrubbed_body(&self, state: &ToolState, body: TurnItemBody) -> TurnItemBody {
        let mut body = body;
        if matches!(body, TurnItemBody::DynamicTool { .. })
            && (state.is_screen
                || state.is_unresolved_goat_call
                || state.is_code_run
                || crate::mcp_tool::mcp_call(state).is_some())
        {
            self.redaction.scrub_mcp_body(&mut body);
        }
        let bound = self.output_read_max_bytes;
        match &mut body {
            TurnItemBody::CommandExecution {
                output,
                output_omitted,
                ..
            } => {
                if let Some(text) = output.take() {
                    let text = self.redaction.scrub_output_text(&text);
                    if text.len() <= bound {
                        *output = Some(text);
                    } else {
                        *output_omitted = Some(true);
                    }
                }
            }
            TurnItemBody::DynamicTool {
                output,
                output_omitted,
                ..
            } => {
                if let Some(mut value) = output.take() {
                    self.redaction.scrub_output_value(&mut value);
                    let mut left = bound;
                    if value_text_within(&value, &mut left) {
                        *output = Some(value);
                    } else {
                        *output_omitted = Some(true);
                    }
                }
            }
            TurnItemBody::FileChange {
                patch,
                patch_omitted,
                ..
            } => {
                if let Some(text) = patch.take() {
                    if text.contains("[Earlier output truncated]") {
                        // Source text was front-truncated before diff synthesis (e.g. Antigravity
                        // bound_text); fail closed rather than emit broken line numbers or a
                        // partial credential tail.
                        *patch_omitted = Some(true);
                    } else {
                        let text = scrub_unified_patch_with(&text, |s| {
                            self.redaction.scrub_output_text(s)
                        });
                        if text.len() <= FILE_CHANGE_PATCH_MAX_BYTES {
                            *patch = Some(text);
                        } else {
                            *patch_omitted = Some(true);
                        }
                    }
                }
            }
            _ => {}
        }
        body
    }

    /// Let the flavor normalize tool calls and report background tasks and plan files.
    /// `launch_env` is the session's launch environment (plan file paths read it).
    pub fn with_flavor(
        mut self,
        flavor: Arc<dyn AcpFlavor>,
        launch_env: Vec<(String, String)>,
    ) -> Self {
        self.hooks = Some(Hooks(flavor));
        self.launch_env = launch_env;
        self
    }

    pub fn next_ordinal(&self) -> u32 {
        self.ordinal
    }

    /// Reserve the next ordinal for an item the driver builds itself (subagents).
    pub fn take_ordinal(&mut self) -> u32 {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        ordinal
    }

    fn new_item_id(&mut self, kind: &str) -> ItemId {
        self.counter += 1;
        ItemId::new(format!("{}:{kind}:{}", self.turn_id, self.counter))
    }

    fn auto_review(&self, tool: &ToolState) -> Option<AutoReviewDecision> {
        // Trust the configured flavor, never the agent name or a driver claimed in metadata.
        if self.driver != "antigravity"
            || !matches!(
                self.hooks.as_ref()?.0.engine_driver(),
                EngineDriver::Antigravity
            )
        {
            return None;
        }
        let decision = tool
            .meta
            .as_ref()?
            .pointer("/antigravity/autoReview/decision")?
            .as_str()?;
        match decision {
            "auto_approve" => Some(AutoReviewDecision::Approved),
            "escalate" | "escalated" => Some(AutoReviewDecision::Escalated),
            "auto_deny" | "auto_reject" => Some(AutoReviewDecision::Denied),
            _ => None,
        }
    }

    fn item(
        &mut self,
        id: ItemId,
        tool: Option<&ToolState>,
        status: TurnItemStatus,
        title: Option<String>,
        started_ms: Option<i64>,
        body: TurnItemBody,
    ) -> TurnItem {
        let ordinal = self.ordinal;
        self.ordinal += 1;
        self.item_at(ordinal, id, tool, status, title, started_ms, body)
    }

    /// [Self::item] at an ordinal taken before (a tool shown running keeps its place).
    // discipline-allow: suppression-reason moved unchanged from items.rs
    #[allow(clippy::too_many_arguments)]
    fn item_at(
        &self,
        ordinal: u32,
        id: ItemId,
        tool: Option<&ToolState>,
        status: TurnItemStatus,
        title: Option<String>,
        started_ms: Option<i64>,
        body: TurnItemBody,
    ) -> TurnItem {
        let now = now_ms();
        TurnItem {
            id,
            thread_id: self.thread_id.clone(),
            run_id: None,
            provider_thread_id: Some(self.session_id.clone()),
            provider_turn_id: Some(self.turn_id.clone()),
            native_item_ref: Some(NativeItemRef {
                driver: self.driver.clone(),
                native_id: tool.map(|state| state.tool_call_id.clone()),
                strength: NativeRefStrength::Weak,
                fingerprint: None,
                ordinal: None,
                auto_review: tool.and_then(|state| self.auto_review(state)),
            }),
            parent_item_id: None,
            ordinal,
            status,
            title,
            started_at: started_ms.map(rfc3339_ms),
            completed_at: Some(rfc3339_ms(now)),
            updated_at: rfc3339_ms(now),
            body,
        }
    }

    fn completed(&self, item: TurnItem) -> EngineEvent {
        EngineEvent::ItemCompleted {
            turn_id: self.turn_id.clone(),
            item: Box::new(item),
            locator: None,
        }
    }

    pub(super) fn close_assistant(&mut self, out: &mut Vec<EngineEvent>) {
        self.close_assistant_with_phase(None, out);
    }

    pub(super) fn close_assistant_with_phase(
        &mut self,
        phase: Option<AssistantMessagePhase>,
        out: &mut Vec<EngineEvent>,
    ) {
        if let Some(mut segment) = self.assistant.take() {
            self.boundary_pending = false;
            self.text_withheld = false;
            // Text held back while it could still start an echo is reply text after all.
            let held = segment.echo.flush();
            segment.text.push_str(&held);
            if segment.text.trim().is_empty() {
                return;
            }
            if !self.answer.is_empty() {
                self.answer.push('\n');
            }
            self.answer.push_str(&segment.text);
            let message_id = MessageId::new(segment.item_id.as_str());
            let ordinal = segment.ordinal.unwrap_or_else(|| self.take_ordinal());
            let item = self.item_at(
                ordinal,
                segment.item_id,
                None,
                TurnItemStatus::Completed,
                None,
                Some(segment.started_ms),
                TurnItemBody::AssistantMessage {
                    phase,
                    delivery: None,
                    message_id,
                    text: segment.text,
                    attachments: None,
                    streaming: false,
                },
            );
            out.push(self.completed(item));
        }
    }

    /// The open assistant reply is finished: not held across a tool, not inside an unfinished
    /// markdown construct, and no tool other than `ignored_tools` (turn-holding timers) runs.
    fn open_reply_finished(&self, ignored_tools: &HashSet<String>) -> bool {
        self.assistant.as_ref().is_some_and(|segment| {
            segment.held.is_none()
                && !segment.scan.unfinished()
                && !self.has_running_tools_except(ignored_tools)
        })
    }

    /// Close the open assistant segment because reasoning starts. A finished, substantive reply
    /// ([goat2_contracts::is_substantive_assistant_reply_text]) is the answer the agent gave before
    /// it went on thinking (a steer it read, a wakeup), so it is stamped `FinalAnswer` and folding
    /// keeps it; thin narration ("Checking files.") and anything unfinished stay unphased.
    pub fn close_assistant_for_thought(
        &mut self,
        ignored_tools: &HashSet<String>,
        out: &mut Vec<EngineEvent>,
    ) {
        let final_answer = self.open_reply_finished(ignored_tools)
            && self.assistant.as_ref().is_some_and(|segment| {
                goat2_contracts::is_substantive_assistant_reply_text(&segment.text)
            });
        let phase = final_answer.then_some(AssistantMessagePhase::FinalAnswer);
        self.close_assistant_with_phase(phase, out);
    }

    pub(super) fn close_reasoning(&mut self, out: &mut Vec<EngineEvent>) {
        if let Some(segment) = self.reasoning.take() {
            self.boundary_pending = false;
            if segment.text.trim().is_empty() {
                return;
            }
            let ordinal = segment.ordinal.unwrap_or_else(|| self.take_ordinal());
            let item = self.item_at(
                ordinal,
                segment.item_id,
                None,
                TurnItemStatus::Completed,
                None,
                Some(segment.started_ms),
                TurnItemBody::Reasoning {
                    text: segment.text,
                    streaming: false,
                },
            );
            out.push(self.completed(item));
        }
    }

    /// Close streaming segments (a tool, request or notice comes next).
    pub fn close_segments(&mut self, out: &mut Vec<EngineEvent>) {
        self.close_reasoning(out);
        self.close_assistant(out);
    }

    /// v1 emitTool (adapter.ts:2480-2483): a tool closes only a segment without a `messageId`.
    /// Owner decision G19 (a deliberate v1 delta): such a segment that ends inside an unfinished
    /// markdown construct ([MarkdownScan]) is held open instead, so the text after the tool can
    /// finish it; it keeps its place above the tool row. A `tool_call_update` takes the same
    /// rule as a `tool_call` (v1 runs emitTool for both): a held segment is still unfinished, so
    /// an update of the tool it spans does not close it; a finished one closes as in v1.
    fn close_unnamed_segments(&mut self, out: &mut Vec<EngineEvent>) {
        for reasoning in [true, false] {
            let segment = if reasoning {
                self.reasoning.as_mut()
            } else {
                self.assistant.as_mut()
            };
            let Some(segment) = segment.filter(|s| s.message_id.is_none()) else {
                continue;
            };
            if segment.scan.unfinished() {
                segment.held.get_or_insert(0);
            } else if reasoning {
                self.close_reasoning(out);
            } else {
                self.close_assistant(out);
            }
        }
    }

    /// v1 appendText (adapter.ts:1509-1537) for the assistant or reasoning segment: another
    /// `messageId` closes the open one once intervening work happened (or for reasoning), while
    /// consecutive assistant `messageId`s with no intervening tool coalesce into one seamless
    /// reply so multi-step ACP responses are never split and folded (a prompt boundary in between
    /// splits them: the new message answers the steer). Returns the segment's item
    /// id, the live delta text to broadcast (omitted while only leading whitespace has arrived so
    /// whitespace-only segments never leak an orphaned live stream), and whether a held segment
    /// (owner decision G19) is now to close.
    fn append_segment(
        &mut self,
        reasoning: bool,
        text: &str,
        message_id: Option<String>,
        out: &mut Vec<EngineEvent>,
    ) -> (ItemId, Option<String>, bool) {
        let current = if reasoning {
            &self.reasoning
        } else {
            &self.assistant
        };
        let opens = current.is_none();
        let switches = current.as_ref().is_some_and(
            |s| matches!((&s.message_id, &message_id), (Some(open), Some(new)) if open != new),
        );
        let split_on_switch = switches
            && (reasoning
                || self.boundary_pending
                || self
                    .assistant
                    .as_ref()
                    .is_some_and(|segment| segment.work_intervened));
        let coalesce_switch = switches && !split_on_switch;
        if split_on_switch {
            if reasoning {
                self.close_reasoning(out);
            } else {
                self.close_assistant(out);
            }
        }
        if !reasoning && (switches || opens) {
            self.last_message.clear();
        }
        // Taken out while the text is added; it goes back at the end.
        let open = if reasoning {
            self.reasoning.take()
        } else {
            self.assistant.take()
        };
        let mut segment = match open {
            Some(segment) => segment,
            None => Segment {
                item_id: self.new_item_id(if reasoning { "reasoning" } else { "assistant" }),
                text: String::new(),
                started_ms: now_ms(),
                message_id: None,
                ordinal: None,
                scan: MarkdownScan::new(),
                held: None,
                work_intervened: false,
                image_follows: false,
                echo: Default::default(),
            },
        };
        // Only assistant segments coalesce.
        let effective_text = if coalesce_switch
            && segment.text.ends_with("\n\n")
            && let Some(trimmed) = text.strip_prefix("\n\n")
        {
            trimmed
        } else {
            text
        };
        self.step_ended = false;
        // An echoed prompt-template turn never becomes reply text (echo_guard.rs).
        let unechoed;
        let effective_text = if reasoning {
            effective_text
        } else {
            unechoed = segment.echo.push(&segment.text, effective_text);
            self.text_withheld = !unechoed.ends_with(|c| effective_text.ends_with(c));
            unechoed.as_str()
        };
        let had_visible = !segment.text.trim().is_empty();
        if segment.ordinal.is_none() && (had_visible || !effective_text.trim().is_empty()) {
            segment.ordinal = Some(self.take_ordinal());
        }
        if coalesce_switch || segment.message_id.is_none() {
            segment.message_id = message_id;
        }
        if segment.message_id.is_some() {
            // A named segment continues across tools as in v1; it is no longer held.
            segment.held = None;
        }
        segment.text.push_str(effective_text);
        segment.scan.feed(effective_text);
        let has_visible = !segment.text.trim().is_empty();
        let delta = if !has_visible {
            None
        } else if !had_visible {
            Some(segment.text.clone())
        } else if effective_text.is_empty() {
            None
        } else {
            Some(effective_text.to_owned())
        };
        let release = segment.held.as_mut().is_some_and(|held| {
            *held += effective_text.len();
            *held >= HOLD_MAX_BYTES || (!segment.scan.unfinished() && segment.scan.at_boundary())
        });
        let item_id = segment.item_id.clone();
        if reasoning {
            self.reasoning = Some(segment);
        } else {
            self.assistant = Some(segment);
            if self.last_message.len() <= LAST_MESSAGE_BYTES {
                self.last_message.push_str(text);
            }
            if !effective_text.trim().is_empty() {
                self.assistant_text_seq += 1;
                self.reply_ends_in_text = true;
            }
        }
        (item_id, delta, release)
    }

    /// The latest assistant message when the turn's output ends with it, with the line breaks around
    /// it. A long one is cut.
    pub fn last_reply(&self) -> Option<&str> {
        self.reply_ends_in_text
            .then_some(self.last_message.as_str())
    }

    /// Monotonic sequence of non-empty assistant text chunks observed in this turn.
    pub fn assistant_text_seq(&self) -> u64 {
        self.assistant_text_seq
    }

    pub fn tool(&self, tool_call_id: &str) -> Option<&ToolState> {
        self.tools.iter().find(|t| t.tool_call_id == tool_call_id)
    }

    /// True while any root-session tool call in this turn (other than `ignored` tool call ids,
    /// such as an in-progress native `schedule` timer) has not reached a terminal status.
    pub fn has_running_tools_except(&self, ignored: &HashSet<String>) -> bool {
        self.tools
            .iter()
            .any(|tool| !tool.is_terminal() && !ignored.contains(&tool.tool_call_id))
    }

    /// True when an open assistant segment currently ends inside an unfinished markdown construct
    /// (code fence, inline code, link, or URL), indicating streaming is mid-construct.
    pub fn has_unfinished_markdown(&self) -> bool {
        self.assistant
            .as_ref()
            .is_some_and(|segment| segment.scan.unfinished())
    }

    /// True while a reasoning segment is currently open (the model is still thinking).
    pub fn has_open_reasoning(&self) -> bool {
        self.reasoning.is_some()
    }

    /// What auto-accept knows of a call from this turn's updates: its kind and every path they
    /// named (v1 `autoAcceptPolicyRequest`'s tracked tool, autoAcceptEdits.ts:148-160).
    pub fn tracked_call(&self, tool_call_id: &str) -> (Option<String>, Option<ChangedPaths>) {
        let tool = self.tool(tool_call_id);
        let kind = tool.and_then(|t| t.kind.clone());
        let mut paths = tool.and_then(|t| t.changed_paths.clone());
        if self.chunk_paths_overflow {
            paths = Some(ChangedPaths::Unknown);
        } else if let Some(extra) = self.chunk_paths.get(tool_call_id) {
            paths = merge_changed_paths(paths, extra.clone());
        }
        (kind, paths)
    }

    pub fn tool_item_id(&self, tool_call_id: &str) -> ItemId {
        ItemId::new(format!("{}:tool:{tool_call_id}", self.turn_id))
    }

    /// The call its row is made from. Approvals read the call as it came.
    fn shown_call(&self, state: &ToolState) -> ToolState {
        let state = state.clone();
        if super::is_plain_driver(&self.driver) {
            state.into_plain(&self.redaction)
        } else {
            state
        }
    }

    fn tool_title(&self, state: &ToolState, body: &TurnItemBody) -> Option<String> {
        if state.is_screen {
            let from_meta = match body {
                TurnItemBody::DynamicTool { output_meta, .. } => output_meta
                    .as_deref()
                    .and_then(|m| m.screen_run.as_ref())
                    .and_then(|sr| sr.title.as_deref()),
                _ => None,
            };
            self.redaction
                .scrub_safe_cell_title(state.cell_title.as_deref())
                .or_else(|| self.redaction.scrub_safe_cell_title(from_meta))
                .or_else(|| Some("Screen tool".into()))
        } else if state.is_unresolved_goat_call {
            Some(goat2_contracts::UNRESOLVED_GOAT_CALL_TITLE.into())
        } else if state.is_code_run {
            self.redaction
                .scrub_safe_cell_title(state.cell_title.as_deref())
                .or_else(|| Some("Code mode".into()))
        } else {
            state.title.clone()
        }
    }

    fn write_tool(
        &mut self,
        index: usize,
        turn_end: Option<TurnItemStatus>,
        out: &mut Vec<EngineEvent>,
    ) {
        let state = self.shown_call(&self.tools[index]);
        if self.written_tools.contains(&state.tool_call_id) {
            return;
        }
        self.written_tools.push(state.tool_call_id.clone());
        let id = self.tool_item_id(&state.tool_call_id);
        let status = tool_status(&state, turn_end);
        let mut body = self.scrubbed_body(&state, tool_body(&state));
        // Images join the output after redaction, so the credential rules never rewrite image
        // bytes (the host stores them as thread blobs): the ones the flavor read from its own
        // folder, else the ones the result holds inline but the row dropped, else the workspace
        // image a read row names. A row already showing an image is left as it is, and screen and
        // code-run rows keep their own output rules (screen output is never kept).
        if state.is_terminal()
            && !state.is_screen
            && !state.is_unresolved_goat_call
            && !state.is_code_run
            && let TurnItemBody::DynamicTool {
                output,
                output_omitted: None | Some(false),
                ..
            } = &body
            && !output.as_ref().is_some_and(tool_media::has_inline_images)
        {
            let workspace_ref = self
                .workspace
                .as_ref()
                .map(|(written, root)| (written.as_path(), root));
            let mut images = match &self.hooks {
                Some(hooks) => {
                    hooks
                        .0
                        .tool_result_images_in_workspace(&self.session_id, workspace_ref, &state)
                }
                None => Vec::new(),
            };
            if images.is_empty() {
                images = inline_result_images(&state);
            }
            if images.is_empty()
                && let Some((written, root)) = &self.workspace
                && let Some(image) = workspace_read_image(&state, written, root)
            {
                images.push(image);
                if state.is_plain {
                    drop_read_note(&mut body);
                }
            }
            append_tool_images(&mut body, images);
        }
        let title = self.tool_title(&state, &body);
        // A tool shown running keeps the ordinal it took then (v1 resolveItemOrdinal).
        let ordinal = self
            .tool_ordinals
            .remove(&state.tool_call_id)
            .unwrap_or_else(|| self.take_ordinal());
        let item = self.item_at(
            ordinal,
            id,
            Some(&state),
            status,
            title,
            Some(state.started_ms),
            body,
        );
        out.push(self.completed(item));
    }

    /// Show a tool that is still running (v1 emitTool's running `turn_item.updated`,
    /// adapter.ts:2648-2843): once per call, never for a call already completed or failed
    /// (written), with the id, kind and title its completion uses and without output.
    fn start_tool(&mut self, index: usize, out: &mut Vec<EngineEvent>) {
        let state = &self.tools[index];
        if state.is_terminal()
            || self.written_tools.contains(&state.tool_call_id)
            || self.tool_ordinals.contains_key(&state.tool_call_id)
        {
            return;
        }
        let state = self.shown_call(state);
        let ordinal = self.take_ordinal();
        self.tool_ordinals
            .insert(state.tool_call_id.clone(), ordinal);
        let body = self.scrubbed_body(&state, started_tool_body(&state));
        let title = self.tool_title(&state, &body);
        let mut item = self.item_at(
            ordinal,
            self.tool_item_id(&state.tool_call_id),
            Some(&state),
            TurnItemStatus::Running,
            title,
            Some(state.started_ms),
            body,
        );
        item.completed_at = None;
        out.push(EngineEvent::ItemStarted {
            turn_id: self.turn_id.clone(),
            item: Box::new(item),
        });
    }

    /// Track a tool call seen outside `session/update` (a permission request's `toolCall`).
    /// It is not shown running here: v1 `beginApprovalRequest` (adapter.ts:4148-4215) projects the
    /// request, not the tool; the call's next `tool_call` / `tool_call_update` shows it.
    pub fn observe_tool_call(&mut self, tool_call: &Value) -> Option<ToolState> {
        let id = text_field(tool_call, "toolCallId")?;
        let index = match self.tools.iter().position(|t| t.tool_call_id == id) {
            Some(index) => index,
            None => {
                self.tools.push(ToolState {
                    tool_call_id: id,
                    started_ms: now_ms(),
                    ..ToolState::default()
                });
                self.tools.len() - 1
            }
        };
        self.tools[index].merge(tool_call);
        // v1 emitTool (adapter.ts:2485-2487) keeps the normalized state.
        if let Some(hooks) = &self.hooks {
            let merged = std::mem::take(&mut self.tools[index]);
            self.tools[index] = hooks.0.normalize_tool_call(merged);
        }
        Some(self.tools[index].clone())
    }
}
