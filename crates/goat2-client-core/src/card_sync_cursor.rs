//! Pure JSON card-sync cursor algebra and `subscribe_cards` parameter sanitization (Issue #7117).
//!
//! Consolidates duplicated iOS (`LiveCardCursorStore.swift`) and Android
//! (`LiveGoatCoreClientCardsPolicy.kt`, `LiveGoatCoreClientCardMetadata.kt`,
//! `LiveGoatCoreClientCardsCatchupGuard.kt`) cursor operations into one deterministic Rust module:
//! - Delta cursor merge (`apply_cards_caught_up_cursor`) validating `epoch`/`cardSeq`, sorting
//!   `remotes` ascending by `nodeId` (required by `goat2-contracts` `remote_list::deserialize`),
//!   capping to [`MAX_CARD_CURSOR_REMOTES`] (256), omitting empty `remotes`, preserving legacy
//!   `local` on delta, and emitting deterministic sorted-key JSON.
//! - Remote peer removal (`drop_remote_from_card_cursor`).
//! - Key-order-independent cursor equality (`card_cursors_semantically_equal`).
//! - Host-invariant `subscribe_cards` sanitization (`sanitize_subscribe_cards_params`) ensuring
//!   `projectPage` is never combined with a non-empty cursor, inline `after`, or `options.known`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

/// Maximum remote peer cursors retained inside a merged card-sync cursor.
pub const MAX_CARD_CURSOR_REMOTES: usize = 256;

/// Maximum JSON byte size accepted for a single card-sync cursor or subscription params payload.
pub const MAX_CARD_CURSOR_JSON_BYTES: usize = 1024 * 1024;

/// Applies a `cards_caught_up` cursor onto an optional `held_json` cursor.
///
/// - Rejects incoming cursors that exceed [`MAX_CARD_CURSOR_JSON_BYTES`], are not JSON objects,
///   lack a non-empty `epoch` string, or lack a non-negative integer `cardSeq`.
/// - When `is_delta == false`, normalizes `remotes` (sorted ascending by `nodeId`, capped at
///   [`MAX_CARD_CURSOR_REMOTES`], omitted if empty) and emits canonical sorted-key JSON.
/// - When `is_delta == true`, merges `remotes` from `held_json` and `incoming_cursor_json`
///   (incoming wins per `nodeId`, sorted ascending, capped at 256, omitted if empty), updates
///   top-level `epoch`/`cardSeq` and any incoming fields while preserving legacy `local` if not
///   overridden, and emits canonical sorted-key JSON.
pub fn apply_cards_caught_up_cursor(
    held_json: Option<&str>,
    incoming_cursor_json: &str,
    is_delta: bool,
) -> Option<String> {
    if incoming_cursor_json.len() > MAX_CARD_CURSOR_JSON_BYTES {
        return None;
    }
    let Value::Object(mut incoming) = serde_json::from_str::<Value>(incoming_cursor_json).ok()?
    else {
        return None;
    };

    let epoch = incoming
        .get("epoch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let _card_seq = incoming.get("cardSeq").and_then(Value::as_u64)?;
    let _ = epoch;

    if !is_delta {
        normalize_remotes_field(&mut incoming);
        return serde_json::to_string(&Value::Object(incoming)).ok();
    }

    let held_obj = held_json
        .filter(|s| s.len() <= MAX_CARD_CURSOR_JSON_BYTES)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        });

    let mut by_node: BTreeMap<String, Value> = BTreeMap::new();
    if let Some(ref held) = held_obj {
        collect_remotes(held.get("remotes"), &mut by_node);
    }
    collect_remotes(incoming.get("remotes"), &mut by_node);

    // Preserve legacy `local` object from `held` if the delta frame did not supply one.
    if !incoming.contains_key("local")
        && let Some(local) = held_obj
            .as_ref()
            .and_then(|h| h.get("local"))
            .filter(|v| v.is_object())
    {
        incoming.insert("local".to_owned(), local.clone());
    }

    write_remotes_field(&mut incoming, by_node);
    serde_json::to_string(&Value::Object(incoming)).ok()
}

/// Removes a remote machine entry (`nodeId == remote_node_id`) from a serialized card cursor.
///
/// Omits `"remotes"` if the resulting array is empty. Returns `held_json` unchanged when
/// `remote_node_id` is blank, `held_json` is malformed, or no entry matches `remote_node_id`.
pub fn drop_remote_from_card_cursor(held_json: &str, remote_node_id: &str) -> String {
    let target = remote_node_id.trim();
    if target.is_empty() || held_json.len() > MAX_CARD_CURSOR_JSON_BYTES {
        return held_json.to_owned();
    }
    let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(held_json) else {
        return held_json.to_owned();
    };
    let Some(Value::Array(remotes)) = obj.get("remotes") else {
        return held_json.to_owned();
    };
    let has_match = remotes
        .iter()
        .any(|item| remote_node_id_of(item) == Some(target));
    if !has_match {
        return held_json.to_owned();
    }
    let mut kept: Vec<Value> = Vec::with_capacity(remotes.len().saturating_sub(1));
    for item in remotes {
        if remote_node_id_of(item) != Some(target) {
            kept.push(item.clone());
        }
    }
    if kept.is_empty() {
        obj.remove("remotes");
    } else {
        obj.insert("remotes".to_owned(), Value::Array(kept));
    }
    serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| held_json.to_owned())
}

