//! Sleep-safe Connector Health Monitor, local stdio `startKey` hashing, and failure-only
//! `ConnectorHintEngine` (4 structured hint classes — strictly suppressed on successful calls).

use std::collections::BTreeMap;
use std::sync::Mutex;

use goat2_contracts::{ConnectorFailureHint, ConnectorHealthStatus, ConnectorHintKind};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Consecutive transient errors before transitioning to `Unreachable`.
const UNREACHABLE_THRESHOLD: u32 = 2;

#[derive(Debug, Clone, Default)]
struct ProbeState {
    consecutive_errors: u32,
    status: Option<ConnectorHealthStatus>,
    last_detail: Option<String>,
    last_probe_at_ms: i64,
    last_start_key: Option<String>,
}

/// Sleep-safe health state tracker per connector.
#[derive(Default)]
pub struct ConnectorHealthMonitor {
    states: Mutex<BTreeMap<String, ProbeState>>,
}

impl ConnectorHealthMonitor {
    /// Computes deterministic `startKey` for local stdio MCP servers (`cmd`, `args`, sorted env keys).
    pub fn compute_start_key(command: &str, args: &[String], env_keys: &[String]) -> String {
        let mut sorted_env = env_keys.to_vec();
        sorted_env.sort();
        let payload = serde_json::json!({
            "command": command,
            "args": args,
            "envKeys": sorted_env,
        });
        let bytes = serde_json::to_vec(&payload).unwrap_or_default();
        let digest = Sha256::digest(&bytes);
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Records a successful probe, resetting consecutive error counters.
    pub fn record_success(&self, connector_id: &str, now_ms: i64, start_key: Option<String>) {
        let mut guard = self.states.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(connector_id.to_owned()).or_default();
        entry.consecutive_errors = 0;
        entry.status = Some(ConnectorHealthStatus::Healthy);
        entry.last_detail = None;
        entry.last_probe_at_ms = now_ms;
        if let Some(k) = start_key {
            entry.last_start_key = Some(k);
        }
    }

    /// Records a transient failure; discards samples overlapping OS sleep/wake jumps (> 5 min gap
    /// during an active probe) and transitions to `Unreachable` after 2 consecutive failures.
    pub fn record_transient_failure(
        &self,
        connector_id: &str,
        detail: String,
        probe_started_ms: i64,
        probe_finished_ms: i64,
    ) -> ConnectorHealthStatus {
        const SLEEP_JUMP_MS: i64 = 5 * 60 * 1000;
        if probe_finished_ms.saturating_sub(probe_started_ms) > SLEEP_JUMP_MS {
            return self.status(connector_id);
        }
        let mut guard = self.states.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(connector_id.to_owned()).or_default();
        entry.consecutive_errors = entry.consecutive_errors.saturating_add(1);
        entry.last_probe_at_ms = probe_finished_ms;
        entry.last_detail = Some(detail);
        let status = if entry.consecutive_errors >= UNREACHABLE_THRESHOLD {
            ConnectorHealthStatus::Unreachable
        } else {
            ConnectorHealthStatus::Degraded
        };
        entry.status = Some(status);
        status
    }

    /// Marks a connector as needing re-authentication immediately.
    pub fn record_needs_auth(&self, connector_id: &str, detail: String, now_ms: i64) {
        let mut guard = self.states.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(connector_id.to_owned()).or_default();
        entry.status = Some(ConnectorHealthStatus::NeedsAuth);
        entry.last_detail = Some(detail);
        entry.last_probe_at_ms = now_ms;
    }

    /// Returns current tracked health status.
    pub fn status(&self, connector_id: &str) -> ConnectorHealthStatus {
        let guard = self.states.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(connector_id)
            .and_then(|s| s.status)
            .unwrap_or(ConnectorHealthStatus::Healthy)
    }

    /// Resets cached probe state (used on `connector.restart`).
    pub fn reset(&self, connector_id: &str) {
        let mut guard = self.states.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(connector_id);
    }
}

/// Failure-only structured agent hint classifier (4 hint classes).
///
/// Strictly returns `None` on successful responses (`is_error == false` and no JSON-RPC `error`
/// object) to prevent false positives on normal tool payload content!
pub struct ConnectorHintEngine;

impl ConnectorHintEngine {
    /// Inspects a JSON-RPC / MCP tool response frame and returns a structured hint ONLY on error.
    pub fn classify_error_frame(
        connector_id: &str,
        response: &Value,
    ) -> Option<ConnectorFailureHint> {
        let rpc_err = response.get("error");
        let is_tool_error = response
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if rpc_err.is_none() && !is_tool_error {
            return None;
        }
        let code = rpc_err.and_then(|e| e.get("code")).and_then(Value::as_i64);
        let msg = rpc_err
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                response
                    .get("result")
                    .and_then(|r| r.get("content"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|c| c.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
            })
            .unwrap_or_default();
        Self::classify_error_message(connector_id, code, &msg)
    }

    /// Classifies an explicit error code + message into one of the 4 structured hint kinds.
    pub fn classify_error_message(
        connector_id: &str,
        rpc_code: Option<i64>,
        message: &str,
    ) -> Option<ConnectorFailureHint> {
        let lower = message.to_ascii_lowercase();

        if rpc_code == Some(-32001)
            || lower.contains("sign_in_required")
            || lower.contains("token expired")
            || lower.contains("invalid_token")
            || lower.contains("unauthorized")
            || lower.contains("401")
        {
            return Some(ConnectorFailureHint {
                kind: ConnectorHintKind::SignInExpired,
                summary: format!(
                    "Authentication for '{connector_id}' expired or was rejected; do not retry blindly—invoke connector.authenticate."
                ),
                action_label: "Sign in again".to_owned(),
            });
        }

        if lower.contains("insufficient_scope")
            || lower.contains("insufficient scope")
            || lower.contains("missing scope")
            || lower.contains("forbidden")
            || lower.contains("connector_scope_read_only")
            || lower.contains("connector_tool_denied")
        {
            return Some(ConnectorFailureHint {
                kind: ConnectorHintKind::InsufficientScope,
                summary: format!(
                    "Connector '{connector_id}' lacks the required OAuth or bot scope; ask the owner to adjust scopes in Settings > Connectors."
                ),
                action_label: "Review scopes".to_owned(),
            });
        }

        if lower.contains("connector_account_denied")
            || lower.contains("account required")
            || lower.contains("unknown account")
            || lower.contains("invalid account")
            || lower.contains("ambiguous account")
        {
            return Some(ConnectorFailureHint {
                kind: ConnectorHintKind::AccountRequiredOrInvalid,
                summary: format!(
                    "Specify a valid allowed accountId for '{connector_id}' (inspect connector.status for available accounts)."
                ),
                action_label: "Select account".to_owned(),
            });
        }

        if lower.contains("client_id")
            || lower.contains("registration_unavailable")
            || lower.contains("dcr_forbidden")
            || lower.contains("auth config")
            || lower.contains("missing secret")
            || lower.contains("api key")
        {
            return Some(ConnectorFailureHint {
                kind: ConnectorHintKind::AuthConfigMissing,
                summary: format!(
                    "Connector '{connector_id}' needs OAuth client credentials or a Vault secret before connecting."
                ),
                action_label: "Configure credentials".to_owned(),
            });
        }

        None
    }
}
