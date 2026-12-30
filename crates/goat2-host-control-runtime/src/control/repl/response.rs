use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use goat2_contracts::{
    ScreenCellActionKind, ScreenRunMeta, ScreenRunStatus, sanitize_screen_run_meta,
};
use goat2_host_kit::http_guard::HttpGuard;
use serde_json::{Value, json};

use super::{REPL_SECRET_DELEGATION_HINT, ReplControlState};
use crate::control::fleet_http::attach_origin_cors;
use crate::control::{redact_host_text, redact_host_value};

fn is_auth_or_secret_error_code(code: &str) -> bool {
    code.starts_with("secret_")
        || code.starts_with("credential_")
        || code.starts_with("password_")
        || matches!(
            code,
            "no_secret_store"
                | "auth_required"
                | "login_required"
                | "redaction_refused"
                | "vault_locked"
                | "mfa_required"
        )
}

pub(super) fn attach_no_store_headers(response: &mut Response) {
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
}

pub(super) fn attach_cors_and_headers(
    guard: &HttpGuard,
    headers: &HeaderMap,
    response: &mut Response,
) {
    attach_no_store_headers(response);
    attach_origin_cors(guard, headers, response);
}

#[allow(clippy::too_many_arguments)] // reason: internal JSON error builder taking HTTP context and response fields
pub(super) fn error_response(
    state: &ReplControlState,
    headers: &HeaderMap,
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
    session_id: Option<&str>,
    elapsed_ms: u64,
) -> Response {
    let mut payload = json!({
        "ok": false,
        "sessionId": session_id,
        "result": null,
        "console": [],
        "screenRun": null,
        "calls": [],
        "error": {
            "code": code,
            "message": message.into(),
        },
        "elapsedMs": elapsed_ms,
    });
    redact_host_value(&state.host, &mut payload);
    let mut resp = (status, axum::Json(payload)).into_response();
    attach_cors_and_headers(&state.http_guard, headers, &mut resp);
    resp
}

