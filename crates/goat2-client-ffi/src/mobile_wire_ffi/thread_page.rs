//! Stateless `HostFrame::Page` thread-page wire projector UniFFI export (`R-17C`).
//!
//! Wraps `goat2_client_core::feed_projection` (`classify_log_line`,
//! `extract_inherited_input_role`, `compute_history_pagination_state`,
//! `project_usage_limit_recovery`) and the reply rules of `goat2_client_core::internal_delivery`
//! (`is_suppressed_assistant_message`, `sanitize_assistant_reply`) into a single JSON projection export shared by iOS Swift and Android Kotlin.

use std::collections::{HashMap, HashSet};

use goat2_client_core::feed_projection::{
    PaginationNextAction, ProjectedAutoReviewDecision, ProjectedLogEvent, ProjectedLogLine,
    ProjectedMessageRole, ProjectedRequestResolved, ProjectedTodoListSnapshot,
    ProjectedUsageLimitRecovery, classify_log_line, compute_history_pagination_state,
    project_latest_todo_list, project_usage_limit_recovery,
};
use goat2_client_core::routing::WireMachineRef;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::FfiMobileWireError;

#[path = "thread_page_items.rs"]
mod items;
#[path = "thread_page_prepass.rs"]
mod prepass;

use items::{
    apply_active_markdown_override, apply_request_resolution, build_completed_item,
    build_request_opened_item, collect_pending_request_ids, insert_or_merge_item,
    is_work_turn_item, project_legacy_flat_line, role_label, visible_reply_text,
};
use prepass::{
    extract_attachments, extract_inherited_lines, extract_own_lines, extract_slash_commands,
    extract_timestamp_ms, line_seq, non_empty_trimmed, opt_str, parse_inherited_summary,
    parse_machine, run_prepass, sort_lines_by_seq_asc,
};

/// Schema version emitted by `wire_project_thread_page_json`.
pub const THREAD_PAGE_PROJECTION_SCHEMA_VERSION: i32 = 1;

const IGNORED_META_TYPES: &[&str] = &[
    "thread.created",
    "thread.changed",
    "run.started",
    "run.accepted",
    "run.finished",
    "item.started",
    "item.updated",
    "item.delta",
    "input.delivered",
    "input.changed",
    "input.steering",
    "input.steer_read",
    "input.cancelled",
    "input.dropped",
    "checkpoint",
    "goal.updated",
    "provider.switched",
    "session.cleared",
    "branch.switched",
    "child.started",
    "child.reported",
];

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ThreadPageProjectOptions {
    active_markdown_override: Option<String>,
    include_work_items: Option<bool>,
    order: Option<String>,
    inherited_input_roles: Option<Map<String, Value>>,
    suppress_placeholders: Option<bool>,
    keeps_list_across_runs: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageOrder {
    Chronological,
    NewestFirst,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectedRunBoundary {
    pub(super) run_id: String,
    pub(super) started_at_ms: Option<i64>,
    pub(super) finished_at_ms: Option<i64>,
    pub(super) outcome: Option<String>,
    pub(super) stopped_by: Option<String>,
    pub(super) reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectedSlashCommand {
    pub(super) name: String,
    pub(super) description: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectedPageCursors {
    min_seq: Option<u64>,
    max_seq: Option<u64>,
    oldest_seq: Option<u64>,
    newest_seq: Option<u64>,
    next_before_seq: Option<u64>,
    next_inherited_cursor: Option<Value>,
    next_inherited_cursor_json: Option<String>,
    next_action: String,
    has_more_local: bool,
    has_more_inherited: bool,
    inherited_status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectedInheritedSummary {
    pub(super) status: String,
    pub(super) detail: Option<String>,
    pub(super) segment_count: u32,
    pub(super) total_lines: u32,
    pub(super) next_cursor_json: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectedPageMetadata {
    thread_id: Option<String>,
    req_id: Option<String>,
    machine: Option<WireMachineRef>,
    has_open_run: bool,
    active_run_id: Option<String>,
    saw_run_lifecycle: bool,
    total_raw_lines: usize,
    own_line_count: usize,
    inherited_line_count: usize,
    projected_item_count: usize,
    run_boundaries: Vec<ProjectedRunBoundary>,
    pending_request_ids: Vec<String>,
    slash_commands: Vec<ProjectedSlashCommand>,
    inherited_history: Option<ProjectedInheritedSummary>,
    /// The usage limit card of this page's own lines. Current only on the newest page.
    usage_limit_recovery: Option<ProjectedUsageLimitRecovery>,
    /// Latest persisted `todo_list` checklist snapshot from this page's own lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    todo_list: Option<ProjectedTodoListSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectedThreadPageItem {
    pub(super) id: String,
    pub(super) seq: Option<u64>,
    pub(super) at: Option<String>,
    pub(super) timestamp_ms: Option<i64>,
    pub(super) raw_type: String,
    pub(super) event_kind: String,
    pub(super) role: String,
    pub(super) is_human: bool,
    pub(super) is_work_item: bool,
    pub(super) clears_assistant_streaming: bool,
    pub(super) streaming: bool,
    pub(super) from_inherited_history: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) run_id: Option<String>,
    pub(super) text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) read_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) attachments: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) context_record_mention_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) host_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) is_notice_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) approval_exact: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) auto_review: Option<ProjectedAutoReviewDecision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) resolved: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) resolution: Option<ProjectedRequestResolved>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) projected_event: Option<ProjectedLogEvent>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectedThreadPageOutput {
    schema_version: i32,
    items: Vec<ProjectedThreadPageItem>,
    cursors: ProjectedPageCursors,
    has_more: bool,
    next_before: Option<u64>,
    status: &'static str,
    metadata: ProjectedPageMetadata,
}

