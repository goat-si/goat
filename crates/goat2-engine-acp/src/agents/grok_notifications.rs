//! xAI extension notifications: background task lifecycle, subagent ends, wake turns and
//! prompt completion carried on session notifications.
//!
//! Ported from v1 `packages/provider-grok/src/server/xaiAcpExtension.ts`:
//! `xAiPromptCompleteFromSessionUpdate` (:57-76), `isXAiTaskCompletedWakeNotification` (:78-87),
//! `XAiTaskLifecycleNotification` / `xAiBackgroundTaskLifecycleMutation` /
//! `registerXAiBackgroundTaskTracking` (:382-485), `xAiSubagentFinishedNotice` /
//! `registerXAiSubagentFinished` (:487-524). v1 decodes each payload with an Effect schema and drops
//! a notification that does not decode; GOAT 2 checks the same fields by hand.

use serde_json::{Map, Value, json};

use goat2_contracts::{ProviderFailure, ProviderFailureClass, ProviderRetry, TurnItemStatus};

use crate::flavor::{BackgroundStatus, FlavorEvent};

use super::grok_tools::non_empty;

/// v1 `xAiSessionNotificationMethods` (xaiAcpExtension.ts:49-53).
pub const SESSION_NOTIFICATION_METHODS: [&str; 3] = [
    "x.ai/session_notification",
    "_x.ai/session_notification",
    "_x.ai/session/update",
];

const RETRY_STATE_METHODS: [&str; 4] = [
    "x.ai/retry_state",
    "_x.ai/retry_state",
    "x.ai/session/retry_state",
    "_x.ai/session/retry_state",
];

const WORKFLOW_STOP_METHODS: [&str; 6] = [
    "x.ai/workflow_stop",
    "_x.ai/workflow_stop",
    "x.ai/workflow/stop",
    "_x.ai/workflow/stop",
    "x.ai/workflow_stopped",
    "_x.ai/workflow_stopped",
];

const EXIT_DRAIN_METHODS: [&str; 4] = [
    "x.ai/exit_drain",
    "_x.ai/exit_drain",
    "x.ai/session/exit_drain",
    "_x.ai/session/exit_drain",
];

/// v1 `registerXAiBackgroundTaskTracking` methods (xaiAcpExtension.ts:472-478).
const TASK_LIFECYCLE_METHODS: [(&str, BackgroundStatus); 4] = [
    ("x.ai/task_backgrounded", BackgroundStatus::Running),
    ("_x.ai/task_backgrounded", BackgroundStatus::Running),
    ("x.ai/task_completed", BackgroundStatus::Completed),
    ("_x.ai/task_completed", BackgroundStatus::Completed),
];

/// v1 `XAI_TASK_COMPLETED_PROMPT_ID_PREFIX`.
pub const TASK_COMPLETED_PROMPT_ID_PREFIX: &str = "task-completed-";

/// A string field that may be absent; a present non-string fails the decode.
fn opt_str<'a>(record: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, ()> {
    match record.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(()),
    }
}

/// A nullable string field (`Schema.optional(Schema.NullOr(Schema.String))`).
fn opt_null_str<'a>(record: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, ()> {
    match record.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(()),
    }
}

/// The `{sessionId, update: {sessionUpdate}}` envelope every xAI session notification has.
fn envelope(params: &Value) -> Option<(&str, &Map<String, Value>)> {
    let session_id = params.get("sessionId")?.as_str()?;
    let update = params.get("update")?.as_object()?;
    update.get("sessionUpdate")?.as_str()?;
    Some((session_id, update))
}

/// v1 `isXAiTaskCompletedWakeNotification`: Grok answers a finished background command in a turn
/// of its own, tagging every frame with a `task-completed-*` prompt id.
pub fn is_task_completed_wake(params: &Value) -> bool {
    params
        .get("_meta")
        .and_then(|m| m.get("promptId"))
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with(TASK_COMPLETED_PROMPT_ID_PREFIX))
}

