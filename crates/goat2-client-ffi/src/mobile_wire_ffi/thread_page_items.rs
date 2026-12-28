//! Turn-item, request, legacy-line, and streaming-tail item builders for
//! `wire_project_thread_page_json` (`R-17C`).

use std::collections::HashSet;

use goat2_client_core::feed_projection::{
    ProjectedLogEvent, ProjectedLogLine, ProjectedMessageRole, ProjectedRequestKind,
    ProjectedRequestOpened, ProjectedRequestResolved, ProjectedTurnItem,
    is_human_input_source_kind,
};
use goat2_client_core::internal_delivery::{
    is_suppressed_assistant_message, sanitize_assistant_reply,
};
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
            | ProjectedTurnItem::WorkspacePreparation { .. }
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

/// The reply text a person sees: without leaked echoes and envelopes, `None` when nothing is left or the
/// whole reply is silent. With `suppress_placeholders` off the text stays raw.
pub(super) fn visible_reply_text(
    text: &str,
    streaming: bool,
    suppress_placeholders: bool,
) -> Option<String> {
    let shown = if !suppress_placeholders {
        text.to_owned()
    } else if is_suppressed_assistant_message(text, streaming) {
        return None;
    } else {
        sanitize_assistant_reply(text, streaming)
    };
    (!shown.trim().is_empty()).then_some(shown)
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
            text, streaming, ..
        } => {
            let streaming = *streaming && !run_finished;
            let shown = visible_reply_text(text, streaming, suppress_placeholders);
            if shown.is_none() && raw_attachments.is_empty() {
                return None;
            }
            (
                fallback_id,
                "item_completed:assistant_message",
                "assistant",
                false,
                shown.unwrap_or_default(),
                streaming,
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

    let approval_exact = match item {
        ProjectedTurnItem::ApprovalRequest { exact, .. } => Some(*exact),
        _ => None,
    };
    let auto_review = match &line.event {
        ProjectedLogEvent::ItemCompleted { auto_review, .. } => *auto_review,
        _ => None,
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
        approval_exact,
        auto_review,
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
    has_inline_item: bool,
    timestamp_ms: Option<i64>,
    active_run_id: Option<&str>,
    from_inherited: bool,
) -> ProjectedThreadPageItem {
    let text = if !request.summary.is_empty() {
        request.summary.clone()
    } else {
        request.context.clone().unwrap_or_default()
    };
    let approval_exact = (request.kind == ProjectedRequestKind::Approval && has_inline_item)
        .then_some(request.exact);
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
        approval_exact,
        auto_review: None,
        resolved: Some(false),
        resolution: None,
        projected_event: Some(line.event.clone()),
    }
}

fn sync_projected_event_exact(event: Option<&mut ProjectedLogEvent>, approval_exact: Option<bool>) {
    let Some(exact_val) = approval_exact else {
        return;
    };
    match event {
        Some(ProjectedLogEvent::ItemCompleted {
            item: ProjectedTurnItem::ApprovalRequest { exact, .. },
            ..
        }) => {
            *exact = exact_val;
        }
        Some(ProjectedLogEvent::RequestOpened { request })
            if request.kind == ProjectedRequestKind::Approval =>
        {
            request.exact = exact_val;
        }
        _ => {}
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
        // Notice-only (e.g. `codex-hooks` or `usage_limit`) sticks monotonically once reported.
        if existing.is_notice_only == Some(true) || incoming.is_notice_only == Some(true) {
            existing.is_notice_only = Some(true);
        } else if existing.is_notice_only.is_none() {
            existing.is_notice_only = incoming.is_notice_only;
        }
        // Approval `exact` merges monotonically fail-closed: any explicit `false` wins.
        existing.approval_exact = match (existing.approval_exact, incoming.approval_exact) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), _) | (_, Some(true)) => Some(true),
            (None, None) => None,
        };
        if should_replace_request_event(
            existing.projected_event.as_ref(),
            incoming.projected_event.as_ref(),
        ) {
            existing.projected_event = incoming.projected_event;
        }
        sync_projected_event_exact(existing.projected_event.as_mut(), existing.approval_exact);
        if existing.run_id.is_none() {
            existing.run_id = incoming.run_id;
        }
        return;
    }
    items.push(incoming);
}

