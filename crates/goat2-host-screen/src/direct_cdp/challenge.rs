//! Whether the page shows a CAPTCHA or bot challenge. Only a person answers one: the agent is told about it, and nothing it
//! sends reaches the page while it shows. Nothing here clicks, solves or waits for a challenge.

use super::super::outcome::refused;
use super::super::tab::{OpError, TabHandle};
use serde_json::{Map, Value, json};

/// Ops that reach the page or change how it sees the browser, so also a challenge. Reading, leaving the page and the
/// person's own input stay possible, and a saved login or secret keeps its own checks.
fn could_act(op: &str) -> bool {
    matches!(
        op,
        "click"
            | "hover"
            | "scroll"
            | "select_text"
            | "emulate"
            | "type_text"
            | "press_key"
            | "paste"
            | "set_value"
            | "select"
            | "drag"
            | "upload"
            | "evaluate"
            | "wait_for_function"
            | "route"
            | "clear_storage"
    )
}

/// The challenge a person sees on the page now. An error when the page could not be looked at.
pub(super) async fn visible(handle: &TabHandle) -> Result<Option<Value>, &'static str> {
    let look = handle.call_world(super::super::scripts::CHALLENGE_PROBE_FN, &[]);
    match super::race_with_dialog(handle, look).await {
        Ok(Some(Value::Bool(false))) => Ok(None),
        Ok(Some(shown)) if shown["vendor"].is_string() => Ok(Some(shown)),
        Ok(Some(_)) => Err("unavailable"),
        // A dialog blocks the page's scripts.
        Ok(None) => Err("dialog_open"),
        Err(OpError::Expired) => Err("expired"),
        Err(OpError::Closed) => Err("tab_closed"),
        Err(OpError::Failed) => Err("unavailable"),
    }
}

/// Why an op may not go out now: a challenge shows, or it is not known whether one does.
pub(crate) async fn refusal(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
) -> Option<Value> {
    // A reset only takes back what the agent changed. The host sends one after every cell that emulated.
    let resets = op == "emulate" && request.get("emulation") == Some(&json!({"reset": true}));
    if !could_act(op) || resets {
        return None;
    }
    match visible(handle).await {
        Ok(None) => None,
        Ok(Some(_)) => Some(refused("bot_challenge")),
        Err(reason) => Some(refused(reason)),
    }
}
