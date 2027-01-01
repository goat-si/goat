//! Extra tab operations.

use super::dynamic_secrets::DynamicSecrets;
use super::outcome::{dispatched_ok, lost_channel, refused};
use super::redact::{lower_limits, redact_url};
use super::scripts::CLEAR_SESSION_FN;
use super::tab::{
    PendingDialog, TabEntry, TabHandle, redact_dialog_location_field, sanitize_dialog_location,
};
use super::transport::CdpError;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const STORAGE_KINDS: [&str; 6] = [
    "cookies",
    "local_storage",
    "session_storage",
    "indexed_db",
    "cache_storage",
    "service_workers",
];

/// Whether storage on this page's origin stays untouched: an identity-provider sign-in or payment
/// host, or a parent domain of one (the rule set routes use). Clearing it would sign the person out.
pub(crate) fn protected_storage_origin(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    parsed.host_str().is_some_and(|host| {
        goat2_host_secrets::blocked_hosts::evaluate_passkey_rp_id(host.trim_end_matches('.'))
            .is_blocked()
    })
}

fn parse_storage_kinds(raw: Option<&Value>) -> Option<Vec<&str>> {
    let Some(raw) = raw else {
        return Some(STORAGE_KINDS.to_vec());
    };
    let values = raw.as_array()?;
    if values.is_empty() || values.len() > STORAGE_KINDS.len() {
        return None;
    }
    let mut kinds = Vec::new();
    for value in values {
        let kind = value.as_str()?;
        if !STORAGE_KINDS.contains(&kind) || kinds.contains(&kind) {
            return None;
        }
        kinds.push(kind);
    }
    Some(kinds)
}

async fn clear_storage(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(kinds) = parse_storage_kinds(request.get("storages")) else {
        return refused("params_not_allowed");
    };
    let Some((url, dialog)) = handle.with_tab(|tab| (tab.url.clone(), tab.dialog.is_some())) else {
        return refused("tab_closed");
    };
    if dialog {
        return refused("unavailable");
    }
    if (handle.browser.policy)().refusal(&url).is_some() {
        return refused("blocked_host");
    }
    let Ok(parsed) = url::Url::parse(&url) else {
        return refused("params_not_allowed");
    };
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return refused("params_not_allowed");
    }
    if protected_storage_origin(&url) {
        return refused("blocked_host");
    }
    let origin = parsed.origin().ascii_serialization();
    if Instant::now() >= handle.deadline {
        return refused("expired");
    }
    let storage_types: Vec<&str> = kinds
        .iter()
        .filter_map(|kind| match *kind {
            "session_storage" => None,
            "indexed_db" => Some("indexeddb"),
            kind => Some(kind),
        })
        .collect();
    if !storage_types.is_empty()
        && handle
            .cdp(
                "Storage.clearDataForOrigin",
                json!({"origin": origin, "storageTypes": storage_types.join(",")}),
            )
            .await
            .is_err()
    {
        return lost_channel();
    }
    if kinds.contains(&"session_storage") {
        match handle.call_world(CLEAR_SESSION_FN, &[json!(origin)]).await {
            Ok(Value::Bool(true)) => {}
            _ => return lost_channel(),
        }
    }
    dispatched_ok(
        &handle.request_id,
        Some(json!({"cleared": kinds, "origin": redact_url(&origin)})),
    )
}

fn dialog_response_value(
    pending: &PendingDialog,
    known: Option<DynamicSecrets>,
    seen: Option<Vec<String>>,
    same_origin_with_main_frame: bool,
) -> Option<Value> {
    let max_url_chars = lower_limits(None).max_url_chars;
    let include_url = same_origin_with_main_frame && known.is_some() && seen.is_some();
    let mut secrets = known.unwrap_or_default();
    if let Some(seen_values) = seen {
        secrets.sensitive_values.extend(seen_values);
    }
    let mut val = Map::new();
    if let Some(origin) = pending.origin.as_deref() {
        let masked = redact_dialog_location_field(origin, &secrets, max_url_chars, true);
        if !masked.is_empty() {
            val.insert("origin".into(), json!(masked));
        }
    }
    if include_url && let Some(url) = pending.url.as_deref() {
        let masked = redact_dialog_location_field(url, &secrets, max_url_chars, false);
        if !masked.is_empty() {
            val.insert("url".into(), json!(masked));
        }
    }
    if val.is_empty() {
        return None;
    }
    // Preserve backward-compatible `sent: true` expected by `screen/tabs.rs` when `value` is non-null.
    val.insert("sent".into(), json!(true));
    Some(Value::Object(val))
}

