//! Pure thread-list and thread-read pagination/filtering helpers (moved from
//! `goat2-host-core::core::thread_list`, host free).

use goat2_contracts::text::clamp_chars;
use goat2_contracts::{LogEvent, ProjectId, ThreadCard, ThreadId, ThreadKind};
use goat2_host_api::ThreadListArgs;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn card_matches_statuses(card: &ThreadCard, busy: bool, wanted: &[String]) -> bool {
    let card_status = serde_json::to_value(&card.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let outcome = card.latest_run_outcome.as_ref().and_then(|o| {
        serde_json::to_value(o)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
    });
    wanted.iter().any(|filter| match filter.as_str() {
        "running" | "busy" => busy || card_status == "running",
        "idle" => !busy && card_status == "idle",
        "needs_you" | "needsyou" => card.needs_you.is_some() || card_status == "needs_you",
        "completed" => !busy && outcome.as_deref() == Some("completed"),
        "failed" => card_status == "failed" || (!busy && outcome.as_deref() == Some("failed")),
        "cancelled" | "interrupted" => {
            !busy
                && matches!(
                    outcome.as_deref(),
                    Some("interrupted" | "stopped_by_person")
                )
        }
        other => card_status == other || outcome.as_deref() == Some(other),
    })
}

pub const THREAD_LIST_DEFAULT_LIMIT: u32 = 20;
pub const THREAD_LIST_MAX_LIMIT: u32 = 100;
/// Per-page serialized JSON budget for `thread.read` lines so one page of large messages
/// paginates cleanly instead of hitting the outbound MCP byte cap.
pub const THREAD_READ_PAGE_MAX_BYTES: usize = 24 * 1024;

pub fn thread_card_order(
    updated_at: &str,
    id: &str,
    other_updated_at: &str,
    other_id: &str,
) -> std::cmp::Ordering {
    other_updated_at
        .cmp(updated_at)
        .then_with(|| id.cmp(other_id))
}

pub fn sort_and_filter_thread_cards(
    mut cards: Vec<ThreadCard>,
    after: Option<&ThreadListCursor>,
) -> Vec<ThreadCard> {
    cards.sort_by(|a, b| {
        thread_card_order(&a.updated_at, a.id.as_str(), &b.updated_at, b.id.as_str())
    });
    if let Some(cursor) = after {
        cards.retain(|card| {
            thread_card_order(
                &cursor.updated_at,
                &cursor.id,
                &card.updated_at,
                card.id.as_str(),
            ) == std::cmp::Ordering::Less
        });
    }
    cards
}

pub fn is_message_view_event(event: &LogEvent) -> bool {
    match event {
        LogEvent::InputAccepted(_) | LogEvent::UserNotified(_) | LogEvent::ChildReported(_) => true,
        LogEvent::ItemCompleted(ic) => matches!(
            ic.item.body,
            goat2_contracts::TurnItemBody::UserMessage { .. }
                | goat2_contracts::TurnItemBody::AssistantMessage { .. }
                | goat2_contracts::TurnItemBody::ProposedPlan { .. }
        ),
        _ => false,
    }
}

pub fn is_activity_view_event(event: &LogEvent) -> bool {
    match event {
        LogEvent::RunStarted(_)
        | LogEvent::RunFinished(_)
        | LogEvent::RequestOpened(_)
        | LogEvent::RequestResolved(_)
        | LogEvent::ChildReported(_)
        | LogEvent::ThreadChanged(_) => true,
        LogEvent::ItemCompleted(ic) => !matches!(
            ic.item.body,
            goat2_contracts::TurnItemBody::UserMessage { .. }
                | goat2_contracts::TurnItemBody::AssistantMessage { .. }
        ),
        _ => false,
    }
}

pub fn log_event_run_id(event: &LogEvent) -> Option<goat2_contracts::RunId> {
    match event {
        LogEvent::RunStarted(e) => Some(e.run_id.clone()),
        LogEvent::RunAccepted(e) => Some(e.run_id.clone()),
        LogEvent::RunFinished(e) => Some(e.run_id.clone()),
        LogEvent::ItemCompleted(e) => Some(e.run_id.clone()),
        LogEvent::RequestOpened(e) => e.run_id.clone(),
        LogEvent::UserNotified(e) => e.run_id.clone(),
        _ => None,
    }
}

pub fn truncate_log_line_text(line: &mut goat2_contracts::LogLine, max_chars: usize) {
    match &mut line.event {
        LogEvent::InputAccepted(i) => {
            i.text = clamp_chars(&i.text, max_chars);
            if let Some(quote) = &mut i.quoted_message {
                quote.excerpt = clamp_chars(&quote.excerpt, max_chars);
                if let Some(selected) = &mut quote.selected_text {
                    *selected = clamp_chars(selected, max_chars);
                }
            }
        }
        LogEvent::UserNotified(u) => u.text = clamp_chars(&u.text, max_chars),
        LogEvent::ChildReported(c) => c.summary = clamp_chars(&c.summary, max_chars),
        LogEvent::ItemCompleted(ic) => match &mut ic.item.body {
            goat2_contracts::TurnItemBody::UserMessage { text, .. }
            | goat2_contracts::TurnItemBody::AssistantMessage { text, .. }
            | goat2_contracts::TurnItemBody::Reasoning { text, .. } => {
                *text = clamp_chars(text, max_chars);
            }
            goat2_contracts::TurnItemBody::ProposedPlan { markdown, .. } => {
                *markdown = clamp_chars(markdown, max_chars);
            }
            goat2_contracts::TurnItemBody::CommandExecution { input, output, .. } => {
                *input = clamp_chars(input, max_chars);
                if let Some(out) = output {
                    *out = clamp_chars(out, max_chars);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

/// Trim oldest lines from the front of an ascending `thread.read` page so the kept tail stays
/// within `max_bytes` while always preserving at least the newest 1 line for forward progress.
/// Returns `(kept_lines, trimmed_any)`.
pub fn cap_thread_read_lines(
    mut lines: Vec<goat2_contracts::LogLine>,
    max_bytes: usize,
) -> (Vec<goat2_contracts::LogLine>, bool) {
    if lines.len() <= 1 {
        return (lines, false);
    }
    let mut total_bytes = 0usize;
    let mut keep_count = 0usize;
    for line in lines.iter().rev() {
        let size = serde_json::to_vec(line).map(|v| v.len()).unwrap_or(0) + 1;
        if keep_count > 0 && total_bytes.saturating_add(size) > max_bytes {
            break;
        }
        total_bytes = total_bytes.saturating_add(size);
        keep_count += 1;
    }
    if keep_count >= lines.len() {
        return (lines, false);
    }
    let drop_count = lines.len() - keep_count;
    lines.drain(..drop_count);
    (lines, true)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadListCursor {
    pub updated_at: String,
    pub id: String,
}

fn sha256_thread_id(input: &str) -> ThreadId {
    let digest: String = Sha256::digest(input.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ThreadId::new(format!("thr_{}", &digest[..32]))
}

/// Derive caller- and peer-isolated candidate `ThreadId`s and the launch-receipt key for
/// read-only `thread.list(clientRequestId)` reconciliation.
pub fn client_request_candidate_ids(
    caller_thread_id: &ThreadId,
    peer_node_id: Option<&str>,
    key: &str,
) -> (Vec<ThreadId>, String) {
    let mut ids = Vec::new();
    let mut push_id = |id: ThreadId| {
        if !ids.contains(&id) {
            ids.push(id);
        }
    };
    let receipt_key = match peer_node_id {
        None => {
            push_id(ThreadId::new(format!(
                "thr_{}",
                goat2_host_kit::util::stable_id(&[caller_thread_id.as_str(), "thread.start", key])
            )));
            let local_key = format!("local:{caller_thread_id}:{key}");
            push_id(sha256_thread_id(&format!("local-launch\n{local_key}")));
            local_key
        }
        Some(peer_id) => {
            let dedupe_key = format!("{peer_id}:{caller_thread_id}:launch:{key}");
            push_id(sha256_thread_id(&format!("remote-launch\n{dedupe_key}")));
            dedupe_key
        }
    };
    (ids, receipt_key)
}

pub fn card_matches_list_filters(
    card: &ThreadCard,
    busy: bool,
    args: &ThreadListArgs,
    title_needle: Option<&str>,
    include_finished: bool,
    status_filters: Option<&[String]>,
) -> bool {
    if title_needle.is_some_and(|needle| !card.title.to_lowercase().contains(needle)) {
        return false;
    }
    if args
        .settled
        .is_some_and(|want| card.settled_at.is_some() != want)
    {
        return false;
    }
    if args
        .snoozed
        .is_some_and(|want| card.snoozed_until.is_some() != want)
    {
        return false;
    }
    if !include_finished && !busy {
        return false;
    }
    status_filters.is_none_or(|wanted| card_matches_statuses(card, busy, wanted))
}

pub fn card_visible_in_all_projects(
    card: &ThreadCard,
    include_subagents: Option<bool>,
    include_own_children_in_all: bool,
    owned: bool,
) -> bool {
    match include_subagents {
        Some(true) => true,
        Some(false) => card.kind != ThreadKind::Worker,
        None => card.kind != ThreadKind::Worker || (include_own_children_in_all && owned),
    }
}

pub fn parse_thread_list_cursor(raw: Option<&str>) -> Result<Option<ThreadListCursor>, ()> {
    match raw {
        Some(raw) => match serde_json::from_str::<ThreadListCursor>(raw) {
            Ok(cursor) if !cursor.id.is_empty() => Ok(Some(cursor)),
            _ => Err(()),
        },
        None => Ok(None),
    }
}

pub fn normalize_thread_list_statuses(args: &ThreadListArgs) -> Option<Vec<String>> {
    let mut norm = Vec::new();
    if let Some(single) = args.status.as_deref() {
        let s = single.trim().to_ascii_lowercase();
        if !s.is_empty() {
            norm.push(s);
        }
    }
    if let Some(list) = args.statuses.as_ref() {
        for raw in list {
            let s = raw.trim().to_ascii_lowercase();
            if !s.is_empty() && !norm.contains(&s) {
                norm.push(s);
            }
        }
    }
    (!norm.is_empty()).then_some(norm)
}

pub fn resolve_thread_list_scope<'a>(
    args: &'a ThreadListArgs,
    caller_project: Option<&'a ProjectId>,
    is_bot_caller: bool,
    has_workspace_filters: bool,
) -> (&'static str, Option<&'a ProjectId>, bool) {
    if args.all_projects == Some(true) {
        ("all_projects", None, false)
    } else if args.project_id.is_some() {
        ("project", args.project_id.as_ref(), false)
    } else if args.all_projects == Some(false) {
        if caller_project.is_some() {
            ("project", caller_project, false)
        } else {
            ("launched_by_self", None, true)
        }
    } else if is_bot_caller || caller_project.is_none() {
        ("all_projects", None, !has_workspace_filters)
    } else if has_workspace_filters {
        ("project", caller_project, false)
    } else {
        ("launched_by_self", None, true)
    }
}

pub fn thread_list_scope_hint(
    scope: &str,
    project_id: Option<&ProjectId>,
    total: usize,
    total_all_projects: usize,
) -> Option<String> {
    if scope == "all_projects" || total_all_projects <= total {
        return None;
    }
    let unit = |n: usize| if n == 1 { "thread" } else { "threads" };
    let message = match scope {
        "project" => {
            if let Some(pid) = project_id {
                format!(
                    "Showing project '{pid}' only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                    unit(total),
                    unit(total_all_projects),
                )
            } else {
                format!(
                    "Showing current project only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                    unit(total),
                    unit(total_all_projects),
                )
            }
        }
        _ => format!(
            "Showing threads launched by this thread only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
            unit(total),
            unit(total_all_projects),
        ),
    };
    Some(message)
}

pub struct ThreadListPageMeta<'a> {
    pub scope: &'a str,
    pub detail: &'a str,
    pub running: usize,
    pub total: usize,
    pub total_all_projects: usize,
    pub remaining_after_cursor: usize,
    pub hint: Option<&'a str>,
    pub max_bytes: usize,
}

/// Pack serialized thread-list entries into a single page bounded by `meta.max_bytes`.
pub fn pack_thread_list_page(
    meta: &ThreadListPageMeta<'_>,
    entries: Vec<(ThreadCard, Value, bool)>,
) -> Value {
    let candidate_count = entries.len();
    let build_payload = |packed: &[(ThreadCard, Value, bool)]| {
        let returned = packed.len();
        let has_more = returned < meta.remaining_after_cursor;
        let truncated_by_budget = returned < candidate_count;
        let next_cursor = has_more
            .then(|| {
                packed.last().and_then(|(card, _, _)| {
                    serde_json::to_string(&ThreadListCursor {
                        updated_at: card.updated_at.clone(),
                        id: card.id.as_str().to_owned(),
                    })
                    .ok()
                })
            })
            .flatten();
        let threads: Vec<Value> = packed.iter().map(|(_, item, _)| item.clone()).collect();
        let children: Vec<Value> = packed
            .iter()
            .filter(|(_, _, owned)| *owned)
            .map(|(_, item, _)| item.clone())
            .collect();
        let mut value = json!({
            "scope": meta.scope,
            "detail": meta.detail,
            "children": children,
            "threads": threads,
            "running": meta.running,
            "returned": returned,
            "total": meta.total,
            "totalAllProjects": meta.total_all_projects,
            "hasMore": has_more,
            "truncated": has_more,
            "truncatedByBudget": truncated_by_budget,
            "nextCursor": next_cursor,
        });
        if let Some(h) = meta.hint {
            value["hint"] = json!(h);
        }
        value
    };

    let mut packed: Vec<(ThreadCard, Value, bool)> = Vec::with_capacity(candidate_count);
    let mut used_bytes = build_payload(&[]).to_string().len() + 192;
    let mut children_count = 0usize;
    for (card, item, owned) in entries {
        let item_bytes = item.to_string().len();
        let mut added = item_bytes + usize::from(!packed.is_empty());
        if owned {
            added += item_bytes + usize::from(children_count > 0);
        }
        if !packed.is_empty() && used_bytes + added > meta.max_bytes {
            break;
        }
        used_bytes += added;
        if owned {
            children_count += 1;
        }
        packed.push((card, item, owned));
    }

    let mut payload = build_payload(&packed);
    while packed.len() > 1 && payload.to_string().len() > meta.max_bytes {
        packed.pop();
        payload = build_payload(&packed);
    }
    payload
}

/// Stamp `host` on a peer's `thread.list` response and trim items if needed to stay within `max_bytes`.
pub fn stamp_and_cap_remote_thread_list_page(
    mut value: Value,
    peer_node_id: &str,
    max_bytes: usize,
) -> Result<Value, &'static str> {
    let Some(obj) = value.as_object_mut() else {
        return Err("invalid_peer_response");
    };
    obj.insert("host".into(), json!(peer_node_id));
    if let Some(threads) = obj.get_mut("threads").and_then(Value::as_array_mut) {
        for item in threads {
            if let Some(item) = item.as_object_mut() {
                item.insert("host".into(), json!(peer_node_id));
            }
        }
    }
    while value.to_string().len() > max_bytes {
        let Some(threads) = value.get_mut("threads").and_then(Value::as_array_mut) else {
            break;
        };
        if threads.len() <= 1 {
            return Err("payload_too_large");
        }
        threads.pop();
        let last = threads.last().cloned().unwrap_or(Value::Null);
        let returned = threads.len();
        let next = json!({"updatedAt": last["updatedAt"], "id": last["threadId"]}).to_string();
        value["children"] = json!([]);
        value["returned"] = json!(returned);
        value["hasMore"] = json!(true);
        value["truncated"] = json!(true);
        value["truncatedByBudget"] = json!(true);
        value["nextCursor"] = json!(next);
    }
    Ok(value)
}

#[cfg(test)]
mod client_request_id_tests {
    use super::*;

    #[test]
    fn candidate_ids_strictly_isolate_local_and_remote_peer_namespaces() {
        let caller_a = ThreadId::new("thr_caller_a");
        let caller_b = ThreadId::new("thr_caller_b");

        let (local_a, local_key_a) = client_request_candidate_ids(&caller_a, None, "req-1");
        let (local_b, local_key_b) = client_request_candidate_ids(&caller_b, None, "req-1");
        let (peer1_a, peer1_key_a) =
            client_request_candidate_ids(&caller_a, Some("peer-1"), "req-1");
        let (peer2_a, peer2_key_a) =
            client_request_candidate_ids(&caller_a, Some("peer-2"), "req-1");

        assert_eq!(local_a.len(), 2);
        assert_eq!(local_key_a, "local:thr_caller_a:req-1");
        assert_eq!(local_key_b, "local:thr_caller_b:req-1");
        assert_eq!(peer1_a.len(), 1);
        assert_eq!(peer1_key_a, "peer-1:thr_caller_a:launch:req-1");
        assert_eq!(peer2_key_a, "peer-2:thr_caller_a:launch:req-1");

        for id in &local_a {
            assert!(!local_b.contains(id), "cross-caller local collision");
            assert!(!peer1_a.contains(id), "local vs peer-1 collision");
            assert!(!peer2_a.contains(id), "local vs peer-2 collision");
        }
        assert_ne!(peer1_a, peer2_a, "cross-peer collision");
    }
}
