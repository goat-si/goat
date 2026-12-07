#[test]
fn screen_call_receipt_refusal_never_records_typed_values() {
    let actions = std::sync::Mutex::new(super::super::supervisor::CellActions::default());
    let frame = serde_json::json!({"method":"type_text","args":[{"text":"private typed text", "value":"secret-value", "name":"private window", "url":"https://example.com/private"}]});
    let response = serde_json::json!({"error":{"code":"screen_paused","effectStarted":false,"message":"private text"}});
    super::record_screen_call(&actions, &frame, &response, std::time::Instant::now());
    let actions = actions.lock().unwrap();
    assert_eq!(actions.calls[0].outcome, "refused");
    assert_eq!(
        actions.calls[0].error_code.as_deref(),
        Some("screen_paused")
    );
    let json = serde_json::to_string(&actions.calls).unwrap();
    for secret in ["private", "secret-value", "https://"] {
        assert!(!json.contains(secret));
    }
}

#[test]
fn screen_call_receipt_preserves_partial_and_unknown_outcomes() {
    let actions = std::sync::Mutex::new(super::super::supervisor::CellActions::default());
    super::record_screen_call(
        &actions,
        &serde_json::json!({"method":"click","args":[{}]}),
        &serde_json::json!({"result":{"v":{"category":"partial"}}}),
        std::time::Instant::now(),
    );
    super::record_screen_call(
        &actions,
        &serde_json::json!({"method":"click","args":[{}]}),
        &serde_json::json!({"error":{"code":"unknown_outcome","effectStarted":true}}),
        std::time::Instant::now(),
    );
    let actions = actions.lock().unwrap();
    assert_eq!(actions.calls[0].outcome, "partial");
    assert_eq!(actions.calls[1].outcome, "unknown_outcome");
}