fn request_event_richness(event: Option<&ProjectedLogEvent>) -> usize {
    match event {
        Some(ProjectedLogEvent::RequestOpened { request }) => {
            request.questions.len()
                + request.approval_options.len()
                + request.decision_options.len()
                + usize::from(request.secret.is_some())
                + usize::from(request.handoff.is_some())
                + usize::from(request.provider_request_kind.is_some())
        }
        Some(ProjectedLogEvent::ItemCompleted { item, .. }) => match item {
            ProjectedTurnItem::UserInputRequest { questions, .. } => questions.len(),
            ProjectedTurnItem::ApprovalRequest { options, .. } => options.len() + 1,
            _ => 0,
        },
        _ => 0,
    }
}

fn should_replace_request_event(
    existing: Option<&ProjectedLogEvent>,
    incoming: Option<&ProjectedLogEvent>,
) -> bool {
    let Some(inc) = incoming else {
        return false;
    };
    let ex_score = request_event_richness(existing);
    let in_score = request_event_richness(Some(inc));
    if in_score != ex_score {
        return in_score > ex_score;
    }
    matches!(inc, ProjectedLogEvent::RequestOpened { .. })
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
    suppress_placeholders: bool,
    prepass: &PrepassState,
    active_run_id: Option<&str>,
) -> Option<ProjectedThreadPageItem> {
    let raw_type = opt_str(entry, "type")
        .or_else(|| opt_str(entry, "role"))
        .unwrap_or_default();
    let lower = raw_type.to_ascii_lowercase();
    let seq = line_seq(entry);
    let id = opt_str(entry, "messageId")
        .or_else(|| opt_str(entry, "id"))
        .or_else(|| seq.map(|s| format!("seq-{s}")))
        .unwrap_or_else(|| format!("msg-{index}"));
    let fallback_id = opt_str(entry, "id");

    let (role, is_human, read_at_ms, inherited_atts, inherited_mentions) = match lower.as_str() {
        "user" | "user_message" | "human" => {
            let (resolved_role, human) =
                resolve_flat_user_attribution(entry, &id, fallback_id.as_deref(), prepass);
            let read_at = prepass
                .read_at_ms_by_input_id
                .get(&id)
                .or_else(|| {
                    fallback_id
                        .as_deref()
                        .and_then(|fid| prepass.read_at_ms_by_input_id.get(fid))
                })
                .copied();
            let atts = prepass
                .input_attachments_by_id
                .get(&id)
                .or_else(|| {
                    fallback_id
                        .as_deref()
                        .and_then(|fid| prepass.input_attachments_by_id.get(fid))
                })
                .cloned()
                .unwrap_or_default();
            let mentions = prepass
                .context_mentions_by_input_id
                .get(&id)
                .or_else(|| {
                    fallback_id
                        .as_deref()
                        .and_then(|fid| prepass.context_mentions_by_input_id.get(fid))
                })
                .cloned()
                .unwrap_or_default();
            (resolved_role, human, read_at, atts, mentions)
        }
        "assistant" | "assistant_message" | "proposed_plan" => {
            ("assistant", false, None, Vec::new(), Vec::new())
        }
        "tool" | "tool_call" | "command_execution" | "dynamic_tool" => {
            ("tool", false, None, Vec::new(), Vec::new())
        }
        "system" | "system_notice" | "status" | "error" => {
            ("system", false, None, Vec::new(), Vec::new())
        }
        _ => return None,
    };
    let streaming = entry
        .get("streaming")
        .or_else(|| entry.get("isStreaming"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let raw_text = ["text", "body", "content", "summary", "message"]
        .iter()
        .find_map(|k| opt_str(entry, k))
        .unwrap_or_default();
    let text = if matches!(lower.as_str(), "assistant" | "assistant_message") {
        visible_reply_text(&raw_text, streaming, suppress_placeholders).unwrap_or_default()
    } else {
        raw_text
    };
    let own_attachments = extract_attachments(entry.get("attachments"));
    let attachments = if own_attachments.is_empty() {
        inherited_atts
    } else {
        own_attachments
    };
    if text.is_empty() && attachments.is_empty() {
        return None;
    }
    let own_mentions = extract_context_mentions(entry.get("contextRecords"));
    let context_record_mention_ids = if own_mentions.is_empty() {
        inherited_mentions
    } else {
        own_mentions
    };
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
        streaming,
        from_inherited_history: from_inherited,
        run_id: opt_str(entry, "runId").or_else(|| active_run_id.map(str::to_owned)),
        text,
        read_at_ms,
        attachments,
        context_record_mention_ids,
        host_request_id: None,
        is_notice_only: None,
        approval_exact: None,
        auto_review: None,
        resolved: None,
        resolution: None,
        projected_event: None,
    })
}