#[allow(clippy::too_many_arguments)] // reason: builds final REPL JSON response from supervisor outcome, receipts, and HTTP context
pub(super) fn build_run_response(
    state: &ReplControlState,
    headers: &HeaderMap,
    session_id: String,
    cell_id: String,
    started: Instant,
    outcome: Result<
        crate::screen::supervisor::CellResult,
        crate::screen::supervisor::SupervisorError,
    >,
    landed_calls: Arc<Mutex<BTreeSet<u64>>>,
    cell_actions: Arc<Mutex<crate::screen::supervisor::CellActions>>,
) -> Response {
    let mut waited_ms = None;
    let (frame, context_reset) = match outcome {
        Ok(res) => {
            waited_ms = Some(res.timing.waited_ms()).filter(|ms| *ms > 0);
            (res.frame, res.context_reset)
        }
        Err(error) => {
            let (status, code, message) = if !landed_calls.lock().unwrap().is_empty() {
                (
                    "failed",
                    "unknown_outcome",
                    "The screen call may have landed; inspect the target before retrying.",
                )
            } else {
                match error {
                    crate::screen::supervisor::SupervisorError::Stopped => {
                        ("stopped", "stopped", "Screen cell stopped.")
                    }
                    crate::screen::supervisor::SupervisorError::EmergencyStopped => (
                        "stopped",
                        "computer_use_emergency_stopped",
                        "Computer use is halted by an emergency stop; resume computer use explicitly before running screen automation.",
                    ),
                    crate::screen::supervisor::SupervisorError::Child(
                        crate::screen::child::ChildError::Deadline,
                    ) => ("deadline", "deadline", "Screen cell deadline exceeded."),
                    crate::screen::supervisor::SupervisorError::PendingLimit => (
                        "failed",
                        "pending_limit",
                        "A screen cell is already pending.",
                    ),
                    crate::screen::supervisor::SupervisorError::ScreenBusy => (
                        "failed",
                        "screen_busy",
                        "This computer is running as many screen cells as it can; nothing ran. Try again shortly.",
                    ),
                    _ => (
                        "failed",
                        "runtime_unavailable",
                        "The screen cell runtime is unavailable.",
                    ),
                }
            };
            (
                json!({
                    "status": status,
                    "error": { "code": code, "message": message },
                    "console": [],
                }),
                false,
            )
        }
    };

    let status = match frame["status"].as_str() {
        Some("completed") => ScreenRunStatus::Completed,
        Some("stopped") => ScreenRunStatus::Stopped,
        Some("deadline") => ScreenRunStatus::Deadline,
        Some("resource_exhausted" | "output_limit") => ScreenRunStatus::ResourceExhausted,
        _ => ScreenRunStatus::Failed,
    };
    let ok = status == ScreenRunStatus::Completed;
    let possibly_landed: Vec<u64> = landed_calls.lock().unwrap().iter().copied().collect();
    let (action_kind, action_count, steps, raw_targets, calls) = {
        let actions = cell_actions.lock().unwrap();
        let kind = match actions.kind() {
            ScreenCellActionKind::Observe if !possibly_landed.is_empty() => {
                ScreenCellActionKind::Input
            }
            kind => kind,
        };
        (
            kind,
            actions.action_count,
            actions.steps.clone(),
            actions.targets.clone(),
            actions.calls.clone(),
        )
    };
    let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let error_code = if !ok {
        let code = match status {
            ScreenRunStatus::Stopped => {
                if frame["error"]["code"].as_str() == Some("computer_use_emergency_stopped") {
                    "computer_use_emergency_stopped"
                } else {
                    "stopped"
                }
            }
            ScreenRunStatus::Deadline => "deadline",
            ScreenRunStatus::ResourceExhausted => "resource_exhausted",
            _ => frame["error"]["code"]
                .as_str()
                .unwrap_or("downstream_failure"),
        };
        Some(code.to_owned())
    } else {
        None
    };
    let status_str = match status {
        ScreenRunStatus::Completed => "completed",
        ScreenRunStatus::Stopped => "stopped",
        ScreenRunStatus::Deadline => "deadline",
        ScreenRunStatus::ResourceExhausted => "resource_exhausted",
        ScreenRunStatus::Failed | ScreenRunStatus::Unknown(_) => "failed",
    };
    let action_str = match action_kind {
        ScreenCellActionKind::Observe => "observe",
        ScreenCellActionKind::Open => "open",
        ScreenCellActionKind::Launch => "launch",
        ScreenCellActionKind::Input => "input",
        ScreenCellActionKind::Mixed | ScreenCellActionKind::Unknown(_) => "mixed",
    };

    let mut scrubbed_targets = crate::screen::supervisor::scrub_screen_targets(raw_targets, |s| {
        redact_host_text(&state.host, s)
    });
    crate::cua::desktop_apps::enrich_screen_target_app_icons(
        &mut scrubbed_targets,
        state.host.files_state().assets(),
        state.host.options().skills_home_dir.as_deref(),
    );

    let scrubbed_calls =
        crate::screen::supervisor::scrub_screen_calls(calls, |s| redact_host_text(&state.host, s));

    let screen_run_meta = sanitize_screen_run_meta(&ScreenRunMeta {
        cell_id: Some(cell_id.clone()),
        title: None,
        status: Some(status_str.to_owned()),
        action: Some(action_str.to_owned()),
        action_count: (action_count > 0).then(|| serde_json::Number::from(action_count)),
        duration_ms: Some(serde_json::Number::from(elapsed_ms)),
        waited_ms: waited_ms.map(serde_json::Number::from),
        steps: (!steps.is_empty()).then_some(steps),
        calls: (!scrubbed_calls.is_empty()).then_some(scrubbed_calls.clone()),
        targets: (!scrubbed_targets.is_empty()).then_some(scrubbed_targets),
        error_code: error_code.clone(),
        extra: BTreeMap::new(),
    });

    let host_errors_may_have_landed =
        frame.get("hostErrorsMayHaveLanded") == Some(&Value::Bool(true));
    let error_obj = error_code.map(|code| {
        let mut obj = frame
            .get("error")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let effect_started = obj
            .get("effectStarted")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || !possibly_landed.is_empty()
            || host_errors_may_have_landed;
        obj.insert("code".into(), json!(code));
        if !obj.contains_key("message") && !frame["error"]["message"].is_null() {
            obj.insert("message".into(), frame["error"]["message"].clone());
        }
        obj.insert("effectStarted".into(), json!(effect_started));
        obj.insert("cellId".into(), json!(cell_id));
        if is_auth_or_secret_error_code(&code) {
            obj.insert("nextStep".into(), json!(REPL_SECRET_DELEGATION_HINT));
        }
        if !possibly_landed.is_empty() || host_errors_may_have_landed {
            obj.insert("nothingSent".into(), json!(false));
        }
        Value::Object(obj)
    });

    let console = frame
        .get("console")
        .cloned()
        .filter(Value::is_array)
        .unwrap_or_else(|| json!([]));
    let result_val = frame.get("value").cloned().unwrap_or(Value::Null);

    let mut payload = json!({
        "ok": ok,
        "sessionId": session_id,
        "result": result_val,
        "console": console,
        "screenRun": screen_run_meta,
        "calls": scrubbed_calls,
        "error": error_obj,
        "elapsedMs": elapsed_ms,
    });
    if context_reset {
        payload["contextReset"] = json!(true);
    }
    if !possibly_landed.is_empty() {
        payload["possiblyLandedCallIds"] = json!(possibly_landed);
    }
    if let Some(journal) = frame
        .get("journal")
        .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
    {
        payload["journal"] = journal.clone();
    }
    if let Some(partial) = frame
        .get("partial")
        .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
    {
        payload["partial"] = partial.clone();
    }

    redact_host_value(&state.host, &mut payload);

    let mut resp = (StatusCode::OK, axum::Json(payload)).into_response();
    attach_cors_and_headers(&state.http_guard, headers, &mut resp);
    resp
}
