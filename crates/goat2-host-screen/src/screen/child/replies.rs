//! Error and reply frames for screen calls: script-error classification, app/phone error serialization and app reply hoisting.

use super::*;

/// Classifies uncaught guest JS exceptions (e.g. `TypeError`, `ReferenceError`) as
/// `"script_error"` instead of letting callers default them to `"downstream_failure"` (`DF-801`).
pub(super) fn classify_script_error_frame(frame: &mut Value) {
    if frame.get("status").and_then(Value::as_str) != Some("failed") {
        return;
    }
    let Some(error) = frame.get_mut("error").and_then(Value::as_object_mut) else {
        return;
    };
    if error.get("code").and_then(Value::as_str).is_some() {
        return;
    }
    let msg = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if matches!(
        msg,
        "Host calls remain unawaited."
            | "A promise remains suspended; reset is required."
            | "Promise tracking limit reached; reset is required."
    ) {
        return;
    }
    error.insert("code".into(), json!("script_error"));
}

/// Serializes an [crate::screen::app_port::AppError] into a JSON-RPC error frame, preserving PII-safe
/// structured metadata (`refused`, `detail`, `rawCode`, `recoveryAction`, `retryAfterMs`).
pub(super) fn serialize_app_error(error: &crate::screen::app_port::AppError) -> Value {
    let landed = error.effect().may_have_landed();
    let mut err = serde_json::Map::new();
    err.insert("code".into(), json!(error.code()));
    err.insert("message".into(), json!(error.message()));
    if let Some(next_step) = error.next_step() {
        err.insert("nextStep".into(), json!(next_step));
    }
    err.insert("effectStarted".into(), json!(landed));
    err.insert("safety".into(), json!({"possibleCommit": landed}));
    if let Some(refused) = error.refused() {
        err.insert("refused".into(), json!(refused));
    }
    if let Some(detail) = error.detail() {
        err.insert("detail".into(), json!(detail.as_str()));
    }
    if let Some(raw_code) = error.raw_code() {
        err.insert("rawCode".into(), json!(raw_code.as_str()));
    }
    if let Some(action) = error.recovery_action() {
        err.insert("recoveryAction".into(), json!(action));
    }
    if let Some(ms) = error.retry_after_ms() {
        err.insert("retryAfterMs".into(), json!(ms));
    }
    if !error.candidate_windows().is_empty() {
        err.insert("candidateWindows".into(), json!(error.candidate_windows()));
    }
    json!({"error": Value::Object(err)})
}

/// Serializes a [crate::screen::phone_port::PhoneError] into a JSON-RPC error frame, preserving PII-safe
/// structured metadata (`detail`, `rawCode`, `recoveryAction`) and conservative effect flags.
pub(super) fn serialize_phone_error(error: &crate::screen::phone_port::PhoneError) -> Value {
    let landed = error.effect().may_have_landed();
    let mut err = serde_json::Map::new();
    err.insert("code".into(), json!(error.code()));
    err.insert("message".into(), json!(error.message()));
    if let Some(next_step) = error.next_step() {
        err.insert("nextStep".into(), json!(next_step));
    }
    err.insert("effectStarted".into(), json!(landed));
    err.insert("nothingSent".into(), json!(!landed));
    err.insert("safety".into(), json!({"possibleCommit": landed}));
    if let Some(detail) = error.detail() {
        err.insert("detail".into(), json!(detail.as_str()));
    }
    if let Some(raw_code) = error.raw_code() {
        err.insert("rawCode".into(), json!(raw_code.as_str()));
    }
    if let Some(action) = error.recovery_action() {
        err.insert("recoveryAction".into(), json!(action));
    }
    if let Some(ms) = error.retry_after_ms() {
        err.insert("retryAfterMs".into(), json!(ms));
    }
    if !error.candidates().is_empty() {
        err.insert("candidates".into(), json!(error.candidates()));
    } else if !error.app_candidates().is_empty() {
        err.insert("candidates".into(), json!(error.app_candidates()));
    }
    if !error.changing_nodes().is_empty() {
        err.insert("changingNodes".into(), json!(error.changing_nodes()));
    }
    json!({"error": Value::Object(err)})
}

