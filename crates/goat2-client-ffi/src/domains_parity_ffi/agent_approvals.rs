//! Agent approvals and `human_approval/1` signed display card projection for Swift & Kotlin.
//! Text in, one JSON envelope out; zero state, zero panics crossing FFI.

use std::panic::catch_unwind;

use goat2_client_core::domains::agent_approvals::{
    AGENT_APPROVALS_SCHEMA_VERSION, AgentApprovalsError, project_agent_approvals,
    project_human_approval_card,
};
use serde::Serialize;
use serde_json::json;

fn error(kind: &str, code: &str, message: &str) -> String {
    json!({
        "schemaVersion": AGENT_APPROVALS_SCHEMA_VERSION,
        "ok": false,
        "kind": kind,
        "error": { "code": code, "message": message }
    })
    .to_string()
}

fn envelope<T: Serialize>(
    kind: &str,
    run: impl FnOnce() -> Result<T, AgentApprovalsError> + std::panic::UnwindSafe,
) -> String {
    match catch_unwind(run) {
        Ok(Ok(data)) => match serde_json::to_value(data) {
            Ok(data) => json!({
                "schemaVersion": AGENT_APPROVALS_SCHEMA_VERSION,
                "ok": true,
                "kind": kind,
                "data": data
            })
            .to_string(),
            Err(_) => error(kind, "internal", "the answer could not be written"),
        },
        Ok(Err(refused)) => error(kind, refused.code(), &refused.to_string()),
        Err(_) => error(kind, "internal", "the call failed"),
    }
}

/// Projects Settings -> Agent approvals from connectors snapshot, leases, receipts, and inbox count.
#[uniffi::export]
pub fn project_agent_approvals_json(input_json: String) -> String {
    envelope("agent_approvals_projection", || {
        project_agent_approvals(&input_json)
    })
}

/// Projects `human_approval/1` signed display card fields from an approval wire payload.
#[uniffi::export]
pub fn project_human_approval_card_json(wire_json: String) -> String {
    envelope("human_approval_card_projection", || {
        project_human_approval_card(&wire_json)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const FIXTURE: &str =
        include_str!("../../../goat2-client-core/tests/fixtures/agent-approvals.json");

    #[test]
    fn golden_cases_cross_ffi_boundary_unchanged() {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
        for case in fixture["approvals"].as_array().expect("approvals") {
            let out: Value =
                serde_json::from_str(&project_agent_approvals_json(case["input"].to_string()))
                    .expect("envelope");
            assert_eq!(out["schemaVersion"], 1);
            assert_eq!(out["ok"], true);
            assert_eq!(out["kind"], "agent_approvals_projection");
            assert_eq!(out["data"], case["expect"], "{}", case["name"]);
        }
        for case in fixture["humanApprovalCards"]
            .as_array()
            .expect("humanApprovalCards")
        {
            let out: Value = serde_json::from_str(&project_human_approval_card_json(
                case["wire"].to_string(),
            ))
            .expect("envelope");
            assert_eq!(out["schemaVersion"], 1);
            assert_eq!(out["ok"], true);
            assert_eq!(out["kind"], "human_approval_card_projection");
            assert_eq!(out["data"], case["expect"], "{}", case["name"]);
        }
    }

    #[test]
    fn invalid_json_becomes_error_envelope() {
        let out: Value = serde_json::from_str(&project_agent_approvals_json("{".to_owned()))
            .expect("envelope");
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "invalid_json");
    }

    #[test]
    fn panic_becomes_internal_error() {
        let out: Value = serde_json::from_str(&envelope::<Value>("test", || panic!("boom")))
            .expect("envelope");
        assert_eq!(out["ok"], false);
        assert_eq!(out["error"]["code"], "internal");
        assert!(!out.to_string().contains("boom"));
    }
}
