//! Canonical GenUI card JSON schema & zero-egress security validator.
//!
//! Enforces `crates/goat2-contracts/src/genui/validate.rs` + `#6771` duplicate-key rejection,
//! top-level `null` normalization for optional collections, JS whitespace trimming,
//! streaming incomplete-JSON detection, and the per-message 8-card / 256 KiB GenUI budget.

#[path = "../../../goat2-contracts/src/genui/mod.rs"]
mod protocol;

pub use protocol::{
    GENUI_CARD_PROTOCOL_VERSION, GenUiAlign, GenUiButtonVariant, GenUiCardSpec, GenUiComputedOp,
    GenUiConditionOp, GenUiDirection, GenUiIntent, GenUiJustify, GenUiKeyValueItem, GenUiListItem,
    GenUiListStyle, GenUiNode, GenUiSelectOption, GenUiSpacing, GenUiStateBinding, GenUiStateValue,
    GenUiTabItem, GenUiTableColumn, GenUiTextStyle, GenUiTone, MAX_GENUI_BINDINGS,
    MAX_GENUI_CARD_BYTES, MAX_GENUI_COLLECTION_ITEMS, MAX_GENUI_DEPTH, MAX_GENUI_INTENTS,
    MAX_GENUI_NODES, MAX_GENUI_STATE_ENTRIES, MAX_GENUI_STRING_CHARS,
};

use crate::detector::{DetectedRichBlock, RichBlockKind, js_trim};
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use std::cell::RefCell;
use std::fmt;

/// Default per-message GenUI card count cap (`assistantMarkdownGenUi.ts`).
pub const DEFAULT_GENUI_MAX_CARDS_PER_MESSAGE: usize = 8;

/// Default per-message GenUI cumulative payload byte cap (256 KiB).
pub const DEFAULT_GENUI_MAX_BYTES_PER_MESSAGE: usize = 256 * 1024;

/// Failure returned by [`parse_and_validate_genui_card`] or [`validate_relative_path`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiParseFailure {
    pub code: String,
    pub message: String,
    pub incomplete: bool,
}

impl GenUiParseFailure {
    pub(crate) fn reject(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            incomplete: false,
        }
    }

    pub(crate) fn incomplete_err(code: &str, message: impl Into<String>, incomplete: bool) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            incomplete,
        }
    }
}

impl From<protocol::GenUiValidationError> for GenUiParseFailure {
    fn from(err: protocol::GenUiValidationError) -> Self {
        Self::reject(err.code, err.message)
    }
}

pub fn validate_genui_card(spec: &GenUiCardSpec) -> Result<(), GenUiParseFailure> {
    protocol::validate_genui_card(spec).map_err(Into::into)
}

pub fn validate_relative_path(path: &str) -> Result<(), GenUiParseFailure> {
    protocol::validate_genui_relative_path(path).map_err(Into::into)
}

/// Remaining GenUI card & byte budget across a single assistant message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiBudget {
    pub remaining_cards: usize,
    pub remaining_bytes: usize,
}

impl Default for GenUiBudget {
    fn default() -> Self {
        Self {
            remaining_cards: DEFAULT_GENUI_MAX_CARDS_PER_MESSAGE,
            remaining_bytes: DEFAULT_GENUI_MAX_BYTES_PER_MESSAGE,
        }
    }
}

/// Result of spending a [`GenUiBudget`] across detected blocks in document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenUiBudgetPlan {
    pub budgeted_block_ids: Vec<String>,
    pub remaining: GenUiBudget,
}

/// Strict parser & validator for raw GenUI v1 JSON strings.
///
/// Rejects oversized payloads, duplicate object keys at any nesting depth (`#6771`),
/// invalid schemas, prototype-pollution keys, and all zero-egress/script markers.
/// Normalizes top-level `null` on `initialState`, `bindings`, and `intents` to empty.
pub fn parse_and_validate_genui_card(
    raw: &str,
    streaming: bool,
) -> Result<GenUiCardSpec, GenUiParseFailure> {
    if raw.len() > MAX_GENUI_CARD_BYTES {
        return Err(GenUiParseFailure::reject(
            "payload_too_large",
            format!("card exceeds {MAX_GENUI_CARD_BYTES} UTF-8 bytes"),
        ));
    }
    let trimmed = js_trim(raw);
    if trimmed.is_empty() {
        return Err(GenUiParseFailure::incomplete_err(
            "empty",
            "empty card payload",
            streaming,
        ));
    }

    // Single-pass parse rejecting duplicate keys at any depth and returning owned `Value`.
    let mut value = parse_unique_json_value(trimmed, streaming)?;
    let Some(obj) = value.as_object_mut() else {
        return Err(GenUiParseFailure::reject(
            "invalid_root",
            "card must be a JSON object",
        ));
    };

    // `#6771` & TS `validate.ts:751-775` parity: normalize explicit top-level `null` on optional
    // collection fields (`initialState`, `bindings`, `intents`) to absent/empty.
    for field in ["initialState", "bindings", "intents"] {
        if obj.get(field).is_some_and(Value::is_null) {
            obj.remove(field);
        }
    }

    let spec: GenUiCardSpec = serde_json::from_value(value).map_err(|err| {
        GenUiParseFailure::reject("invalid_schema", format!("invalid GenUI schema: {err}"))
    })?;

    validate_genui_card(&spec)?;
    Ok(spec)
}

