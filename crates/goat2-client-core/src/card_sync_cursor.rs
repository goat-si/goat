//! Pure JSON card-sync cursor algebra and `subscribe_cards` parameter sanitization (Issue #7117).
//!
//! Consolidates duplicated iOS (`LiveCardCursorStore.swift`) and Android
//! (`LiveGoatCoreClientCardsPolicy.kt`, `LiveGoatCoreClientCardMetadata.kt`,
//! `LiveGoatCoreClientCardsCatchupGuard.kt`) cursor operations into one deterministic Rust module:
//! - Delta cursor merge (`apply_cards_caught_up_cursor`) validating `epoch`/`cardSeq`, sorting
//!   `remotes` ascending by `nodeId` (required by `goat2-contracts` `remote_list::deserialize`),
//!   capping to [`MAX_CARD_CURSOR_REMOTES`] (256), omitting empty `remotes`, preserving legacy
//!   `local` on delta, and emitting deterministic sorted-key JSON regardless of `serde_json`
//!   feature unification (`preserve_order`).
//! - Remote peer removal (`drop_remote_from_card_cursor`).
//! - Key-order-independent cursor equality (`card_cursors_semantically_equal`).
//! - Host-invariant `subscribe_cards` sanitization (`sanitize_subscribe_cards_params`) ensuring
//!   `projectPage` is never combined with a non-empty cursor, inline `after`, or `options.known`.
//!
//! Staged Issue #7117 cutover: this PR exposes the pure-Rust core + UniFFI exports first (same
//! Rust-first pattern as #7968); follow-up mobile PRs switch Swift/Kotlin callers over and remove
//! the duplicated platform cursor helpers.

use std::collections::BTreeMap;

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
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
        return to_canonical_json(&Value::Object(incoming));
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
    to_canonical_json(&Value::Object(incoming))
}

/// Removes a remote machine entry (`nodeId == remote_node_id`) from a serialized card cursor.
///
/// Omits `"remotes"` if the resulting array is empty and emits canonical sorted-key JSON.
/// Returns `held_json` unchanged when `remote_node_id` is blank, `held_json` is malformed or
/// oversized, or no entry matches `remote_node_id`.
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
    to_canonical_json(&Value::Object(obj)).unwrap_or_else(|| held_json.to_owned())
}

/// Semantic JSON equality for `cards_caught_up` cursors so reordered JSON object keys
/// (`{"cardSeq":42,"epoch":"e1"}` vs `{"epoch":"e1","cardSeq":42}`) and equivalent numeric
/// representations (`1` vs `1.0`) compare equal without triggering redundant disk persistence
/// or workspace rebuilds.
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
            json_values_semantically_equal(&val_a, &val_b)
        }
    }
}

/// Enforces the host `subscribe_cards` invariant (`crates/goat2-host-ws/src/ws/connection/dispatch.rs`):
/// `subscribe_cards` MUST NEVER combine `projectPage` with a non-empty `cursor`, inline non-null
/// `after`, or inline non-null `options.known`.
///
/// Strips `projectPage` when any cursor/after/known signal is present; returns `None` when
/// stripping leaves an empty `{}` object, or canonical sorted-key JSON otherwise. Leaves other
/// topics, non-conflicting payloads, and inputs above [`MAX_CARD_CURSOR_JSON_BYTES`] untouched
/// (defense-in-depth cap preventing unbounded JSON parsing).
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
        to_canonical_json(&Value::Object(obj))
    }
}

/// Recursively serializes any [`Value`] with object keys sorted lexicographically, guaranteeing
/// identical output even when workspace Cargo feature unification enables `serde_json/preserve_order`.
struct CanonicalValue<'a>(&'a Value);