/// v1 `xAiPromptCompleteFromSessionUpdate`: a root `turn_completed` with a prompt id GOAT sent, as
/// `(promptId, stopReason, agentResult)`.
pub fn prompt_complete_from_session_update(
    params: &Value,
) -> Option<(String, Option<String>, Option<Value>)> {
    let (_, update) = envelope(params)?;
    if update.get("sessionUpdate")?.as_str()? != "turn_completed" {
        return None;
    }
    // Require prompt identity to avoid matching background completions or unrelated turns.
    let prompt_id =
        non_empty(update.get("prompt_id")).or_else(|| non_empty(update.get("promptId")))?;
    if prompt_id.starts_with(TASK_COMPLETED_PROMPT_ID_PREFIX) {
        return None;
    }
    let stop_reason =
        non_empty(update.get("stop_reason")).or_else(|| non_empty(update.get("stopReason")));
    Some((prompt_id, stop_reason, update.get("agent_result").cloned()))
}

/// v1 `xAiBackgroundTaskLifecycleMutation` (xaiAcpExtension.ts:444-465) for one of the
/// `task_backgrounded` / `task_completed` methods. v1's wake `report` has no GOAT 2 consumer.
pub fn background_task_event(method: &str, params: &Value) -> Option<FlavorEvent> {
    let status = TASK_LIFECYCLE_METHODS
        .iter()
        .find(|(name, _)| *name == method)
        .map(|(_, status)| *status)?;
    let (session_id, update) = envelope(params)?;
    let task_id_field = opt_str(update, "task_id").ok()?;
    let tool_call_id = opt_str(update, "tool_call_id").ok()?;
    opt_str(update, "command").ok()?;
    opt_null_str(update, "description").ok()?;
    opt_null_str(update, "monitor_description").ok()?;
    let snapshot = match update.get("task_snapshot") {
        None => None,
        Some(Value::Object(snapshot)) => Some(snapshot),
        Some(_) => return None,
    };
    let (snapshot_task_id, output, exit_code) = match snapshot {
        Some(snapshot) => {
            let exit_code = match snapshot.get("exit_code") {
                None | Some(Value::Null) => None,
                Some(Value::Number(n)) => n.as_f64(),
                Some(_) => return None,
            };
            opt_str(snapshot, "command").ok()?;
            opt_null_str(snapshot, "display_command").ok()?;
            opt_null_str(snapshot, "description").ok()?;
            opt_str(snapshot, "kind").ok()?;
            (
                opt_str(snapshot, "task_id").ok()?,
                opt_str(snapshot, "output").ok()?,
                exit_code,
            )
        }
        None => (None, None, None),
    };
    let nonempty = |s: Option<&str>| {
        s.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let task_id = nonempty(snapshot_task_id)
        .or_else(|| nonempty(task_id_field))
        .or_else(|| nonempty(tool_call_id))?;
    let status = match (status, exit_code) {
        (BackgroundStatus::Completed, Some(code)) if code != 0.0 => BackgroundStatus::Failed,
        (status, _) => status,
    };
    Some(FlavorEvent::BackgroundTask {
        session_id: session_id.to_owned(),
        task_id,
        status,
        output: output.map(str::to_owned),
    })
}

/// v1 `xAiSubagentFinishedNotice` (xaiAcpExtension.ts:495-510): sent on the parent session.
pub fn subagent_finished_event(params: &Value) -> Option<FlavorEvent> {
    let (session_id, update) = envelope(params)?;
    for key in [
        "prompt_id",
        "promptId",
        "stop_reason",
        "stopReason",
        "child_session_id",
        "status",
    ] {
        opt_str(update, key).ok()?;
    }
    let output = opt_null_str(update, "output").ok()?;
    let error = opt_null_str(update, "error").ok()?;
    if update.get("sessionUpdate")?.as_str()? != "subagent_finished" {
        return None;
    }
    let child_session_id = non_empty(update.get("child_session_id"))?;
    let status = match update.get("status").and_then(Value::as_str) {
        Some("completed") => TurnItemStatus::Completed,
        Some("failed") => TurnItemStatus::Failed,
        Some("cancelled") => TurnItemStatus::Cancelled,
        _ => return None,
    };
    let text = if status == TurnItemStatus::Completed {
        output
    } else {
        error
    };
    Some(FlavorEvent::FinishSubagent {
        session_id: session_id.to_owned(),
        child_session_id,
        status,
        result: text
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    })
}

fn opt_u32(record: &Map<String, Value>, keys: &[&str]) -> Result<Option<u32>, ()> {
    for key in keys {
        match record.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::Number(n)) => {
                let v = n.as_u64().ok_or(())?;
                return u32::try_from(v).map(Some).map_err(|_| ());
            }
            Some(_) => return Err(()),
        }
    }
    Ok(None)
}

