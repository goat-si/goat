//! P3-C slice 3 frames are closed: unknown fields (also inside the McpApp request body) are refused
//! by serde with one fixed message and by the schema, and nothing from the input is echoed.
use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn frames() -> Vec<(Value, Vec<&'static str>)> {
    let base = |v: Value| {
        let mut v = v;
        for (k, x) in [("reqId", "r"), ("clientRequestId", "c"), ("threadId", "t")] {
            v[k] = json!(x);
        }
        v
    };
    vec![
        (
            base(json!({"type": "create_asset_url", "attachmentId": "a"})),
            vec![""],
        ),
        (
            base(json!({"type": "mcp_app_request", "itemId": "i",
                "request": {"op": "call_tool", "name": "n", "arguments": {"private_arg": "private_value_sentinel"}}})),
            vec!["", "request"],
        ),
        (
            base(json!({"type": "mcp_app_request", "itemId": "i",
                "request": {"op": "update_model_context", "conversationThreadId": "t"}})),
            vec!["", "request"],
        ),
    ]
}

#[test]
fn slice3_frames_reject_unknown_fields_without_echoing() {
    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (frame, places) in frames() {
        assert!(validator.is_valid(&frame), "{frame}");
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_ok(),
            "{frame}"
        );
        for place in places {
            let mut bad = frame.clone();
            let target = if place.is_empty() {
                &mut bad
            } else {
                &mut bad[place]
            };
            target["private_field_sentinel"] = json!("private_value_sentinel");
            let error = serde_json::from_value::<ClientFrame>(bad.clone())
                .expect_err("unknown field must be refused")
                .to_string();
            assert_eq!(error, "invalid client frame", "{bad}");
            assert!(!validator.is_valid(&bad), "schema accepts {bad}");
        }
    }
    // A malformed body (wrong type, unknown op) is refused with the same message.
    for request in [
        json!({"op": "call_tool", "name": 7, "arguments": {}}),
        json!({"op": "private_op_sentinel"}),
        json!({"op": "call_tool", "name": "n", "arguments": ["private_value_sentinel"]}),
    ] {
        let frame = json!({"type": "mcp_app_request", "reqId": "r", "clientRequestId": "c",
            "threadId": "t", "itemId": "i", "request": request});
        let error = serde_json::from_value::<ClientFrame>(frame)
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid client frame");
    }
}
