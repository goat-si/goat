//! Host control-plane module: approval gate, secret redaction, and handlers for
//! `environment.settings_*`, `provider.*`, and `machine.*`.

use std::cmp::Reverse;

use serde_json::Value;

use crate::api::{Caller, CommandError, SurfaceError, SurfaceResult};
use crate::core::Host;
// Moved to goat2-host-secrets (PART_HOT Wave 2 W2-ports). Its last non-test caller, the CLI, moved to
// goat2-host-cli (W2-cli); the control tests keep `super::redact_value`.
#[cfg(test)]
pub(crate) use crate::secrets::redact::redact_value;
use crate::secrets::redact::{redact_text_with_sorted, redact_value_with_sorted};

pub mod decommission;
pub mod fleet_http;
pub(crate) mod gate;
pub mod machine;
pub(crate) mod provider;
pub(crate) mod provider_diagnosis;
pub(crate) mod remote_settings;
pub mod repl;
pub(crate) mod settings;
#[cfg(test)]
mod tests;

pub use machine::{
    DrainRegistryError, MachineDrainRegistry, admit_placement_for_host, complete_drain_machine,
    cordon_machine, drain_machine, machine_drain_state, select_placement_target, uncordon_machine,
};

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
    redact_text_with_sorted(
        text,
        Some(host.inner.secrets.approval_values().as_ref()),
        &refs,
    )
}

/// Recursively redacts a JSON value against live `ApprovalValues`, stored provider secrets,
/// and the shared redaction ruleset.
pub(crate) fn redact_host_value(host: &Host, value: &mut Value) {
    let secrets = host_secret_values(host);
    let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    redact_value_with_sorted(
        value,
        Some(host.inner.secrets.approval_values().as_ref()),
        &refs,
    );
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
