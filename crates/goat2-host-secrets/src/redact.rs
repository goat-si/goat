//! The single redaction ruleset (crates/goat2-secret-redaction over packages/secret-redaction),
//! plus the JSON walkers the host's control plane and CLI redact values with (moved from
//! goat2-host `control/mod.rs`, PART_HOT Wave 2 W2-ports).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use regex::Regex;
use serde_json::Value;

use crate::secrets::approval_values::ApprovalValues;

pub use goat2_secret_redaction::*;

/// Recursively redacts all strings in `value` using longest-first replacement of `extra_secrets`
/// (with `crate::secrets::redact::replacement()`) followed by `crate::secrets::redact::redact_text`.
pub fn redact_value(value: &mut Value, extra_secrets: &[String]) {
    let mut sorted: Vec<&str> = extra_secrets
        .iter()
        .map(String::as_str)
        .filter(|secret| !secret.is_empty())
        .collect();
    sorted.sort_unstable_by_key(|secret| Reverse(secret.len()));
    redact_value_with_sorted(value, None, &sorted);
}

pub fn redact_text_with_sorted(
    text: &str,
    approval_values: Option<&ApprovalValues>,
    sorted_secrets: &[&str],
) -> String {
    let mut result = match approval_values {
        Some(values) => values.redact(text),
        None => text.to_owned(),
    };
    let replacement = crate::secrets::redact::replacement();
    for secret in sorted_secrets {
        if result.contains(secret) {
            result = result.replace(secret, replacement);
        }
    }
    crate::secrets::redact::redact_text(&result)
}

/// Recursively redacts all strings and object keys in `value` using `redact`.
/// Uses a zero-allocation fast path when no object keys change, and keeps colliding
/// redacted keys apart in linear time (`"<key> 2"`, `"<key> 3"`, ...).
pub fn redact_value_with(value: &mut Value, redact: impl Fn(&str) -> String) {
    redact_value_with_ref(value, &redact);
}

fn redact_value_with_ref(value: &mut Value, redact: &impl Fn(&str) -> String) {
    match value {
        Value::String(text) => {
            let next = redact(text);
            if next != *text {
                *text = next;
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value_with_ref(item, redact);
            }
        }
        Value::Object(map) => {
            let any_key_changed = map.keys().any(|key| redact(key) != *key);
            if any_key_changed {
                let old = std::mem::take(map);
                let mut next_suffix: HashMap<String, usize> = HashMap::new();
                for (key, mut entry) in old {
                    redact_value_with_ref(&mut entry, redact);
                    let base = redact(&key);
                    let final_key = if !map.contains_key(&base) {
                        base
                    } else {
                        let mut n = next_suffix.get(&base).copied().unwrap_or(2);
                        let chosen = loop {
                            let candidate = format!("{base} {n}");
                            n += 1;
                            if !map.contains_key(&candidate) {
                                break candidate;
                            }
                        };
                        next_suffix.insert(base, n);
                        chosen
                    };
                    map.insert(final_key, entry);
                }
            } else {
                for entry in map.values_mut() {
                    redact_value_with_ref(entry, redact);
                }
            }
        }
        _ => {}
    }
}

/// Clones `value` and applies [`redact_value_with`] to the clone, leaving `value` untouched.
pub fn redact_value_cloned_with(value: &Value, redact: impl Fn(&str) -> String) -> Value {
    let mut out = value.clone();
    redact_value_with_ref(&mut out, &redact);
    out
}

/// Returns `true` if `predicate` holds for any string value or object key in `value`.
pub fn any_json_string(value: &Value, predicate: impl Fn(&str) -> bool) -> bool {
    any_json_string_ref(value, &predicate)
}

fn any_json_string_ref(value: &Value, predicate: &impl Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => predicate(text),
        Value::Array(items) => items
            .iter()
            .any(|item| any_json_string_ref(item, predicate)),
        Value::Object(map) => map
            .iter()
            .any(|(key, entry)| predicate(key) || any_json_string_ref(entry, predicate)),
        _ => false,
    }
}

pub fn redact_value_with_sorted(
    value: &mut Value,
    approval_values: Option<&ApprovalValues>,
    sorted_secrets: &[&str],
) {
    redact_value_with(value, |text| {
        redact_text_with_sorted(text, approval_values, sorted_secrets)
    });
}

const PROSE_AFTER_CREDENTIAL: &str = "under in on at from via behind below above inside \
    shown found located stored saved kept managed set sent required optional needed \
    not never only always usually available hidden visible case case-sensitive case-insensitive \
    the a an your my this that each per valid expired rotated reset changed";
const PROSE_AFTER_BEARER: &str = "token tokens auth authentication authorization \
    header headers scheme prefix format mode type value credential credentials";

