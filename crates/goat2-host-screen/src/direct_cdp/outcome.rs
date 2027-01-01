//! Outcome helpers in the browser helper's wire shape (the retired Node helper's tabActions.ts), parsed
//! into [ScreenTabOutcome] at the port boundary exactly like answers from the Node helper.

use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};

/// `{kind:"refused", reason}`.
pub(crate) fn refused(reason: &str) -> Value {
    json!({"kind": "refused", "reason": reason})
}

/// `{kind:"ok", value?, receipt:{kind:"dispatched", requestId}}` for effecting ops.
pub(crate) fn dispatched_ok(request_id: &str, value: Option<Value>) -> Value {
    let mut outcome =
        json!({"kind": "ok", "receipt": {"kind": "dispatched", "requestId": request_id}});
    if let Some(value) = value.filter(|v| !v.is_null()) {
        outcome["value"] = value;
    }
    outcome
}

/// `{kind:"ok", value, truncated?}` for reads.
pub(crate) fn ok_value(value: Value, truncated: bool) -> Value {
    let mut outcome = json!({"kind": "ok", "value": value});
    if truncated {
        outcome["truncated"] = Value::Bool(true);
    }
    outcome
}

/// `{kind:"unknown", reason:"lost_channel"}`: the effect may have landed.
pub(crate) fn lost_channel() -> Value {
    json!({"kind": "unknown", "reason": "lost_channel"})
}

/// {kind:"unknown", reason:"navigation_failed"}: an opened page did not load, and its tab was closed. A request may
/// have reached a server, so it is never "nothing was sent".
pub(crate) fn navigation_failed() -> Value {
    json!({"kind": "unknown", "reason": "navigation_failed"})
}

/// {kind:"unknown", reason:"evaluation_failed"}: the expression threw in the page after it started, so
/// earlier statements may have taken effect. Its end is known, so it does not latch the tab.
pub(crate) fn evaluation_failed() -> Value {
    json!({"kind": "unknown", "reason": "evaluation_failed"})
}

/// Whether the outcome leaves the tab's state unknown (latches the tab's unknown-effect guard).
pub(crate) fn is_unknown(outcome: &Value) -> bool {
    outcome.get("kind").and_then(Value::as_str) == Some("unknown")
        && outcome.get("reason").and_then(Value::as_str) != Some("evaluation_failed")
}

/// The serialized size budget of a value (the contract's ScreenRelayValue cap).
pub(crate) fn fits_value_budget(value: &Value) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| {
        bytes.len() <= goat2_contracts::screen_relay::SCREEN_RELAY_VALUE_MAX_BYTES
    })
}

/// Parses a wire outcome; a value that does not parse (too big, wrong shape) becomes
/// `unknown lost_channel` when `effecting` (it may have landed) and `refused unavailable` otherwise.
pub(crate) fn to_outcome(mut outcome: Value, effecting: bool) -> ScreenTabOutcome {
    // Strip host-diagnostic extension keys not declared on ScreenTabOutcome's strict contract.
    if let Some(obj) = outcome.as_object_mut()
        && obj.get("kind").and_then(Value::as_str) == Some("refused")
    {
        obj.remove("locator_error");
        obj.remove("submission_diagnostics");
    }
    serde_json::from_value::<ScreenTabOutcome>(outcome).unwrap_or_else(|_| {
        let fallback = if effecting {
            lost_channel()
        } else {
            refused("unavailable")
        };
        serde_json::from_value(fallback).unwrap_or(ScreenTabOutcome::Unknown {
            reason: goat2_contracts::screen_relay::ScreenTabUnknownReason::LostChannel,
        })
    })
}

/// Ops that may change page or tab state (tabActions.ts EFFECTING_OPS).
pub(crate) fn is_effecting(op: &str) -> bool {
    matches!(
        op,
        "open"
            | "open_with_profile"
            | "close"
            | "navigate"
            | "history"
            | "reload"
            | "claim"
            | "claim_external_tab"
            | "keep"
            | "click"
            | "hover"
            | "type_text"
            | "press_key"
            | "scroll"
            | "set_value"
            | "drag"
            | "select_text"
            | "select"
            | "evaluate"
            | "dialog"
            | "upload"
            | "emulate"
            | "clear_storage"
            | "route"
            | "unroute"
            | "fill_secret"
            | "fill_login"
            | "fill_card"
            | "import_state"
            | "browser.import_state"
            | "paste"
            | "collect"
    )
}
