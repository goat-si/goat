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
