//! Turn-item, request, legacy-line, and streaming-tail item builders for
//! `wire_project_thread_page_json` (`R-17C`).

use std::collections::HashSet;

use goat2_client_core::feed_projection::{
    ProjectedLogLine, ProjectedMessageRole, ProjectedRequestOpened, ProjectedRequestResolved,
    ProjectedTurnItem, is_placeholder_reply,
};
use goat2_client_core::mobile_ui_contracts::is_no_reply_suppressed;
use serde_json::{Map, Value};

use super::ProjectedThreadPageItem;
use super::prepass::{
    PrepassState, extract_attachments, extract_context_mentions, extract_timestamp_ms, line_seq,
    non_empty_trimmed, opt_str,
};

pub(super) fn is_work_turn_item(item: &ProjectedTurnItem) -> bool {
    !matches!(
        item,
        ProjectedTurnItem::UserMessage { .. }
            | ProjectedTurnItem::AssistantMessage { .. }
            | ProjectedTurnItem::ProposedPlan { .. }
            | ProjectedTurnItem::UserInputRequest { .. }
            | ProjectedTurnItem::ApprovalRequest { .. }
            | ProjectedTurnItem::SystemNotice { .. }
            | ProjectedTurnItem::Error { .. }
            | ProjectedTurnItem::Unknown { .. }
    )
}

pub(super) fn role_label(role: ProjectedMessageRole) -> &'static str {
    match role {
        ProjectedMessageRole::Human => "human",
        ProjectedMessageRole::Assistant => "assistant",
        ProjectedMessageRole::Agent => "agent",
        ProjectedMessageRole::System => "system",
        ProjectedMessageRole::Tool => "tool",
    }
}

