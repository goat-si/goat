//! Thin mobile diagnostics redaction facade delegating directly to `goat2-secret-redaction`
//! (`MIG-17`, replacing duplicated Swift/Kotlin `DiagnosticsRedactor`).

use serde_json::{Map, Value};

/// Canonical placeholder written in place of redacted credentials.
pub const REDACTION_MARKER: &str = "[REDACTED]";

/// Default UTF-8 byte cap for a single diagnostic text chunk scrubbed on mobile.
pub const MAX_DIAGNOSTICS_BYTES: usize = 256 * 1024;

/// Scrubs diagnostic text via the single shared `goat2-secret-redaction` engine, bounding
/// oversized inputs safely on UTF-8 character boundaries.
pub fn redact_diagnostics_text(raw: &str) -> String {
    let bounded = truncate_utf8_budget(raw, MAX_DIAGNOSTICS_BYTES);
    goat2_secret_redaction::redact_diagnostic(bounded)
}

/// Like [`redact_diagnostics_text`], preserving `Bearer` / `Basic` scheme words on
/// `Authorization:` header lines.
pub fn redact_diagnostics_preserving_auth_scheme(raw: &str) -> String {
    let bounded = truncate_utf8_budget(raw, MAX_DIAGNOSTICS_BYTES);
    goat2_secret_redaction::redact_diagnostic_preserving_auth_scheme(bounded, REDACTION_MARKER)
}

/// Recursively scrubs credentials inside a parsed JSON value via `goat2-secret-redaction`,
/// additionally scrubbing diagnostic-profile credential patterns in both object keys and string leaves.
pub fn redact_diagnostics_json(value: &mut Value) {
    goat2_secret_redaction::redact_json_credentials(value);
    scrub_json_diagnostic(value);
}

/// Parses `raw` as JSON when valid and scrubs credentials structurally; otherwise falls back to
/// [`redact_diagnostics_text`].
pub fn redact_diagnostics_json_str(raw: &str) -> String {
    let bounded = truncate_utf8_budget(raw, MAX_DIAGNOSTICS_BYTES);
    if let Ok(mut parsed) = serde_json::from_str::<Value>(bounded) {
        redact_diagnostics_json(&mut parsed);
        if let Ok(serialized) = serde_json::to_string(&parsed) {
            return serialized;
        }
    }
    goat2_secret_redaction::redact_diagnostic(bounded)
}

/// Delegates credential key-name classification directly to `goat2-secret-redaction`.
pub fn is_sensitive_key(name: &str) -> bool {
    goat2_secret_redaction::is_secret_name(name)
}

/// Fail-closed check: returns `true` when `text` exceeds the inspection budget or when a fresh
/// redaction pass still modifies `text`.
pub fn has_residual_credential(text: &str) -> bool {
    if text.len() > MAX_DIAGNOSTICS_BYTES {
        return true;
    }
    goat2_secret_redaction::redact_diagnostic(text) != text
}

fn scrub_json_diagnostic(value: &mut Value) {
    match value {
        Value::String(s) => {
            if s != REDACTION_MARKER {
                *s = goat2_secret_redaction::redact_diagnostic(s);
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_json_diagnostic(item);
            }
        }
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (key, mut val) in entries {
                scrub_json_diagnostic(&mut val);
                let clean_key = goat2_secret_redaction::redact_diagnostic(&key);
                insert_apart(map, clean_key, val);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn insert_apart(map: &mut Map<String, Value>, key: String, val: Value) {
    if !map.contains_key(&key) {
        map.insert(key, val);
        return;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{key}#{suffix}");
        if !map.contains_key(&candidate) {
            map.insert(candidate, val);
            return;
        }
        suffix += 1;
    }
}

fn truncate_utf8_budget(raw: &str, max_bytes: usize) -> &str {
    if raw.len() <= max_bytes {
        return raw;
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    &raw[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delegates_diagnostic_scrubbing_to_shared_engine() {
        // Assemble synthetic 3-part token at runtime so static secret scanners do not false-positive.
        let synthetic_tok = [
            "eyJ",
            "hbGciOiJub25lIn0",
            ".",
            "eyJ",
            "zdWIiOiJ0ZXN0In0",
            ".",
            "c2lnbmF0dXJlMTIz",
        ]
        .concat();
        let bearer_hdr = format!("{}: {} {}", "Authorization", "Bearer", synthetic_tok);
        let redacted = redact_diagnostics_text(&bearer_hdr);
        assert!(redacted.contains(REDACTION_MARKER));
        assert!(!redacted.contains("hbGciOiJub25lIn0"));
        assert!(!has_residual_credential(&redacted));

        let preserved = redact_diagnostics_preserving_auth_scheme(&bearer_hdr);
        assert!(preserved.contains("Bearer"));
        assert!(preserved.contains(REDACTION_MARKER));
        assert!(!preserved.contains("hbGciOiJub25lIn0"));
    }

    #[test]
    fn scrubs_query_params_and_preserves_benign_diagnostics() {
        let sample = format!(
            "HTTP status code: 404 on https://host.example/pair?{}=abc99887766&ok=1",
            "access_token"
        );
        let redacted = redact_diagnostics_text(&sample);
        assert!(redacted.contains("HTTP status code: 404"));
        assert!(redacted.contains("ok=1"));
        assert!(!redacted.contains("abc99887766"));
        assert!(redacted.contains(REDACTION_MARKER));
    }

    #[test]
    fn scrubs_json_credentials_recursively_and_checks_sensitive_keys() {
        assert!(is_sensitive_key(&format!("{}_{}", "access", "token")));
        assert!(!is_sensitive_key("thread_id"));

        let key = format!("{}_{}", "refresh", "token");
        let raw_json = format!(r#"{{"{}":"tok_val_1234567890","threadId":"thr_1"}}"#, key);
        let scrubbed = redact_diagnostics_json_str(&raw_json);
        let parsed: Value = serde_json::from_str(&scrubbed).unwrap();
        assert_eq!(parsed[&key], REDACTION_MARKER);
        assert_eq!(parsed["threadId"], "thr_1");
        assert!(!has_residual_credential(&scrubbed));

        // Diagnostic-profile credentials embedded inside JSON object keys are also scrubbed.
        let hex_key = "a1b2c3d4".repeat(4);
        let keyed_json = format!(r#"{{"{}":"ok"}}"#, hex_key);
        let scrubbed_keyed = redact_diagnostics_json_str(&keyed_json);
        assert!(!scrubbed_keyed.contains(&hex_key));
        assert!(!has_residual_credential(&scrubbed_keyed));
    }

    #[test]
    fn caps_oversized_inputs_without_splitting_utf8_characters() {
        let huge = "가".repeat(MAX_DIAGNOSTICS_BYTES);
        let out = redact_diagnostics_text(&huge);
        assert!(!out.is_empty());
        assert!(out.len() <= MAX_DIAGNOSTICS_BYTES);
        assert!(out.is_char_boundary(out.len()));
        assert!(has_residual_credential(&huge));
    }
}
