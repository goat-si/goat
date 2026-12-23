// Parity-Pair: packages/goat2-client/src/usageLimitRecovery.ts
//! Usage limit recovery card projection.
//!
//! Follows `packages/goat2-client/src/usageLimitRecovery.ts`, with the ChatGPT plan guidance of
//! `apps/mobile/src/features/threads/UsageLimitRecoveryCard.tsx`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// The host's `context` on a usage limit request whose reset time the provider did not give.
pub const USAGE_LIMIT_UNKNOWN_RESET_CONTEXT: &str =
    "The provider did not say when this limit resets; GOAT checks again at the time shown.";
/// ChatGPT plan limit codes: `CHATGPT_USAGE_LIMIT_CODE` (`packages/shared/src/usageLimits.ts`) and the
/// Android name for it.
const CHATGPT_LIMIT_CODES: [&str; 2] = [
    "subscription_sharing_usage_limit_exceeded",
    "chatgpt_usage_limit",
];
/// The same for a limit that only a ChatGPT workspace admin can raise.
const CHATGPT_WORKSPACE_LIMIT_CODES: [&str; 2] = [
    "subscription_sharing_workplace_individual_usage_limit_exceeded",
    "chatgpt_workspace_usage_limit",
];
const DEFAULT_SUMMARY: &str = "The provider reached a usage limit.";

/// The usage limit card a thread shows now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedUsageLimitRecovery {
    /// The open request to dismiss; `None` when the host has nothing left to close.
    pub request_id: Option<String>,
    /// The run to retry.
    pub run_id: Option<String>,
    pub summary: String,
    pub reset_at: Option<String>,
    pub reset_unknown: bool,
    pub error_code: Option<String>,
    pub is_chatgpt_limit: bool,
    pub is_workspace_limit: bool,
    /// A reset time is known, so resuming then can be offered. The client compares it with its clock.
    pub can_schedule: bool,
    /// Only the ChatGPT plan guidance applies: the host has nothing to recover, so offer no retry or
    /// dismiss.
    pub guidance_only: bool,
}

type Entry = Map<String, Value>;

#[derive(Clone)]
struct OpenedLimit {
    request_id: String,
    generation: u64,
    run_id: Option<String>,
    summary: String,
    reset_at: Option<String>,
    reset_unknown: bool,
    error_code: Option<String>,
}

struct RunError {
    code: Option<String>,
    message: Option<String>,
    reset_at: Option<String>,
}

fn text(entry: &Entry, key: &str) -> Option<String> {
    let value = entry.get(key)?.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// Splits `usage_limit:<generation>:<runId>`; other ids (`usage_limit:session:...`) name no run.
fn parse_request_id(request_id: &str) -> Option<(u64, String)> {
    let (generation, run_id) = request_id.strip_prefix("usage_limit:")?.split_once(':')?;
    if generation.is_empty() || run_id.is_empty() || !generation.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((generation.parse().unwrap_or(u64::MAX), run_id.to_owned()))
}

fn opened_limit(request: &Entry) -> Option<OpenedLimit> {
    if text(request, "kind")? != "usage_limit" {
        return None;
    }
    let request_id = text(request, "requestId")?;
    let parsed = parse_request_id(&request_id);
    let details = request.get("usageLimit").and_then(Value::as_object);
    Some(OpenedLimit {
        generation: parsed.as_ref().map_or(0, |(generation, _)| *generation),
        run_id: parsed
            .map(|(_, run_id)| run_id)
            .or_else(|| text(request, "runId")),
        request_id,
        summary: text(request, "summary").unwrap_or_else(|| DEFAULT_SUMMARY.to_owned()),
        reset_at: text(request, "expiresAt")
            .or_else(|| text(request, "resetAt"))
            .or_else(|| details.and_then(|d| text(d, "resetAt"))),
        reset_unknown: text(request, "context").as_deref()
            == Some(USAGE_LIMIT_UNKNOWN_RESET_CONTEXT),
        error_code: text(request, "errorCode").or_else(|| details.and_then(|d| text(d, "code"))),
    })
}

fn run_error(item: &Entry) -> RunError {
    let failure = item.get("failure").and_then(Value::as_object);
    let field = |failure_key: &str, item_key: &str| {
        failure
            .and_then(|f| text(f, failure_key))
            .or_else(|| text(item, item_key))
    };
    RunError {
        code: field("code", "errorCode"),
        message: field("message", "message"),
        reset_at: field("resetAt", "resetAt"),
    }
}

#[derive(Default)]
struct LimitFold {
    /// Still open, oldest first.
    open: Vec<OpenedLimit>,
    /// Every request seen, oldest first; a checkpoint does not clear it.
    seen: Vec<OpenedLimit>,
    /// How a closed request ended, and at which line.
    closed: HashMap<String, (usize, String)>,
    active_run: Option<String>,
    /// The latest `run.finished` when it failed and no run started after it.
    failed_run: Option<(usize, String)>,
    last_error: HashMap<String, RunError>,
}

impl LimitFold {
    fn opened(&mut self, limit: OpenedLimit) {
        self.open.retain(|o| o.request_id != limit.request_id);
        self.seen.retain(|o| o.request_id != limit.request_id);
        self.closed.remove(&limit.request_id);
        self.seen.push(limit.clone());
        self.open.push(limit);
    }

    fn apply(&mut self, at: usize, entry: &Entry) {
        match entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "run.started" => {
                self.failed_run = None;
                self.active_run = text(entry, "runId");
            }
            "run.finished" => {
                self.active_run = None;
                self.failed_run = (text(entry, "outcome").as_deref() == Some("failed"))
                    .then(|| text(entry, "runId"))
                    .flatten()
                    .map(|run_id| (at, run_id));
            }
            "request.opened" | "request_opened" => {
                if let Some(limit) = opened_limit(entry) {
                    self.opened(limit);
                }
            }
            "request.resolved" | "request_resolved" => {
                if let Some(request_id) = text(entry, "requestId") {
                    self.open.retain(|o| o.request_id != request_id);
                    let outcome = text(entry, "outcome").unwrap_or_default();
                    self.closed.insert(request_id, (at, outcome));
                }
            }
            "checkpoint" => {
                // The fold is the host's own list of open requests at this line.
                let requests = entry
                    .get("fold")
                    .and_then(Value::as_object)
                    .and_then(|fold| fold.get("openRequests"))
                    .and_then(Value::as_array);
                if let Some(requests) = requests {
                    self.open.clear();
                    for limit in requests
                        .iter()
                        .filter_map(Value::as_object)
                        .filter_map(opened_limit)
                    {
                        self.opened(limit);
                    }
                }
            }
            "item.completed" => {
                if let Some(item) = entry.get("item").and_then(Value::as_object)
                    && text(item, "type").as_deref() == Some("error")
                    && let Some(run_id) = text(entry, "runId")
                        .or_else(|| text(item, "runId"))
                        .or_else(|| self.active_run.clone())
                {
                    self.last_error.insert(run_id, run_error(item));
                }
            }
            _ => {}
        }
    }

    fn card(&self, limit: &OpenedLimit, request_id: Option<String>) -> ProjectedUsageLimitRecovery {
        let run_id = limit
            .run_id
            .clone()
            .or_else(|| self.failed_run.as_ref().map(|(_, run_id)| run_id.clone()));
        let run_code = run_id
            .as_ref()
            .and_then(|run_id| self.last_error.get(run_id))
            .and_then(|error| error.code.clone());
        recovery(ProjectedUsageLimitRecovery {
            request_id,
            run_id,
            summary: limit.summary.clone(),
            reset_at: limit.reset_at.clone(),
            reset_unknown: limit.reset_unknown,
            error_code: run_code.or_else(|| limit.error_code.clone()),
            is_chatgpt_limit: false,
            is_workspace_limit: false,
            can_schedule: false,
            guidance_only: false,
        })
    }
}