fn opt_u64(record: &Map<String, Value>, keys: &[&str]) -> Result<Option<u64>, ()> {
    for key in keys {
        match record.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::Number(n)) => return n.as_u64().map(Some).ok_or(()),
            Some(_) => return Err(()),
        }
    }
    Ok(None)
}

fn opt_bool(record: &Map<String, Value>, keys: &[&str]) -> Option<bool> {
    keys.iter()
        .find_map(|key| record.get(*key).and_then(Value::as_bool))
}

fn extract_code(record: &Map<String, Value>) -> Option<String> {
    for key in [
        "code",
        "errorCode",
        "error_code",
        "statusCode",
        "status_code",
        "httpStatus",
        "http_status",
    ] {
        match record.get(key) {
            Some(Value::String(_)) => {
                if let Some(s) = non_empty(record.get(key)) {
                    return Some(s);
                }
            }
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    for nested_key in ["error", "lastError", "last_error", "failure"] {
        if let Some(nested) = record.get(nested_key).and_then(Value::as_object)
            && let Some(code) = extract_code(nested)
        {
            return Some(code);
        }
    }
    None
}

fn extract_error_message(record: &Map<String, Value>) -> Option<String> {
    for key in [
        "error",
        "lastError",
        "last_error",
        "failure",
        "reason",
        "message",
    ] {
        match record.get(key) {
            Some(Value::String(_)) => {
                if let Some(s) = non_empty(record.get(key)) {
                    return Some(s);
                }
            }
            Some(Value::Object(nested)) => {
                if let Some(s) = non_empty(nested.get("message"))
                    .or_else(|| non_empty(nested.get("reason")))
                    .or_else(|| non_empty(nested.get("detail")))
                    .or_else(|| non_empty(nested.get("error")))
                {
                    return Some(s);
                }
            }
            _ => {}
        }
    }
    None
}

fn failure_class_for_retry(code: Option<&str>, message: &str) -> ProviderFailureClass {
    let lower = message.to_ascii_lowercase();
    if code == Some("429") || lower.contains("rate limit") || lower.contains("quota") {
        ProviderFailureClass::UsageLimit
    } else if lower.contains("timeout")
        || lower.contains("connection")
        || lower.contains("network")
        || lower.contains("reset")
        || lower.contains("eof")
    {
        ProviderFailureClass::TransportError
    } else {
        ProviderFailureClass::ProviderError
    }
}

fn retry_delay_ms(record: &Map<String, Value>) -> Result<Option<u64>, ()> {
    opt_u64(
        record,
        &[
            "delayMs",
            "delay_ms",
            "retryDelayMs",
            "retry_delay_ms",
            "nextRetryMs",
            "next_retry_ms",
            "backoffMs",
            "backoff_ms",
            "retryAfterMs",
            "retry_after_ms",
        ],
    )
}

/// Convert a terminal `retry_state` object into a structured `sessionUpdate: "notice"` payload.
pub fn retry_state_failure_notice_update(record: &Map<String, Value>) -> Option<Value> {
    let status = ["status", "state", "phase"]
        .iter()
        .find_map(|key| non_empty(record.get(*key)))
        .map(|s| s.to_ascii_lowercase());
    if matches!(
        status.as_deref(),
        Some("idle" | "none" | "cleared" | "ok" | "recovered" | "succeeded" | "completed")
    ) {
        return None;
    }
    let attempt = opt_u32(record, &["attempt", "retryAttempt", "retry_attempt"]).ok()?;
    let max_attempts = opt_u32(
        record,
        &["maxAttempts", "max_attempts", "maxRetries", "max_retries"],
    )
    .ok()?;
    let delay_ms = retry_delay_ms(record).ok()?;
    let code = extract_code(record).map(|c| crate::stderr::sanitize_error_text(&c, &[]));
    let error = extract_error_message(record).map(|e| crate::stderr::sanitize_error_text(&e, &[]));
    let explicit_active = matches!(
        status.as_deref(),
        Some("retrying" | "backoff" | "waiting" | "scheduled" | "active")
    ) || opt_bool(record, &["willRetry", "will_retry"]) == Some(true);
    let explicit_terminal = matches!(
        status.as_deref(),
        Some("failed" | "exhausted" | "error" | "aborted" | "gave_up" | "terminal")
    ) || opt_bool(record, &["failed", "exhausted", "terminal"])
        == Some(true)
        || (opt_bool(record, &["willRetry", "will_retry", "retryable"]) == Some(false)
            && (error.is_some() || code.is_some()))
        || (!explicit_active
            && delay_ms.is_none()
            && matches!((attempt, max_attempts), (Some(a), Some(m)) if m > 0 && a >= m)
            && (error.is_some() || code.is_some()));
    if !explicit_terminal {
        return None;
    }
    let title = match (attempt, max_attempts) {
        (Some(a), Some(m)) if a > 0 && m > 0 => format!("Grok retry failed (attempt {a}/{m})"),
        (Some(a), None) if a > 0 => format!("Grok retry failed (attempt {a})"),
        _ if status.as_deref() == Some("exhausted") => "Grok retries exhausted".into(),
        _ => "Grok retry failed".into(),
    };
    let mut parts = Vec::new();
    if let Some(code) = code.filter(|s| !s.is_empty()) {
        parts.push(format!("Code: {code}"));
    }
    if let Some(error) = error.filter(|s| !s.is_empty()) {
        parts.push(error);
    }
    let description = if parts.is_empty() {
        "Grok stopped retrying after repeated request failures.".into()
    } else {
        parts.join(" — ")
    };
    Some(json!({
        "sessionUpdate": "notice",
        "title": title,
        "description": description,
        "severity": "error",
    }))
}

fn parse_retry_state(session_id: &str, record: &Map<String, Value>) -> Option<FlavorEvent> {
    if let Some(notice) = retry_state_failure_notice_update(record) {
        return Some(FlavorEvent::SessionUpdate(json!({
            "sessionId": session_id,
            "update": notice,
        })));
    }
    let status = ["status", "state", "phase"]
        .iter()
        .find_map(|key| non_empty(record.get(*key)))
        .map(|s| s.to_ascii_lowercase());
    if matches!(
        status.as_deref(),
        Some("idle" | "none" | "cleared" | "ok" | "recovered" | "succeeded" | "completed")
    ) {
        return None;
    }
    let attempt = opt_u32(record, &["attempt", "retryAttempt", "retry_attempt"]).ok()?;
    let max_attempts = opt_u32(
        record,
        &["maxAttempts", "max_attempts", "maxRetries", "max_retries"],
    )
    .ok()?;
    let delay_ms = retry_delay_ms(record).ok()?;
    let active = matches!(
        status.as_deref(),
        Some("retrying" | "backoff" | "waiting" | "scheduled" | "active")
    ) || opt_bool(record, &["willRetry", "will_retry"]) == Some(true)
        || delay_ms.is_some()
        || attempt.is_some_and(|a| a > 0);
    if !active {
        return None;
    }
    let code = extract_code(record).map(|c| crate::stderr::sanitize_error_text(&c, &[]));
    let message = extract_error_message(record)
        .map(|e| crate::stderr::sanitize_error_text(&e, &[]))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Grok is retrying the request.".into());
    let class = failure_class_for_retry(code.as_deref(), &message);
    Some(FlavorEvent::ProviderRetry {
        session_id: session_id.to_owned(),
        failure: ProviderFailure {
            class,
            message,
            code,
            retryable: Some(true),
            reset_at: None,
            log: None,
        },
        retry: ProviderRetry {
            attempt: attempt.unwrap_or(0),
            max_attempts,
            retry_delay_ms: delay_ms,
        },
    })
}

/// Extract a structured notice or `ProviderRetry` from a Grok `retry_state` notification
/// (standalone method or wrapped in a session notification envelope).
pub fn retry_state_event(method: &str, params: &Value) -> Option<FlavorEvent> {
    if RETRY_STATE_METHODS.contains(&method) {
        let obj = params.as_object()?;
        let session_id = obj.get("sessionId").and_then(Value::as_str)?;
        let record = obj.get("update").and_then(Value::as_object).unwrap_or(obj);
        return parse_retry_state(session_id, record);
    }
    let (session_id, update) = envelope(params)?;
    let kind = update.get("sessionUpdate")?.as_str()?;
    if matches!(kind, "retry_state" | "retryState") {
        return parse_retry_state(session_id, update);
    }
    None
}

/// Backward-compatible handling for Grok `workflow_stop` and `exit_drain` notifications.
///
/// - Clean `exit_drain` notifications emit no spurious turn failure; an explicit failure detail
///   becomes a session-scoped warning notice.
/// - `workflow_stop` notifications end any named background task without settling the root turn.
pub fn workflow_stop_or_exit_drain_events(method: &str, params: &Value) -> Vec<FlavorEvent> {
    let obj = match params.as_object() {
        Some(obj) => obj,
        None => return Vec::new(),
    };
    let Some(session_id) = obj.get("sessionId").and_then(Value::as_str) else {
        return Vec::new();
    };
    let update = obj.get("update").and_then(Value::as_object);
    let kind = update
        .and_then(|u| u.get("sessionUpdate"))
        .and_then(Value::as_str);
    let record = update.unwrap_or(obj);

    let is_exit_drain = EXIT_DRAIN_METHODS.contains(&method)
        || matches!(
            kind,
            Some("exit_drain" | "exitDrain" | "session_draining" | "draining")
        );
    if is_exit_drain {
        let failed = matches!(
            non_empty(record.get("status"))
                .map(|s| s.to_ascii_lowercase())
                .as_deref(),
            Some("failed" | "error")
        );
        if failed && let Some(detail) = extract_error_message(record) {
            let detail = crate::stderr::sanitize_error_text(&detail, &[]);
            return vec![FlavorEvent::SessionUpdate(json!({
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "notice",
                    "title": "Grok session drain warning",
                    "description": detail,
                    "severity": "warning",
                }
            }))];
        }
        return Vec::new();
    }

    let is_workflow_stop = WORKFLOW_STOP_METHODS.contains(&method)
        || matches!(
            kind,
            Some("workflow_stop" | "workflow_stopped" | "workflowStop")
        );
    if !is_workflow_stop {
        return Vec::new();
    }
    let task_id = [
        "task_id",
        "taskId",
        "workflow_id",
        "workflowId",
        "run_id",
        "runId",
        "tool_call_id",
    ]
    .iter()
    .find_map(|key| non_empty(record.get(*key)));
    let Some(task_id) = task_id else {
        return Vec::new();
    };
    let exit_code = record.get("exit_code").and_then(Value::as_f64);
    let failed = matches!(
        non_empty(record.get("status"))
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("failed" | "error")
    ) || exit_code.is_some_and(|code| code != 0.0);
    let output = non_empty(record.get("output"))
        .or_else(|| non_empty(record.get("reason")))
        .or_else(|| non_empty(record.get("message")));
    vec![FlavorEvent::BackgroundTask {
        session_id: session_id.to_owned(),
        task_id,
        status: if failed {
            BackgroundStatus::Failed
        } else {
            BackgroundStatus::Completed
        },
        output,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_completed_with_a_failing_exit_code_fails_the_task() {
        let params = json!({"sessionId": "s", "update": {"sessionUpdate": "task_completed",
            "task_snapshot": {"task_id": "call-1-0", "output": "boom", "exit_code": 2, "kind": "bash"}}});
        assert_eq!(
            background_task_event("x.ai/task_completed", &params),
            Some(FlavorEvent::BackgroundTask {
                session_id: "s".into(),
                task_id: "call-1-0".into(),
                status: BackgroundStatus::Failed,
                output: Some("boom".into())
            })
        );
        let running = json!({"sessionId": "s", "update": {"sessionUpdate": "task_backgrounded", "tool_call_id": "t9"}});
        assert!(
            matches!(background_task_event("_x.ai/task_backgrounded", &running),
            Some(FlavorEvent::BackgroundTask { status: BackgroundStatus::Running, ref task_id, .. }) if task_id == "t9")
        );
        let malformed =
            json!({"sessionId": "s", "update": {"sessionUpdate": "task_completed", "task_id": 7}});
        assert_eq!(
            background_task_event("x.ai/task_completed", &malformed),
            None
        );
        assert_eq!(background_task_event("x.ai/other", &params), None);
    }

    #[test]
    fn subagent_finished_carries_output_or_error() {
        let done = json!({"sessionId": "s", "update": {"sessionUpdate": "subagent_finished",
            "child_session_id": "c1", "status": "completed", "output": " 42 ", "error": null}});
        assert_eq!(
            subagent_finished_event(&done),
            Some(FlavorEvent::FinishSubagent {
                session_id: "s".into(),
                child_session_id: "c1".into(),
                status: TurnItemStatus::Completed,
                result: Some("42".into())
            })
        );
        let failed = json!({"sessionId": "s", "update": {"sessionUpdate": "subagent_finished",
            "child_session_id": "c1", "status": "failed", "output": "x", "error": "crashed"}});
        assert!(
            matches!(subagent_finished_event(&failed), Some(FlavorEvent::FinishSubagent { result: Some(ref r), .. }) if r == "crashed")
        );
        let unknown = json!({"sessionId": "s", "update": {"sessionUpdate": "subagent_finished", "child_session_id": "c1", "status": "idle"}});
        assert_eq!(subagent_finished_event(&unknown), None);
    }

    #[test]
    fn wake_frames_carry_task_completed_prompt_ids() {
        assert!(is_task_completed_wake(
            &json!({"sessionId": "s", "_meta": {"promptId": "task-completed-call-1"}, "update": {}})
        ));
        assert!(!is_task_completed_wake(
            &json!({"sessionId": "s", "_meta": {"promptId": "acp-turn-s-0a1b2c3d-1:1"}, "update": {}})
        ));
        assert_eq!(
            prompt_complete_from_session_update(
                &json!({"sessionId": "s", "update": {"sessionUpdate": "turn_completed", "prompt_id": "task-completed-1"}})
            ),
            None
        );
    }

    #[test]
    fn retry_state_failures_and_workflow_stop_exit_drain_are_structured_and_compatible() {
        let failed = retry_state_event(
            "_x.ai/session_notification",
            &json!({"sessionId": "s1", "update": {"sessionUpdate": "retry_state", "status": "failed", "attempt": 3, "maxAttempts": 3, "code": "503", "error": "upstream overloaded Bearer sk-secret12345678"}}),
        )
        .expect("failed retry notice");
        match failed {
            FlavorEvent::SessionUpdate(params) => {
                assert_eq!(params["sessionId"], "s1");
                assert_eq!(params["update"]["sessionUpdate"], "notice");
                assert!(params["update"]["title"].as_str().unwrap().contains("3/3"));
                let desc = params["update"]["description"].as_str().unwrap();
                assert!(desc.contains("503") && desc.contains("upstream overloaded"));
                assert!(!desc.contains("sk-secret12345678"));
            }
            other => panic!("expected SessionUpdate notice, got {other:?}"),
        }
        // Explicitly active final attempt (`status: "retrying"`, `attempt == maxAttempts`) must
        // stay `ProviderRetry` (never prematurely turned into a failure notice), including over `session/update`.
        let active = retry_state_event(
            "session/update",
            &json!({"sessionId": "s1", "update": {"sessionUpdate": "retry_state", "status": "retrying", "attempt": 4, "maxAttempts": 4, "delayMs": 1500, "error": "connection reset"}}),
        )
        .expect("active provider retry");
        assert!(matches!(
            active,
            FlavorEvent::ProviderRetry { session_id, failure, retry }
                if session_id == "s1" && failure.message.contains("connection reset") && retry.attempt == 4 && retry.max_attempts == Some(4) && retry.retry_delay_ms == Some(1500)
        ));
        assert!(
            retry_state_event(
                "_x.ai/session_notification",
                &json!({"sessionId": "s1", "update": {"sessionUpdate": "retry_state", "status": "cleared"}}),
            )
            .is_none()
        );
        assert!(
            workflow_stop_or_exit_drain_events(
                "_x.ai/exit_drain",
                &json!({"sessionId": "s1", "reason": "graceful_shutdown"}),
            )
            .is_empty()
        );
        let wf = workflow_stop_or_exit_drain_events(
            "_x.ai/workflow_stop",
            &json!({"sessionId": "s1", "update": {"sessionUpdate": "workflow_stop", "task_id": "wf-1", "reason": "stopped"}}),
        );
        assert!(matches!(
            wf.as_slice(),
            [FlavorEvent::BackgroundTask { session_id, task_id, status: BackgroundStatus::Completed, .. }]
                if session_id == "s1" && task_id == "wf-1"
        ));
    }
}
