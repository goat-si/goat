//! Additive `alpha.18` sidecar diagnostic extraction and bounded response preservation for UDS.

use serde_json::{Map, Value};

use crate::protocol::PhoneError;
use crate::sidecar::UdsResponse;

/// Keep both alpha.18 key spellings so conflicting attestations remain detectable.
const ADDITIVE_DIAGNOSTIC_KEYS: &[&str] = &[
    "driverDiagnostics",
    "driver_diagnostics",
    "curtainTrigger",
    "curtain_trigger",
    "clearCondition",
    "clear_condition",
    "surfaceAttested",
    "surface_attested",
    "lockStateSignals",
    "lock_state_signals",
    "flagSecureAllowedByHost",
    "flag_secure_allowed_by_host",
    "ddiNotMounted",
    "ddi_not_mounted",
];

/// Upper bound on serialized additive diagnostics appended to a `UdsError` message.
const MAX_ERROR_DIAGNOSTICS_JSON_BYTES: usize = 2048;

fn is_surface_attestation_key(key: &str) -> bool {
    matches!(key, "surfaceAttested" | "surface_attested")
}

fn is_raised_wins_key(key: &str) -> bool {
    matches!(
        key,
        "flagSecureAllowedByHost"
            | "flag_secure_allowed_by_host"
            | "ddiNotMounted"
            | "ddi_not_mounted"
    )
}

/// False or malformed attestation overrides true across layers. For `flagSecureAllowedByHost` and
/// `ddiNotMounted`, anything except false or null takes precedence.
fn merge_diagnostic_entry(
    dest: &mut Map<String, Value>,
    key: String,
    incoming: Value,
    overwrite_non_attest: bool,
) {
    if is_surface_attestation_key(&key) {
        match dest.get(&key) {
            None => {
                dest.insert(key, incoming);
            }
            Some(Value::Bool(true)) if !matches!(incoming, Value::Bool(true)) => {
                dest.insert(key, incoming);
            }
            Some(_) => {
                // Keep the stricter value when layers disagree.
            }
        }
        return;
    }
    if is_raised_wins_key(&key) {
        match dest.get(&key) {
            None => {
                dest.insert(key, incoming);
            }
            Some(Value::Null | Value::Bool(false))
                if !matches!(incoming, Value::Null | Value::Bool(false)) =>
            {
                dest.insert(key, incoming);
            }
            Some(_) => {}
        }
        return;
    }
    if overwrite_non_attest || !dest.contains_key(&key) {
        dest.insert(key, incoming);
    }
}

fn collect_additive_diagnostics(
    source: &Map<String, Value>,
    dest: &mut Map<String, Value>,
    overwrite_non_attest: bool,
) {
    for &key in ADDITIVE_DIAGNOSTIC_KEYS {
        if let Some(value) = source.get(key) {
            merge_diagnostic_entry(dest, key.to_owned(), value.clone(), overwrite_non_attest);
        }
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Preserve alpha.18 diagnostics across bounded NDJSON receipt and error envelopes.
pub(crate) fn parse_uds_response(line: &[u8]) -> Result<UdsResponse, PhoneError> {
    let raw: Value = serde_json::from_slice(line)
        .map_err(|e| PhoneError::Transport(format!("malformed UDS JSON response: {e}")))?;
    let mut resp: UdsResponse = serde_json::from_value(raw.clone())
        .map_err(|e| PhoneError::Transport(format!("malformed UDS JSON response: {e}")))?;

    let mut env_diag = Map::new();
    if let Some(obj) = raw.as_object() {
        collect_additive_diagnostics(obj, &mut env_diag, true);
    }

    if resp.ok {
        if let Some(Value::Object(ref mut result_obj)) = resp.result {
            let mut diag = env_diag.clone();
            collect_additive_diagnostics(result_obj, &mut diag, true);
            if !diag.is_empty() {
                let is_receipt = result_obj.contains_key("verdict")
                    || result_obj.contains_key("effect")
                    || result_obj.get("detail").is_some_and(Value::is_object);
                if is_receipt {
                    let needs_detail_obj =
                        matches!(result_obj.get("detail"), None | Some(Value::Null));
                    if needs_detail_obj {
                        result_obj.insert("detail".to_owned(), Value::Object(Map::new()));
                    }
                    if let Some(Value::Object(detail_obj)) = result_obj.get_mut("detail") {
                        for (k, v) in diag {
                            merge_diagnostic_entry(detail_obj, k, v, false);
                        }
                    }
                } else {
                    for (k, v) in env_diag {
                        merge_diagnostic_entry(result_obj, k, v, false);
                    }
                }
            }
        }
    } else if let Some(ref mut err) = resp.error {
        let mut diag = env_diag;
        if let Some(err_obj) = raw.get("error").and_then(Value::as_object) {
            collect_additive_diagnostics(err_obj, &mut diag, true);
        }
        if !diag.is_empty()
            && let Ok(serialized) = serde_json::to_string(&Value::Object(diag))
        {
            let bounded = if serialized.len() <= MAX_ERROR_DIAGNOSTICS_JSON_BYTES {
                serialized
            } else {
                format!(
                    "{}...",
                    truncate_utf8_bytes(&serialized, MAX_ERROR_DIAGNOSTICS_JSON_BYTES)
                )
            };
            err.message = format!("{} [diagnostics: {bounded}]", err.message);
        }
    }

    Ok(resp)
}
