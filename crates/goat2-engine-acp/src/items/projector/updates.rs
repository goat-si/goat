use std::collections::HashSet;

use goat2_contracts::{
    ContentStreamKind, ItemId, NoticeSeverity, PlanId, PlanStep, PlanStepStatus, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_api::{EngineEvent, tool_media};
use serde_json::{Value, json};

use super::{TurnProjector, put_tool_output};
use crate::items::body::{COMPACTION_TOOL_PREFIX, inline_result_images};
use crate::items::segments::chunk_message_id;
use crate::items::tool_text::tool_output_text;
use crate::items::{ToolState, now_ms};
use crate::policy::{changed_paths_of_tool_call, merge_changed_paths};
use crate::wire::{str_field, text_field};

/// The id of the tool state that holds what an agent's terminal printed
/// ([TurnProjector::terminal_output]). It is never a tool call of the agent, whose ids do not start
/// with a space ([COMPACTION_TOOL_PREFIX]).
const TERMINAL_TOOL_PREFIX: &str = " acp-agent-terminal:";
/// The terminals of an agent one turn keeps the output of. That of any further one is not shown.
const MAX_AGENT_TERMINALS: usize = 256;
/// The tool an image of the agent's reply is shown as, Codex's name for the images it makes: once a turn
/// is folded, clients still show the images of the tools they know as image makers.
const REPLY_IMAGE_TOOL: &str = "image_gen.imagegen";

impl TurnProjector {
    /// Apply one normalized `update` object.
    pub fn apply(&mut self, update: &Value, out: &mut Vec<EngineEvent>) {
        self.apply_update(update, out);
        if self.plan_changed {
            self.show_plan(str_field(update, "sessionUpdate") == Some("plan"), out);
        }
    }

    fn apply_update(&mut self, update: &Value, out: &mut Vec<EngineEvent>) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "agent_message_chunk" | "agent_message" => {
                let images = reply_images(update.get("content"));
                let Some(text) = content_text(update.get("content")) else {
                    return self.show_reply_images(images, out);
                };
                self.close_reasoning(out);
                let (item_id, delta, release) =
                    self.append_segment(false, &text, chunk_message_id(update), out);
                if let Some(delta) = delta {
                    out.push(EngineEvent::TextDelta {
                        turn_id: self.turn_id.clone(),
                        item_id,
                        text: delta,
                    });
                }
                // Before the reply's end: the host may hold a finished reply for its files, and takes work
                // after it as a sign that it was not the answer.
                self.show_reply_images(images, out);
                if release {
                    self.close_assistant(out);
                }
            }
            "agent_thought_chunk" | "agent_thought" => {
                let Some(text) = content_text(update.get("content")) else {
                    return;
                };
                // Callers that know the turn's turn-holding timers close the reply first with them
                // ignored; here every running tool keeps a reply unfinished.
                self.close_assistant_for_thought(&HashSet::new(), out);
                let (item_id, delta, release) =
                    self.append_segment(true, &text, chunk_message_id(update), out);
                if let Some(delta) = delta {
                    // Reasoning streams as reasoning (live UI, side chat), never as assistant text.
                    out.push(EngineEvent::ContentDelta {
                        turn_id: self.turn_id.clone(),
                        item_id,
                        stream_kind: ContentStreamKind::ReasoningText,
                        text: delta,
                    });
                }
                if release {
                    self.close_reasoning(out);
                }
            }
            "tool_call" | "tool_call_update" => {
                let Some(id) = text_field(update, "toolCallId") else {
                    return;
                };
                let already_projected =
                    self.tool_ordinals.contains_key(&id) || self.written_tools.contains(&id);
                if !already_projected {
                    self.close_unnamed_segments(out);
                    self.reply_ends_in_text = false;
                    self.last_message.clear();
                    if let Some(assistant) = self.assistant.as_mut() {
                        assistant.work_intervened = true;
                    }
                }
                let Some(tool) = self.observe_tool_call(update) else {
                    return;
                };
                self.link_terminals(&tool);
                if tool.is_terminal() {
                    self.show_terminal_output(&id);
                }
                self.after_tool_update(&id, out);
            }
            // v1 `trackChunkPaths` (autoAcceptEdits.ts:177-182, adapter.ts:4016-4023): a content
            // chunk that names files counts for auto-accept (GOAT 2 does not show chunk output).
            "tool_call_content_chunk" => {
                let (Some(id), Some(content)) =
                    (text_field(update, "toolCallId"), update.get("content"))
                else {
                    return;
                };
                let paths = changed_paths_of_tool_call(&json!({ "content": [content] }));
                if let Some(tool) = self.tools.iter_mut().find(|t| t.tool_call_id == id) {
                    tool.changed_paths = merge_changed_paths(tool.changed_paths.take(), paths);
                } else if let Some(merged) =
                    merge_changed_paths(self.chunk_paths.remove(&id), paths)
                {
                    if self.chunk_paths.len() >= crate::policy::MAX_UNREAD_TOOL_CALLS {
                        self.chunk_paths_overflow = true;
                        self.chunk_paths.clear();
                    } else {
                        self.chunk_paths.insert(id, merged);
                    }
                }
            }
            // v1 adapter.ts:4047-4087: background output Grok injects as user text (subagent end
            // notices in the same text are the tracker's).
            "user_message_chunk" => {
                let content = update.get("content");
                if content.and_then(|c| c.get("type")).and_then(Value::as_str) != Some("text") {
                    return;
                }
                if let Some(text) = content.and_then(|c| c.get("text")).and_then(Value::as_str) {
                    self.injected_user_text(text);
                }
            }
            "plan" => {
                let id = PlanId::new(format!("{}:plan", self.turn_id));
                let displaced = self.plan.as_ref().is_some_and(|(open, _)| *open != id);
                self.set_todo_plan(id, plan_steps(update), out);
                // After another list, the same steps are written again: the last list is the current one.
                self.plan_changed = displaced || !self.plan_is_written();
            }
            "plan_update" => {
                let Some(plan) = update.get("plan") else {
                    return;
                };
                if let Some(id) = text_field(plan, "planId") {
                    self.replace_plan(&id, plan, out);
                }
            }
            "plan_removed" => {
                if let Some(id) = text_field(update, "planId") {
                    self.remove_plan(&id);
                }
            }
            "compaction_update" | "compaction_summary_chunk" => {
                self.compaction(kind == "compaction_summary_chunk", update, out);
            }
            "terminal_output_chunk" => {
                if let (Some(id), Some(data)) =
                    (str_field(update, "terminalId"), str_field(update, "data"))
                {
                    self.terminal_output(id, data);
                }
            }
            "usage_update" => self.note_usage_update(),
            // v1 acpNoticeContent (noticeProjection.ts:14-24): title, then the description after a
            // blank line; severities other than info keep the warning treatment.
            "notice" => {
                let Some(title) = text_field(update, "title") else {
                    return;
                };
                self.close_segments(out);
                let message = match text_field(update, "description") {
                    Some(description) => format!("{title}\n\n{description}"),
                    None => title,
                };
                let severity = match update.get("severity").and_then(Value::as_str) {
                    Some("info") => Some(NoticeSeverity::Info),
                    _ => Some(NoticeSeverity::Warning),
                };
                let id = self.new_item_id("notice");
                let item = self.item(
                    id,
                    None,
                    TurnItemStatus::Completed,
                    None,
                    None,
                    TurnItemBody::SystemNotice { message, severity },
                );
                out.push(self.completed(item));
            }
            _ => {}
        }
    }

    /// Emit a system notice (unfinished stop reasons, auth hints).
    pub fn notice(&mut self, message: String, warning: bool, out: &mut Vec<EngineEvent>) {
        self.close_segments(out);
        self.notice_preserving_segments(message, warning, out);
    }

    /// The row for a stop reason with an [unfinished_stop_message]: an error for a content policy stop, a
    /// warning for a limit.
    pub fn unfinished_stop(&mut self, stop: &str, message: &str, out: &mut Vec<EngineEvent>) {
        if !goat2_engine_api::is_policy_refusal(stop) {
            return self.notice(message.to_owned(), true, out);
        }
        self.close_segments(out);
        let failure = goat2_engine_api::policy_refusal_failure(message.to_owned());
        let id = self.new_item_id("failure");
        let body = TurnItemBody::Error {
            failure,
            retry: None,
        };
        let item = self.item(id, None, TurnItemStatus::Failed, None, None, body);
        out.push(self.completed(item));
    }

    /// In-turn information does not decide the phase of the still-open reply.
    pub(crate) fn notice_preserving_segments(
        &mut self,
        message: String,
        warning: bool,
        out: &mut Vec<EngineEvent>,
    ) {
        let id = self.new_item_id("notice");
        let item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::SystemNotice {
                message,
                severity: Some(if warning {
                    NoticeSeverity::Warning
                } else {
                    NoticeSeverity::Info
                }),
            },
        );
        out.push(self.completed(item));
    }

    /// Record a proposed plan (v1 `captureProposedPlan`).
    pub fn proposed_plan(&mut self, markdown: String, out: &mut Vec<EngineEvent>) {
        let id = match &self.proposed {
            Some((id, ..)) => id.clone(),
            None => ItemId::new(format!("{}:proposed-plan", self.turn_id)),
        };
        self.proposed_plan_item(id, markdown, out);
    }

    /// [Self::proposed_plan] as the item `id`; another item's plan stays written as it is.
    fn proposed_plan_item(&mut self, id: ItemId, markdown: String, out: &mut Vec<EngineEvent>) {
        // v1 adapter.ts:1157-1192: trimmed, empty skipped, the same plan twice in a turn skipped; a
        // changed plan updates its item.
        let markdown = markdown.trim().to_owned();
        if markdown.is_empty() {
            return;
        }
        let current = self.proposed.take_if(|(current, ..)| *current == id);
        if let Some(same) = current.as_ref().filter(|(_, _, _, last)| *last == markdown) {
            self.proposed = Some(same.clone());
            return;
        }
        self.close_segments(out);
        let (plan_id, ordinal) = match current {
            Some((_, plan_id, ordinal, _)) => (plan_id, ordinal),
            None => {
                let ordinal = self.ordinal;
                self.ordinal += 1;
                (PlanId::new(id.as_str()), ordinal)
            }
        };
        self.proposed = Some((id.clone(), plan_id.clone(), ordinal, markdown.clone()));
        let mut item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::ProposedPlan {
                plan_id,
                markdown,
                streaming: false,
            },
        );
        // `item` took the next ordinal; the plan keeps the one it was first given.
        self.ordinal -= 1;
        item.ordinal = ordinal;
        out.push(self.completed(item));
    }

    /// v1 `lastProposedPlanMarkdown` (adapter.ts:1252-1258): the plan captured in this turn.
    pub fn last_proposed_plan(&self) -> Option<String> {
        self.proposed
            .as_ref()
            .map(|(_, _, _, markdown)| markdown.clone())
    }

    /// Close everything at the end of the prompt. Open tools take `open_tool_status`, and a tool
    /// shown running is closed under its id (v1 `terminalizeOpenRunOwnedItems`,
    /// adapter.ts:6301-6311).
    pub fn finish(&mut self, open_tool_status: TurnItemStatus, out: &mut Vec<EngineEvent>) {
        self.close_reasoning(out);
        let final_phase = (open_tool_status == TurnItemStatus::Completed
            && self
                .assistant
                .as_ref()
                .is_some_and(|segment| segment.held.is_none()))
        .then_some(goat2_contracts::AssistantMessagePhase::FinalAnswer);
        self.close_assistant_with_phase(final_phase, out);
        for index in 0..self.tools.len() {
            let id = self.tools[index].tool_call_id.clone();
            if id.starts_with(COMPACTION_TOOL_PREFIX) {
                self.settle_compaction_text(index, false);
            } else {
                self.show_terminal_output(&id);
            }
            self.write_tool(index, Some(open_tool_status.clone()), out);
        }
        self.write_plan(out);
        self.plan = None;
    }

    /// Images the agent sent in its reply, as a finished row: the host stores images only from a tool's
    /// output. The reply stays open, so text after them continues it.
    fn show_reply_images(&mut self, images: Vec<Value>, out: &mut Vec<EngineEvent>) {
        if images.is_empty() {
            return;
        }
        self.close_reasoning(out);
        self.assistant_text_seq += 1;
        let id = self.new_item_id("image");
        let item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            Some("Image".into()),
            None,
            TurnItemBody::DynamicTool {
                tool_name: Some(REPLY_IMAGE_TOOL.into()),
                input: json!({}),
                output: Some(Value::Array(images)),
                output_omitted: None,
                tool_summary: None,
                output_meta: None,
            },
        );
        out.push(self.completed(item));
    }

    /// Write the turn's todo list, if it has steps or replaces a written one that had.
    fn write_plan(&mut self, out: &mut Vec<EngineEvent>) {
        let Some((plan_id, steps)) = self.plan.clone() else {
            return;
        };
        let written = self.written_plans.get(&plan_id);
        if steps.is_empty() && written.is_none_or(|(_, before)| before.is_empty()) {
            return;
        }
        let ordinal = match written {
            Some((ordinal, _)) => *ordinal,
            None => self.take_ordinal(),
        };
        self.written_plans
            .insert(plan_id.clone(), (ordinal, steps.clone()));
        let item = self.item_at(
            ordinal,
            ItemId::new(plan_id.as_str()),
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::TodoList {
                plan_id,
                steps,
                explanation: None,
            },
        );
        out.push(self.completed(item));
    }

    /// The open list is written as it is now.
    fn plan_is_written(&self) -> bool {
        self.plan.as_ref().is_some_and(|(id, steps)| {
            (self.written_plans.get(id)).is_some_and(|(_, written)| written == steps)
        })
    }

    /// While the turn runs, write a plain `plan` whenever it changes: a finished row again under the same
    /// id, as Codex does. A running row would count as work the turn waits on, and the host would not say
    /// that the provider went silent. The first list waits for the next update when it arrives
    /// (`arrived`) beside a tool shown running, so that a turn ending there closes the tool first.
    /// A plan with an id is written when the turn ends: the agent can still remove it.
    fn show_plan(&mut self, arrived: bool, out: &mut Vec<EngineEvent>) {
        let first =
            (self.plan.as_ref()).is_some_and(|(id, _)| !self.written_plans.contains_key(id));
        if first && arrived && !self.tool_ordinals.is_empty() {
            return;
        }
        self.plan_changed = false;
        self.write_plan(out);
    }

    /// One todo list is open at a time: another plan's is written before this one.
    fn set_todo_plan(&mut self, id: PlanId, steps: Vec<PlanStep>, out: &mut Vec<EngineEvent>) {
        if self.plan.as_ref().is_some_and(|(open, _)| *open != id) {
            if !self.plan_is_written() {
                self.write_plan(out);
            }
            self.plan_changed = false;
        }
        self.plan = Some((id, steps));
    }

    fn todo_plan_id(&self, id: &str) -> PlanId {
        PlanId::new(format!("{}:plan:{id}", self.turn_id))
    }

    fn proposed_plan_id(&self, id: &str) -> ItemId {
        ItemId::new(format!("{}:proposed-plan:{id}", self.turn_id))
    }

    /// ACP `plan_update` (v1 runtimeModel.ts:1337-1387, `emitPlan` adapter.ts:2875-2970): the content
    /// replaces the whole plan `id`, also when its kind changes. Entries are a todo list, written when
    /// the turn ends; Markdown is a proposed plan. Content of an unknown kind only ends the earlier
    /// one.
    fn replace_plan(&mut self, id: &str, plan: &Value, out: &mut Vec<EngineEvent>) {
        match str_field(plan, "type") {
            Some("items") if plan.get("entries").is_some_and(Value::is_array) => {
                self.forget_proposed_plan(id);
                self.set_todo_plan(self.todo_plan_id(id), plan_steps(plan), out);
            }
            Some("markdown") if plan.get("content").is_some_and(Value::is_string) => {
                self.forget_todo_plan(id);
                let markdown = str_field(plan, "content").unwrap_or_default().to_owned();
                self.proposed_plan_item(self.proposed_plan_id(id), markdown, out);
            }
            Some("items" | "markdown") => {}
            _ => self.remove_plan(id),
        }
    }

    /// ACP `plan_removed`: a removal of an unknown plan changes nothing. A Markdown plan already shown
    /// stays in the timeline and is no longer the turn's current plan.
    fn remove_plan(&mut self, id: &str) {
        self.forget_todo_plan(id);
        self.forget_proposed_plan(id);
    }

    fn forget_todo_plan(&mut self, id: &str) {
        let plan_id = self.todo_plan_id(id);
        self.plan.take_if(|(open, _)| *open == plan_id);
    }

    fn forget_proposed_plan(&mut self, id: &str) {
        let item_id = self.proposed_plan_id(id);
        self.proposed.take_if(|(open, ..)| *open == item_id);
    }

    /// ACP `compaction_update` / `compaction_summary_chunk`. As in v1 (runtimeModel.ts:1445-1494,
    /// adapter.ts:2729-2742, 4032-4048) a compaction is a tool state of its own, so it is shown while
    /// it runs and written once, in its place, when it ends or the turn does. The state's content is
    /// the summary, its `rawOutput` the error and its name the driver ([crate::items::tool_body]).
    fn compaction(&mut self, chunk: bool, update: &Value, out: &mut Vec<EngineEvent>) {
        let Some(id) = str_field(update, "compactionId").filter(|id| !id.is_empty()) else {
            return;
        };
        let tool_call_id = format!("{COMPACTION_TOOL_PREFIX}{id}");
        if self.written_tools.contains(&tool_call_id) {
            return;
        }
        let index = match self
            .tools
            .iter()
            .position(|t| t.tool_call_id == tool_call_id)
        {
            Some(index) => index,
            None => {
                self.close_unnamed_segments(out);
                self.tools.push(ToolState {
                    tool_call_id,
                    title: Some("Compact context".into()),
                    kind: Some("think".into()),
                    status: Some("in_progress".into()),
                    name: Some(self.driver.clone()),
                    started_ms: now_ms(),
                    ..ToolState::default()
                });
                self.tools.len() - 1
            }
        };
        let room = self.output_room();
        let state = &mut self.tools[index];
        if chunk {
            if let Some(text) = content_text(update.get("content"))
                && state.raw_input.is_none()
            {
                if text.len() <= room {
                    put_tool_output(state, &text, true);
                } else {
                    leave_summary_out(state);
                }
            }
            return self.start_tool(index, out);
        }
        // An omitted field is unchanged and null clears it.
        match update.get("summary") {
            None => {}
            summary => {
                state.raw_input = None;
                match content_text(summary) {
                    Some(text) if text.len() <= room => put_tool_output(state, &text, false),
                    Some(_) => leave_summary_out(state),
                    None => state.content = None,
                }
            }
        }
        if let Some(error) = update.get("error") {
            state.raw_output = Some(error.clone()).filter(Value::is_string);
        }
        let ended = match str_field(update, "status") {
            Some("completed") => TurnItemStatus::Completed,
            Some("failed") => TurnItemStatus::Failed,
            Some("cancelled") => TurnItemStatus::Cancelled,
            _ => return self.start_tool(index, out),
        };
        self.settle_compaction_text(index, ended != TurnItemStatus::Completed);
        // A tool state has no "cancelled": the row takes that status, then the state only ended.
        if ended != TurnItemStatus::Cancelled {
            self.tools[index].status = str_field(update, "status").map(str::to_owned);
        }
        self.write_tool(index, Some(ended), out);
        self.tools[index].content = None;
        if !self.tools[index].is_terminal() {
            self.tools[index].status = Some("failed".into());
        }
    }

    /// How much more text the compactions and terminals of this turn may hold together until it is
    /// written.
    fn output_room(&self) -> usize {
        let held: usize = self
            .tools
            .iter()
            .map(|state| {
                if state.tool_call_id.starts_with(TERMINAL_TOOL_PREFIX) {
                    (state.raw_output.as_ref().and_then(Value::as_str)).map_or(0, str::len)
                } else if state.tool_call_id.starts_with(COMPACTION_TOOL_PREFIX) {
                    tool_output_text(state).map_or(0, |text| text.len())
                } else {
                    0
                }
            })
            .sum();
        self.output_read_max_bytes.saturating_sub(held)
    }

    /// Before a compaction is written: its text (the error of a `failed` one, else the summary) as
    /// one piece without the session's secrets, or none over the output bound.
    fn settle_compaction_text(&mut self, index: usize, failed: bool) {
        let state = &mut self.tools[index];
        if self.written_tools.contains(&state.tool_call_id) {
            return;
        }
        let error = state.raw_output.take().filter(|_| failed);
        let text = error
            .as_ref()
            .and_then(Value::as_str)
            .filter(|error| !error.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| tool_output_text(state));
        state.content = None;
        if let Some(text) = text.map(|text| self.redaction.scrub_output_text(&text))
            && text.len() <= self.output_read_max_bytes
        {
            put_tool_output(&mut self.tools[index], &text, false);
        }
    }

    /// ACP `terminal_output_chunk` (v1 `applyAcpAgentTerminalUpdate`, runtimeModel.ts:170-186):
    /// base64 bytes an agent's own terminal printed. They are kept in a finished tool state of the
    /// terminal (`rawOutput` the text, `rawInput` the bytes of a character still incomplete), which
    /// holds no turn open, and become the output of the tool that shows the terminal
    /// ([Self::show_terminal_output]) or a row of their own when none does, or when that tool was
    /// written before. Over [Self::output_room] they are left out as a whole (`rawOutput` null).
    fn terminal_output(&mut self, terminal: &str, data: &str) {
        use base64::Engine as _;
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
            return;
        };
        let Some(index) = self.terminal_state(terminal) else {
            return;
        };
        if (self.tools[index].name.as_ref()).is_some_and(|tool| self.written_tools.contains(tool)) {
            self.tools[index].name = None;
        }
        let room = self.output_room();
        let state = &mut self.tools[index];
        let Some(Value::String(text)) = &mut state.raw_output else {
            return;
        };
        let mut pending: Vec<u8> = state
            .raw_input
            .take()
            .and_then(|pending| serde_json::from_value(pending).ok())
            .unwrap_or_default();
        pending.extend(bytes);
        let rest = pending.split_off(complete_utf8_len(&pending));
        let printed = String::from_utf8_lossy(&pending);
        if printed.len() <= room {
            text.push_str(&printed);
            state.raw_input = (!rest.is_empty()).then(|| json!(rest));
        } else {
            state.raw_output = Some(Value::Null);
        }
    }

    /// The state of an agent's terminal, made on first sight. It counts as written, so it is no row
    /// unless [Self::show_terminal_output] makes it one. None over [MAX_AGENT_TERMINALS].
    fn terminal_state(&mut self, terminal: &str) -> Option<usize> {
        let id = format!("{TERMINAL_TOOL_PREFIX}{terminal}");
        if let Some(index) = self.tools.iter().position(|t| t.tool_call_id == id) {
            return Some(index);
        }
        let known = (self.tools.iter())
            .filter(|state| state.tool_call_id.starts_with(TERMINAL_TOOL_PREFIX))
            .count();
        if known >= MAX_AGENT_TERMINALS {
            return None;
        }
        self.written_tools.push(id.clone());
        self.tools.push(ToolState {
            tool_call_id: id,
            status: Some("completed".into()),
            raw_output: Some(json!("")),
            started_ms: now_ms(),
            ..ToolState::default()
        });
        Some(self.tools.len() - 1)
    }

    /// Remember that `tool` shows these terminals, so their output is no row of its own. A tool
    /// already written shows nothing more.
    fn link_terminals(&mut self, tool: &ToolState) {
        if self.written_tools.contains(&tool.tool_call_id) {
            return;
        }
        for terminal in shown_terminals(tool) {
            if let Some(index) = self.terminal_state(&terminal) {
                self.tools[index].name = Some(tool.tool_call_id.clone());
            }
        }
    }

    /// Before the tool `id` is written: what its terminals printed joins its content. The state of a
    /// terminal no tool shows becomes a command row (v1 `projectAgentTerminalUpdate`,
    /// adapter.ts:3344-3398, which writes it as `acp-agent-terminal:<id>` too).
    fn show_terminal_output(&mut self, id: &str) {
        let Some(index) = self.tools.iter().position(|t| t.tool_call_id == id) else {
            return;
        };
        if id.starts_with(TERMINAL_TOOL_PREFIX) {
            let state = &mut self.tools[index];
            if state.name.is_none() && state.raw_output != Some(json!("")) {
                state.kind = Some("execute".into());
                state.title = Some("Terminal".into());
                state.status = None;
                self.written_tools.retain(|written| written != id);
            }
            return;
        }
        if self.written_tools.iter().any(|written| written == id) {
            return;
        }
        for terminal in shown_terminals(&self.tools[index]) {
            // Taken: what the terminal prints from now on is not part of this tool's row.
            let printed = self
                .terminal_state(&terminal)
                .and_then(|state| self.tools[state].raw_output.replace(json!("")));
            let tool = &mut self.tools[index];
            let Some(Value::Array(content)) = &mut tool.content else {
                return;
            };
            match printed {
                // An entry of its own, so it stays apart from text the agent put there itself.
                Some(Value::String(text)) if !text.is_empty() => {
                    content.push(
                        json!({"type": "content", "content": {"type": "text", "text": text}}),
                    );
                    tool.output_put = true;
                }
                Some(Value::Null) => {
                    content.retain(|entry| str_field(entry, "type") != Some("content"));
                    tool.output_put = false;
                    tool.raw_output.get_or_insert(Value::Null);
                    return;
                }
                _ => {}
            }
        }
    }
}