fn resolve_flat_user_attribution(
    entry: &Map<String, Value>,
    id: &str,
    fallback_id: Option<&str>,
    prepass: &PrepassState,
) -> (&'static str, bool) {
    let inherited = prepass
        .inherited_roles
        .get(id)
        .or_else(|| fallback_id.and_then(|fid| prepass.inherited_roles.get(fid)));
    let inherited_obj = inherited.and_then(Value::as_object);

    let from_kind = inherited
        .and_then(Value::as_str)
        .or_else(|| inherited_obj.and_then(|o| o.get("fromKind").and_then(Value::as_str)))
        .or_else(|| {
            entry
                .get("from")
                .and_then(Value::as_object)
                .and_then(|f| f.get("kind"))
                .and_then(Value::as_str)
        });
    let created_by = inherited_obj
        .and_then(|o| o.get("createdBy").and_then(Value::as_str))
        .or_else(|| entry.get("createdBy").and_then(Value::as_str));
    let creation_source = inherited_obj
        .and_then(|o| o.get("creationSource").and_then(Value::as_str))
        .or_else(|| entry.get("creationSource").and_then(Value::as_str));
    let sender_thread_id = entry
        .get("senderThreadId")
        .and_then(Value::as_str)
        .or_else(|| inherited_obj.and_then(|o| o.get("senderThreadId").and_then(Value::as_str)));

    if sender_thread_id.is_some_and(|s| !s.trim().is_empty()) {
        return ("agent", false);
    }
    if let Some(kind) = from_kind {
        match kind {
            "system" => return ("system", false),
            "child" => return ("agent", false),
            k if !k.is_empty() && !is_human_input_source_kind(k) => return ("system", false),
            _ => {}
        }
    }
    if let Some(actor) = created_by {
        match actor {
            "system" => return ("system", false),
            "agent" => return ("agent", false),
            "user" | "" => {}
            _ => return ("system", false),
        }
    }
    if let Some(source) = creation_source {
        match source {
            "mcp" => return ("agent", false),
            "server" | "provider" => return ("system", false),
            _ => {}
        }
    }
    ("human", true)
}

pub(super) fn apply_active_markdown_override(
    override_text: Option<&str>,
    saw_run_lifecycle: bool,
    has_open_run: bool,
    suppress_placeholders: bool,
    active_run_id: Option<&str>,
    items: &mut Vec<ProjectedThreadPageItem>,
) {
    let Some(raw) = override_text else { return };
    if saw_run_lifecycle && !has_open_run {
        return;
    }
    let Some(shown) = visible_reply_text(raw, true, suppress_placeholders) else {
        return;
    };
    let trimmed = shown.trim();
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
        last_streaming.text = shown;
        last_streaming.streaming = true;
    } else if !covered {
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
            run_id: active_run_id.map(str::to_owned),
            text: shown,
            read_at_ms: None,
            attachments: Vec::new(),
            context_record_mention_ids: Vec::new(),
            host_request_id: None,
            is_notice_only: None,
            approval_exact: None,
            auto_review: None,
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