// discipline-allow: suppression-reason internal builder taking prepass context without duplicating structs
#[allow(clippy::too_many_arguments)]
pub(super) fn build_completed_item(
    line: &ProjectedLogLine,
    item_id: &str,
    item: &ProjectedTurnItem,
    nested_obj: Option<&Map<String, Value>>,
    index: usize,
    run_id: Option<String>,
    timestamp_ms: Option<i64>,
    run_finished: bool,
    from_inherited: bool,
    suppress_placeholders: bool,
    prepass: &PrepassState,
) -> Option<ProjectedThreadPageItem> {
    let fallback_id = non_empty_trimmed(Some(item_id))
        .map(str::to_owned)
        .or_else(|| line.seq.map(|s| format!("seq-{s}")))
        .unwrap_or_else(|| format!("item-{index}"));
    let raw_attachments = nested_obj
        .and_then(|o| o.get("attachments"))
        .map(|v| extract_attachments(Some(v)))
        .unwrap_or_default();
    let raw_mentions = nested_obj
        .and_then(|o| o.get("contextRecords"))
        .map(|v| extract_context_mentions(Some(v)))
        .unwrap_or_default();

    let (
        id,
        event_kind,
        role,
        is_human,
        text,
        streaming,
        attachments,
        mentions,
        read_at_ms,
        host_request_id,
        is_notice_only,
    ) = match item {
        ProjectedTurnItem::UserMessage {
            role,
            is_human,
            message_id,
            text,
            ..
        } => {
            let msg_id = non_empty_trimmed(Some(message_id.as_str()))
                .map(str::to_owned)
                .unwrap_or_else(|| fallback_id.clone());
            let atts = if raw_attachments.is_empty() {
                prepass
                    .input_attachments_by_id
                    .get(&msg_id)
                    .or_else(|| prepass.input_attachments_by_id.get(&fallback_id))
                    .cloned()
                    .unwrap_or_default()
            } else {
                raw_attachments
            };
            if text.is_empty() && atts.is_empty() {
                return None;
            }
            let ctx = if raw_mentions.is_empty() {
                prepass
                    .context_mentions_by_input_id
                    .get(&msg_id)
                    .or_else(|| prepass.context_mentions_by_input_id.get(&fallback_id))
                    .cloned()
                    .unwrap_or_default()
            } else {
                raw_mentions
            };
            let read_at = prepass
                .read_at_ms_by_input_id
                .get(&msg_id)
                .or_else(|| prepass.read_at_ms_by_input_id.get(&fallback_id))
                .copied();
            (
                msg_id,
                "item_completed:user_message",
                role_label(*role),
                *is_human,
                text.clone(),
                false,
                atts,
                ctx,
                read_at,
                None,
                None,
            )
        }
        ProjectedTurnItem::AssistantMessage {
            text,
            streaming,
            suppressed_placeholder,
            ..
        } => {
            let suppressed =
                suppress_placeholders && (*suppressed_placeholder || is_no_reply_suppressed(text));
            if (text.trim().is_empty() || suppressed) && raw_attachments.is_empty() {
                return None;
            }
            (
                fallback_id,
                "item_completed:assistant_message",
                "assistant",
                false,
                text.clone(),
                if run_finished { false } else { *streaming },
                raw_attachments,
                raw_mentions,
                None,
                None,
                None,
            )
        }
        ProjectedTurnItem::ProposedPlan {
            markdown,
            streaming,
            ..
        } => {
            if markdown.trim().is_empty() {
                return None;
            }
            (
                fallback_id,
                "item_completed:proposed_plan",
                "assistant",
                false,
                markdown.clone(),
                if run_finished { false } else { *streaming },
                raw_attachments,
                raw_mentions,
                None,
                None,
                None,
            )
        }
        ProjectedTurnItem::ApprovalRequest {
            request_id,
            approvable,
            prompt,
            reason,
            ..
        } => {
            let resolved_req =
                resolve_host_request_id(run_id.as_deref(), &fallback_id, request_id, prepass);
            let body = prompt
                .clone()
                .or_else(|| reason.clone())
                .unwrap_or_default();
            (
                fallback_id,
                "item_completed:approval_request",
                "system",
                false,
                body,
                false,
                raw_attachments,
                raw_mentions,
                None,
                Some(resolved_req),
                Some(!approvable),
            )
        }
        ProjectedTurnItem::UserInputRequest {
            request_id,
            questions,
            ..
        } => {
            let resolved_req =
                resolve_host_request_id(run_id.as_deref(), &fallback_id, request_id, prepass);
            let body = questions
                .first()
                .map(|q| q.question.clone())
                .unwrap_or_default();
            (
                fallback_id,
                "item_completed:user_input_request",
                "system",
                false,
                body,
                false,
                raw_attachments,
                raw_mentions,
                None,
                Some(resolved_req),
                Some(false),
            )
        }
        _ => {
            let (kind, role, text, streaming) = summarize_other_turn_item(item, run_finished);
            (
                fallback_id,
                kind,
                role,
                false,
                text,
                streaming,
                raw_attachments,
                raw_mentions,
                None,
                None,
                None,
            )
        }
    };

    Some(ProjectedThreadPageItem {
        id,
        seq: line.seq,
        at: line.at.clone(),
        timestamp_ms,
        raw_type: line.raw_type.clone(),
        event_kind: event_kind.into(),
        role: role.into(),
        is_human,
        is_work_item: is_work_turn_item(item),
        clears_assistant_streaming: line.clears_assistant_streaming,
        streaming,
        from_inherited_history: from_inherited,
        run_id,
        text,
        read_at_ms,
        attachments,
        context_record_mention_ids: mentions,
        resolved: host_request_id.as_ref().map(|_| false),
        host_request_id,
        is_notice_only,
        resolution: None,
        projected_event: Some(line.event.clone()),
    })
}