/// Semantic JSON equality for `cards_caught_up` cursors so reordered JSON object keys
/// (`{"cardSeq":42,"epoch":"e1"}` vs `{"epoch":"e1","cardSeq":42}`) compare equal without
/// triggering redundant disk persistence or workspace rebuilds.
pub fn card_cursors_semantically_equal(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) if x == y => true,
        (None, _) | (_, None) => false,
        (Some(x), Some(y)) => {
            if x.len() > MAX_CARD_CURSOR_JSON_BYTES || y.len() > MAX_CARD_CURSOR_JSON_BYTES {
                return false;
            }
            let Ok(val_a @ Value::Object(_)) = serde_json::from_str::<Value>(x) else {
                return false;
            };
            let Ok(val_b @ Value::Object(_)) = serde_json::from_str::<Value>(y) else {
                return false;
            };
            val_a == val_b
        }
    }
}

/// Enforces the host `subscribe_cards` invariant (`crates/goat2-host-ws/src/ws/connection/dispatch.rs`):
/// `subscribe_cards` MUST NEVER combine `projectPage` with a non-empty `cursor`, inline non-null
/// `after`, or inline non-null `options.known`.
///
/// Strips `projectPage` when any cursor/after/known signal is present; returns `None` when
/// stripping leaves an empty `{}` object. Leaves all other topics and non-conflicting payloads
/// untouched.
pub fn sanitize_subscribe_cards_params(
    topic: &str,
    params_json: Option<&str>,
    cursor: Option<&str>,
) -> Option<String> {
    let raw = params_json?;
    if topic != "subscribe_cards" || raw.len() > MAX_CARD_CURSOR_JSON_BYTES {
        return Some(raw.to_owned());
    }
    let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(raw) else {
        return Some(raw.to_owned());
    };
    if !obj.contains_key("projectPage") {
        return Some(raw.to_owned());
    }
    let has_cursor = cursor.is_some_and(|c| !c.trim().is_empty());
    let has_inline_after = obj.get("after").is_some_and(|v| !v.is_null());
    let has_inline_known = obj
        .get("options")
        .and_then(Value::as_object)
        .and_then(|opts| opts.get("known"))
        .is_some_and(|v| !v.is_null());
    if !(has_cursor || has_inline_after || has_inline_known) {
        return Some(raw.to_owned());
    }
    obj.remove("projectPage");
    if obj.is_empty() {
        None
    } else {
        serde_json::to_string(&Value::Object(obj)).ok()
    }
}