static PROSE_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| PROSE_AFTER_CREDENTIAL.split_whitespace().collect());
static BEARER_PROSE_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| PROSE_AFTER_BEARER.split_whitespace().collect());

static CREDENTIAL_VALUE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:(?:(?:access|refresh|id|session|auth|bearer|csrf|xsrf|api|client)[_ -]?)?token",
        r"|(?:x[_ -])?api[_ -]?key|client[_ -]?secret|secret|password|passwd|authorization",
        r"|(?:set[_ -]?)?cookie|passcode|pin|access[ -]key|private[ -]key|credential)",
        r"\b\s*(?:[:=]|\s+is\b)\s*(\S+)",
    ))
    .expect("credential value regex")
});
static BEARER_VALUE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bBearer\s+(\S+)").expect("bearer regex"));
static EXTRA_SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"-----BEGIN (?:[A-Z0-9]{1,16} ){0,3}PRIVATE KEY(?: BLOCK)?-----",
        r"|\b(?:goat|g2)_(?:pat|tok|sec|key|auth|mcp|live|test)_[A-Za-z0-9_-]{8,}\b",
        r"|\b(?:goat|g2)_[A-Za-z0-9-]{20,}\b",
        r"|(?i:\b(?:GOAT_ACP_MCP_AUTHORIZATION|GOAT_MCP_AUTHORIZATION|GOAT_MCP_BEARER_TOKEN|GOAT_CUA_LEASE_AUTHORIZATION)\s*[=:]\s*\S+)",
        r"|\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
        r"|\bAIza[0-9A-Za-z_-]{35,}\b",
        r"|\b[sr]k_(?:live|test)_[A-Za-z0-9]{10,}\b",
        r"|\brk-[A-Za-z0-9_-]{16,}\b",
        r"|\b(?:xoxe\.)?(?:xox[a-z]|xapp)-[A-Za-z0-9-]{10,}\b",
    ))
    .expect("extra secret regex")
});
static JOSE_RUN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]*){2,}").expect("jose regex"));
static URL_SAFE_INDIFFERENT: LazyLock<GeneralPurpose> = LazyLock::new(|| {
    GeneralPurpose::new(
        &URL_SAFE,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    )
});

fn decode_b64url(input: &str) -> String {
    let trimmed = input.trim_end_matches('=');
    let usable = if trimmed.len() % 4 == 1 {
        &trimmed[..trimmed.len() - 1]
    } else {
        trimmed
    };
    URL_SAFE_INDIFFERENT
        .decode(usable)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn may_start_json_object(part: &[u8], offset: usize) -> bool {
    match (part.get(offset), part.get(offset + 1)) {
        (Some(b'e'), Some(n)) => matches!(n, b'w'..=b'z' | b'0'..=b'9' | b'-' | b'_'),
        (Some(b'I'), Some(n)) => matches!(n, b'A'..=b'P'),
        (Some(b'C'), Some(n)) => matches!(n, b'Q'..=b'Z' | b'a'..=b'v'),
        (Some(b'D'), Some(n)) => matches!(n, b'Q'..=b'Z' | b'a'..=b'f'),
        _ => false,
    }
}

fn is_jose_header(part: &str) -> bool {
    let d = decode_b64url(part);
    d.trim_start().starts_with('{')
        && serde_json::from_str::<Value>(&d)
            .ok()
            .and_then(|v| v.as_object().map(|o| o.contains_key("alg")))
            .unwrap_or(false)
}

fn is_json_object(part: &str) -> bool {
    let b = part.as_bytes();
    if b.len() < 2 || !may_start_json_object(b, 0) {
        return false;
    }
    let d = decode_b64url(part);
    d.trim_end().ends_with('}')
        && serde_json::from_str::<Value>(&d)
            .ok()
            .is_some_and(|v| v.is_object())
}

fn has_jose_header(part: &str) -> bool {
    let b = part.as_bytes();
    if b.len() < 8 {
        return false;
    }
    let mut checks = 0usize;
    for off in 0..=b.len() - 8 {
        if !may_start_json_object(b, off) {
            continue;
        }
        let rest = &part[off..];
        if !decode_b64url(&rest[..rest.len().min(16)])
            .trim_start()
            .starts_with('{')
        {
            continue;
        }
        checks += 1;
        if checks > 8 || is_jose_header(rest) {
            return true;
        }
    }
    false
}

/// Detects JWT / JWS / JWE tokens in free text without flagging dotted filenames or versions.
fn contains_jose_token(text: &str) -> bool {
    JOSE_RUN_RE.find_iter(text).any(|m| {
        let p: Vec<&str> = m.as_str().split('.').collect();
        p.len() >= 3 && (0..p.len() - 2).any(|i| has_jose_header(p[i]) || is_json_object(p[i + 1]))
    })
}

fn has_credential_value(text: &str) -> bool {
    let clean = |v: &str| {
        v.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']'])
            .to_ascii_lowercase()
    };
    CREDENTIAL_VALUE_RE.captures_iter(text).any(|c| {
        c.get(1)
            .is_some_and(|m| !PROSE_SET.contains(clean(m.as_str()).as_str()))
    }) || BEARER_VALUE_RE.captures_iter(text).any(|c| {
        c.get(1).is_some_and(|m| {
            let w = clean(m.as_str());
            !w.is_empty() && !BEARER_PROSE_SET.contains(w.as_str())
        })
    })
}

