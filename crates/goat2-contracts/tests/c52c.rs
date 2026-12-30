use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

static SCHEMA: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
});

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
    assert!(!SCHEMA.is_valid(&value));
}

fn assert_refused(frame: Value) {
    assert!(!SCHEMA.is_valid(&frame), "schema accepted {frame}");
    let error = serde_json::from_value::<ClientFrame>(frame).unwrap_err();
    assert_eq!(error.to_string(), "invalid client frame");
}

#[test]
fn closed_frames_round_trip_and_reject_unknown_fields_without_echoing() {
    for mut frame in [
        json!({"type":"subscribe_projects","subId":"s"}),
        json!({"type":"pull_request_list","reqId":"r","clientRequestId":"c","cwd":"/repo","state":"all","involvement":"all","limit":20}),
        json!({"type":"settle_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"unsettle_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"snooze_thread","reqId":"r","clientRequestId":"c","threadId":"t","snoozedUntil":"2024-02-29T00:00:00Z"}),
        json!({"type":"unsnooze_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"set_auto_settle","reqId":"r","clientRequestId":"c","threadId":"t","enabled":true}),
        json!({"type":"handoff_take_over","reqId":"r","clientRequestId":"c","threadId":"t","requestId":"q"}),
        json!({"type":"settle_thread","reqId":"r","clientRequestId":"c","threadId":"t","expectedLatestRunId":"run"}),
    ] {
        assert!(SCHEMA.is_valid(&frame), "{frame}");
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        frame["private_field_sentinel"] = json!("private_value_sentinel");
        assert_refused(frame);
    }
}

#[test]
fn retry_is_closed_and_has_no_input_payload() {
    let mut frame =
        json!({"type":"retry_thread", "reqId":"r", "clientRequestId":"c", "threadId":"t"});
    let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    frame["text"] = json!("SECRET_SENTINEL");
    assert_refused(frame);
}

#[test]
fn projects_and_thread_action_frames_round_trip() {
    let frame = json!({"type":"projects","subId":"s","projects":[]});
    let decoded: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    assert!(serde_json::from_value::<ClientFrame>(json!({"type":"snooze_thread","reqId":"r","clientRequestId":"c","threadId":"t","snoozedUntil":"2025-02-30T00:00:00Z"})).is_err());
}

#[test]
fn legacy_frames_remain_open() {
    let frame = json!({"type":"subscribe_settings","subId":"s","futureField":"value"});
    assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
    assert!(SCHEMA.is_valid(&frame));
}

#[test]
fn pull_request_list_validates_its_closed_inputs() {
    let base = json!({"type":"pull_request_list","reqId":"r","clientRequestId":"c","cwd":"/repo","state":"all","involvement":"all","limit":20});
    assert!(serde_json::from_value::<ClientFrame>(base.clone()).is_ok());
    for (key, value) in [
        ("limit", json!(0)),
        ("limit", json!(51)),
        ("query", json!(null)),
        ("query", json!("x".repeat(201))),
        ("repository", json!("bad")),
        ("state", json!("future")),
        ("author", json!("bad--login")),
        ("author", json!("a".repeat(40))),
        ("draft", json!(null)),
        ("review", json!("unknown")),
        ("checks", json!("unknown")),
        ("labels", json!(["bug\" is:open"])),
        ("labels", json!(["a".repeat(101)])),
        ("labels", json!([])),
        ("labels", json!(vec!["bug"; 11])),
        ("labels", json!(["bug\u{2028}is:open"])),
    ] {
        let mut frame = base.clone();
        frame[key] = value;
        assert!(
            serde_json::from_value::<ClientFrame>(frame).is_err(),
            "accepted {key}"
        );
    }
    let mut invalid = base.clone();
    let mut filtered = base.clone();
    filtered["author"] = json!("alice");
    filtered["draft"] = json!(false);
    filtered["review"] = json!("approved");
    filtered["checks"] = json!("passing");
    filtered["labels"] = json!(["bug", "needs review"]);
    assert!(serde_json::from_value::<ClientFrame>(filtered.clone()).is_ok());
    filtered["checks"] = json!("pending");
    assert!(serde_json::from_value::<ClientFrame>(filtered).is_ok());
    invalid["cursor"] =
        json!({"updatedBefore":"not-a-timestamp","delivered":1,"scopeHash":"not-a-hash"});
    assert!(serde_json::from_value::<ClientFrame>(invalid.clone()).is_err());
    let mut unicode = base.clone();
    unicode["query"] = json!("😀".repeat(100));
    assert!(serde_json::from_value::<ClientFrame>(unicode.clone()).is_ok());
    unicode["query"] = json!("😀".repeat(101));
    assert!(serde_json::from_value::<ClientFrame>(unicode).is_err());
    assert!(
        !SCHEMA.is_valid(&invalid),
        "schema accepted malformed cursor"
    );
    for (key, value) in [
        ("limit", json!(51)),
        ("query", json!("x".repeat(201))),
        ("repository", json!("bad")),
        ("query", json!(null)),
        ("labels", json!(["bug\" is:open"])),
        ("labels", json!([])),
        ("labels", json!(vec!["bug"; 11])),
        ("labels", json!(["bug\u{2028}is:open"])),
    ] {
        let mut frame = base.clone();
        frame[key] = value;
        assert!(!SCHEMA.is_valid(&frame), "schema accepted {key}");
    }
}