/// Spends one per-message [`GenUiBudget`] across detected blocks in document order.
pub fn plan_genui_message_budget(
    blocks: &[DetectedRichBlock],
    budget: GenUiBudget,
) -> GenUiBudgetPlan {
    let mut remaining = budget;
    let mut budgeted_block_ids = Vec::new();
    for block in blocks {
        if block.kind != RichBlockKind::GenUi {
            continue;
        }
        let payload_bytes = block.raw_content.len();
        if remaining.remaining_cards == 0 || payload_bytes > remaining.remaining_bytes {
            continue;
        }
        remaining.remaining_cards -= 1;
        remaining.remaining_bytes -= payload_bytes;
        budgeted_block_ids.push(block.id.clone());
    }
    GenUiBudgetPlan {
        budgeted_block_ids,
        remaining,
    }
}

struct UniqueValueSeed<'a> {
    duplicate_key: &'a RefCell<Option<String>>,
}

impl<'de> DeserializeSeed<'de> for UniqueValueSeed<'_> {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(UniqueValueVisitor {
            duplicate_key: self.duplicate_key,
        })
    }
}

struct UniqueValueVisitor<'a> {
    duplicate_key: &'a RefCell<Option<String>>,
}

impl<'de> Visitor<'de> for UniqueValueVisitor<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value without duplicate object keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("non-finite JSON number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(elem) = seq.next_element_seed(UniqueValueSeed {
            duplicate_key: self.duplicate_key,
        })? {
            items.push(elem);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut obj = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if obj.contains_key(&key) {
                *self.duplicate_key.borrow_mut() = Some(key);
                return Err(de::Error::custom("duplicate key"));
            }
            let val = map.next_value_seed(UniqueValueSeed {
                duplicate_key: self.duplicate_key,
            })?;
            obj.insert(key, val);
        }
        Ok(Value::Object(obj))
    }
}

