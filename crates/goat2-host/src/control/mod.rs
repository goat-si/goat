//! Host control-plane module: approval gate, secret redaction, and handlers for
//! `environment.settings_*`, `provider.*`, and `machine.*`.

use std::cmp::Reverse;

use serde_json::Value;

use crate::api::{Caller, CommandError, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::secrets::approval_values::ApprovalValues;

pub(crate) mod gate;
pub mod machine;
pub(crate) mod provider;
pub(crate) mod provider_diagnosis;
pub(crate) mod settings;
#[cfg(test)]
mod tests;

pub use machine::{
    DrainRegistryError, MachineDrainRegistry, admit_placement_for_host, complete_drain_machine,
    cordon_machine, drain_machine, machine_drain_state, select_placement_target, uncordon_machine,
};

/// Recursively redacts all strings in `value` using longest-first replacement of `extra_secrets`
/// (with `crate::secrets::redact::replacement()`) followed by `crate::secrets::redact::redact_text`.
pub(crate) fn redact_value(value: &mut Value, extra_secrets: &[String]) {
    let mut sorted: Vec<&str> = extra_secrets
        .iter()
        .map(String::as_str)
        .filter(|secret| !secret.is_empty())
        .collect();
    sorted.sort_unstable_by_key(|secret| Reverse(secret.len()));
    redact_value_with_sorted(value, None, &sorted);
}

fn redact_text_with_sorted(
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

fn redact_value_with_sorted(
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

fn host_secret_values(host: &Host) -> Vec<String> {
    let mut secrets: Vec<String> = host
        .inner
        .providers
        .redaction_values()
        .into_iter()
        .filter(|value| value.chars().count() >= crate::providers::MIN_SECRET_CHARS)
        .collect();
    secrets.sort_unstable_by_key(|value| Reverse(value.len()));
    secrets
}

/// Redacts a single string against live `ApprovalValues`, stored provider secrets, and the
/// shared redaction ruleset.
pub(crate) fn redact_host_text(host: &Host, text: &str) -> String {
    let secrets = host_secret_values(host);
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    redact_text_with_sorted(text, Some(host.inner.approval_values.as_ref()), &refs)
}

/// Recursively redacts a JSON value against live `ApprovalValues`, stored provider secrets,
/// and the shared redaction ruleset.
pub(crate) fn redact_host_value(host: &Host, value: &mut Value) {
    let secrets = host_secret_values(host);
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    redact_value_with_sorted(value, Some(host.inner.approval_values.as_ref()), &refs);
}

/// Deterministic internal command `clientRequestId` derived from caller thread, path, and key.
pub(crate) fn command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Converts a host `CommandError` into a redacted `SurfaceResult::Error`.
pub(crate) fn command_error_to_surface(host: &Host, error: CommandError) -> SurfaceResult {
    let mut details = error.details;
    if let Some(ref mut value) = details {
        redact_host_value(host, value);
    }
    SurfaceError {
        code: error.code,
        reason: error.reason,
        message: redact_host_text(host, &error.message),
        retryable: error.retryable,
        details,
    }
    .into()
}
