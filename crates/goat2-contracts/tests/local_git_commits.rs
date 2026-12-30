use goat2_contracts::{ClientFrame, codegen};
use serde_json::json;

#[test]
fn malformed_requests_are_rejected_by_serde_and_schema() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    for value in [
        json!({"type":"vcs_commits","reqId":"r","threadId":"t","extra":true}),
        json!({"type":"vcs_commits","reqId":"r","threadId":"t","runId":null}),
        json!({"type":"vcs_diff","reqId":"r","threadId":"t","scope":"commit","commitSha":"HEAD"}),
        json!({"type":"vcs_diff","reqId":"r","threadId":"t","scope":"commit","commitSha":null}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(value.clone()).is_err(),
            "serde accepted {value}"
        );
        assert!(!schema.is_valid(&value), "schema accepted {value}");
    }
}
