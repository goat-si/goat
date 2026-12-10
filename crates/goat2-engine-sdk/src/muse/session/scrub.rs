//! The engine helper's event redaction for Muse (apps/engine-helper/src/redact.ts `createSafeHost`:
//! `redactString`, `redactValue` and `preserveMuseEnvelope` in engines/muse/index.ts), applied to every event the
//! native session writes before the translator's own redactor sees it, as on the helper path.

use serde_json::{Map, Value, json};

/// The marker redact.ts writes.
const REDACTED: &str = "[redacted]";

/// `[^\s"']`.
fn token_char(c: char) -> bool {
    !c.is_whitespace() && c != '"' && c != '\''
}

/// `value.replace(/Bearer\s+[^\s"']+/gi, "Bearer [redacted]")`.
pub(super) fn replace_bearer(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find("bearer") {
        let start = search + found;
        let after = start + "bearer".len();
        let spaces = text[after..]
            .find(|c: char| !c.is_whitespace())
            .unwrap_or(text.len() - after);
        let token_start = after + spaces;
        let token_len = text[token_start..]
            .find(|c: char| !token_char(c))
            .unwrap_or(text.len() - token_start);
        if spaces == 0 || token_len == 0 {
            search = after;
            continue;
        }
        out.push_str(&text[copied..start]);
        out.push_str("Bearer [redacted]");
        copied = token_start + token_len;
        search = copied;
    }
    out.push_str(&text[copied..]);
    out
}

/// `SENSITIVE_OBJECT_KEY`: /^(?:authorization|x[_-]api[_-]?key|api[_-]?key|password|passwd|client[_-]?secret|secret|
/// (?:access|bearer|refresh|id|session|auth|csrf|xsrf)[_-]?token|token|set[_-]?cookie|cookie)$/i.
fn sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let joined = |parts: &[&str]| {
        let mut forms = vec![parts.concat()];
        if parts.len() == 2 {
            forms.push(format!("{}_{}", parts[0], parts[1]));
            forms.push(format!("{}-{}", parts[0], parts[1]));
        }
        forms
    };
    let mut names: Vec<String> = [
        "authorization",
        "password",
        "passwd",
        "secret",
        "token",
        "cookie",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    names.extend(joined(&["api", "key"]));
    names.extend(joined(&["client", "secret"]));
    names.extend(joined(&["set", "cookie"]));
    for prefix in [
        "access", "bearer", "refresh", "id", "session", "auth", "csrf", "xsrf",
    ] {
        names.extend(joined(&[prefix, "token"]));
    }
    for sep in ["_", "-"] {
        names.extend(
            joined(&["api", "key"])
                .into_iter()
                .map(|rest| format!("x{sep}{rest}")),
        );
    }
    names.contains(&key)
}

/// The session's exact secrets, longest first (redact.ts `collectOrderedSecrets`).
pub(super) struct Scrubber {
    secrets: Vec<String>,
}

impl Scrubber {
    pub(super) fn new(mut secrets: Vec<String>) -> Self {
        secrets.retain(|secret| !secret.is_empty());
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.encode_utf16().count()));
        secrets.dedup();
        Self { secrets }
    }

    /// `redactString`.
    pub(super) fn scrub_text(&self, text: &str) -> String {
        let mut out = text.to_string();
        for secret in &self.secrets {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED);
            }
        }
        replace_bearer(&out)
    }

    /// `redactValue`.
    fn scrub_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.scrub_text(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.scrub_value(v)).collect())
            }
            Value::Object(record) => {
                if record.get("type").and_then(Value::as_str) == Some("image")
                    && let Some(data) = record.get("data").and_then(Value::as_str)
                    && self.scrub_text(data) != data
                {
                    let mut omitted = Map::new();
                    omitted.insert("type".into(), json!("image_omitted"));
                    if let Some(mime) = record.get("mimeType").and_then(Value::as_str) {
                        omitted.insert("mimeType".into(), json!(self.scrub_text(mime)));
                    }
                    omitted.insert("reason".into(), json!("redacted"));
                    return Value::Object(omitted);
                }
                Value::Object(
                    record
                        .iter()
                        .map(|(key, v)| {
                            let value = if sensitive_key(key) && !v.is_boolean() {
                                json!(REDACTED)
                            } else {
                                self.scrub_value(v)
                            };
                            (key.clone(), value)
                        })
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }

    /// `redactEvent`: every string redacted, then `preserveMuseEnvelope` puts the helper's own envelope members
    /// back.
    pub(super) fn scrub_event(&self, event: Value) -> Value {
        let mut cleaned = self.scrub_value(&event);
        preserve_envelope(&event, &mut cleaned);
        cleaned
    }
}

