use goat2_contracts::{ClientFrame, IssueWriteInput};
use serde_json::json;

#[test]
fn issue_write_frames_are_closed_bounded_and_account_pinned() {
    let frame = json!({"type":"issue_write","reqId":"r","clientRequestId":"c","cwd":"/repo","issue":{"host":"github.com","repository":"owner/repo","number":1},"expectedAccountId":"viewer-1","input":{"kind":"create","title":"Bug","body":"","labels":["bug"]}});
    assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
    for change in [
        json!({"kind":"create","title":" ","body":""}),
        json!({"kind":"create","title":"Bug","body":"","labels":["bug","BUG"]}),
        json!({"kind":"state","state":"open","stateReason":"completed"}),
        json!({"kind":"comment","body":"hello","extra":true}),
        json!({"kind":"comment","body":" "}),
    ] {
        let mut bad = frame.clone();
        bad["input"] = change;
        assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
    }
    let mut no_account = frame.clone();
    no_account
        .as_object_mut()
        .unwrap()
        .remove("expectedAccountId");
    assert!(serde_json::from_value::<ClientFrame>(no_account.clone()).is_err());
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(!validator.is_valid(&no_account));
    let mut wrong_number = frame;
    wrong_number["issue"]["number"] = json!(7);
    assert!(serde_json::from_value::<ClientFrame>(wrong_number).is_err());
}

#[test]
fn issue_write_root_refuses_invalid_values() {
    for input in [
        json!({"kind":"comment","body":" "}),
        json!({"kind":"create","title":"Bug","body":"x".repeat(65537)}),
        json!({"kind":"state","state":"open","stateReason":"completed"}),
    ] {
        assert!(serde_json::from_value::<IssueWriteInput>(input).is_err());
    }
    let error = serde_json::from_value::<IssueWriteInput>(
        json!({"kind":"comment","body":"hello","private-marker":"x"}),
    )
    .unwrap_err()
    .to_string();
    assert!(!error.contains("private-marker"));
}
