//! fetch (the retired Node helper's tabFetch.ts): a same-context GET from the tab, rendered as markdown
//! or text and redacted.
//!
//! The request is made by the page's renderer from the isolated world (page scripts cannot replace
//! `fetch` there; the helper runs it in the main world), so it passes the tab's Fetch egress guard
//! and its context's SOCKS policy proxy like any page request, with the page's own cookies. The
//! answer passes the static rules and every value the masking knows for the tab (cookies and
//! sensitive field values); a fetch whose values cannot be learned is refused.

use super::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use super::outcome::{fits_value_budget, ok_value, refused};
use super::tab::{OpError, TabHandle};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::Instant;

const MAX_FETCH_BODY_BYTES: u64 = 262_144;
const MAX_FETCH_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_MAX_CHARS: u64 = 16_384;
const MAX_FETCH_CHARS: u64 = 131_072;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
const TAB_FETCH_FN: &str = include_str!("js/tab_fetch.js");

/// Why a fetch that never got a response failed (tabFetch.ts classifyFetchError).
fn classify(message: &str, cross_origin: bool) -> &'static str {
    let lower = message.to_lowercase();
    if lower.contains("content security policy") || lower.contains("csp") {
        "csp"
    } else if lower.contains("err_name_not_resolved")
        || lower.contains("dns")
        || lower.contains("enotfound")
    {
        "dns"
    } else if lower.contains("cors") || (cross_origin && lower.contains("failed to fetch")) {
        "cors"
    } else {
        "network"
    }
}

fn utf16_prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

/// Serves fetch.
pub(crate) async fn run(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let Some(raw_url) = request.get("url").and_then(Value::as_str) else {
        return refused("params_not_allowed");
    };
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return refused("params_not_allowed");
    };
    if !matches!(parsed.scheme(), "http" | "https")
        || !super::egress::is_allowed_navigation_url(raw_url, handle.browser.egress)
    {
        return refused("params_not_allowed");
    }
    let format = match request.get("format") {
        None => "markdown",
        Some(Value::String(f)) if f == "markdown" || f == "text" => f.as_str(),
        Some(_) => return refused("params_not_allowed"),
    };
    let max_chars = match request.get("maxChars") {
        None => DEFAULT_MAX_CHARS,
        Some(v) => match v.as_u64().filter(|n| (1..=MAX_SAFE_INTEGER).contains(n)) {
            Some(n) => n.min(MAX_FETCH_CHARS),
            None => return refused("params_not_allowed"),
        },
    };
    let left = handle.deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return refused("expired");
    }
    let timeout = left
        .min(Duration::from_millis(MAX_FETCH_TIMEOUT_MS))
        .max(Duration::from_millis(100));
    let fetched = handle
        .call_world(
            TAB_FETCH_FN,
            &[
                json!(parsed.as_str()),
                json!(MAX_FETCH_BODY_BYTES),
                json!(timeout.as_millis() as u64),
                json!(format),
            ],
        )
        .await;
    let fetched = match fetched {
        Ok(Value::Object(fetched)) => fetched,
        Ok(_) | Err(OpError::Failed) => return refused("unavailable"),
        Err(OpError::Expired) => return refused("expired"),
        Err(OpError::Closed) => return refused("tab_closed"),
    };
    let Some(mut values) = super::ops::known_secrets(handle).await else {
        return refused("redaction_refused");
    };
    let Some(seen) = super::ops::seen_secrets(handle) else {
        return refused("redaction_refused");
    };
    values.extend(seen);
    let redactor = DynamicSecretRedactor::new(&DynamicSecrets {
        cookies: Vec::new(),
        sensitive_values: values,
    });
    let scrub_text = |s: &str| {
        let text = super::redact::redact_observed_text(s);
        match &redactor {
            Some(redactor) => redactor.redact_text(&text),
            None => text,
        }
    };
    let scrub_url = |s: &str| {
        let url = super::redact::redact_url(s);
        match &redactor {
            Some(redactor) => redactor.redact_text(&url),
            None => url,
        }
    };
    if fetched.get("kind").and_then(Value::as_str) == Some("err") {
        let message = fetched.get("message").and_then(Value::as_str).unwrap_or("");
        let cross_origin = fetched.get("crossOrigin") == Some(&Value::Bool(true));
        return ok_value(
            json!({
                "url": scrub_url(parsed.as_str()),
                "status": 0,
                "ok": false,
                "contentType": "",
                "format": format,
                "text": "",
                "truncated": false,
                "detail": classify(message, cross_origin),
            }),
            false,
        );
    }
    let final_url = fetched
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| !u.is_empty())
        .unwrap_or(parsed.as_str());
    let content_type = fetched
        .get("contentType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut text = scrub_text(fetched.get("text").and_then(Value::as_str).unwrap_or(""));
    let mut truncated = fetched.get("truncated") == Some(&Value::Bool(true));
    let max_chars = max_chars as usize;
    if text.encode_utf16().count() > max_chars {
        text = utf16_prefix(&text, max_chars).to_owned();
        truncated = true;
    }
    let mut value = json!({
        "url": scrub_url(final_url),
        "status": fetched.get("status").and_then(Value::as_u64).unwrap_or(0),
        "ok": fetched.get("ok") == Some(&Value::Bool(true)),
        "contentType": utf16_prefix(&scrub_text(content_type), 256),
        "format": format,
        "text": text,
        "truncated": truncated,
    });
    if let Some(bytes) = fetched
        .get("byteLength")
        .and_then(Value::as_f64)
        .filter(|b| b.is_finite())
    {
        value["byteLength"] = json!(bytes as u64);
    }
    if !fits_value_budget(&value) {
        return refused("unavailable");
    }
    ok_value(value, false)
}
