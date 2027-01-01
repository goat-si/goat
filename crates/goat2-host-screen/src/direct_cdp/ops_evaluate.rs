//! evaluate (parity with the "evaluate" case of the retired Node helper's tabActions.ts).
//!
//! The expression runs in the page's main world. Before that, expressions that read cookies are
//! refused ([super::evaluate_guard]); after it, the result passes the static redaction rules and a
//! dynamic redactor over every value the masking knows, collected before and after the run (cookie
//! values and masked field values). The fill fence and the record of pages a script ran in are kept
//! around this op ([super::ops_fill]). Low-entropy and preference cookies are spared by name and value
//! ([super::dynamic_secrets]), so a theme or language never corrupts a result.

use super::dynamic_secrets::{DynamicSecretRedactor, merge};
use super::outcome::{dispatched_ok, evaluation_failed, fits_value_budget, lost_channel, refused};
use super::tab::TabHandle;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const MAX_EXPRESSION_UNITS: usize = 65_536;

/// How V8 writes a stack frame into an error's description.
const FRAME: &str = "\n    at ";

/// Whether a failed evaluate looks as if the expression never ran: a SyntaxError without any frame.
/// V8 could not parse it then, so no code was on the stack. A SyntaxError the running code threw (JSON.parse) has
/// frames, and one from a rejected promise says so. The frames are in the error's own description:
/// `exceptionDetails.stackTrace` only comes while the console is on (ops_logs_console.rs).
fn looks_unparsed(evaluated: &Value) -> bool {
    let details = &evaluated["exceptionDetails"];
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let class = evaluated
        .pointer("/exceptionDetails/exception/className")
        .or_else(|| evaluated.pointer("/result/className"))
        .and_then(Value::as_str);
    let ran = details.get("stackTrace").is_some()
        || text(&details["exception"]["description"]).contains(FRAME)
        || text(&details["text"]).contains("in promise");
    class == Some("SyntaxError") && !ran
}

/// Whether errors on this page carry frames at all. A page can turn them off
/// (`Error.stackTraceLimit`, `Error.prepareStackTrace`); then a throw looks like a parse error.
/// Only read: an error thrown to find out would run the page's own `prepareStackTrace`.
const FRAMES_SHOWN: &str = r#"(() => {
  const limit = Object.getOwnPropertyDescriptor(Error, "stackTraceLimit")?.value;
  let owner = Error;
  while (owner && !Object.hasOwn(owner, "prepareStackTrace")) owner = Object.getPrototypeOf(owner);
  const format = owner ? Object.getOwnPropertyDescriptor(owner, "prepareStackTrace") : {};
  return !format.get && typeof format.value !== "function" && typeof limit === "number" && limit >= 1;
})()"#;

async fn errors_show_frames(handle: &TabHandle) -> bool {
    let read =
        json!({"expression": FRAMES_SHOWN, "returnByValue": true, "throwOnSideEffect": true});
    let answered = handle.cdp("Runtime.evaluate", read).await;
    answered.is_ok_and(|shown| shown["result"]["value"] == true)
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
    let secrets = async { Ok(super::ops::known_secrets(handle).await) };
    let before = match super::ops::race_with_dialog(handle, secrets).await {
        Ok(Some(Some(before))) => before,
        Ok(None) => return refused("dialog_open"),
        _ => return refused("unavailable"),
    };
    if Instant::now() >= handle.deadline {
        return refused("expired");
    }
    // A modal pauses Runtime.evaluate. Release the tab's operation lock so the next call can answer it.
    let mut started = false;
    let evaluate = async {
        started = true;
        handle.cdp(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": true}),
        ).await
    };
    let evaluated = match super::ops::race_with_dialog(handle, evaluate).await {
        Ok(Some(value)) => value,
        Ok(None) if !started => return refused("dialog_open"),
        Ok(None) => return pending_dialog(handle),
        Err(_) => return lost_channel(),
    };
    if evaluated.get("exceptionDetails").is_some() {
        // As the desktop answers: an expression that did not parse ran nothing and is refused; one
        // that threw may have acted before it did, so it is never reported as unsent.
        // An attached Chrome tab makes no such claim, as before.
        return if handle.external_tab_id.is_none()
            && looks_unparsed(&evaluated)
            && errors_show_frames(handle).await
        {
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
    let secrets = async { Ok(super::ops::known_secrets(handle).await) };
    let after = match super::ops::race_with_dialog(handle, secrets).await {
        Ok(Some(Some(after))) => after,
        Ok(None) => return pending_dialog(handle),
        _ => return lost_channel(),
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

fn pending_dialog(handle: &TabHandle) -> Value {
    let Some(dialog) = handle.with_tab(|tab| tab.dialog.clone()).flatten() else {
        return lost_channel();
    };
    // The page is paused, so neither its result nor a dialog message can be checked for secrets.
    dispatched_ok(
        &handle.request_id,
        Some(json!({"pendingDialog": {"seq": dialog.seq, "type": dialog.kind}})),
    )
}

#[cfg(test)]
#[path = "ops_evaluate_tests.rs"]
mod tests;