/// A compaction whose summary is over the bound shows none, never a part: a set `rawInput` keeps
/// later chunks out until the agent replaces the summary.
fn leave_summary_out(state: &mut ToolState) {
    state.content = None;
    state.raw_input = Some(Value::Null);
}

/// The terminals a tool's content shows, each once.
fn shown_terminals(tool: &ToolState) -> Vec<String> {
    let mut ids = Vec::new();
    for entry in tool
        .content
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if str_field(entry, "type") == Some("terminal")
            && let Some(id) = str_field(entry, "terminalId")
            && !ids.iter().any(|known| known == id)
        {
            ids.push(id.to_owned());
        }
    }
    ids
}

/// How many of `bytes` come before a UTF-8 character that is cut off at the end.
fn complete_utf8_len(bytes: &[u8]) -> usize {
    let mut start = bytes.len().saturating_sub(3);
    while start < bytes.len() {
        match std::str::from_utf8(&bytes[start..]) {
            Err(error) if error.error_len().is_none() => return start + error.valid_up_to(),
            Err(_) => start += 1,
            Ok(_) => break,
        }
    }
    bytes.len()
}

/// Text of an ACP content block or ACP v2 array of content blocks (v1 `acpContentBlockDisplayText`).
pub fn content_text(content: Option<&Value>) -> Option<String> {
    let content = content?;
    if let Some(items) = content.as_array() {
        let joined: Vec<String> = items.iter().filter_map(content_block_text).collect();
        return (!joined.is_empty()).then(|| joined.join("\n"));
    }
    content_block_text(content)
}