fn remote_node_id_of(item: &Value) -> Option<&str> {
    item.as_object()?
        .get("nodeId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn collect_remotes(value: Option<&Value>, by_node: &mut BTreeMap<String, Value>) {
    let Some(Value::Array(list)) = value else {
        return;
    };
    for item in list {
        if let Some(node_id) = remote_node_id_of(item) {
            by_node.insert(node_id.to_owned(), item.clone());
        }
    }
}

fn normalize_remotes_field(obj: &mut Map<String, Value>) {
    if !obj.contains_key("remotes") {
        return;
    }
    let mut by_node = BTreeMap::new();
    collect_remotes(obj.get("remotes"), &mut by_node);
    write_remotes_field(obj, by_node);
}

fn write_remotes_field(obj: &mut Map<String, Value>, by_node: BTreeMap<String, Value>) {
    if by_node.is_empty() {
        obj.remove("remotes");
    } else {
        let remotes: Vec<Value> = by_node
            .into_values()
            .take(MAX_CARD_CURSOR_REMOTES)
            .collect();
        obj.insert("remotes".to_owned(), Value::Array(remotes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn delta_merge_sorts_remotes_caps_at_256_preserves_local_and_rejects_invalid() {
        // Missing epoch or negative/missing cardSeq rejected.
        assert_eq!(
            apply_cards_caught_up_cursor(None, r#"{"cardSeq":1}"#, false),
            None
        );
        assert_eq!(
            apply_cards_caught_up_cursor(None, r#"{"epoch":"   ","cardSeq":1}"#, false),
            None
        );
        assert_eq!(
            apply_cards_caught_up_cursor(None, r#"{"epoch":"e1","cardSeq":-1}"#, false),
            None
        );
        assert_eq!(
            apply_cards_caught_up_cursor(None, r#"{"epoch":"e1"}"#, false),
            None
        );

        let held = json!({
            "epoch": "e1",
            "cardSeq": 10,
            "local": { "epoch": "e1", "cardSeq": 10 },
            "remotes": [
                { "nodeId": "node-z", "epoch": "rz1", "cardSeq": 5 },
                { "nodeId": "node-a", "epoch": "ra1", "cardSeq": 2 }
            ]
        })
        .to_string();

        let delta = json!({
            "epoch": "e1",
            "cardSeq": 12,
            "remotes": [
                { "nodeId": "node-m", "epoch": "rm1", "cardSeq": 7 },
                { "nodeId": "node-a", "epoch": "ra1", "cardSeq": 9 }
            ]
        })
        .to_string();

        let merged_str = apply_cards_caught_up_cursor(Some(&held), &delta, true).expect("merged");
        let merged: Value = serde_json::from_str(&merged_str).expect("valid json");
        assert_eq!(merged["epoch"], "e1");
        assert_eq!(merged["cardSeq"], 12);
        assert_eq!(merged["local"]["cardSeq"], 10);
        let remotes = merged["remotes"].as_array().expect("remotes array");
        let ids: Vec<&str> = remotes
            .iter()
            .map(|r| r["nodeId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["node-a", "node-m", "node-z"]);
        assert_eq!(remotes[0]["cardSeq"], 9);

        // Non-delta replaces held remotes completely and omits empty remotes.
        let full = r#"{"epoch":"e2","cardSeq":1,"remotes":[]}"#;
        let replaced = apply_cards_caught_up_cursor(Some(&held), full, false).expect("full");
        assert_eq!(replaced, r#"{"cardSeq":1,"epoch":"e2"}"#);

        // Cap at MAX_CARD_CURSOR_REMOTES (256).
        let many: Vec<Value> = (0..300)
            .map(|i| json!({ "nodeId": format!("node-{i:03}"), "epoch": "e", "cardSeq": i }))
            .collect();
        let big = json!({ "epoch": "e3", "cardSeq": 1, "remotes": many }).to_string();
        let capped_str = apply_cards_caught_up_cursor(None, &big, true).expect("capped");
        let capped: Value = serde_json::from_str(&capped_str).expect("json");
        assert_eq!(
            capped["remotes"].as_array().unwrap().len(),
            MAX_CARD_CURSOR_REMOTES
        );
    }

    #[test]
    fn drop_remote_and_semantic_equality_parity() {
        let cursor = r#"{"epoch":"e1","cardSeq":7,"remotes":[{"nodeId":"n1","cardSeq":1},{"nodeId":"n2","cardSeq":2}]}"#;
        let after_n1 = drop_remote_from_card_cursor(cursor, "n1");
        assert!(card_cursors_semantically_equal(
            Some(&after_n1),
            Some(r#"{"cardSeq":7,"remotes":[{"cardSeq":2,"nodeId":"n2"}],"epoch":"e1"}"#),
        ));
        // Dropping unknown remote returns input unchanged.
        assert_eq!(drop_remote_from_card_cursor(&after_n1, "missing"), after_n1);
        // Dropping last remote removes the "remotes" key altogether.
        let after_n2 = drop_remote_from_card_cursor(&after_n1, "n2");
        assert_eq!(after_n2, r#"{"cardSeq":7,"epoch":"e1"}"#);

        assert!(card_cursors_semantically_equal(None, None));
        assert!(!card_cursors_semantically_equal(Some(&after_n2), None));
        assert!(!card_cursors_semantically_equal(
            Some("{bad"),
            Some("{bad2")
        ));
    }

    #[test]
    fn sanitize_subscribe_cards_strips_project_page_when_cursor_after_or_known_present() {
        // Non-subscribe_cards topic untouched.
        assert_eq!(
            sanitize_subscribe_cards_params(
                "subscribe_thread",
                Some(r#"{"projectPage":{"limit":20}}"#),
                Some(r#"{"epoch":"e1","cardSeq":1}"#),
            )
            .as_deref(),
            Some(r#"{"projectPage":{"limit":20}}"#)
        );

        // No cursor/after/known -> projectPage preserved.
        assert_eq!(
            sanitize_subscribe_cards_params(
                "subscribe_cards",
                Some(r#"{"projectPage":{"limit":20}}"#),
                None,
            )
            .as_deref(),
            Some(r#"{"projectPage":{"limit":20}}"#)
        );

        // Non-empty cursor -> projectPage stripped, empty object becomes None.
        assert_eq!(
            sanitize_subscribe_cards_params(
                "subscribe_cards",
                Some(r#"{"projectPage":{"limit":20}}"#),
                Some(r#"{"epoch":"e1","cardSeq":1}"#),
            ),
            None
        );

        // Inline after preserves remaining fields.
        let kept = sanitize_subscribe_cards_params(
            "subscribe_cards",
            Some(r#"{"projectPage":{"limit":20},"after":{"epoch":"e1","cardSeq":1}}"#),
            None,
        )
        .expect("kept");
        let parsed: Value = serde_json::from_str(&kept).expect("json");
        assert!(parsed.get("projectPage").is_none());
        assert_eq!(parsed["after"]["cardSeq"], 1);

        // Inline options.known strips projectPage too.
        let kept_known = sanitize_subscribe_cards_params(
            "subscribe_cards",
            Some(r#"{"projectPage":{"limit":20},"options":{"known":{"epoch":"e1"}}}"#),
            None,
        )
        .expect("kept_known");
        let parsed_known: Value = serde_json::from_str(&kept_known).expect("json");
        assert!(parsed_known.get("projectPage").is_none());
        assert_eq!(parsed_known["options"]["known"]["epoch"], "e1");
    }
}
