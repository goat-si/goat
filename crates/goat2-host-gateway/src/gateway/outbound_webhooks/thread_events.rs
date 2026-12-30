//! General thread events for outbound webhooks (B-07 v3): `thread.completed`, `thread.failed`,
//! `thread.needs_input` and `pr.updated`, from the same live log batches as the run events, and
//! the `safe_generic` payload filter. Like every kind, each is sent only to subscriptions that
//! list it.

use goat2_contracts::inline_marks::strip_inline_marks;
use goat2_contracts::{
    InputAccepted, InputSource, LogEvent, LogLine, RequestKind, RunOutcome, ThreadCard, ThreadId,
};
use serde_json::{Map, Value};

use super::{OutboundEvent, OutboundEventKind, bounded_text};

/// `client_request_id` prefix of the system inputs a pull request watch writes into a thread.
pub const PR_WATCH_INPUT_PREFIX: &str = "pr-watch:";

/// Data keys a `safe_generic` payload keeps: ids, kinds, states and counters. Everything else
/// (titles, summaries, failure reasons, board text, routine names) is dropped.
const GENERIC_KEYS: [&str; 19] = [
    "threadId",
    "threadKind",
    "botId",
    "parentThreadId",
    "runId",
    "outcome",
    "requestId",
    "requestKind",
    "inputId",
    "phase",
    "boardId",
    "eventId",
    "seq",
    "kind",
    "urgent",
    "routineId",
    "firingId",
    "dispatchStatus",
    "trigger",
];

fn context(thread_id: &ThreadId, card: &ThreadCard) -> Map<String, Value> {
    let mut data = Map::new();
    data.insert("threadId".into(), thread_id.as_str().into());
    data.insert(
        "threadKind".into(),
        serde_json::to_value(&card.kind).unwrap_or(Value::Null),
    );
    if let Some(bot) = &card.bot_id {
        data.insert("botId".into(), bot.as_str().into());
    }
    if let Some(parent) = &card.parent {
        data.insert("parentThreadId".into(), parent.thread_id.as_str().into());
    }
    data
}

/// Whether an input is a pull request watch update the host relayed (never a person's or an
/// agent's message that happens to reuse the prefix).
fn is_pr_watch_input(input: &InputAccepted) -> bool {
    matches!(input.from, InputSource::System)
        && input.kind.is_none()
        && input.created_by.is_none()
        && input.sender_thread_id.is_none()
        && input.creation_source.is_none()
        && input.client_request_id.starts_with(PR_WATCH_INPUT_PREFIX)
}

/// The general thread events one published log line carries.
pub fn thread_events_for_line(
    thread_id: &ThreadId,
    card: &ThreadCard,
    line: &LogLine,
    occurred_at_ms: u64,
    redact: &dyn Fn(&str) -> String,
) -> Vec<OutboundEvent> {
    let mut data = context(thread_id, card);
    let (kind, identity) = match &line.event {
        LogEvent::RunFinished(done) => {
            let kind = match done.outcome {
                RunOutcome::Completed => OutboundEventKind::ThreadCompleted,
                RunOutcome::Failed => OutboundEventKind::ThreadFailed,
                _ => return Vec::new(),
            };
            data.insert("runId".into(), done.run_id.as_str().into());
            data.insert(
                "outcome".into(),
                serde_json::to_value(&done.outcome).unwrap_or(Value::Null),
            );
            data.insert("title".into(), bounded_text(&card.title, redact).into());
            if kind == OutboundEventKind::ThreadFailed
                && let Some(reason) = &done.reason
            {
                data.insert("reason".into(), bounded_text(reason, redact).into());
            }
            (kind, done.run_id.as_str().to_owned())
        }
        LogEvent::RequestOpened(opened) if opened.kind != RequestKind::UsageLimit => {
            data.insert("requestId".into(), opened.request_id.as_str().into());
            data.insert(
                "requestKind".into(),
                serde_json::to_value(&opened.kind).unwrap_or(Value::Null),
            );
            if let Some(run) = &opened.run_id {
                data.insert("runId".into(), run.as_str().into());
            }
            // An approval keeps its text: it shows a command, exactly as it would run.
            let summary = match opened.kind {
                RequestKind::Approval => std::borrow::Cow::Borrowed(opened.summary.as_str()),
                _ => strip_inline_marks(&opened.summary),
            };
            data.insert("summary".into(), bounded_text(&summary, redact).into());
            (
                OutboundEventKind::ThreadNeedsInput,
                opened.request_id.as_str().to_owned(),
            )
        }
        LogEvent::InputAccepted(input) if is_pr_watch_input(input) => {
            let phase = input.client_request_id[PR_WATCH_INPUT_PREFIX.len()..]
                .split(':')
                .next()
                .filter(|phase| matches!(*phase, "progress" | "terminal"))
                .unwrap_or("update");
            data.insert("inputId".into(), input.input_id.as_str().into());
            data.insert("phase".into(), phase.into());
            data.insert("summary".into(), bounded_text(&input.text, redact).into());
            (
                OutboundEventKind::PrUpdated,
                input.input_id.as_str().to_owned(),
            )
        }
        _ => return Vec::new(),
    };
    vec![OutboundEvent::new(
        kind,
        &[thread_id.as_str(), &identity],
        occurred_at_ms,
        Value::Object(data),
    )]
}

/// The `safe_generic` view of an event's data: only [GENERIC_KEYS]; a board author keeps its
/// kind and member id.
pub(super) fn generic_data(data: &Value) -> Value {
    let Some(object) = data.as_object() else {
        return Value::Object(Map::new());
    };
    let mut out: Map<String, Value> = object
        .iter()
        .filter(|(key, _)| GENERIC_KEYS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(author) = object.get("author").and_then(Value::as_object) {
        let kept: Map<String, Value> = author
            .iter()
            .filter(|(key, _)| matches!(key.as_str(), "kind" | "memberId"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        out.insert("author".into(), Value::Object(kept));
    }
    Value::Object(out)
}

#[cfg(test)]
#[path = "thread_events_tests.rs"]
mod tests;
