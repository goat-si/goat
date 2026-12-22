//! evaluate (parity with the "evaluate" case of the retired Node helper's tabActions.ts).
//!
//! The expression runs in the page's main world. Before that, expressions that read cookies are
//! refused ([super::evaluate_guard]); after it, the result passes the static redaction rules and a
//! dynamic redactor over every value the masking knows, collected before and after the run (cookie
//! values and masked field values). The headless backend has no secret fill, so no fill fence or
//! taint record is needed here. Low-entropy and preference cookies are spared by name and value
//! ([super::dynamic_secrets]), so a theme or language never corrupts a result.

use super::dynamic_secrets::{DynamicSecretRedactor, merge};
use super::outcome::{dispatched_ok, evaluation_failed, fits_value_budget, lost_channel, refused};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const MAX_EXPRESSION_UNITS: usize = 65_536;

/// Whether the answer of a failed evaluate says the expression never ran: V8 could not parse it, so
/// no page code is on the stack. A SyntaxError the running code threw (JSON.parse) has frames, and one
/// from a rejected promise says so.
fn failed_to_parse(evaluated: &Value) -> bool {
    let class = evaluated
        .pointer("/exceptionDetails/exception/className")
        .or_else(|| evaluated.pointer("/result/className"))
        .and_then(Value::as_str);
    let details = &evaluated["exceptionDetails"];
    let ran = details["stackTrace"]["callFrames"]
        .as_array()
        .is_some_and(|frames| !frames.is_empty())
        || details["stackTrace"].get("parent").is_some()
        || details["text"]
            .as_str()
            .is_some_and(|text| text.contains("in promise"));
    class == Some("SyntaxError") && !ran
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
    let Some(before) = super::ops::known_secrets(handle).await else {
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
        // As the desktop answers: an expression that did not parse ran nothing and is refused; one
        // that threw may have acted before it did, so it is never reported as unsent.
        // Chromium reports the stack only where Runtime is enabled. The extension transport never enables
        // it, so there a parse error and a throw look alike and neither may be reported as unsent.
        let has_stacks = handle.external_tab_id.is_none();
        return if has_stacks && failed_to_parse(&evaluated) {
            refused("evaluation_failed")
        } else {
            evaluation_failed()
        };
    }
    let mut result = evaluated
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null);
    // After the run the page may hold new secrets. Without a complete read of them the result is
    // withheld; the expression already ran, so the outcome is unknown (it may have landed).
    let Some(after) = super::ops::known_secrets(handle).await else {
        return lost_channel();
    };
    let redactor = DynamicSecretRedactor::new(&merge(&before, &after));
    let cut = super::redact::redact_unknown_value(&mut result, redactor.as_ref());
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
