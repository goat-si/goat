//! The single redaction ruleset (crates/goat2-secret-redaction over packages/secret-redaction),
//! plus the JSON walkers the host's control plane and CLI redact values with (moved from
//! goat2-host `control/mod.rs`, PART_HOT Wave 2 W2-ports).

use std::cmp::Reverse;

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

pub fn redact_value_with_sorted(
    value: &mut Value,
    approval_values: Option<&ApprovalValues>,
    sorted_secrets: &[&str],
) {
    match value {
        Value::String(text) => {
            *text = redact_text_with_sorted(text, approval_values, sorted_secrets);
        }
        Value::Array(items) => {
            for item in items {
                redact_value_with_sorted(item, approval_values, sorted_secrets);
            }
        }
        Value::Object(map) => {
            for entry in map.values_mut() {
                redact_value_with_sorted(entry, approval_values, sorted_secrets);
            }
        }
        _ => {}
    }
}