/// Project a raw `HostFrame::Page` (or wrapped `{"page": ...}`) JSON string into a normalized,
/// pagination-aware thread-page projection JSON ready for Swift & Kotlin clients.
#[uniffi::export]
pub fn wire_project_thread_page_json(
    raw_page_json: String,
    options_json: Option<String>,
) -> Result<String, FfiMobileWireError> {
    let options = parse_options(options_json.as_deref())?;
    let order = parse_order(options.order.as_deref())?;
    let include_work_items = options.include_work_items.unwrap_or(true);
    let suppress_placeholders = options.suppress_placeholders.unwrap_or(true);

    let root_val: Value =
        serde_json::from_str(&raw_page_json).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: e.to_string(),
        })?;
    let root = root_val
        .as_object()
        .ok_or_else(|| FfiMobileWireError::InvalidJson {
            reason: "expected JSON object for thread page".into(),
        })?;
    let page_obj = root.get("page").and_then(Value::as_object).unwrap_or(root);

    let inherited_val = page_obj
        .get("inheritedHistory")
        .or_else(|| root.get("inheritedHistory"));
    let inherited_lines = extract_inherited_lines(inherited_val);
    let own_lines = sort_lines_by_seq_asc(extract_own_lines(page_obj, root));

    let own_min_seq = own_lines
        .iter()
        .copied()
        .filter_map(line_seq)
        .filter(|&s| s > 0)
        .min();
    let own_max_seq = own_lines
        .iter()
        .copied()
        .filter_map(line_seq)
        .filter(|&s| s > 0)
        .max();

    let inherited_count = inherited_lines.len();
    let own_count = own_lines.len();
    let mut combined_lines: Vec<(&Map<String, Value>, bool)> =
        Vec::with_capacity(inherited_count + own_count);
    for l in &inherited_lines {
        combined_lines.push((l, true));
    }
    for l in &own_lines {
        combined_lines.push((l, false));
    }

    let prepass_state = run_prepass(
        &combined_lines,
        options.inherited_input_roles,
        suppress_placeholders,
    );
    let inherited_roles_json = if prepass_state.inherited_roles.is_empty() {
        None
    } else {
        serde_json::to_string(&prepass_state.inherited_roles).ok()
    };

    let mut projected_items: Vec<ProjectedThreadPageItem> =
        Vec::with_capacity(combined_lines.len());
    let mut own_todo_lines: Vec<ProjectedLogLine> = Vec::new();
    let mut latest_started_run_id: Option<String> = None;
    let mut resolutions_by_request_id: HashMap<String, ProjectedRequestResolved> = HashMap::new();
    let mut seen_stall_keys: HashSet<String> = HashSet::new();
    let mut active_run_id: Option<String> = None;
    let mut saw_run_lifecycle = false;

    for (index, &(entry, from_inherited)) in combined_lines.iter().enumerate() {
        // Reset run tracking at the inherited -> own boundary so a mid-run fork window never
        // leaves `hasOpenRun == true` on an idle child thread.
        if index == inherited_count && inherited_count > 0 {
            active_run_id = None;
            saw_run_lifecycle = false;
        }
        let line_json = serialize_normalized_line(entry)?;
        let needs_inherited_roles = line_needs_inherited_roles(entry);
        let roles_arg = if needs_inherited_roles {
            inherited_roles_json.as_deref()
        } else {
            None
        };
        let projected_line = match classify_log_line(&line_json, roles_arg) {
            Ok(line) => line,
            Err(_) => {
                if let Some(flat) = project_legacy_flat_line(
                    entry,
                    index,
                    from_inherited,
                    suppress_placeholders,
                    &prepass_state,
                    active_run_id.as_deref(),
                ) {
                    projected_items.push(flat);
                }
                continue;
            }
        };

        let timestamp_ms = extract_timestamp_ms(entry);
        match &projected_line.event {
            ProjectedLogEvent::RunLifecycle {
                event_type, run_id, ..
            } => {
                saw_run_lifecycle = true;
                if event_type == "run.started" {
                    if let Some(rid) = non_empty_trimmed(run_id.as_deref()) {
                        active_run_id = Some(rid.to_owned());
                        if !from_inherited {
                            latest_started_run_id = Some(rid.to_owned());
                        }
                    }
                } else if event_type == "run.finished" {
                    let finished_id = non_empty_trimmed(run_id.as_deref());
                    if finished_id.is_none()
                        || active_run_id.is_none()
                        || active_run_id.as_deref() == finished_id
                    {
                        active_run_id = None;
                    }
                }
            }
            ProjectedLogEvent::ChildLifecycle { .. } => {}
            ProjectedLogEvent::RequestResolved { resolution } => {
                resolutions_by_request_id.insert(resolution.request_id.clone(), resolution.clone());
                apply_request_resolution(resolution, &mut projected_items);
            }
            ProjectedLogEvent::InputAccepted {
                input_id,
                role,
                is_human,
                text,
                context_record_mention_ids,
                ..
            } => {
                let effective_id = non_empty_trimmed(Some(input_id.as_str()))
                    .or_else(|| non_empty_trimmed(entry.get("id").and_then(Value::as_str)));
                if let Some(id) = effective_id
                    && (prepass_state.covered_input_ids.contains(id)
                        || prepass_state.suppressed_input_ids.contains(id))
                {
                    continue;
                }
                let attachments = extract_attachments(entry.get("attachments"));
                if text.is_empty() && attachments.is_empty() {
                    continue;
                }
                let id = effective_id
                    .map(str::to_owned)
                    .or_else(|| projected_line.seq.map(|s| format!("seq-{s}")))
                    .unwrap_or_else(|| format!("msg-{index}"));
                let read_at_ms = prepass_state.read_at_ms_by_input_id.get(&id).copied();
                projected_items.push(ProjectedThreadPageItem {
                    id,
                    seq: projected_line.seq,
                    at: projected_line.at,
                    timestamp_ms,
                    raw_type: projected_line.raw_type,
                    event_kind: "input_accepted".into(),
                    role: role_label(*role).into(),
                    is_human: *is_human,
                    is_work_item: false,
                    clears_assistant_streaming: projected_line.clears_assistant_streaming,
                    streaming: false,
                    from_inherited_history: from_inherited,
                    run_id: active_run_id.clone(),
                    text: text.clone(),
                    read_at_ms,
                    attachments,
                    context_record_mention_ids: context_record_mention_ids.clone(),
                    host_request_id: None,
                    is_notice_only: None,
                    approval_exact: None,
                    auto_review: None,
                    resolved: None,
                    resolution: None,
                    projected_event: Some(projected_line.event),
                });
            }
            ProjectedLogEvent::UserNotified {
                run_id,
                role,
                text,
                stall,
                ..
            } => {
                let shown = visible_reply_text(text, false, suppress_placeholders);
                if stall.is_none() && shown.is_none() {
                    continue;
                }
                let shown = shown.unwrap_or_default();
                let trimmed = shown.trim();
                if let Some(st) = stall
                    && !seen_stall_keys.insert(st.dedup_key.clone())
                {
                    continue;
                }
                let effective_run_id = run_id.clone().or_else(|| active_run_id.clone());
                if *role == ProjectedMessageRole::Assistant
                    && !trimmed.is_empty()
                    && let Some(ref rid) = effective_run_id
                    && let Some(replies) = prepass_state.completed_assistant_texts_by_run.get(rid)
                    && replies_cover(trimmed, replies)
                {
                    continue;
                }
                let id = non_empty_trimmed(entry.get("id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .or_else(|| projected_line.seq.map(|s| format!("user-notified-seq-{s}")))
                    .unwrap_or_else(|| format!("user-notified-{index}"));
                projected_items.push(ProjectedThreadPageItem {
                    id,
                    seq: projected_line.seq,
                    at: projected_line.at,
                    timestamp_ms,
                    raw_type: projected_line.raw_type,
                    event_kind: "user_notified".into(),
                    role: role_label(*role).into(),
                    is_human: false,
                    is_work_item: false,
                    clears_assistant_streaming: false,
                    streaming: false,
                    from_inherited_history: from_inherited,
                    run_id: effective_run_id,
                    text: if trimmed.is_empty() && stall.is_some() {
                        "Worker stalled".into()
                    } else {
                        shown
                    },
                    read_at_ms: None,
                    attachments: Vec::new(),
                    context_record_mention_ids: Vec::new(),
                    host_request_id: None,
                    is_notice_only: None,
                    approval_exact: None,
                    auto_review: None,
                    resolved: None,
                    resolution: None,
                    projected_event: Some(projected_line.event),
                });
            }
            ProjectedLogEvent::ItemCompleted {
                item_id,
                run_id,
                item,
                ..
            } => {
                if !from_inherited
                    && matches!(
                        item,
                        goat2_client_core::feed_projection::ProjectedTurnItem::TodoList { .. }
                    )
                {
                    own_todo_lines.push(projected_line.clone());
                }
                if !include_work_items && is_work_turn_item(item) {
                    continue;
                }
                let effective_run_id = run_id.clone().or_else(|| active_run_id.clone());
                let nested_obj = entry.get("item").and_then(Value::as_object);
                let item_ts = nested_obj.and_then(extract_timestamp_ms).or(timestamp_ms);
                let run_finished = effective_run_id
                    .as_deref()
                    .is_some_and(|rid| prepass_state.finished_run_ids.contains(rid));

                if let Some(built) = build_completed_item(
                    &projected_line,
                    item_id,
                    item,
                    nested_obj,
                    index,
                    effective_run_id,
                    item_ts,
                    run_finished,
                    from_inherited,
                    suppress_placeholders,
                    &prepass_state,
                ) {
                    insert_or_merge_item(built, &mut projected_items);
                }
            }
            ProjectedLogEvent::RequestOpened { request } => {
                let has_inline_item = entry.get("item").is_some_and(Value::is_object);
                let item = build_request_opened_item(
                    &projected_line,
                    request,
                    has_inline_item,
                    timestamp_ms,
                    active_run_id.as_deref(),
                    from_inherited,
                );
                insert_or_merge_item(item, &mut projected_items);
            }
            ProjectedLogEvent::Other { raw_type } => {
                let lower = raw_type.to_ascii_lowercase();
                if IGNORED_META_TYPES.contains(&lower.as_str()) {
                    continue;
                }
                if let Some(flat) = project_legacy_flat_line(
                    entry,
                    index,
                    from_inherited,
                    suppress_placeholders,
                    &prepass_state,
                    active_run_id.as_deref(),
                ) {
                    projected_items.push(flat);
                }
            }
        }
    }

    for resolution in resolutions_by_request_id.values() {
        apply_request_resolution(resolution, &mut projected_items);
    }

    let has_open_run = active_run_id.is_some();
    apply_active_markdown_override(
        options.active_markdown_override.as_deref(),
        saw_run_lifecycle,
        has_open_run,
        suppress_placeholders,
        active_run_id.as_deref(),
        &mut projected_items,
    );

    let pending_request_ids = collect_pending_request_ids(&projected_items);
    let inherited_json_str = inherited_val.and_then(|v| serde_json::to_string(v).ok());

    let explicit_has_more = page_obj
        .get("hasMore")
        .and_then(Value::as_bool)
        .or_else(|| root.get("hasMore").and_then(Value::as_bool));
    let effective_local_min = if explicit_has_more == Some(false) {
        None
    } else {
        own_min_seq
    };
    let base_pagination =
        compute_history_pagination_state(effective_local_min, inherited_json_str.as_deref())?;

    let has_more_local = match explicit_has_more {
        Some(false) => false,
        Some(true) => own_min_seq.is_some_and(|s| s > 1),
        None => base_pagination.has_more_local,
    };
    let next_before_seq = if has_more_local { own_min_seq } else { None };
    let has_more_inherited = base_pagination.has_more_inherited;
    let has_more = has_more_local || has_more_inherited;
    let next_action = if next_before_seq.is_some() {
        "read_local_before"
    } else if base_pagination.next_inherited_cursor_json.is_some() {
        "read_inherited_cursor"
    } else if matches!(
        base_pagination.next_action,
        PaginationNextAction::ReadInheritedPending
    ) || base_pagination.inherited_status.as_deref() == Some("pending")
    {
        "read_inherited_pending"
    } else {
        "exhausted"
    }
    .to_owned();

    let next_inherited_cursor = base_pagination
        .next_inherited_cursor_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok());

    if order == PageOrder::NewestFirst {
        projected_items.reverse();
    }

    let status = if has_open_run {
        "running"
    } else if projected_items.is_empty() && own_count == 0 && inherited_count == 0 {
        "empty"
    } else {
        "idle"
    };

    let todo_list = project_latest_todo_list(
        &own_todo_lines,
        active_run_id
            .as_deref()
            .or(latest_started_run_id.as_deref()),
        has_open_run,
        options.keeps_list_across_runs.unwrap_or(false),
    );

    let output = ProjectedThreadPageOutput {
        schema_version: THREAD_PAGE_PROJECTION_SCHEMA_VERSION,
        cursors: ProjectedPageCursors {
            min_seq: own_min_seq,
            max_seq: own_max_seq,
            oldest_seq: own_min_seq,
            newest_seq: own_max_seq,
            next_before_seq,
            next_inherited_cursor,
            next_inherited_cursor_json: base_pagination.next_inherited_cursor_json,
            next_action,
            has_more_local,
            has_more_inherited,
            inherited_status: base_pagination.inherited_status,
        },
        has_more,
        next_before: next_before_seq,
        status,
        metadata: ProjectedPageMetadata {
            thread_id: opt_str(page_obj, "threadId").or_else(|| opt_str(root, "threadId")),
            req_id: opt_str(page_obj, "reqId").or_else(|| opt_str(root, "reqId")),
            machine: parse_machine(page_obj.get("machine").or_else(|| root.get("machine"))),
            has_open_run,
            active_run_id,
            saw_run_lifecycle,
            total_raw_lines: combined_lines.len(),
            own_line_count: own_count,
            inherited_line_count: inherited_count,
            projected_item_count: projected_items.len(),
            run_boundaries: prepass_state.run_boundaries,
            pending_request_ids,
            slash_commands: extract_slash_commands(page_obj, root, &own_lines),
            inherited_history: parse_inherited_summary(inherited_val),
            usage_limit_recovery: project_usage_limit_recovery(&own_lines),
            todo_list,
        },
        items: projected_items,
    };

    serde_json::to_string(&output).map_err(|e| FfiMobileWireError::InvalidJson {
        reason: e.to_string(),
    })
}