impl Serialize for CanonicalValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Null => serializer.serialize_unit(),
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Number(n) => n.serialize(serializer),
            Value::String(s) => serializer.serialize_str(s),
            Value::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&CanonicalValue(item))?;
                }
                seq.end()
            }
            Value::Object(map) => {
                let sorted: BTreeMap<&str, &Value> =
                    map.iter().map(|(k, v)| (k.as_str(), v)).collect();
                let mut out = serializer.serialize_map(Some(sorted.len()))?;
                for (k, v) in sorted {
                    out.serialize_entry(k, &CanonicalValue(v))?;
                }
                out.end()
            }
        }
    }
}

fn to_canonical_json(value: &Value) -> Option<String> {
    serde_json::to_string(&CanonicalValue(value)).ok()
}

fn json_numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    if a == b {
        return true;
    }
    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
        return x == y;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => {
            if x != y {
                return false;
            }
            // Reject lossy float collisions with integers outside exact f64 precision (2^53).
            if let Some(int_a) = a.as_u64() {
                return int_a <= (1u64 << 53) && (int_a as f64) == y;
            }
            if let Some(int_b) = b.as_u64() {
                return int_b <= (1u64 << 53) && x == (int_b as f64);
            }
            if let Some(int_a) = a.as_i64() {
                return int_a.unsigned_abs() <= (1u64 << 53) && (int_a as f64) == y;
            }
            if let Some(int_b) = b.as_i64() {
                return int_b.unsigned_abs() <= (1u64 << 53) && x == (int_b as f64);
            }
            true
        }
        _ => false,
    }
}

fn json_values_semantically_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => json_numbers_equal(x, y),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| json_values_semantically_equal(x, y))
        }
        (Value::Object(xm), Value::Object(ym)) => {
            xm.len() == ym.len()
                && xm.iter().all(|(k, xv)| {
                    ym.get(k)
                        .is_some_and(|yv| json_values_semantically_equal(xv, yv))
                })
        }
        _ => false,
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

        // Non-delta replaces held remotes completely, omits empty remotes, and sorts keys canonically
        // (independent of serde_json/preserve_order).
        let full = r#"{"epoch":"e2","cardSeq":1,"remotes":[]}"#;
        let replaced = apply_cards_caught_up_cursor(Some(&held), full, false).expect("full");
        assert_eq!(replaced, r#"{"cardSeq":1,"epoch":"e2"}"#);

        // Nested objects inside remotes also serialize with sorted keys.
        let nested =
            r#"{"epoch":"e2","cardSeq":1,"remotes":[{"nodeId":"n1","meta":{"z":2,"a":1}}]}"#;
        let canonical = apply_cards_caught_up_cursor(None, nested, false).expect("canonical");
        assert_eq!(
            canonical,
            r#"{"cardSeq":1,"epoch":"e2","remotes":[{"meta":{"a":1,"z":2},"nodeId":"n1"}]}"#
        );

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
        // Numerically equal representations (1 vs 1.0) compare equal.
        assert!(card_cursors_semantically_equal(
            Some(r#"{"epoch":"e1","cardSeq":7}"#),
            Some(r#"{"cardSeq":7.0,"epoch":"e1"}"#),
        ));
        // Dropping unknown remote returns input unchanged.
        assert_eq!(drop_remote_from_card_cursor(&after_n1, "missing"), after_n1);
        // Dropping last remote removes the "remotes" key altogether in canonical key order.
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

        // Inline after preserves remaining fields in canonical sorted key order.
        let kept = sanitize_subscribe_cards_params(
            "subscribe_cards",
            Some(r#"{"projectPage":{"limit":20},"after":{"epoch":"e1","cardSeq":1}}"#),
            None,
        )
        .expect("kept");
        assert_eq!(kept, r#"{"after":{"cardSeq":1,"epoch":"e1"}}"#);

        // Inline options.known strips projectPage too.
        let kept_known = sanitize_subscribe_cards_params(
            "subscribe_cards",
            Some(r#"{"projectPage":{"limit":20},"options":{"known":{"epoch":"e1"}}}"#),
            None,
        )
        .expect("kept_known");
        assert_eq!(kept_known, r#"{"options":{"known":{"epoch":"e1"}}}"#);
    }
}