fn content_block_text(content: &Value) -> Option<String> {
    match content.get("type").and_then(Value::as_str) {
        Some("text") | None => content
            .get("text")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_owned),
        Some("resource_link") => text_field(content, "uri"),
        _ => None,
    }
}

/// The images of an ACP content block or array of content blocks a client can show, as the blocks of a
/// tool's output and within its bounds.
fn reply_images(content: Option<&Value>) -> Vec<Value> {
    let blocks = match content {
        Some(Value::Array(blocks)) => blocks.as_slice(),
        Some(block) => std::slice::from_ref(block),
        None => &[],
    };
    let images: Vec<Value> = blocks
        .iter()
        .filter_map(tool_media::inline_image_block)
        .collect();
    if images.is_empty() {
        return images;
    }
    inline_result_images(&ToolState {
        raw_output: Some(Value::Array(images)),
        ..ToolState::default()
    })
}

/// Text of a `user_message_chunk` (single content block) or ACP v2 `user_message` (array of
/// content blocks).
pub fn user_message_text(content: Option<&Value>) -> Option<String> {
    let content = content?;
    if let Some(items) = content.as_array() {
        let joined: Vec<String> = items
            .iter()
            .filter_map(|block| content_text(Some(block)))
            .collect();
        return (!joined.is_empty()).then(|| joined.join("\n"));
    }
    content_text(Some(content))
}