/// Outcome of hoisting an [crate::screen::app_port::AppReply] into the cell wire envelope (`c`/`w`/`e`/`r`).
pub(super) struct FormattedAppReply {
    pub(super) response: Value,
    /// True if this reply must halt remaining calls in the active batch.
    pub(super) halts_batch: bool,
    /// True if this reply must halt subsequent effecting calls in the entire cell.
    pub(super) halts_cell: bool,
}

/// Hoists `AppReply` verdict metadata (`c`, `w`, `e`, `r`) to the top-level `result` object
/// (matching `tabs.rs`), strips `waitFor` metadata leakage (`DF-607`), promotes `partial` /
/// non-recoverable `refused` (`FAILED_CATEGORIES`, `DF-401`/`DF-406`), and passes Tier 2
/// `recoverable: true` refusals through without halting (`DF-806`).
pub(super) fn format_app_reply_response(
    method: crate::screen::app_port::AppMethod,
    reply: &mut crate::screen::app_port::AppReply,
) -> FormattedAppReply {
    let is_input_envelope = reply.value.as_object().is_some_and(|m| {
        m.get("category").and_then(Value::as_str).is_some() && m.contains_key("result")
    });
    if is_input_envelope {
        let mut map = reply.value.take().as_object().cloned().unwrap_or_default();
        let category = map
            .remove("category")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unverifiable".to_owned());
        let mut inner_value = map.remove("result").unwrap_or(Value::Null);
        if let Some(settle) = map.remove("settle") {
            if inner_value.is_null() {
                inner_value = json!({});
            }
            if let Some(obj) = inner_value.as_object_mut() {
                obj.insert("settle".into(), settle);
            }
        }
        let warnings: Vec<Value> = map
            .remove("warnings")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let evidence: Vec<Value> = map
            .remove("evidence")
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let refusal = map.remove("refusal");

        if category == "partial" {
            let not_sent_focus = warnings.iter().any(|w| {
                w.as_str()
                    .is_some_and(|s| s.contains("no text or keys were sent"))
            });
            let message = if not_sent_focus {
                "Target focus was not confirmed; a focus action may have been sent, but no text or keys were sent."
            } else {
                "The action only partially completed; its effect is uncertain."
            };
            return FormattedAppReply {
                response: json!({
                    "error": {
                        "code": "unknown_outcome",
                        "message": message,
                        "nextStep": "Observe the window before acting again; do not blindly resend.",
                        "effectStarted": true,
                        "safety": {"possibleCommit": true},
                        "recoveryAction": "use_different_tool",
                        "evidence": evidence,
                    }
                }),
                halts_batch: true,
                halts_cell: true,
            };
        }

        if category == "refused" {
            let is_recoverable = refusal
                .as_ref()
                .and_then(|r| r.get("recoverable"))
                .and_then(Value::as_bool)
                == Some(true);
            if is_recoverable {
                let mut result = serde_json::Map::new();
                result.insert("v".into(), inner_value);
                result.insert("c".into(), json!("refused"));
                result.insert("e".into(), Value::Array(evidence));
                if !warnings.is_empty() {
                    result.insert("w".into(), Value::Array(warnings));
                }
                // An input that may still land needs a fresh read before the next one.
                let may_land = refusal
                    .as_ref()
                    .is_some_and(|r| r["effectStarted"] == Value::Bool(true));
                if let Some(r) = refusal {
                    result.insert("r".into(), r);
                }
                return FormattedAppReply {
                    response: json!({"result": Value::Object(result)}),
                    halts_batch: true,
                    halts_cell: may_land,
                };
            }
            return FormattedAppReply {
                response: json!({
                    "error": {
                        "code": "downstream_failure",
                        "message": "The driver refused the input before it reached the app.",
                        "nextStep": "Observe the window and try an alternative approach.",
                        "effectStarted": false,
                        "safety": {"possibleCommit": false},
                        "evidence": evidence,
                    }
                }),
                halts_batch: true,
                halts_cell: false,
            };
        }

        let mut result = serde_json::Map::new();
        result.insert("v".into(), inner_value);
        result.insert("c".into(), json!(category));
        result.insert("e".into(), Value::Array(evidence));
        if !warnings.is_empty() {
            result.insert("w".into(), Value::Array(warnings));
        }
        return FormattedAppReply {
            response: json!({"result": Value::Object(result)}),
            halts_batch: category == "suspected_noop",
            halts_cell: false,
        };
    }

    if matches!(
        method,
        crate::screen::app_port::AppMethod::WaitFor
            | crate::screen::app_port::AppMethod::VerifyState
    ) && let Some(map) = reply.value.as_object_mut()
        && map.contains_key("category")
    {
        let category = map.remove("category");
        let evidence = map.remove("evidence");
        let mut result = serde_json::Map::new();
        result.insert("v".into(), reply.value.clone());
        if let Some(c) = category {
            result.insert("c".into(), c);
        }
        if let Some(e) = evidence {
            result.insert("e".into(), e);
        }
        return FormattedAppReply {
            response: json!({"result": Value::Object(result)}),
            halts_batch: false,
            halts_cell: false,
        };
    }

    FormattedAppReply {
        response: json!({"result": {"v": reply.value}}),
        halts_batch: false,
        halts_cell: false,
    }
}

