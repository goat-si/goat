//! Turn item builders: apps/engine-helper/src/items.ts.
use serde_json::{Map, Value, json};

/// apps/engine-helper/src/items.ts:19: output is omitted whole if its JSON exceeds the bound.
pub(crate) const TOOL_OUTPUT_READ_MAX_BYTES: usize = 64 * 1024 * 1024;

/// apps/engine-helper/src/items.ts:55: fields shared by emitted items.
pub(crate) struct ItemBase<'a> {
    pub id: &'a str,
    pub turn_id: &'a str,
    pub driver: &'a str,
    pub native_id: Option<&'a str>,
    pub strength: Option<&'a str>,
    pub parent_item_id: Option<&'a str>,
    pub status: Option<&'a str>,
    pub title: Option<&'a str>,
    pub started_at: Option<&'a str>,
    pub completed_at: Option<&'a str>,
    pub now: &'a str,
}

/// apps/engine-helper/src/items.ts:75: compose the helper's JSON TurnItem.
pub(crate) fn item(base: &ItemBase<'_>, kind: &str, body: Map<String, Value>) -> Value {
    let mut value = json!({"id":base.id,"providerTurnId":base.turn_id,
        "nativeItemRef":{"driver":base.driver,"nativeId":base.native_id,"strength":base.strength.unwrap_or(if base.native_id.is_some() {"strong"} else {"none"})},
        "parentItemId":base.parent_item_id,"status":base.status.unwrap_or("completed"),"title":base.title,
        "startedAt":base.started_at,"completedAt":base.completed_at.unwrap_or(base.now),"updatedAt":base.now,"type":kind});
    if let Some(object) = value.as_object_mut() {
        object.extend(body);
    }
    value
}
/// apps/engine-helper/src/items.ts:100: completed assistant message.
pub(crate) fn assistant_message(
    base: &ItemBase<'_>,
    text: &str,
    message_id: Option<&str>,
) -> Value {
    item(
        base,
        "assistant_message",
        serde_json::Map::from_iter([
            (
                String::from("messageId"),
                json!(message_id.unwrap_or(base.id)),
            ),
            (String::from("text"), json!(text)),
            (String::from("streaming"), json!(false)),
        ]),
    )
}
/// apps/engine-helper/src/items.ts:108: completed reasoning.
pub(crate) fn reasoning(base: &ItemBase<'_>, text: &str) -> Value {
    item(
        base,
        "reasoning",
        serde_json::Map::from_iter([
            (String::from("text"), json!(text)),
            (String::from("streaming"), json!(false)),
        ]),
    )
}
/// apps/engine-helper/src/items.ts:124: an error item with a safe message.
pub(crate) fn error_item(base: &ItemBase<'_>, message: &str, failure_class: &str) -> Value {
    item(
        base,
        "error",
        serde_json::Map::from_iter([(
            String::from("failure"),
            json!({"class":failure_class,"message":message,"code":null,"retryable":null}),
        )]),
    )
}
/// apps/engine-helper/src/items.ts:24,31: keep the entire JSON-encoded output or omit it.
pub(crate) fn tool_value_fields(value: Option<Value>, max_bytes: usize) -> Map<String, Value> {
    let mut result = Map::new();
    if let Some(value) = value {
        if serde_json::to_vec(&value).is_ok_and(|encoded| encoded.len() > max_bytes) {
            result.insert("outputOmitted".into(), json!(true));
        } else {
            result.insert("output".into(), value);
        }
    }
    result
}
/// apps/engine-helper/src/items.ts:24: empty text has no output field.
pub(crate) fn tool_output_fields(text: Option<&str>, max_bytes: usize) -> Map<String, Value> {
    tool_value_fields(
        text.filter(|text| !text.is_empty()).map(|text| json!(text)),
        max_bytes,
    )
}
