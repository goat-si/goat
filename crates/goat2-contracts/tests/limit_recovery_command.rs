use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn limit_recovery_command_is_closed() {
    let valid = json!({"type":"update_limit_recovery", "reqId":"r", "clientRequestId":"c", "threadId":"t", "expectedRunId":"run", "resetAt":"2026-12-05T12:00:00Z", "action":"resume_at_reset"});
    for action in [
        "resume_at_reset",
        "cancel_auto_resume",
        "resume_now",
        "snooze_until_reset",
        "wake_now",
    ] {
        let mut frame = valid.clone();
        frame["action"] = json!(action);
        assert!(
            serde_json::from_value::<ClientFrame>(frame).is_ok(),
            "{action}"
        );
    }
    for (key, value) in [
        ("action", json!("unknown")),
        ("extra", json!(true)),
        ("machine", json!(null)),
    ] {
        let mut frame = valid.clone();
        frame[key] = value;
        assert!(
            serde_json::from_value::<ClientFrame>(frame).is_err(),
            "{key}"
        );
    }
    let mut no_reset = valid.clone();
    no_reset["resetAt"] = json!(null);
    no_reset["action"] = json!("resume_now");
    assert!(serde_json::from_value::<ClientFrame>(no_reset.clone()).is_ok());
    no_reset.as_object_mut().unwrap().remove("resetAt");
    assert!(serde_json::from_value::<ClientFrame>(no_reset).is_err());
}
