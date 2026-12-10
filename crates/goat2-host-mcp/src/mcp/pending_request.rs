//! `pending_request.list`, `pending_request.read` and `pending_request.respond`: GOAT 1's paths and argument
//! shapes for a thread's open engine questions (goat origin/dev 916b5ccc1b2
//! `packages/contracts/src/agentSurface/entries/pending_request.ts` and `orchestratorMcp.ts`
//! `OrchestratorMcpPendingRequest*Input`), answered by the host's `decision.*` methods.
//!
//! A request is the decision item `pending:<threadId>:<requestId>`, so every rule `decision.*`
//! enforces holds here unchanged: a caller sees only its own thread and the worker threads it
//! started (here or on a machine it launched on), the asking thread never answers itself, a
//! question whose thread runs with more than the caller's runtime mode needs the person, and an
//! approval, sign-in, secret or handoff needs the person (`humanRequired`). This module adds a
//! second guard of its own: `respond` answers only an open question that does not need the
//! person, and refuses `decision` outright.
//!
//! GOAT 2 deltas: approvals are never answered here (GOAT 2 has no outside MCP client holding v1's
//! `orchestration:approve`); v1's `hosts` SSH fan-out, launcher filters, `respondedBy` and
//! `relayedFromUser` are not accepted (unknown fields are refused); `status` uses the inbox words
//! (open, answered, expired, withdrawn); `respond` answers `{threadId, requestId, status}`, not
//! v1's log sequence.

use async_trait::async_trait;
use goat2_contracts::{
    DecisionAnswerInput, DecisionApprovalAnswer, DecisionItem, DecisionSource, DecisionStatus,
    RequestKind,
};
use goat2_host_ports::bot::decisions::{DecisionListArgs, DecisionReadArgs};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult};

/// The paths this module answers.
pub const PENDING_REQUEST_PATHS: &[&str] = &[
    "pending_request.list",
    "pending_request.read",
    "pending_request.respond",
];

/// Whether `path` is one of [PENDING_REQUEST_PATHS].
pub fn handles(path: &str) -> bool {
    PENDING_REQUEST_PATHS.contains(&path)
}

/// One `decision.list` page (its maximum).
const LIST_PAGE: u32 = 100;
/// Pages read before an answer says `truncated`.
const LIST_MAX_PAGES: usize = 10;
/// v1 caps launched results at 100.
const LAUNCHED_MAX: usize = 100;
/// v1 `pendingResponseReasonError`.
const REASON_MESSAGE: &str = "Send reason with 1-2000 characters including non-whitespace text; it is shown to the user as response provenance.";

/// v1 `OrchestratorMcpPendingRequestListInput.scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingRequestScope {
    Thread,
    Launched,
}

/// `pending_request.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRequestListArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<PendingRequestScope>,
}

/// `pending_request.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRequestReadArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub request_id: String,
}

/// `pending_request.respond`. `reason` is checked as `decision.answer` checks it (trimmed, then 1 to
/// 2000 UTF-16 code units).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingRequestRespondArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Map<String, Value>>,
    /// Accepted only to refuse it with a clear reason: approvals need the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<DecisionApprovalAnswer>,
    pub reason: String,
}

/// The three host methods this module needs (a seam for its unit tests).
#[async_trait]
pub trait DecisionPort: Send + Sync {
    async fn list(&self, caller: &Caller, args: DecisionListArgs) -> SurfaceResult;
    async fn read(&self, caller: &Caller, args: DecisionReadArgs) -> SurfaceResult;
    async fn answer(&self, caller: &Caller, args: DecisionAnswerInput) -> SurfaceResult;
}

/// [DecisionPort] over the host.
pub struct HostDecisions<'a>(pub &'a dyn McpHost);

#[async_trait]
impl DecisionPort for HostDecisions<'_> {
    async fn list(&self, caller: &Caller, args: DecisionListArgs) -> SurfaceResult {
        self.0.decision_list(caller, args).await
    }
    async fn read(&self, caller: &Caller, args: DecisionReadArgs) -> SurfaceResult {
        self.0.decision_read(caller, args).await
    }
    async fn answer(&self, caller: &Caller, args: DecisionAnswerInput) -> SurfaceResult {
        self.0.decision_answer(caller, args).await
    }
}