/// Fills in what follows from the code and the reset time.
fn recovery(mut card: ProjectedUsageLimitRecovery) -> ProjectedUsageLimitRecovery {
    let code = card.error_code.as_deref().unwrap_or_default();
    card.is_workspace_limit = CHATGPT_WORKSPACE_LIMIT_CODES.contains(&code);
    card.is_chatgpt_limit = card.is_workspace_limit || CHATGPT_LIMIT_CODES.contains(&code);
    card.can_schedule = card.reset_at.is_some();
    card
}

/// Projects the usage limit card from a thread's own log lines, in any order.
///
/// 1. An open `usage_limit` request; one with a reset time first, then the highest generation, then the
///    newest.
/// 2. After a failed latest run, that run's newest limit request if the host withdrew it once the run had
///    failed (a provider switch).
/// 3. After a failed latest run whose last error is a ChatGPT plan limit, the guidance alone.
///
/// The lines must include the thread's newest ones: an older history page cannot know that a limit was
/// resolved later.
pub fn project_usage_limit_recovery(lines: &[&Entry]) -> Option<ProjectedUsageLimitRecovery> {
    let mut ordered: Vec<(u64, &Entry)> = lines
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let seq = entry.get("seq").and_then(Value::as_u64);
            (seq.unwrap_or(index as u64 + 1), *entry)
        })
        .collect();
    ordered.sort_by_key(|(seq, _)| *seq);
    let mut fold = LimitFold::default();
    for (at, (_, entry)) in ordered.iter().enumerate() {
        fold.apply(at, entry);
    }

    // `max_by_key` keeps the last of equal keys: the newest request.
    if let Some(active) = fold
        .open
        .iter()
        .max_by_key(|limit| (limit.reset_at.is_some(), limit.generation))
    {
        return Some(fold.card(active, Some(active.request_id.clone())));
    }

    let (failed_at, failed_run) = fold.failed_run.as_ref()?;
    if let Some(limit) = fold
        .seen
        .iter()
        .rev()
        .find(|limit| limit.run_id.as_ref() == Some(failed_run))
        && fold
            .closed
            .get(&limit.request_id)
            .is_some_and(|(at, outcome)| outcome == "withdrawn" && at > failed_at)
    {
        return Some(fold.card(limit, None));
    }

    let error = fold.last_error.get(failed_run)?;
    let card = recovery(ProjectedUsageLimitRecovery {
        request_id: None,
        run_id: Some(failed_run.clone()),
        summary: error
            .message
            .clone()
            .unwrap_or_else(|| DEFAULT_SUMMARY.to_owned()),
        reset_at: error.reset_at.clone(),
        reset_unknown: error.reset_at.is_none(),
        error_code: error.code.clone(),
        is_chatgpt_limit: false,
        is_workspace_limit: false,
        can_schedule: false,
        guidance_only: true,
    });
    card.is_chatgpt_limit.then_some(card)
}
