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

    /// `redactEvent` with `preserveMuseEnvelope`: every string is redacted except a provider_usage snapshot
    /// (fixed vocabulary, timestamps, numbers and GOAT's instance id), which the helper put back untouched. The
    /// other envelope members it restored (event and item types, statuses, GOAT handles and turn ids) hold no
    /// text either rule changes.
    pub(super) fn scrub_event(&self, event: Value) -> Value {
        let usage = (event.get("type").and_then(Value::as_str) == Some("provider_usage"))
            .then(|| event.get("usage").cloned())
            .flatten();
        let mut cleaned = self.scrub_value(&event);
        if let (Some(usage), Some(map)) = (usage, cleaned.as_object_mut()) {
            map.insert("usage".into(), usage);
        }
        cleaned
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