fn invalid(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

fn human_required() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "human_required",
        "This request needs the person: approvals, sign-ins and questions above your runtime mode are answered in GOAT, never by an agent. Hand it over with decision.escalate or leave it to the person.",
        false,
    )
}

fn unexpected(what: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Internal,
        "internal",
        format!("unexpected {what} answer from the host"),
        false,
    )
}

/// A thread or request id that names exactly one decision item: not blank, no `:` (the item id
/// separator) and no control characters, at most 256 UTF-16 code units.
fn check_id(name: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty()
        || value.contains(':')
        || value.chars().any(char::is_control)
        || value.encode_utf16().count() > 256
    {
        return Err(format!(
            "{name} must be a non-empty id without ':' or control characters"
        ));
    }
    Ok(())
}

fn check_reason(reason: &str) -> Result<(), String> {
    let trimmed = reason.trim();
    if trimmed.is_empty() || trimmed.encode_utf16().count() > 2000 {
        return Err(REASON_MESSAGE.to_owned());
    }
    Ok(())
}

/// Argument checks the router runs before anything else (None: not one of these paths).
pub fn validate(path: &str, args: &Value) -> Option<Result<(), String>> {
    let checked = match path {
        "pending_request.list" => serde_json::from_value::<PendingRequestListArgs>(args.clone())
            .map_err(|e| e.to_string())
            .and_then(|a| check_list(&a)),
        "pending_request.read" => serde_json::from_value::<PendingRequestReadArgs>(args.clone())
            .map_err(|e| e.to_string())
            .and_then(|a| check_target(a.thread_id.as_deref(), &a.request_id)),
        "pending_request.respond" => {
            serde_json::from_value::<PendingRequestRespondArgs>(args.clone())
                .map_err(|e| e.to_string())
                .and_then(|a| {
                    check_target(a.thread_id.as_deref(), &a.request_id)?;
                    check_reason(&a.reason)?;
                    if a.answers.is_some() && a.decision.is_some() {
                        return Err("send answers or decision, not both".to_owned());
                    }
                    Ok(())
                })
        }
        _ => return None,
    };
    Some(checked)
}

fn check_list(a: &PendingRequestListArgs) -> Result<(), String> {
    if let Some(thread) = &a.thread_id {
        check_id("threadId", thread)?;
        if a.scope == Some(PendingRequestScope::Launched) {
            return Err("threadId lists one thread; omit it with scope launched".to_owned());
        }
    }
    Ok(())
}

fn check_target(thread: Option<&str>, request: &str) -> Result<(), String> {
    if let Some(thread) = thread {
        check_id("threadId", thread)?;
    }
    check_id("requestId", request)
}

/// Routes one call (the router has already run [validate]).
pub async fn dispatch(
    host: &dyn McpHost,
    caller: &Caller,
    path: &str,
    args: Value,
) -> SurfaceResult {
    let port = HostDecisions(host);
    let checked = validate(path, &args);
    if let Some(Err(message)) = checked {
        return invalid(message);
    }
    match path {
        "pending_request.list" => match serde_json::from_value(args) {
            Ok(a) => list(&port, caller, a).await,
            Err(e) => invalid(e.to_string()),
        },
        "pending_request.read" => match serde_json::from_value(args) {
            Ok(a) => read(&port, caller, a).await,
            Err(e) => invalid(e.to_string()),
        },
        "pending_request.respond" => match serde_json::from_value(args) {
            Ok(a) => respond(&port, caller, a).await,
            Err(e) => invalid(e.to_string()),
        },
        _ => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "unknown_path",
            "Unknown path",
            false,
        ),
    }
}

fn item_id(thread: &str, request: &str) -> String {
    format!("pending:{thread}:{request}")
}

/// The items of every page `decision.list` returns for one status, with what it could not read.
#[derive(Debug, Default)]
struct Collected {
    items: Vec<DecisionItem>,
    truncated: bool,
    unavailable_hosts: Vec<Value>,
    unreadable: Vec<Value>,
}

