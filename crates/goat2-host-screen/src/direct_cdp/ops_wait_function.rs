//! wait_for_function: polls a read-only page expression until it is truthy.
//!
//! The same cookie and storage guard as evaluate runs first, and the browser itself refuses any side
//! effect (`throwOnSideEffect`), so a refusal always means that nothing changed. A value leaves the host
//! only after the masking values were read again.

use super::super::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets, merge};
use super::super::ops_evaluate::snapshot;
use super::super::outcome::{fits_value_budget, ok_value, refused};
use super::super::tab::TabHandle;
use super::super::transport::CdpError;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

const MAX_EXPRESSION_UNITS: usize = 16_384;
const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_TIMEOUT_MS: u64 = 30_000;
const DEFAULT_POLLING_MS: u64 = 100;
/// How long one run of the expression may take.
const MAX_RUN: Duration = Duration::from_millis(1_000);
/// Room for the browser to answer after it stopped a run.
const RUN_GRACE: Duration = Duration::from_millis(500);
/// Runs in a row the browser may leave unanswered while the page moves.
const MAX_FAILED_RUNS: u32 = 5;

/// JavaScript truthiness of a by-value CDP result.
fn truthy(result: &Value) -> bool {
    if let Some(special) = result["unserializableValue"].as_str() {
        return !matches!(special, "NaN" | "-0" | "0n" | "-0n");
    }
    match &result["value"] {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub(super) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let millis = |key: &str, default: u64, min: u64, max: u64| match request.get(key) {
        None => Some(default),
        Some(v) => v.as_u64().filter(|n| (min..=max).contains(n)),
    };
    let expression = request
        .get("expression")
        .and_then(Value::as_str)
        .filter(|e| !e.trim().is_empty() && e.encode_utf16().count() <= MAX_EXPRESSION_UNITS);
    let (Some(expression), Some(timeout), Some(polling)) = (
        expression,
        millis("timeoutMs", DEFAULT_TIMEOUT_MS, 0, MAX_TIMEOUT_MS),
        millis("pollingMs", DEFAULT_POLLING_MS, 50, 2_000),
    ) else {
        return refused("params_not_allowed");
    };
    if super::super::evaluate_guard::check_blocked_evaluate_expression(expression).blocked {
        return refused("redaction_refused");
    }
    let until = (Instant::now() + Duration::from_millis(timeout)).min(handle.deadline);
    let mut polls = 0u64;
    let mut failed_runs = 0;
    // The masking values of the current document, read before the expression first runs in it.
    let mut held: Option<(u64, DynamicSecrets)> = None;
    loop {
        if Instant::now() >= handle.deadline {
            return refused("expired");
        }
        let Some((document, dialog)) = handle.with_tab(|t| (t.doc_generation, t.dialog.is_some()))
        else {
            return refused("tab_closed");
        };
        if dialog {
            return refused("unavailable");
        }
        if held.as_ref().is_none_or(|(known, _)| *known != document) {
            held = snapshot(handle).await.map(|values| (document, values));
        }
        let Some((_, before)) = &held else {
            failed_runs += 1;
            if failed_runs >= MAX_FAILED_RUNS {
                return refused("redaction_refused");
            }
            tokio::time::sleep(Duration::from_millis(polling)).await;
            continue;
        };
        let left = until.saturating_duration_since(Instant::now());
        let budget = left.clamp(Duration::from_millis(50), MAX_RUN);
        polls += 1;
        let answered = handle
            .cdp_raw(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "throwOnSideEffect": true,
                    "returnByValue": true,
                    "awaitPromise": false,
                    "userGesture": false,
                    "silent": true,
                    "timeout": budget.as_millis() as u64,
                }),
                Instant::now() + budget + RUN_GRACE,
            )
            .await;
        match answered {
            Ok(answer) if answer.get("exceptionDetails").is_some() => {
                return refused("evaluation_failed");
            }
            Ok(answer) => {
                failed_runs = 0;
                if truthy(&answer["result"])
                    && let Some(reply) =
                        met(handle, document, before, &answer["result"], polls).await
                {
                    return reply;
                }
            }
            Err(CdpError::Closed | CdpError::Connect) => return refused("disconnected"),
            // The browser stopped an expression that ran past its time.
            Err(CdpError::Protocol { message, .. })
                if message.to_ascii_lowercase().contains("terminated") =>
            {
                return refused("evaluation_failed");
            }
            // The page is between two documents, or too busy to answer.
            Err(CdpError::Timeout | CdpError::Protocol { .. }) => {
                failed_runs += 1;
                if failed_runs >= MAX_FAILED_RUNS {
                    return refused("unavailable");
                }
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return ok_value(
                json!({"status": "timeout", "met": false, "polls": polls}),
                false,
            );
        }
        tokio::time::sleep(left.min(Duration::from_millis(polling))).await;
    }
}

/// The reply for a truthy result, masked; None when the page moved to another document meanwhile (the
/// expression is asked again there).
async fn met(
    handle: &TabHandle,
    document: u64,
    before: &DynamicSecrets,
    result: &Value,
    polls: u64,
) -> Option<Value> {
    let (Some(after), Some(seen)) = (
        snapshot(handle).await,
        super::super::ops::seen_secrets(handle),
    ) else {
        return Some(refused("redaction_refused"));
    };
    if handle.with_tab(|t| t.doc_generation)? != document {
        return None;
    }
    let seen = DynamicSecrets {
        cookies: Vec::new(),
        sensitive_values: seen,
    };
    let mut value = result["value"].clone();
    let cut = super::super::redact::redact_unknown_value(&mut value);
    if let Some(redactor) = DynamicSecretRedactor::new(&merge(&merge(before, &after), &seen)) {
        redactor.redact_value(&mut value);
    }
    let reply = json!({"status": "met", "met": true, "value": value, "polls": polls});
    Some(if fits_value_budget(&reply) {
        ok_value(reply, cut > 0)
    } else {
        refused("unavailable")
    })
}

#[cfg(test)]
#[path = "ops_wait_function_tests.rs"]
mod tests;