fn summarize_other_turn_item(
    item: &ProjectedTurnItem,
    run_finished: bool,
) -> (&'static str, &'static str, String, bool) {
    match item {
        ProjectedTurnItem::Reasoning { text, streaming } => (
            "item_completed:reasoning",
            "tool",
            text.clone(),
            if run_finished { false } else { *streaming },
        ),
        ProjectedTurnItem::CommandExecution { input, .. } => (
            "item_completed:command_execution",
            "tool",
            input.clone(),
            false,
        ),
        ProjectedTurnItem::FileChange { file_name, .. } => (
            "item_completed:file_change",
            "tool",
            file_name.clone(),
            false,
        ),
        ProjectedTurnItem::DynamicTool {
            tool_summary,
            tool_name,
            ..
        } => (
            "item_completed:dynamic_tool",
            "tool",
            tool_summary
                .clone()
                .or_else(|| tool_name.clone())
                .unwrap_or_default(),
            false,
        ),
        ProjectedTurnItem::SystemNotice { message, .. } => (
            "item_completed:system_notice",
            "system",
            message.clone(),
            false,
        ),
        ProjectedTurnItem::Error { message, .. } => {
            ("item_completed:error", "system", message.clone(), false)
        }
        ProjectedTurnItem::WorkspacePreparation { error, reason, .. } => (
            "item_completed:workspace_preparation",
            "system",
            if error.is_empty() {
                reason.clone().unwrap_or_default()
            } else {
                error.clone()
            },
            false,
        ),
        ProjectedTurnItem::Subagent { prompt, .. } => {
            ("item_completed:subagent", "agent", prompt.clone(), false)
        }
        ProjectedTurnItem::ScreenCell { action, .. } => {
            ("item_completed:screen_cell", "tool", action.clone(), false)
        }
        ProjectedTurnItem::Compaction { summary, .. } => (
            "item_completed:compaction",
            "system",
            summary.clone().unwrap_or_default(),
            false,
        ),
        ProjectedTurnItem::Handoff { summary, .. } => (
            "item_completed:handoff",
            "system",
            summary.clone().unwrap_or_default(),
            false,
        ),
        ProjectedTurnItem::TodoList { explanation, .. } => (
            "item_completed:todo_list",
            "tool",
            explanation.clone().unwrap_or_default(),
            false,
        ),
        ProjectedTurnItem::WebSearch { patterns, .. } => (
            "item_completed:web_search",
            "tool",
            patterns.join(", "),
            false,
        ),
        ProjectedTurnItem::FileSearch { pattern, .. } => (
            "item_completed:file_search",
            "tool",
            pattern.clone().unwrap_or_default(),
            false,
        ),
        ProjectedTurnItem::Checkpoint { checkpoint_id, .. } => (
            "item_completed:checkpoint",
            "tool",
            checkpoint_id.clone(),
            false,
        ),
        ProjectedTurnItem::ThreadCreated {
            target_thread_id, ..
        } => (
            "item_completed:thread_created",
            "agent",
            target_thread_id.clone(),
            false,
        ),
        ProjectedTurnItem::Unknown { summary, .. } => (
            "item_completed:unknown",
            "assistant",
            summary.clone(),
            false,
        ),
        _ => ("item_completed", "assistant", String::new(), false),
    }
}

fn resolve_host_request_id(
    run_id: Option<&str>,
    item_id: &str,
    fallback_request_id: &str,
    prepass: &PrepassState,
) -> String {
    let key = (run_id.unwrap_or_default().to_owned(), item_id.to_owned());
    if let Some(mapped) = prepass.host_request_id_by_scoped_item.get(&key) {
        return mapped.clone();
    }
    if run_id.is_none()
        && let Some(mapped) = prepass.host_request_id_by_runless_item.get(item_id)
    {
        return mapped.clone();
    }
    if !fallback_request_id.is_empty() {
        fallback_request_id.to_owned()
    } else {
        item_id.to_owned()
    }
}

pub(super) fn build_request_opened_item(
    line: &ProjectedLogLine,
    request: &ProjectedRequestOpened,
    timestamp_ms: Option<i64>,
    active_run_id: Option<&str>,
    from_inherited: bool,
) -> ProjectedThreadPageItem {
    let text = if !request.summary.is_empty() {
        request.summary.clone()
    } else {
        request.context.clone().unwrap_or_default()
    };
    ProjectedThreadPageItem {
        id: format!("request-{}", request.request_id),
        seq: line.seq,
        at: line.at.clone(),
        timestamp_ms,
        raw_type: line.raw_type.clone(),
        event_kind: "request_opened".into(),
        role: "system".into(),
        is_human: false,
        is_work_item: false,
        clears_assistant_streaming: false,
        streaming: false,
        from_inherited_history: from_inherited,
        run_id: request
            .run_id
            .clone()
            .or_else(|| active_run_id.map(str::to_owned)),
        text,
        read_at_ms: None,
        attachments: Vec::new(),
        context_record_mention_ids: Vec::new(),
        host_request_id: Some(request.request_id.clone()),
        is_notice_only: Some(request.is_notice_only),
        resolved: Some(false),
        resolution: None,
        projected_event: Some(line.event.clone()),
    }
}

pub(super) fn insert_or_merge_item(
    incoming: ProjectedThreadPageItem,
    items: &mut Vec<ProjectedThreadPageItem>,
) {
    if let Some(ref req_id) = incoming.host_request_id
        && let Some(existing) = items
            .iter_mut()
            .find(|it| it.host_request_id.as_deref() == Some(req_id.as_str()))
    {
        if existing.text.len() < incoming.text.len() {
            existing.text = incoming.text;
        }
        if incoming.event_kind == "request_opened" {
            existing.projected_event = incoming.projected_event;
            existing.is_notice_only = incoming.is_notice_only;
        }
        if existing.run_id.is_none() {
            existing.run_id = incoming.run_id;
        }
        return;
    }
    items.push(incoming);
}