/// The marker a cell puts on each member of a group it started together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BatchMeta {
    pub(super) index: usize,
    pub(super) size: usize,
    /// On the last member of an app.batch that asked to wait until the window comes to rest.
    pub(super) settle: bool,
}

pub(super) fn extract_batch_meta(frame: &Value) -> Option<BatchMeta> {
    let args = frame.get("args").and_then(Value::as_array)?.first()?;
    let batch = args.get("batch").and_then(Value::as_object)?;
    let index = batch.get("index")?.as_u64()? as usize;
    let size = batch.get("size")?.as_u64()? as usize;
    // app.batch holds up to 25 steps and is checked as a batch even when it holds one.
    let sizes = if crate::screen::app_port::is_step_batch(args) {
        1..=crate::screen::app_port::MAX_BATCH_STEPS
    } else {
        2..=16
    };
    (sizes.contains(&size) && index < size).then_some(BatchMeta {
        index,
        size,
        settle: batch.get("settle") == Some(&Value::Bool(true)),
    })
}

/// `for_good` says that no read lifts this halt.
pub(super) fn not_run_response(halted_by: u64, for_good: bool) -> Value {
    not_run(
        halted_by,
        if for_good {
            "This cell sends no more input. Continue in a new cell: call observe() first, then act."
        } else {
            "Take a full observe() of the window (not a query or a page) before acting again; after it this cell may act again."
        },
    )
}

/// Whether a halt lasts for the rest of the cell. Only a read of the app window named in [CellState::halt_lift] lifts one.
/// A tab read must not: a locator reads the page by itself, and a retry would then repeat a click that may have landed.
pub(super) fn halts_for_good(halted_by: u64, lift: Option<&(u64, String)>) -> bool {
    lift.is_none_or(|(call, _)| *call != halted_by)
}

/// [not_run_response] for a phone call: no phone read lifts a cell's halt.
pub(super) fn phone_not_run_response(halted_by: u64) -> Value {
    not_run(
        halted_by,
        "This cell sends no more phone input. Continue in a new cell: call phone.observe() first, then act. phone.releaseControl() still works in this cell.",
    )
}

fn not_run(halted_by: u64, next_step: &str) -> Value {
    json!({
        "error": {
            "code": "not_run",
            "message": format!("Call {halted_by} in this cell failed, so this call did not run."),
            "nextStep": next_step,
            "effectStarted": false,
            "safety": {"possibleCommit": false}
        }
    })
}