async fn collect(
    port: &dyn DecisionPort,
    caller: &Caller,
    status: Option<DecisionStatus>,
    host: Option<&str>,
) -> Result<Collected, SurfaceResult> {
    let mut out = Collected::default();
    let mut cursor = None;
    for page in 1..=LIST_MAX_PAGES {
        let args = DecisionListArgs {
            status,
            limit: Some(LIST_PAGE),
            cursor: cursor.take(),
            host: host.map(str::to_owned),
        };
        let value = match port.list(caller, args).await {
            SurfaceResult::Ok { value, .. } => value,
            other => return Err(other),
        };
        let items: Vec<DecisionItem> = serde_json::from_value(value["items"].clone())
            .map_err(|_| unexpected("decision list"))?;
        out.items.extend(items);
        for (from, into) in [
            ("unavailableHosts", &mut out.unavailable_hosts),
            ("unreadable", &mut out.unreadable),
        ] {
            for v in value[from].as_array().into_iter().flatten() {
                if !into.contains(v) {
                    into.push(v.clone());
                }
            }
        }
        let next = value["nextCursor"].as_str().map(str::to_owned);
        if value["truncated"] != true || next.is_none() {
            return Ok(out);
        }
        if page == LIST_MAX_PAGES {
            out.truncated = true;
        }
        cursor = next;
    }
    Ok(out)
}

/// The engine request a `pending:` item projects (None for a durable decision).
fn pending_of(item: &DecisionItem) -> Option<&goat2_contracts::DecisionPending> {
    (item.source == DecisionSource::PendingRequest)
        .then_some(item.pending.as_ref())
        .flatten()
}

/// A user-input question (v1 lists only these; approvals and other person-only asks are left out).
fn is_question(item: &DecisionItem) -> bool {
    pending_of(item).is_some() && item.kind == Some(RequestKind::Question)
}

fn extras(value: &mut Value, collected: &Collected) {
    if !collected.unavailable_hosts.is_empty() {
        value["unavailableHosts"] = json!(collected.unavailable_hosts);
    }
    if !collected.unreadable.is_empty() {
        value["unreadable"] = json!(collected.unreadable);
    }
}

pub async fn list(
    port: &dyn DecisionPort,
    caller: &Caller,
    args: PendingRequestListArgs,
) -> SurfaceResult {
    let collected = match collect(port, caller, None, args.host.as_deref()).await {
        Ok(c) => c,
        Err(e) => return e,
    };
    match args.scope.unwrap_or(PendingRequestScope::Thread) {
        PendingRequestScope::Thread => {
            let thread = args
                .thread_id
                .clone()
                .unwrap_or_else(|| caller.thread_id.to_string());
            let ids: Vec<&str> = collected
                .items
                .iter()
                .filter(|i| is_question(i))
                .filter_map(pending_of)
                .filter(|p| p.thread_id.as_str() == thread)
                .map(|p| p.request_id.as_str())
                .collect();
            let mut value = json!({ "requestIds": ids });
            if let Some(host) = &args.host {
                value["host"] = json!(host);
            }
            if collected.truncated {
                value["truncated"] = json!(true);
            }
            extras(&mut value, &collected);
            SurfaceResult::ok(value)
        }
        PendingRequestScope::Launched => {
            let questions: Vec<Value> = collected
                .items
                .iter()
                .filter(|i| is_question(i))
                .filter(|i| pending_of(i).is_some_and(|p| p.thread_id != caller.thread_id))
                .filter_map(launched_question)
                .collect();
            let truncated = collected.truncated || questions.len() > LAUNCHED_MAX;
            let questions: Vec<Value> = questions.into_iter().take(LAUNCHED_MAX).collect();
            let mut value = json!({
                "questions": questions,
                "truncated": truncated,
                "unavailableHosts": collected.unavailable_hosts,
            });
            if let Some(host) = &args.host {
                value["host"] = json!(host);
            }
            if !collected.unreadable.is_empty() {
                value["unreadable"] = json!(collected.unreadable);
            }
            SurfaceResult::ok(value)
        }
    }
}

fn launched_question(item: &DecisionItem) -> Option<Value> {
    let pending = pending_of(item)?;
    let mut q = json!({
        "host": item.machine.as_ref().map(|m| m.node_id.clone()),
        "threadId": pending.thread_id,
        "title": item.from.thread_title.clone().unwrap_or_else(|| item.title.clone()),
        "requestId": pending.request_id,
        "questions": pending.questions,
        "humanRequired": item.human_required,
    });
    if let Some(machine) = &item.machine {
        q["machine"] = json!(machine);
    }
    if item.truncated {
        q["truncated"] = json!(true);
    }
    Some(q)
}