/// Returns `true` if `text` looks like it carries a secret, token, key, or credential value
/// (used to block secret persistence in browser site notes).
pub fn contains_site_note_secret(text: &str) -> bool {
    redact_text(text) != text
        || EXTRA_SECRET_RE.is_match(text)
        || contains_jose_token(text)
        || has_credential_value(text)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn redact_value_redacts_object_keys_nested_keys_and_handles_collisions() {
        let pattern_secret = format!("{}{}{}", "sk-", "proj-", "a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6");
        let extra_a = format!("{}{}", "custom-host-secret-", "alpha000111222");
        let extra_b = format!("{}{}", "custom-host-secret-", "bravo333444555");
        let approval_secret = format!("{}{}", "approved-ephemeral-", "998877665544");

        let approvals = std::sync::Arc::new(ApprovalValues::default());
        let _approval_reg = approvals.register(&approval_secret);

        let mut value = json!({
            pattern_secret.clone(): "v-pattern",
            extra_a.clone(): 1,
            extra_b.clone(): 2,
            approval_secret.clone(): "v-approval",
            "normalKey": "safe value",
            "nested": [
                {
                    extra_a.clone(): pattern_secret.clone(),
                    "keptKey": "still safe"
                }
            ]
        });

        let mut sorted = vec![extra_a.as_str(), extra_b.as_str()];
        sorted.sort_unstable_by_key(|s| Reverse(s.len()));
        redact_value_with_sorted(&mut value, Some(&approvals), &sorted);

        let serialized = serde_json::to_string(&value).unwrap();
        assert!(
            !serialized.contains(&pattern_secret),
            "pattern secret leaked in JSON: {serialized}"
        );
        assert!(
            !serialized.contains(&extra_a),
            "extra_a secret leaked in JSON: {serialized}"
        );
        assert!(
            !serialized.contains(&extra_b),
            "extra_b secret leaked in JSON: {serialized}"
        );
        assert!(
            !serialized.contains(&approval_secret),
            "approval secret leaked in JSON: {serialized}"
        );
        let obj = value.as_object().unwrap();
        assert_eq!(obj.get("normalKey"), Some(&json!("safe value")));
        // All 6 distinct top-level entries must survive without collision loss.
        assert_eq!(
            obj.len(),
            6,
            "redacted key collisions must not drop entries: {obj:?}"
        );
        let nested_obj = value["nested"][0].as_object().unwrap();
        assert_eq!(nested_obj.get("keptKey"), Some(&json!("still safe")));
        assert_eq!(nested_obj.len(), 2);

        // Fast path: when no keys contain secrets, non-secret keys remain untouched and secret values still redact.
        let mut clean_keys = json!({
            "alpha": pattern_secret.clone(),
            "beta": { "gamma": extra_a.clone(), "delta": "ok" }
        });
        redact_value(&mut clean_keys, std::slice::from_ref(&extra_a));
        let clean_str = serde_json::to_string(&clean_keys).unwrap();
        assert!(!clean_str.contains(&pattern_secret));
        assert!(!clean_str.contains(&extra_a));
        assert_eq!(clean_keys["beta"]["delta"], json!("ok"));
        assert!(clean_keys.as_object().unwrap().contains_key("alpha"));
        assert!(clean_keys.as_object().unwrap().contains_key("beta"));
    }

    #[test]
    fn redact_value_with_handles_many_colliding_keys_linearly() {
        let mut map = serde_json::Map::new();
        map.insert("[REDACTED] 2".to_owned(), json!("preexisting"));
        for i in 0..4_000usize {
            let key = format!("ghp_{i:024}");
            map.insert(key, json!(i));
        }
        let mut value = Value::Object(map);
        redact_value_with(&mut value, redact_text);
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 4_001);
        assert_eq!(obj.get("[REDACTED] 2"), Some(&json!("preexisting")));
        assert!(!obj.keys().any(|k| k.contains("ghp_")));
    }
}
