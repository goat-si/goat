//! Pure thread-list and thread-read pagination/filtering helpers (moved from
//! `goat2-host-core::core::thread_list`, host free).

use goat2_contracts::text::clamp_chars;
use goat2_contracts::{LogEvent, ThreadCard};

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
        LogEvent::InputAccepted(i) => i.text = clamp_chars(&i.text, max_chars),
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
