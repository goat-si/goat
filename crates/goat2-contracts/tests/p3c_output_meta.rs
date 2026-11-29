//! P3-C slice 12: `dynamic_tool.outputMeta` (v1 `CompactToolOutput`, toolOutput.ts:21,43-57 @
//! 916b5ccc1b2) is absent or an object of at most 8192 bytes as compact JSON, checked on read and
//! write with one fixed message that never echoes the input.
use goat2_contracts::{COMPACT_TOOL_OUTPUT_MAX_BYTES, CompactToolOutput, TurnItemBody, codegen};
use serde_json::{Value, json};

fn body(meta: Value) -> Value {
    json!({"type": "dynamic_tool", "toolName": "t", "input": {}, "outputOmitted": true, "outputMeta": meta})
}

/// An object whose compact JSON is exactly `bytes` long.
fn meta_of(bytes: usize) -> Value {
    let pad = bytes - r#"{"futureKey":""}"#.len();
    let text = "SENTINEL".repeat(pad / 8 + 1);
    json!({"futureKey": &text[..pad]})
}

#[test]
fn output_meta_is_bounded_at_8192_bytes_on_read_and_write() {
    let at = meta_of(COMPACT_TOOL_OUTPUT_MAX_BYTES);
    assert_eq!(serde_json::to_vec(&at).unwrap().len(), 8192);
    let parsed: TurnItemBody = serde_json::from_value(body(at.clone())).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), body(at));

    let over = body(meta_of(COMPACT_TOOL_OUTPUT_MAX_BYTES + 1));
    let err = serde_json::from_value::<TurnItemBody>(over)
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SENTINEL"), "{err}");

    // A directly built value over the bound is refused on write: no build writes what it cannot read.
    let mut big = CompactToolOutput::default();
    big.extra
        .insert("futureKey".into(), json!("x".repeat(8192)));
    let mut built = parsed;
    if let TurnItemBody::DynamicTool { output_meta, .. } = &mut built {
        *output_meta = Some(Box::new(big));
    }
    assert!(serde_json::to_value(&built).is_err());
}

#[test]
fn malformed_output_meta_is_refused_without_echo_and_never_falls_back() {
    let schema = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&codegen::schema_value::<TurnItemBody>())
        .unwrap();
    for meta in [
        json!(null),
        json!([]),
        json!("SENTINEL"),
        json!({"isError": "SENTINEL_value"}),
        json!({"htmlRender": {"attachmentId": "SENTINEL_id"}}),
        json!({"threadId": null}),
    ] {
        let value = body(meta);
        assert!(!schema.is_valid(&value), "schema accepts {value}");
        let err = serde_json::from_value::<TurnItemBody>(value.clone())
            .unwrap_err()
            .to_string();
        assert!(!err.contains("SENTINEL"), "{err}");
    }
}

#[test]
fn absent_output_meta_and_newer_keys_are_kept_as_written() {
    let older = json!({"type": "dynamic_tool", "toolName": "t", "input": {}});
    let parsed: TurnItemBody = serde_json::from_value(older.clone()).unwrap();
    assert!(matches!(
        parsed,
        TurnItemBody::DynamicTool {
            output_meta: None,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), older);

    let newer = body(
        json!({"status": "future_status", "goatMcpApp": {"attachmentId": "a",
        "server": "s", "tool": "t", "resourceUri": "ui://s/t", "futureFlag": 1}, "futureKey": [1]}),
    );
    let parsed: TurnItemBody = serde_json::from_value(newer.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), newer);
}

/// Slice 13 (pool review P2s on slice 12): the bound is measured on the object as read, so an
/// unknown key nested anywhere counts; nested unknown keys round-trip; a key repeated through
/// `extra` is refused on write; counts may be any JSON number in serde, schema and TS alike.
#[test]
fn nested_unknown_keys_count_round_trip_and_cannot_repeat_typed_keys() {
    let schema = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&codegen::schema_value::<TurnItemBody>())
        .unwrap();
    for nested in [
        json!({"thread": {"threadId": "t", "futureKey": "SENTINEL".repeat(1100)}}),
        json!({"settle": {"outcome": "o", "reason": "r", "futureKey": "SENTINEL".repeat(1100)}}),
        json!({"threads": [{"futureKey": "SENTINEL".repeat(1100)}]}),
        json!({"goatMcpApp": {"attachmentId": "a", "server": "s", "tool": "t", "resourceUri": "u",
            "csp": {"futureKey": "SENTINEL".repeat(1100)}}}),
    ] {
        let err = serde_json::from_value::<TurnItemBody>(body(nested))
            .unwrap_err()
            .to_string();
        assert!(!err.contains("SENTINEL"), "{err}");
    }

    let kept = body(json!({
        "thread": {"threadId": "t", "futureA": 1},
        "threads": [{"threadId": "c", "futureB": [2]}],
        "settle": {"outcome": "o", "reason": "r", "futureC": "x"},
        "goatMcpApp": {"attachmentId": "a", "server": "s", "tool": "t", "resourceUri": "u",
            "csp": {"connectDomains": ["https://a.example"], "futureD": true},
            "permissions": {"camera": {}, "futureE": {}}},
        "linkedCount": 1.5,
    }));
    assert!(schema.is_valid(&kept), "schema rejects {kept}");
    let parsed: TurnItemBody = serde_json::from_value(kept.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), kept);

    // A typed key repeated through extra, at the top or nested, is refused on write.
    let typed: TurnItemBody = serde_json::from_value(body(json!({"status": "rolled_back",
        "htmlRender": {"attachmentId": "a", "title": "T", "height": 1}})))
    .unwrap();
    for (top, nested) in [(Some("status"), None), (None, Some("title"))] {
        let mut built = typed.clone();
        if let TurnItemBody::DynamicTool {
            output_meta: Some(meta),
            ..
        } = &mut built
        {
            if let Some(key) = top {
                meta.extra.insert(key.into(), json!("future"));
            }
            if let (Some(key), Some(html)) = (nested, meta.html_render.as_mut()) {
                html.extra.insert(key.into(), json!("other"));
            }
        }
        assert!(serde_json::to_value(&built).is_err(), "{top:?} {nested:?}");
    }
    assert!(serde_json::to_value(&typed).is_ok());
}
