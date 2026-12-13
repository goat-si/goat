//! MCP-layer wiring for [`goat2_sandbox::ImmutableSafetyGate`] (PRD Part 9).

use serde_json::json;

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

pub use goat2_sandbox::safety_gate::{
    ERR_IMMUTABLE_SAFETY_GATE_DENIED, ImmutableSafetyGate, SafetyGateViolation,
    is_prohibited_bypass_env_key,
};

/// Convert an immutable safety gate violation into a non-retryable MCP [`SurfaceResult`].
pub fn safety_gate_surface_error(violation: &SafetyGateViolation) -> SurfaceResult {
    SurfaceError::new(
        ErrorCode::PermissionDenied,
        violation.code,
        violation.reason.clone(),
        false,
    )
    .with_details(json!({
        "code": violation.code,
        "invariant": violation.invariant,
    }))
    .into()
}

/// Inspect MCP call arguments against the sealed global [`ImmutableSafetyGate`].
pub fn enforce_mcp_call_safety_gate(args: &serde_json::Value) -> Option<SurfaceResult> {
    ImmutableSafetyGate::global()
        .check_json_bypass_attempt(args)
        .err()
        .map(|v| safety_gate_surface_error(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_safety_gate_denies_bypass_attempts_and_allows_benign_args() {
        let denied = enforce_mcp_call_safety_gate(&json!({
            "path": "/tmp/example.txt",
            "bypassSafetyGate": true
        }))
        .expect("bypass attempt must be denied");
        let serialized = serde_json::to_value(&denied).unwrap();
        assert_eq!(serialized["error"]["code"], "permission_denied");
        assert_eq!(
            serialized["error"]["reason"],
            ERR_IMMUTABLE_SAFETY_GATE_DENIED
        );

        let nested_denied = enforce_mcp_call_safety_gate(&json!({
            "options": { "disableSafetyGate": true }
        }));
        assert!(nested_denied.is_some());

        assert!(
            enforce_mcp_call_safety_gate(&json!({
                "path": "/tmp/example.txt",
                "bypassSafetyGate": false
            }))
            .is_none()
        );
    }
}