/// The item named by `thread`/`request`, if `value` carries exactly that engine request.
fn matching(item: DecisionItem, thread: &str, request: &str) -> Option<DecisionItem> {
    let p = pending_of(&item)?;
    (p.thread_id.as_str() == thread && p.request_id.as_str() == request).then_some(item)
}

fn status_word(status: DecisionStatus) -> &'static str {
    match status {
        DecisionStatus::Open => "open",
        DecisionStatus::Answered => "answered",
        DecisionStatus::Expired => "expired",
        DecisionStatus::Withdrawn => "withdrawn",
    }
}

fn rendered(item: &DecisionItem, host: Option<&str>) -> SurfaceResult {
    let Some(pending) = pending_of(item) else {
        return unexpected("decision read");
    };
    let mut value = json!({
        "threadId": pending.thread_id,
        "requestId": pending.request_id,
        "title": item.title,
        "status": status_word(item.status),
        "questions": pending.questions,
        "humanRequired": item.human_required,
    });
    if let Some(approval) = &pending.approval {
        value["approval"] = json!(approval);
    }
    if item.status != DecisionStatus::Open {
        if let Some(by) = item
            .answered_by_label
            .as_ref()
            .or(item.answered_by.as_ref())
        {
            value["respondedBy"] = json!(by);
        }
        if let Some(answer) = &item.answer {
            value["answer"] = json!(answer);
        }
        value["resolvedAt"] = json!(item.updated_at);
    }
    if let Some(host) = host {
        value["host"] = json!(host);
    }
    if item.truncated {
        value["truncated"] = json!(true);
    }
    SurfaceResult::ok(value)
}

/// The open item, or the error `decision.read` gave (`decision_not_found` when it is not open or
/// not the caller's to see).
async fn open_item(
    port: &dyn DecisionPort,
    caller: &Caller,
    thread: &str,
    request: &str,
    host: Option<&str>,
) -> Result<DecisionItem, SurfaceResult> {
    let args = DecisionReadArgs {
        id: item_id(thread, request),
        host: host.map(str::to_owned),
    };
    match port.read(caller, args).await {
        SurfaceResult::Ok { value, .. } => {
            serde_json::from_value::<DecisionItem>(value["item"].clone())
                .ok()
                .and_then(|item| matching(item, thread, request))
                .ok_or_else(|| unexpected("decision read"))
        }
        other => Err(other),
    }
}

fn not_found(result: &SurfaceResult) -> bool {
    matches!(result, SurfaceResult::Error { error } if error.reason == "decision_not_found")
}

pub async fn read(
    port: &dyn DecisionPort,
    caller: &Caller,
    args: PendingRequestReadArgs,
) -> SurfaceResult {
    let thread = args
        .thread_id
        .clone()
        .unwrap_or_else(|| caller.thread_id.to_string());
    let host = args.host.as_deref();
    let missing = match open_item(port, caller, &thread, &args.request_id, host).await {
        Ok(item) => return rendered(&item, host),
        Err(e) if not_found(&e) => e,
        Err(e) => return e,
    };
    // Not open: a resolved request is read from the caller's history (the same visibility). A
    // history that could not be read in full never says "not found": the caller retries or
    // narrows with host instead.
    let id = item_id(&thread, &args.request_id);
    let mut incomplete = false;
    for status in [
        DecisionStatus::Answered,
        DecisionStatus::Expired,
        DecisionStatus::Withdrawn,
    ] {
        let collected = match collect(port, caller, Some(status), host).await {
            Ok(c) => c,
            Err(e) => return e,
        };
        incomplete |= collected.truncated
            || !collected.unavailable_hosts.is_empty()
            || !collected.unreadable.is_empty();
        if let Some(item) = collected
            .items
            .into_iter()
            .filter(|i| i.id == id)
            .find_map(|i| matching(i, &thread, &args.request_id))
        {
            return rendered(&item, host);
        }
    }
    if incomplete {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "pending_request_history_incomplete",
            "The request is not open, and its history could not be read in full (a machine or thread was unreadable, or the history is longer than one read). Try again, or pass host.",
            true,
        );
    }
    missing
}