fn plan_steps(update: &Value) -> Vec<PlanStep> {
    update
        .get("entries")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .enumerate()
                // v1 `emitPlan` (adapter.ts:2926-2931): a cancelled entry is no work left to do, and
                // a step has no such status.
                .filter(|(_, entry)| str_field(entry, "status") != Some("cancelled"))
                .filter_map(|(index, entry)| {
                    let text = text_field(entry, "content")?;
                    let status = match entry.get("status").and_then(Value::as_str) {
                        Some("in_progress") => PlanStepStatus::Running,
                        Some("completed") => PlanStepStatus::Completed,
                        _ => PlanStepStatus::Pending,
                    };
                    Some(PlanStep {
                        id: format!("step-{}", index + 1),
                        text,
                        status,
                        duration_anchor_at: None,
                        duration_ms: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// v1 `acpUnfinishedStopMessage` (unfinishedStop.ts:4-17).
pub fn unfinished_stop_message(stop_reason: &str) -> Option<&'static str> {
    match stop_reason {
        "refusal" => Some(
            "The agent refused this request. The agent's next turn won't include this message or its reply.",
        ),
        // Agents hand on their provider's own word for the same thing.
        reason if goat2_engine_api::is_policy_refusal(reason) => Some(
            "The agent stopped: the provider's content policy refused this request. Rephrase it or choose another model.",
        ),
        "max_tokens" => Some("The agent stopped because its reply reached the output token limit."),
        "max_turn_requests" => {
            Some("The agent stopped because it reached its request limit for this turn.")
        }
        _ => None,
    }
}
