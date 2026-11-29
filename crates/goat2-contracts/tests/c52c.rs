use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::json;

#[test]
fn opened_at_typescript_accepts_the_null_serde_accepts() {
    use ts_rs::TS;
    let value = json!({"requestId":"r","runId":null,"itemId":null,"kind":"question","summary":"q","openedAt":null});
    assert!(serde_json::from_value::<goat2_contracts::RequestOpened>(value).is_ok());
    assert!(
        goat2_contracts::RequestOpened::decl(&ts_rs::Config::default())
            .contains("openedAt?: string | null")
    );
}

#[test]
fn settle_expected_run_rejects_null_in_serde_and_schema() {
    let value = json!({"type":"settle_thread","reqId":"r","clientRequestId":"c","threadId":"t","expectedLatestRunId":null});
    assert!(serde_json::from_value::<ClientFrame>(value.clone()).is_err());
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    assert!(!jsonschema::validator_for(&schema).unwrap().is_valid(&value));
}

#[test]
fn projects_and_thread_action_frames_round_trip() {
    for frame in [
        json!({"type":"subscribe_projects","subId":"s"}),
        json!({"type":"settle_thread","reqId":"r","clientRequestId":"c","threadId":"t","expectedLatestRunId":"run"}),
        json!({"type":"unsettle_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"snooze_thread","reqId":"r","clientRequestId":"c","threadId":"t","snoozedUntil":"2024-02-29T00:00:00Z"}),
        json!({"type":"unsnooze_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"set_auto_settle","reqId":"r","clientRequestId":"c","threadId":"t","enabled":true}),
    ] {
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    }
    let frame = json!({"type":"projects","subId":"s","projects":[]});
    let decoded: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    assert!(serde_json::from_value::<ClientFrame>(json!({"type":"snooze_thread","reqId":"r","clientRequestId":"c","threadId":"t","snoozedUntil":"2025-02-30T00:00:00Z"})).is_err());
}
