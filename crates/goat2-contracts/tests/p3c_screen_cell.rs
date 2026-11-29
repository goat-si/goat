//! P3-C slice 6: the persisted screen_cell item keeps to its bounds in serde and the schema.
use goat2_contracts::{TurnItemBody, codegen};
use serde_json::{Value, json};

fn body(images: Value) -> Value {
    json!({"type": "screen_cell", "cellStatus": "failed", "action": "mixed", "durationMs": 12, "images": images})
}

fn image(id: &str) -> Value {
    json!({"attachmentId": id, "mimeType": "image/jpeg", "width": 2, "height": 1, "byteLen": 9})
}

#[test]
fn screen_cell_bounds_hold_in_serde_and_schema() {
    let schema = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&codegen::schema_value::<TurnItemBody>())
        .unwrap();
    let ok = [
        body(json!([])),
        body(json!([image("a"), image("b"), image("c"), image("d")])),
        body(json!([image(&"x".repeat(128))])),
    ];
    for value in ok {
        assert!(schema.is_valid(&value), "schema rejects {value}");
        let parsed: TurnItemBody = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(parsed, TurnItemBody::ScreenCell { .. }), "{value}");
        assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
    }
    let bad = [
        body(json!([
            image("a"),
            image("b"),
            image("c"),
            image("d"),
            image("e")
        ])),
        body(json!([image("")])),
        body(json!([image(&"x".repeat(129))])),
        body(json!([image("../etc/passwd")])),
        body(json!([image("a b")])),
        body(
            json!([{"attachmentId": "a", "mimeType": "image/png", "width": 0, "height": 1, "byteLen": 1}]),
        ),
    ];
    for value in bad {
        assert!(!schema.is_valid(&value), "schema accepts {value}");
        // A bad known-kind body must not fall back to Unknown either.
        assert!(
            !matches!(
                serde_json::from_value::<TurnItemBody>(value.clone()),
                Ok(TurnItemBody::ScreenCell { .. })
            ),
            "serde accepts {value}"
        );
        assert!(
            serde_json::from_value::<TurnItemBody>(value.clone()).is_err(),
            "serde reads {value}"
        );
    }
}

/// Writing refuses what reading refuses, so no build can emit a line it cannot read back.
#[test]
fn writing_a_directly_built_invalid_screen_cell_fails() {
    let mut body: TurnItemBody = serde_json::from_value(body(json!([image("a")]))).unwrap();
    if let TurnItemBody::ScreenCell { images, .. } = &mut body {
        images[0].attachment_id = "a b".into();
    }
    assert!(serde_json::to_value(&body).is_err());
    let mut body: TurnItemBody = serde_json::from_value(body_ok()).unwrap();
    if let TurnItemBody::ScreenCell { images, .. } = &mut body {
        let one = images[0].clone();
        images.extend(std::iter::repeat_n(one, 4));
    }
    assert!(serde_json::to_value(&body).is_err());
}

fn body_ok() -> Value {
    body(json!([image("a")]))
}

#[test]
fn future_screen_cell_values_are_kept_on_read() {
    let value = json!({"type": "screen_cell", "cellStatus": "future_status", "action": "future_action",
        "engine": "future_engine", "durationMs": 1,
        "images": [{"attachmentId": "a", "mimeType": "image/avif", "width": 1, "height": 1, "byteLen": 1}]});
    let parsed: TurnItemBody = serde_json::from_value(value.clone()).unwrap();
    assert!(matches!(parsed, TurnItemBody::ScreenCell { .. }));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), value);
}
