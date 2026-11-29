use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::json;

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