fn parse_unique_json_value(trimmed: &str, streaming: bool) -> Result<Value, GenUiParseFailure> {
    let duplicate_key = RefCell::new(None);
    let mut de = serde_json::Deserializer::from_str(trimmed);
    let parsed = UniqueValueSeed {
        duplicate_key: &duplicate_key,
    }
    .deserialize(&mut de)
    .and_then(|val| de.end().map(|()| val));

    match parsed {
        Ok(val) => Ok(val),
        Err(_) => {
            if let Some(dup) = duplicate_key.into_inner() {
                return Err(GenUiParseFailure::reject(
                    "duplicate_key",
                    format!("duplicate JSON object key `{dup}`"),
                ));
            }
            Err(GenUiParseFailure::incomplete_err(
                "invalid_json",
                "invalid JSON",
                streaming,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detector::detect_rich_blocks;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct TextVectorFile {
        text: Vec<TextVector>,
        paths: Vec<PathVector>,
        whitespace: Vec<u32>,
    }

    #[derive(Deserialize)]
    struct TextVector {
        text: String,
        blocked: bool,
    }

    #[derive(Deserialize)]
    struct PathVector {
        path: String,
        ok: bool,
    }

    fn card_with_text(text: &str) -> String {
        serde_json::json!({
            "version": 1,
            "cardId": "card-1",
            "root": {
                "type": "text",
                "id": "t1",
                "text": text
            }
        })
        .to_string()
    }

    #[test]
    fn matches_all_goat2_contracts_genui_zero_egress_vectors() {
        let raw = include_str!("../../../goat2-contracts/src/genui/text_vectors.json");
        let vectors: TextVectorFile = serde_json::from_str(raw).unwrap();
        assert!(!vectors.text.is_empty());
        assert!(!vectors.paths.is_empty());
        assert!(!vectors.whitespace.is_empty());

        for case in &vectors.text {
            let res = parse_and_validate_genui_card(&card_with_text(&case.text), false);
            assert_eq!(
                res.is_err(),
                case.blocked,
                "text vector mismatch for {:?}: {:?}",
                case.text,
                res
            );
        }

        for case in &vectors.paths {
            let res = validate_relative_path(&case.path);
            assert_eq!(
                res.is_ok(),
                case.ok,
                "path vector mismatch for {:?}: {:?}",
                case.path,
                res
            );
        }

        for &cp in &vectors.whitespace {
            let ch = char::from_u32(cp).unwrap();
            let text = format!("{ch}//evil.example");
            assert!(
                parse_and_validate_genui_card(&card_with_text(&text), false).is_err(),
                "expected whitespace U+{cp:04X} before //evil.example to be blocked"
            );
        }
    }

    #[test]
    fn rejects_duplicate_keys_normalizes_top_level_nulls_and_enforces_streaming_flag() {
        let dup_top = r#"{"version":1,"cardId":"card-1","cardId":"card-2","root":{"type":"text","id":"t1","text":"hi"}}"#;
        let dup_err = parse_and_validate_genui_card(dup_top, false).unwrap_err();
        assert_eq!(dup_err.code, "duplicate_key");
        assert_eq!(dup_err.message, "duplicate JSON object key `cardId`");

        let dup_nested = r#"{"version":1,"cardId":"card-1","initialState":{"a":1,"a":2},"root":{"type":"text","id":"t1","text":"hi"}}"#;
        assert_eq!(
            parse_and_validate_genui_card(dup_nested, false)
                .unwrap_err()
                .code,
            "duplicate_key"
        );

        // `#6771` parity: top-level null for optional collections normalizes cleanly to empty.
        let with_nulls = r#"{"version":1,"cardId":"card-nulls","initialState":null,"bindings":null,"intents":null,"root":{"type":"text","id":"t1","text":"ok"}}"#;
        let spec = parse_and_validate_genui_card(with_nulls, false).unwrap();
        assert!(spec.initial_state.is_empty());
        assert!(spec.bindings.is_empty());
        assert!(spec.intents.is_empty());

        let partial = r#"{"version":1,"cardId":"card-1","root":{"type":"text""#;
        let err = parse_and_validate_genui_card(partial, true).unwrap_err();
        assert_eq!(err.code, "invalid_json");
        assert!(err.incomplete);

        let huge = "a".repeat(MAX_GENUI_CARD_BYTES + 1);
        assert_eq!(
            parse_and_validate_genui_card(&huge, false)
                .unwrap_err()
                .code,
            "payload_too_large"
        );

        let proto =
            r#"{"version":1,"cardId":"__proto__","root":{"type":"text","id":"t1","text":"ok"}}"#;
        assert_eq!(
            parse_and_validate_genui_card(proto, false)
                .unwrap_err()
                .code,
            "forbidden_key"
        );
    }

    #[test]
    fn enforces_node_intent_and_depth_invariants() {
        let bad_btn = serde_json::json!({
            "version": 1,
            "cardId": "card-btn",
            "root": {
                "type": "button",
                "id": "b1",
                "label": "Go",
                "intentId": "missing_intent"
            }
        })
        .to_string();
        assert_eq!(
            parse_and_validate_genui_card(&bad_btn, false)
                .unwrap_err()
                .code,
            "unknown_intent"
        );

        let bad_open_file = serde_json::json!({
            "version": 1,
            "cardId": "card-file",
            "intents": {
                "open": { "kind": "open_file", "relativePath": "src/main.rs", "line": 0 }
            },
            "root": { "type": "text", "id": "t1", "text": "ok" }
        })
        .to_string();
        assert_eq!(
            parse_and_validate_genui_card(&bad_open_file, false)
                .unwrap_err()
                .code,
            "invalid_line"
        );

        let bad_grid = serde_json::json!({
            "version": 1,
            "cardId": "card-grid",
            "root": { "type": "grid", "id": "g1", "columns": 5, "children": [] }
        })
        .to_string();
        assert_eq!(
            parse_and_validate_genui_card(&bad_grid, false)
                .unwrap_err()
                .code,
            "invalid_grid_columns"
        );
    }

    /// Cases both apps used to check in their own validators.
    #[test]
    fn refuses_the_hostile_cards_the_apps_check() {
        let code = |card: String| {
            parse_and_validate_genui_card(&card, false)
                .err()
                .map(|failure| failure.code)
        };
        let fields = |fields: &str| {
            code(format!(
                r#"{{"version":1,"cardId":"c",{fields}"root":{{"type":"divider","id":"d"}}}}"#
            ))
        };
        let root = |root: &str| code(format!(r#"{{"version":1,"cardId":"c","root":{root}}}"#));

        for text in [
            "http://\u{301}evil",
            "<script\u{301}>",
            "data:\u{301}x",
            "url(\u{301}x)",
        ] {
            assert_eq!(
                fields(&format!(r#""title":"{text}","#)).as_deref(),
                Some("egress_or_script_blocked"),
                "{text:?}"
            );
        }
        for bad in [
            r#""\ud800""#,
            r#""\udc00""#,
            "01",
            "1.",
            "1e400",
            "NaN",
            "\"\u{1}\"",
        ] {
            assert_eq!(
                fields(&format!(r#""extra":{bad},"#)).as_deref(),
                Some("invalid_json"),
                "{bad}"
            );
        }
        let nested = |levels: usize| "[".repeat(levels) + &"]".repeat(levels);
        assert_eq!(fields(&format!(r#""extra":{},"#, nested(126))), None);
        assert_eq!(
            fields(&format!(r#""extra":{},"#, nested(128))).as_deref(),
            Some("invalid_json")
        );

        for (card, expected) in [
            (
                r#"{"type":"grid","id":"g","columns":true,"children":[]}"#,
                "invalid_schema",
            ),
            (
                r#"{"type":"grid","id":"g","columns":2.0,"children":[]}"#,
                "invalid_schema",
            ),
            (
                r#"{"type":"grid","id":"g","columns":-0,"children":[]}"#,
                "invalid_schema",
            ),
            (
                r#"{"type":"stack","id":"s","wrap":1,"children":[]}"#,
                "invalid_schema",
            ),
            (r#"{"type":"video","id":"v"}"#, "invalid_schema"),
            (
                "{\"type\":\"toggle\",\"id\":\"t\",\"label\":\"L\",\"state\u{212A}ey\":\"on\"}",
                "invalid_schema",
            ),
            (r#"{"type":"tabs","id":"t","tabs":[]}"#, "invalid_tabs"),
            (
                r#"{"type":"table","id":"t","columns":[],"rows":[]}"#,
                "invalid_table_columns",
            ),
            (
                r#"{"type":"slider","id":"s","label":"L","stateKey":"k","min":5,"max":5}"#,
                "invalid_slider_range",
            ),
            (
                r#"{"type":"progress","id":"p","value":-1}"#,
                "invalid_progress",
            ),
            (
                r#"{"type":"select","id":"s","label":"L","stateKey":"k","options":[]}"#,
                "invalid_options",
            ),
        ] {
            assert_eq!(root(card).as_deref(), Some(expected), "{card}");
        }
        let stacks = |depth: usize| {
            (1..depth).fold(
                r#"{"type":"divider","id":"d"}"#.to_owned(),
                |child, level| {
                    format!(r#"{{"type":"stack","id":"s{level}","children":[{child}]}}"#)
                },
            )
        };
        assert_eq!(root(&stacks(8)), None);
        assert_eq!(root(&stacks(9)).as_deref(), Some("max_depth_exceeded"));
        let wide = |nodes: usize| {
            let leaves: Vec<_> = (1..nodes)
                .map(|n| format!(r#"{{"type":"divider","id":"d{n}"}}"#))
                .collect();
            format!(
                r#"{{"type":"stack","id":"r","children":[{}]}}"#,
                leaves.join(",")
            )
        };
        assert_eq!(root(&wide(256)), None);
        assert_eq!(root(&wide(257)).as_deref(), Some("max_nodes_exceeded"));
    }

    #[test]
    fn enforces_per_message_genui_card_and_byte_budget() {
        let mut md = String::new();
        for i in 0..10 {
            md.push_str(&format!(
                "```genui\n{{\"version\":1,\"cardId\":\"c{i}\",\"root\":{{\"type\":\"text\",\"id\":\"t1\",\"text\":\"ok\"}}}}\n```\n"
            ));
        }
        let blocks = detect_rich_blocks(&md);
        let plan = plan_genui_message_budget(&blocks, GenUiBudget::default());
        assert_eq!(
            plan.budgeted_block_ids.len(),
            DEFAULT_GENUI_MAX_CARDS_PER_MESSAGE
        );
        assert_eq!(plan.remaining.remaining_cards, 0);
    }
}