const STATUSES: &[&str] = &[
    "pending",
    "waiting",
    "running",
    "inProgress",
    "completed",
    "failed",
    "cancelled",
    "interrupted",
    "declined",
];
const ITEM_TYPES: &[&str] = &[
    "assistant_message",
    "reasoning",
    "subagent",
    "compaction",
    "command_execution",
    "file_change",
    "web_search",
    "dynamic_tool",
    "approval_request",
    "user_input_request",
    "error",
    "todo_list",
    "user_message",
];
const STREAM_KINDS: &[&str] = &[
    "assistant_text",
    "reasoning_text",
    "reasoning_summary_text",
    "plan_text",
    "command_output",
    "file_change_output",
    "unknown",
];
const REQUEST_KINDS: &[&str] = &["approval", "question", "signin"];
const STEER_STATUSES: &[&str] = &["completed", "cancelled"];
const OUTCOMES: &[&str] = &["done", "failed", "interrupted"];
const DRIVERS: &[&str] = &["muse"];
const REF_STRENGTHS: &[&str] = &["strong", "weak", "none"];
const ITEM_REQUEST_KINDS: &[&str] = &[
    "command",
    "file-read",
    "file-change",
    "mcp-elicitation",
    "permission",
];
const ORIGINS: &[&str] = &["provider_native"];
const FAILURE_CLASSES: &[&str] = &[
    "usage_limit",
    "provider_error",
    "transport_error",
    "permission_error",
    "validation_error",
    "unknown",
];
const STEP_STATUSES: &[&str] = &["pending", "running", "completed"];

/// index.ts `restoreField`: put `from[field]` back on `to` when it is a string (and in `allowed`, if given).
fn restore(from: Option<&Value>, to: Option<&mut Value>, field: &str, allowed: Option<&[&str]>) {
    let (Some(Value::Object(from)), Some(Value::Object(to))) = (from, to) else {
        return;
    };
    let Some(Value::String(value)) = from.get(field) else {
        return;
    };
    if allowed.is_none_or(|allowed| allowed.contains(&value.as_str())) {
        to.insert(field.to_string(), Value::String(value.clone()));
    }
}

/// Copy `from[field]` over `to[field]` as is (index.ts plain assignments).
fn copy_field(from: &Value, to: &mut Value, field: &str) {
    if let (Some(value), Some(to)) = (from.get(field), to.as_object_mut()) {
        to.insert(field.to_string(), value.clone());
    }
}

