use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::json;

#[test]
fn vcs_commits_request_roundtrips() {
    let value = json!({"type":"vcs_commits","reqId":"r","threadId":"t"});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
}

#[test]
fn commit_list_response_roundtrips() {
    let value = json!({"type":"vcs_commits","reqId":"r","threadId":"t","list":{"commits":[{"sha":"0123456789012345678901234567890123456789","subject":"subject","author":"author","committedAt":"2026-01-01T00:00:00Z","parents":[]}],"truncated":false}});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
}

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

#[test]
fn commit_diff_request_roundtrips() {
    let value = json!({"type":"vcs_diff","reqId":"r","threadId":"t","scope":"commit","commitSha":"0123456789012345678901234567890123456789"});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
}
