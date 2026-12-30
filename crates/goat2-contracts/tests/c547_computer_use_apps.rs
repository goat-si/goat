use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::json;

#[test]
fn names_use_utf16_and_trimmed_sorted_unique_apps() {
    let frame = |app: String| json!({"type":"revoke_computer_use_app","reqId":"r","clientRequestId":"c","threadId":"thread-1","app":app});
    assert!(serde_json::from_value::<ClientFrame>(frame("😀".repeat(128))).is_ok());
    assert!(serde_json::from_value::<ClientFrame>(frame("😀".repeat(129))).is_err());
    assert!(serde_json::from_value::<ClientFrame>(frame(" Notes ".into())).is_err());
    let answer = |apps| json!({"type":"command_result","reqId":"r","ok":true,"value":{"computerUseApps":{"threadId":"thread-1","apps":apps}}});
    assert!(serde_json::from_value::<HostFrame>(answer(json!([{"app":"B"},{"app":"A"}]))).is_err());
    assert!(
        serde_json::from_value::<HostFrame>(answer(json!([{"app":"A"},{"app":" A "}]))).is_err()
    );
}

#[test]
fn old_status_bytes_are_unchanged() {
    let value: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let bytes = serde_json::to_string(&value).unwrap();
    assert_eq!(
        bytes,
        r#"{"type":"host_status","subId":"status","pressure":{"level":"elevated","since":"2026-11-29T00:00:00Z","reasons":[{"signal":"cpu","level":"elevated","message":"CPU busy"}],"loadPerCore":1.5,"eventLoopDelayMs":null},"disk":{"level":"ok","since":"2026-11-29T00:00:00Z","availableBytes":100,"totalBytes":200},"admission":{"running":2,"waiting":3,"waitingThreadIds":["thread-1"],"maxRuns":null}}"#
    );
}

#[test]
fn answer_bounds_are_checked_on_read_and_write() {
    use goat2_contracts::ComputerUseApps;
    let value = json!({"threadId":"thread-1","apps":(0..256).map(|i| json!({"app":format!("App {i:03}")})).collect::<Vec<_>>()});
    let mut apps: ComputerUseApps = serde_json::from_value(value).unwrap();
    assert!(serde_json::to_value(&apps).is_ok());
    apps.apps[0].app = "😀".repeat(129);
    assert!(serde_json::to_value(&apps).is_err());
}

#[test]
fn audit_app_identity_round_trips_at_the_utf16_limit() {
    use goat2_contracts::{ComputerUseApp, RequestOpened};
    let mut request: RequestOpened = serde_json::from_value(json!({
        "requestId":"request-1", "runId":null, "itemId":null,
        "kind":"approval", "summary":"Always allow revoked"
    }))
    .unwrap();
    let app = "😀".repeat(128);
    request.computer_use_app = Some(ComputerUseApp { app: app.clone() });
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(value["computerUseApp"]["app"], app);
    assert_eq!(
        serde_json::from_value::<RequestOpened>(value.clone())
            .unwrap()
            .computer_use_app
            .unwrap()
            .app,
        app
    );
    let schema =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<RequestOpened>())
            .unwrap();
    assert!(schema.is_valid(&value));
    let mut bad = value;
    bad["computerUseApp"] = json!(null);
    assert!(serde_json::from_value::<RequestOpened>(bad.clone()).is_err());
    assert!(!schema.is_valid(&bad));
}

#[test]
fn command_result_limits_computer_use_to_256_apps() {
    let schema =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    for n in [256, 257] {
        let apps = (0..n)
            .map(|i| json!({"app":format!("App {i:03}")}))
            .collect::<Vec<_>>();
        let frame = json!({"type":"command_result","reqId":"r","ok":true,
            "value":{"computerUseApps":{"threadId":"thread-1","apps":apps}}});
        assert_eq!(schema.is_valid(&frame), n == 256);
        assert_eq!(serde_json::from_value::<HostFrame>(frame).is_ok(), n == 256);
    }
}
