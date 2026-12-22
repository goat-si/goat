use std::collections::HashSet;

use goat2_contracts::{
    ContentStreamKind, ItemId, NoticeSeverity, PlanId, PlanStep, PlanStepStatus, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_api::EngineEvent;
use serde_json::{Value, json};

use super::TurnProjector;
use crate::items::segments::chunk_message_id;
use crate::policy::{changed_paths_of_tool_call, merge_changed_paths};
use crate::wire::text_field;

impl TurnProjector {
    /// Apply one normalized `update` object.
    pub fn apply(&mut self, update: &Value, out: &mut Vec<EngineEvent>) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "agent_message_chunk" | "agent_message" => {
                let Some(text) = content_text(update.get("content")) else {
                    return;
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
                    if let Some(assistant) = self.assistant.as_mut() {
                        assistant.work_intervened = true;
                    }
                }
                if self.observe_tool_call(update).is_none() {
                    return;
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
                let steps = plan_steps(update);
                let plan_id = self
                    .plan
                    .as_ref()
                    .map(|(id, _)| id.clone())
                    .unwrap_or_else(|| PlanId::new(format!("{}:plan", self.turn_id)));
                self.plan = Some((plan_id, steps));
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
        // v1 adapter.ts:1157-1192: trimmed, empty skipped, the same plan twice in a turn skipped; a
        // changed plan updates the turn's one proposed-plan item.
        let markdown = markdown.trim().to_owned();
        if markdown.is_empty() {
            return;
        }
        if self
            .proposed
            .as_ref()
            .is_some_and(|(_, _, _, last)| *last == markdown)
        {
            return;
        }
        self.close_segments(out);
        let (id, plan_id, ordinal) = match self.proposed.take() {
            Some((id, plan_id, ordinal, _)) => (id, plan_id, ordinal),
            None => {
                let id = ItemId::new(format!("{}:proposed-plan", self.turn_id));
                let ordinal = self.ordinal;
                self.ordinal += 1;
                (id.clone(), PlanId::new(id.as_str()), ordinal)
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
            self.write_tool(index, Some(open_tool_status.clone()), out);
        }
        if let Some((plan_id, steps)) = self.plan.take()
            && !steps.is_empty()
        {
            let id = ItemId::new(plan_id.as_str());
            let item = self.item(
                id,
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
    }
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
        "max_tokens" => Some("The agent stopped because its reply reached the output token limit."),
        "max_turn_requests" => {
            Some("The agent stopped because it reached its request limit for this turn.")
        }
        _ => None,
    }
}