/// Whether the replies of a run already show all of a notification: one starts with it, or it is made of
/// them in order.
fn replies_cover(notification: &str, replies: &[String]) -> bool {
    let mut rest = notification;
    for reply in replies {
        if reply.starts_with(notification) {
            return true;
        }
        if let Some(after) = rest.strip_prefix(reply.as_str()) {
            rest = after.trim_start();
        }
    }
    rest.is_empty()
}

fn parse_options(raw: Option<&str>) -> Result<ThreadPageProjectOptions, FfiMobileWireError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ThreadPageProjectOptions::default());
    };
    let val: Value =
        serde_json::from_str(trimmed).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: format!("invalid options_json: {e}"),
        })?;
    if !val.is_object() {
        return Err(FfiMobileWireError::InvalidJson {
            reason: "options_json must be a JSON object".into(),
        });
    }
    serde_json::from_value(val).map_err(|e| FfiMobileWireError::InvalidJson {
        reason: format!("invalid options_json: {e}"),
    })
}

fn parse_order(raw: Option<&str>) -> Result<PageOrder, FfiMobileWireError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("chronological") => Ok(PageOrder::Chronological),
        Some("newest_first") => Ok(PageOrder::NewestFirst),
        Some(other) => Err(FfiMobileWireError::InvalidJson {
            reason: format!("unsupported order '{other}'; expected chronological or newest_first"),
        }),
    }
}

fn line_needs_inherited_roles(entry: &Map<String, Value>) -> bool {
    entry.get("type").and_then(Value::as_str) == Some("item.completed")
        && entry
            .get("item")
            .and_then(Value::as_object)
            .and_then(|item| item.get("type"))
            .and_then(Value::as_str)
            == Some("user_message")
}

fn serialize_normalized_line(entry: &Map<String, Value>) -> Result<String, FfiMobileWireError> {
    let normalized_type = match entry.get("type").and_then(Value::as_str) {
        Some("request_opened") => Some("request.opened"),
        Some("request_resolved") => Some("request.resolved"),
        _ => None,
    };
    if let Some(dot_type) = normalized_type {
        let mut cloned = entry.clone();
        cloned.insert("type".into(), Value::String(dot_type.to_owned()));
        serde_json::to_string(&cloned).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: e.to_string(),
        })
    } else {
        serde_json::to_string(entry).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: e.to_string(),
        })
    }
}

#[cfg(test)]
#[path = "thread_page_reply_tests.rs"]
mod reply_tests;
#[cfg(test)]
#[path = "thread_page_tests.rs"]
mod tests;