pub(super) fn apply_request_resolution(
    resolution: &ProjectedRequestResolved,
    items: &mut [ProjectedThreadPageItem],
) {
    for item in items.iter_mut() {
        if item.host_request_id.as_deref() == Some(resolution.request_id.as_str()) {
            item.resolved = Some(resolution.closes_pending);
            item.resolution = Some(resolution.clone());
        }
    }
}

pub(super) fn project_legacy_flat_line(
    entry: &Map<String, Value>,
    index: usize,
    from_inherited: bool,
) -> Option<ProjectedThreadPageItem> {
    let raw_type = opt_str(entry, "type")
        .or_else(|| opt_str(entry, "role"))
        .unwrap_or_default();
    let lower = raw_type.to_ascii_lowercase();
    let (role, is_human) = match lower.as_str() {
        "user" | "user_message" | "human" => ("human", true),
        "assistant" | "assistant_message" | "proposed_plan" => ("assistant", false),
        "tool" | "tool_call" | "command_execution" | "dynamic_tool" => ("tool", false),
        "system" | "system_notice" | "status" | "error" => ("system", false),
        _ => return None,
    };
    let text = ["text", "body", "content", "summary", "message"]
        .iter()
        .find_map(|k| opt_str(entry, k))
        .unwrap_or_default();
    let attachments = extract_attachments(entry.get("attachments"));
    if text.is_empty() && attachments.is_empty() {
        return None;
    }
    let seq = line_seq(entry);
    let id = opt_str(entry, "messageId")
        .or_else(|| opt_str(entry, "id"))
        .or_else(|| seq.map(|s| format!("seq-{s}")))
        .unwrap_or_else(|| format!("msg-{index}"));
    Some(ProjectedThreadPageItem {
        id,
        seq,
        at: opt_str(entry, "at"),
        timestamp_ms: extract_timestamp_ms(entry),
        raw_type,
        event_kind: format!("legacy:{lower}"),
        role: role.into(),
        is_human,
        is_work_item: role == "tool",
        clears_assistant_streaming: is_human,
        streaming: entry
            .get("streaming")
            .or_else(|| entry.get("isStreaming"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        from_inherited_history: from_inherited,
        run_id: opt_str(entry, "runId"),
        text,
        read_at_ms: None,
        attachments,
        context_record_mention_ids: extract_context_mentions(entry.get("contextRecords")),
        host_request_id: None,
        is_notice_only: None,
        resolved: None,
        resolution: None,
        projected_event: None,
    })
}

pub(super) fn apply_active_markdown_override(
    override_text: Option<&str>,
    saw_run_lifecycle: bool,
    has_open_run: bool,
    items: &mut Vec<ProjectedThreadPageItem>,
) {
    let Some(raw) = override_text else { return };
    let trimmed = raw.trim();
    if trimmed.is_empty() || (saw_run_lifecycle && !has_open_run) {
        return;
    }
    let covered = items.iter().any(|it| {
        if it.role != "assistant" || it.streaming {
            return false;
        }
        let body = it.text.trim();
        body == trimmed || body.starts_with(trimmed)
    });
    if let Some(last_streaming) = items
        .iter_mut()
        .rev()
        .find(|it| it.role == "assistant" && it.streaming)
    {
        last_streaming.text = raw.to_owned();
        last_streaming.streaming = true;
    } else if !covered && !is_placeholder_reply(trimmed) && !is_no_reply_suppressed(trimmed) {
        items.push(ProjectedThreadPageItem {
            id: "streaming-tail".into(),
            seq: None,
            at: None,
            timestamp_ms: None,
            raw_type: "assistant_streaming".into(),
            event_kind: "streaming_tail".into(),
            role: "assistant".into(),
            is_human: false,
            is_work_item: false,
            clears_assistant_streaming: false,
            streaming: true,
            from_inherited_history: false,
            run_id: None,
            text: raw.to_owned(),
            read_at_ms: None,
            attachments: Vec::new(),
            context_record_mention_ids: Vec::new(),
            host_request_id: None,
            is_notice_only: None,
            resolved: None,
            resolution: None,
            projected_event: None,
        });
    }
}

pub(super) fn collect_pending_request_ids(items: &[ProjectedThreadPageItem]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if let Some(ref req_id) = item.host_request_id
            && item.resolved != Some(true)
            && item.is_notice_only != Some(true)
            && seen.insert(req_id.clone())
        {
            out.push(req_id.clone());
        }
    }
    out
}