pub async fn respond(
    port: &dyn DecisionPort,
    caller: &Caller,
    args: PendingRequestRespondArgs,
) -> SurfaceResult {
    if args.decision.is_some() {
        return human_required();
    }
    let Some(answers) = args.answers.clone().filter(|a| !a.is_empty()) else {
        return invalid(
            "answers is required: {questionId: answer} with the question ids from pending_request.read",
        );
    };
    let thread = args
        .thread_id
        .clone()
        .unwrap_or_else(|| caller.thread_id.to_string());
    let host = args.host.as_deref();
    let input: DecisionAnswerInput = match serde_json::from_value(json!({
        "id": item_id(&thread, &args.request_id),
        "host": host,
        "answers": answers,
        "reason": args.reason,
    })) {
        Ok(input) => input,
        Err(_) => return invalid(REASON_MESSAGE),
    };
    // Only an open question an agent may answer; anything else stays with the person.
    match open_item(port, caller, &thread, &args.request_id, host).await {
        Ok(item) if is_question(&item) && !item.human_required => {}
        Ok(_) => return human_required(),
        Err(e) => return e,
    }
    match port.answer(caller, input).await {
        SurfaceResult::Ok { .. } => {
            let mut value = json!({
                "threadId": thread,
                "requestId": args.request_id,
                "status": "answered",
            });
            if let Some(host) = host {
                value["host"] = json!(host);
            }
            SurfaceResult::ok(value)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use goat2_contracts::{RunId, ThreadId, ThreadKind};

    use super::*;

    fn caller() -> Caller {
        Caller {
            process_generation: 1,
            thread_id: ThreadId::from("thr_parent"),
            run_id: RunId::from("run_1"),
            kind: ThreadKind::Bot,
        }
    }

    fn item(thread: &str, request: &str, kind: &str, human: bool) -> Value {
        json!({
            "id": format!("pending:{thread}:{request}"),
            "source": "pending_request",
            "kind": kind,
            "from": {"threadId": thread, "threadTitle": "worker"},
            "title": "Pick a database",
            "context": "",
            "options": [],
            "recommended": null,
            "expiresAt": null,
            "status": "open",
            "answer": null,
            "answeredBy": null,
            "createdAt": "2026-12-09T00:00:00Z",
            "updatedAt": "2026-12-09T00:00:00Z",
            "humanRequired": human,
            "pending": {
                "threadId": thread,
                "requestId": request,
                "questions": [{"id": "database", "header": "Database", "question": "Which?", "options": []}],
            },
        })
    }

    /// Answers `decision.list` with `pages` in turn and `decision.read` with `read`; records calls.
    #[derive(Default)]
    struct Fake {
        pages: Mutex<Vec<Value>>,
        read: Mutex<Option<Value>>,
        calls: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl DecisionPort for Fake {
        async fn list(&self, _: &Caller, args: DecisionListArgs) -> SurfaceResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("list {:?}", args.cursor));
            let mut pages = self.pages.lock().unwrap();
            if pages.is_empty() {
                return SurfaceResult::ok(json!({"items": [], "truncated": false}));
            }
            SurfaceResult::ok(pages.remove(0))
        }
        async fn read(&self, _: &Caller, args: DecisionReadArgs) -> SurfaceResult {
            self.calls.lock().unwrap().push(format!("read {}", args.id));
            match self.read.lock().unwrap().clone() {
                Some(item) => SurfaceResult::ok(json!({ "item": item })),
                None => SurfaceResult::err(
                    ErrorCode::NotFound,
                    "decision_not_found",
                    "the decision is not open",
                    false,
                ),
            }
        }
        async fn answer(&self, _: &Caller, args: DecisionAnswerInput) -> SurfaceResult {
            self.calls
                .lock()
                .unwrap()
                .push(format!("answer {}", args.id));
            SurfaceResult::ok(json!({"id": args.id, "status": "answered"}))
        }
    }

    fn reason_of(r: &SurfaceResult) -> &str {
        match r {
            SurfaceResult::Error { error } => &error.reason,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    fn respond_args(body: Value) -> PendingRequestRespondArgs {
        let mut args = json!({"threadId": "thr_w", "requestId": "ask_1", "reason": "Because."});
        for (k, v) in body.as_object().unwrap() {
            args[k] = v.clone();
        }
        serde_json::from_value(args).unwrap()
    }

    #[test]
    fn ids_that_could_name_another_item_and_bad_reasons_are_refused() {
        for args in [
            json!({"threadId": "thr_w:x", "requestId": "ask_1"}),
            json!({"threadId": "thr_w", "requestId": "x:ask_1"}),
            json!({"threadId": " ", "requestId": "ask_1"}),
            json!({"requestId": "ask\n1"}),
        ] {
            assert!(
                matches!(validate("pending_request.read", &args), Some(Err(_))),
                "{args}"
            );
        }
        let long = "x".repeat(2001);
        for reason in ["", "  \t ", long.as_str()] {
            let args = json!({"requestId": "ask_1", "answers": {"a": "b"}, "reason": reason});
            assert_eq!(
                validate("pending_request.respond", &args),
                Some(Err(REASON_MESSAGE.to_owned()))
            );
        }
        let both =
            json!({"requestId": "a", "answers": {"a": "b"}, "decision": "accept", "reason": "r"});
        assert!(matches!(
            validate("pending_request.respond", &both),
            Some(Err(_))
        ));
        // v1 transport-only and SSH fan-out fields are not accepted from a thread.
        for (path, field) in [
            ("pending_request.list", "hosts"),
            ("pending_request.list", "launcherThreadId"),
            ("pending_request.respond", "respondedBy"),
            ("pending_request.respond", "relayedFromUser"),
        ] {
            let mut args = json!({"requestId": "a", "answers": {"a": "b"}, "reason": "r"});
            if path == "pending_request.list" {
                args = json!({});
            }
            args[field] = json!(["x"]);
            assert!(
                matches!(validate(path, &args), Some(Err(_))),
                "{path} {field}"
            );
        }
        assert!(matches!(
            validate(
                "pending_request.list",
                &json!({"scope": "launched", "threadId": "thr_w"})
            ),
            Some(Err(_))
        ));
        assert_eq!(validate("decision.list", &json!({})), None);
    }

    #[tokio::test]
    async fn a_decision_is_refused_without_asking_the_host() {
        let fake = Fake::default();
        let r = respond(
            &fake,
            &caller(),
            respond_args(json!({"decision": "accept"})),
        )
        .await;
        assert_eq!(reason_of(&r), "human_required");
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn only_an_open_question_an_agent_may_answer_is_answered() {
        // Even if the host's own answer path would take it, an approval, a sign-in or a
        // humanRequired question never reaches decision.answer from here.
        for (kind, human) in [
            ("approval", true),
            ("approval", false),
            ("signin", false),
            ("secret", false),
            ("resend", false),
            ("question", true),
        ] {
            let fake = Fake::default();
            *fake.read.lock().unwrap() = Some(item("thr_w", "ask_1", kind, human));
            let r = respond(
                &fake,
                &caller(),
                respond_args(json!({"answers": {"database": "pg"}})),
            )
            .await;
            assert_eq!(reason_of(&r), "human_required", "{kind} {human}");
            assert_eq!(
                *fake.calls.lock().unwrap(),
                vec!["read pending:thr_w:ask_1"]
            );
        }
        let fake = Fake::default();
        *fake.read.lock().unwrap() = Some(item("thr_w", "ask_1", "question", false));
        let r = respond(
            &fake,
            &caller(),
            respond_args(json!({"answers": {"database": "pg"}})),
        )
        .await;
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec!["read pending:thr_w:ask_1", "answer pending:thr_w:ask_1"]
        );
    }

    #[tokio::test]
    async fn an_item_for_another_request_is_never_taken_for_this_one() {
        let fake = Fake::default();
        *fake.read.lock().unwrap() = Some(item("thr_other", "ask_1", "question", false));
        let r = respond(
            &fake,
            &caller(),
            respond_args(json!({"answers": {"database": "pg"}})),
        )
        .await;
        assert_eq!(reason_of(&r), "internal");
        assert!(
            !fake
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.starts_with("answer"))
        );
    }

    #[tokio::test]
    async fn answers_are_required() {
        let fake = Fake::default();
        for body in [json!({}), json!({"answers": {}})] {
            let r = respond(&fake, &caller(), respond_args(body)).await;
            assert_eq!(reason_of(&r), "invalid_params");
        }
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn list_pages_through_the_host_and_keeps_only_questions() {
        let fake = Fake::default();
        *fake.pages.lock().unwrap() = vec![
            json!({
                "items": [item("thr_w", "ask_1", "question", false), item("thr_w", "ask_2", "approval", true)],
                "truncated": true,
                "nextCursor": "c1",
                "unavailableHosts": [{"host": "m-b"}],
            }),
            json!({
                "items": [item("thr_parent", "ask_3", "question", false), item("thr_x", "ask_4", "question", true)],
                "truncated": false,
                "unavailableHosts": [{"host": "m-b"}],
            }),
        ];
        let launched = list(
            &fake,
            &caller(),
            PendingRequestListArgs {
                scope: Some(PendingRequestScope::Launched),
                ..Default::default()
            },
        )
        .await;
        let SurfaceResult::Ok { value, .. } = launched else {
            panic!("{launched:?}")
        };
        let ids: Vec<&str> = value["questions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| q["requestId"].as_str().unwrap())
            .collect();
        // The approval is left out, and so is the caller's own question.
        assert_eq!(ids, ["ask_1", "ask_4"], "{value}");
        assert_eq!(value["questions"][1]["humanRequired"], true);
        assert_eq!(value["truncated"], false);
        assert_eq!(value["unavailableHosts"], json!([{"host": "m-b"}]));
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec!["list None", "list Some(\"c1\")"]
        );
    }

    #[tokio::test]
    async fn a_list_past_the_page_cap_says_truncated() {
        let fake = Fake::default();
        *fake.pages.lock().unwrap() = (0..LIST_MAX_PAGES + 2)
            .map(|n| json!({"items": [], "truncated": true, "nextCursor": format!("c{n}")}))
            .collect();
        let r = list(&fake, &caller(), PendingRequestListArgs::default()).await;
        let SurfaceResult::Ok { value, .. } = r else {
            panic!("{r:?}")
        };
        assert_eq!(value, json!({"requestIds": [], "truncated": true}));
        assert_eq!(fake.calls.lock().unwrap().len(), LIST_MAX_PAGES);
    }

    #[tokio::test]
    async fn a_host_error_is_passed_on_never_read_as_an_empty_list() {
        struct Down;
        #[async_trait]
        impl DecisionPort for Down {
            async fn list(&self, _: &Caller, _: DecisionListArgs) -> SurfaceResult {
                SurfaceResult::err(ErrorCode::Unavailable, "decisions_unreadable", "x", true)
            }
            async fn read(&self, _: &Caller, _: DecisionReadArgs) -> SurfaceResult {
                unreachable!()
            }
            async fn answer(&self, _: &Caller, _: DecisionAnswerInput) -> SurfaceResult {
                unreachable!()
            }
        }
        let r = list(&Down, &caller(), PendingRequestListArgs::default()).await;
        assert_eq!(reason_of(&r), "decisions_unreadable");
    }
    #[tokio::test]
    async fn a_resolved_request_missing_from_an_incomplete_history_is_not_reported_missing() {
        let args = || PendingRequestReadArgs {
            thread_id: Some("thr_w".into()),
            host: None,
            request_id: "ask_1".into(),
        };
        // A complete history without it: not found, as decision.read said.
        let fake = Fake::default();
        let r = read(&fake, &caller(), args()).await;
        assert_eq!(reason_of(&r), "decision_not_found");
        // A machine could not be read: the request may be there.
        let fake = Fake::default();
        *fake.pages.lock().unwrap() = vec![json!({
            "items": [],
            "truncated": false,
            "unavailableHosts": [{"host": "m-b"}],
        })];
        let r = read(&fake, &caller(), args()).await;
        assert_eq!(reason_of(&r), "pending_request_history_incomplete");
        // Found in history: read back resolved, with who answered.
        let fake = Fake::default();
        let mut answered = item("thr_w", "ask_1", "question", false);
        answered["status"] = json!("answered");
        answered["answeredBy"] = json!("parent");
        *fake.pages.lock().unwrap() = vec![json!({"items": [answered], "truncated": false})];
        let r = read(&fake, &caller(), args()).await;
        let SurfaceResult::Ok { value, .. } = r else {
            panic!("{r:?}")
        };
        assert_eq!(value["status"], "answered");
        assert_eq!(value["respondedBy"], "parent");
        assert_eq!(value["resolvedAt"], "2026-12-09T00:00:00Z");
    }
}
