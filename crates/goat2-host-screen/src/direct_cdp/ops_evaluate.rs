//! evaluate (parity with the "evaluate" case of the retired Node helper's tabActions.ts).
//!
//! The expression runs in the page's main world. Before that, expressions that read cookies are
//! refused ([super::evaluate_guard]); after it, the result passes the static redaction rules and a
//! dynamic redactor over every value the masking knows, collected before and after the run (cookie
//! values and masked field values). The headless backend has no secret fill, so no fill fence or
//! taint record is needed here. All cookies count as sensitive (the helper only spares short or
//! preference-named cookies that are not httpOnly), which redacts at least as much.

use super::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets, merge};
use super::outcome::{dispatched_ok, fits_value_budget, lost_channel, refused};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const MAX_EXPRESSION_UNITS: usize = 65_536;

pub(crate) async fn snapshot(handle: &TabHandle) -> Option<DynamicSecrets> {
    let values = super::ops::known_secrets(handle).await?;
    Some(DynamicSecrets {
        cookies: Vec::new(),
        sensitive_values: values,
    })
}

/// Runs evaluate.
pub(crate) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(expression) = request
        .get("expression")
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty() && e.encode_utf16().count() <= MAX_EXPRESSION_UNITS)
    else {
        return refused("params_not_allowed");
    };
    if super::evaluate_guard::check_blocked_evaluate_expression(expression).blocked {
        return refused("redaction_refused");
    }
    // Unreadable secrets: nothing could be redacted from the result, so nothing runs.
    let Some(before) = snapshot(handle).await else {
        return refused("unavailable");
    };
    if Instant::now() >= handle.deadline {
        return refused("expired");
    }
    let evaluated = handle
        .cdp(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": true}),
        )
        .await;
    let Ok(evaluated) = evaluated else {
        return lost_channel();
    };
    if evaluated.get("exceptionDetails").is_some() {
        return lost_channel();
    }
    let mut result = evaluated
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null);
    // After the run the page may hold new secrets. Without a complete read of them the result is
    // withheld; the expression already ran, so the outcome is unknown (it may have landed).
    let Some(after) = snapshot(handle).await else {
        return lost_channel();
    };
    let cut = super::redact::redact_unknown_value(&mut result);
    if let Some(redactor) = DynamicSecretRedactor::new(&merge(&before, &after)) {
        redactor.redact_value(&mut result);
    }
    // Values past the depth cap came back as a marker: say so, so the cut result is never read as the whole.
    let value = if cut > 0 {
        json!({"result": result, "truncated": true, "omittedValues": cut})
    } else {
        json!({"result": result})
    };
    if !fits_value_budget(&value) {
        return lost_channel();
    }
    dispatched_ok(&handle.request_id, Some(value))
}

#[cfg(test)]
#[path = "ops_evaluate_tests.rs"]
mod tests;