/// Waits until the tab shows a dialog.
async fn next_dialog(handle: &TabHandle) {
    while let Some(changed) = handle.with_tab(|tab| tab.changed.clone()) {
        let mut notified = std::pin::pin!(changed.notified());
        notified.as_mut().enable();
        if handle.with_tab(|tab| tab.dialog.is_some()) != Some(false) {
            return;
        }
        notified.await;
    }
}

async fn dialog(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(accept) = request.get("accept").and_then(Value::as_bool) else {
        return refused("params_not_allowed");
    };
    if request.get("promptText").is_some_and(|v| !v.is_string()) {
        return refused("params_not_allowed");
    }
    let Some((Some(pending), page)) = handle.with_tab(|tab| (tab.dialog.clone(), tab.url.clone()))
    else {
        return refused("no_open_dialog");
    };
    let policy = (handle.browser.policy)();
    for url in std::iter::once(page.as_str()).chain(pending.url.as_deref()) {
        if policy.refusal(url).is_some() {
            return refused("blocked_host");
        }
        if let Some(reason) = crate::screen::dialog_page_refusal(url) {
            return refused(reason);
        }
    }
    if Instant::now() >= handle.deadline {
        return refused("expired");
    }
    let mut params = json!({"accept": accept});
    if accept && let Some(text) = request.get("promptText") {
        params["promptText"] = text.clone();
    }
    // The page may open its next dialog as soon as this one closes, so only this one's record is ever cleared.
    let clear = |tab: &mut TabEntry| {
        if tab.dialog.as_ref().is_some_and(|d| d.seq == pending.seq) {
            tab.dialog = None;
        }
    };
    let answered = handle
        .cdp_raw("Page.handleJavaScriptDialog", params, handle.deadline)
        .await;
    if let Err(error) = answered {
        // It closed on its own just before the answer.
        if matches!(&error, CdpError::Protocol { message, .. } if message.contains("No dialog is showing"))
        {
            handle.with_tab(clear);
            return refused("no_open_dialog");
        }
        return lost_channel();
    }
    // Clear dialog state only after CDP accepted the dismissal, then sweep secrets once scripts
    // have resumed so any password copied into the URL path is redacted before `url` is emitted.
    // The page may open its next dialog as soon as this one closes (a confirm chained into a
    // prompt), and that dialog's opening event can be recorded before this answer returns: clear
    // only the dialog answered here, or the open one is forgotten and every later page call waits
    // out its deadline.
    let main_origin = handle
        .with_tab(|tab| {
            clear(tab);
            sanitize_dialog_location(Some(&tab.url)).0
        })
        .flatten();
    let same_origin = pending.origin.is_some() && pending.origin == main_origin;
    let known = if pending.origin.is_some() || pending.url.is_some() {
        // A page that asks its next question stands still and cannot be read: the location is left out then.
        tokio::select! {
            known = super::ops::known_secrets(handle) => known,
            () = next_dialog(handle) => None,
        }
    } else {
        None
    };
    let seen = super::ops::seen_secrets(handle);
    let value = dialog_response_value(&pending, known, seen, same_origin);
    dispatched_ok(&handle.request_id, value)
}

pub(crate) async fn run(handle: &TabHandle, op: &str, request: &Map<String, Value>) -> Value {
    match op {
        "clear_storage" => clear_storage(handle, request).await,
        "dialog" => dialog(handle, request).await,
        "emulate" | "pdf" => super::ops_emulate::run(handle, op, request).await,
        "evaluate" => super::ops_evaluate::run(handle, request).await,
        _ => refused("unsupported_op"),
    }
}

#[cfg(test)]
#[path = "ops_extra_tests.rs"]
mod tests;