/// index.ts `preserveMuseEnvelope` (engines/muse/index.ts): the helper's fixed-vocabulary envelope members, at their
/// exact paths and only with values from their vocabulary, plus the values GOAT generates (turn ids, handles).
fn preserve_envelope(event: &Value, cleaned: &mut Value) {
    if !event.is_object() || !cleaned.is_object() {
        return;
    }
    copy_field(event, cleaned, "type");
    restore(Some(event), Some(cleaned), "turnId", None);
    restore(Some(event), Some(cleaned), "streamKind", Some(STREAM_KINDS));
    restore(Some(event), Some(cleaned), "kind", Some(REQUEST_KINDS));
    if event.get("status").is_some_and(Value::is_string) {
        restore(Some(event), Some(cleaned), "status", Some(STATUSES));
    } else {
        restore(
            event.get("status"),
            cleaned.get_mut("status"),
            "type",
            Some(STEER_STATUSES),
        );
    }
    restore(
        event.get("outcome"),
        cleaned.get_mut("outcome"),
        "type",
        Some(OUTCOMES),
    );
    restore(
        event.get("locator"),
        cleaned.get_mut("locator"),
        "turnId",
        None,
    );
    if let (Some(item), Some(out)) = (
        event.get("item").filter(|i| i.is_object()),
        cleaned.get_mut("item"),
    ) && out.is_object()
    {
        restore(Some(item), Some(out), "type", Some(ITEM_TYPES));
        restore(Some(item), Some(out), "status", Some(STATUSES));
        restore(Some(item), Some(out), "providerTurnId", None);
        restore(
            item.get("nativeItemRef"),
            out.get_mut("nativeItemRef"),
            "driver",
            Some(DRIVERS),
        );
        restore(
            item.get("nativeItemRef"),
            out.get_mut("nativeItemRef"),
            "strength",
            Some(REF_STRENGTHS),
        );
        restore(
            Some(item),
            Some(out),
            "requestKind",
            Some(ITEM_REQUEST_KINDS),
        );
        restore(Some(item), Some(out), "origin", Some(ORIGINS));
        restore(Some(item), Some(out), "driver", Some(DRIVERS));
        restore(
            item.get("failure"),
            out.get_mut("failure"),
            "class",
            Some(FAILURE_CLASSES),
        );
        if let (Some(steps), Some(Value::Array(out_steps))) = (
            item.get("steps").and_then(Value::as_array),
            out.get_mut("steps"),
        ) {
            for (index, step) in steps.iter().enumerate() {
                restore(
                    Some(step),
                    out_steps.get_mut(index),
                    "status",
                    Some(STEP_STATUSES),
                );
            }
        }
    }
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
    if kind == "provider_usage" {
        // Every field of provider_usage is fixed vocabulary, a timestamp, a finite number or GOAT's instance id.
        copy_field(event, cleaned, "usage");
        return;
    }
    if matches!(
        kind,
        "request_closed" | "continuation_requested" | "continuation_withdrawn"
    ) {
        copy_field(event, cleaned, "key");
    }
    // The continuation offer's text is GOAT's fixed sentence.
    if kind == "continuation_requested" {
        copy_field(event, cleaned, "text");
    }
    if kind != "request_opened" && kind != "session_request_opened" {
        return;
    }
    copy_field(event, cleaned, "key");
    copy_field(event, cleaned, "itemId");
    // A question's summary is GOAT's fixed text, never Muse's.
    if event.get("kind").and_then(Value::as_str) == Some("question") {
        copy_field(event, cleaned, "summary");
    }
    let (Some(item), Some(out)) = (
        event.get("item").filter(|i| i.is_object()),
        cleaned.get_mut("item"),
    ) else {
        return;
    };
    if !out.is_object() {
        return;
    }
    copy_field(item, out, "id");
    copy_field(item, out, "requestId");
    let (Some(questions), Some(Value::Array(out_questions))) = (
        item.get("questions").and_then(Value::as_array),
        out.get_mut("questions"),
    ) else {
        return;
    };
    for (index, question) in questions.iter().enumerate() {
        let Some(target) = out_questions.get_mut(index).filter(|t| t.is_object()) else {
            continue;
        };
        if !question.is_object() {
            continue;
        }
        copy_field(question, target, "id");
        let (Some(options), Some(Value::Array(out_options))) = (
            question.get("options").and_then(Value::as_array),
            target.get_mut("options"),
        ) else {
            continue;
        };
        for (at, option) in options.iter().enumerate() {
            if let Some(target_option) = out_options.get_mut(at).filter(|t| t.is_object())
                && option.is_object()
            {
                copy_field(option, target_option, "value");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_bearer_token_is_replaced() {
        assert_eq!(
            replace_bearer("use Bearer abc now"),
            "use Bearer [redacted] now"
        );
        assert_eq!(replace_bearer("x bearer\t'q"), "x bearer\t'q");
        assert_eq!(
            replace_bearer("BEARER a1 and Bearer\nzz"),
            "Bearer [redacted] and Bearer [redacted]"
        );
        assert_eq!(replace_bearer("Bearer"), "Bearer");
        assert_eq!(replace_bearer("xBearer tok"), "xBearer [redacted]");
    }

    #[test]
    fn sensitive_keys_follow_the_helper_regex() {
        for key in [
            "Authorization",
            "x-api-key",
            "X_APIKEY",
            "api_key",
            "apiKey",
            "client-secret",
            "access_token",
            "idToken",
            "set-cookie",
            "token",
            "passwd",
        ] {
            assert!(sensitive_key(key), "{key}");
        }
        for key in [
            "inputTokens",
            "tokens",
            "authorized",
            "keyId",
            "secretive",
            "x-api",
        ] {
            assert!(!sensitive_key(key), "{key}");
        }
    }

    #[test]
    fn envelope_members_survive_secrets_that_collide_with_them() {
        let scrubber = Scrubber::new(vec![
            "turn_finished".into(),
            "interrupted".into(),
            "approval:handle-1".into(),
        ]);
        let finished =
            json!({ "type": "turn_finished", "turnId": "t", "outcome": { "type": "interrupted" } });
        assert_eq!(scrubber.scrub_event(finished.clone()), finished);
        let opened = json!({
            "type": "request_opened",
            "turnId": "t",
            "key": "approval:handle-1",
            "itemId": "request:approval:handle-1",
            "kind": "approval",
            "summary": "run interrupted",
            "item": { "id": "request:approval:handle-1", "requestId": "approval:handle-1", "type": "approval_request", "status": "waiting", "prompt": "interrupted" },
        });
        let cleaned = scrubber.scrub_event(opened);
        assert_eq!(cleaned["key"], "approval:handle-1");
        assert_eq!(cleaned["item"]["requestId"], "approval:handle-1");
        assert_eq!(cleaned["item"]["id"], "request:approval:handle-1");
        assert_eq!(cleaned["summary"], "run [redacted]");
        assert_eq!(cleaned["item"]["prompt"], "[redacted]");
        let closed = json!({ "type": "request_closed", "key": "approval:handle-1" });
        assert_eq!(scrubber.scrub_event(closed.clone()), closed);
        let other = json!({ "type": "turn_finished", "turnId": "t", "outcome": { "type": "failed", "reason": "turn_finished" } });
        assert_eq!(
            scrubber.scrub_event(other)["outcome"],
            json!({ "type": "failed", "reason": "[redacted]" })
        );
    }

    #[test]
    fn events_are_scrubbed_like_the_helper() {
        let scrubber = Scrubber::new(vec!["s3cr3t-value-123".into()]);
        let event = json!({
            "type": "item_completed",
            "turnId": "t",
            "item": {
                "type": "dynamic_tool",
                "input": { "token": 42, "enabled": true, "q": "Bearer xyz s3cr3t-value-123" },
                "image": { "type": "image", "data": "AAs3cr3t-value-123", "mimeType": "image/png" },
            },
        });
        assert_eq!(
            scrubber.scrub_event(event),
            json!({
                "type": "item_completed",
                "turnId": "t",
                "item": {
                    "type": "dynamic_tool",
                    "input": { "token": "[redacted]", "enabled": true, "q": "Bearer [redacted] [redacted]" },
                    "image": { "type": "image_omitted", "mimeType": "image/png", "reason": "redacted" },
                },
            })
        );
        let usage =
            json!({ "type": "provider_usage", "usage": { "token": "kept", "label": "Bearer x" } });
        assert_eq!(scrubber.scrub_event(usage.clone()), usage);
    }
}
