//! A Rust port of the native feed's reference reducer (`apps/mobile/modules/goat-thread-feed/src/reducer.ts`:
//! `applyRowBatch`, `validateRow`, `summarizeRows`), over JSON values, so projector tests apply every batch exactly as
//! the TS, Swift and Kotlin feeds do. `tests/projection_contract.rs` proves it against the feed's shared fixture.
//!
//! Its domain is narrower than JavaScript's, and the Rust projector never leaves it: numbers must be JSON integers
//! (`1.0` is refused where `Number.isSafeInteger` takes it) and strings are well-formed UTF-16 (no lone surrogates).

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of these helpers

use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedState {
    pub revision: u64,
    pub rows: Vec<Map<String, Value>>,
}

const KINDS: [&str; 15] = [
    "user",
    "assistant",
    "reasoning",
    "tool",
    "diff",
    "plan",
    "approval",
    "subagent",
    "artifact",
    "media",
    "status",
    "separator",
    "botActivity",
    "htmlRender",
    "mcpApp",
];

fn lanes_of(kind: &str) -> &'static [&'static str] {
    match kind {
        "user" | "assistant" | "reasoning" | "status" => &["text"],
        "tool" => &["output"],
        _ => &[],
    }
}

type Fields = Vec<(&'static str, &'static str)>;

/// (required, optional) fields per kind, with their `FieldType`.
fn schema(kind: &str) -> (Fields, Fields) {
    match kind {
        "user" => (
            vec![],
            vec![
                ("pending", "boolean"),
                ("timestamp", "string"),
                ("meta", "string"),
                ("actions", "actions"),
            ],
        ),
        "assistant" => (
            vec![],
            vec![
                ("streaming", "boolean"),
                ("model", "string"),
                ("meta", "string"),
                ("actions", "actions"),
            ],
        ),
        "reasoning" => (vec![], vec![("collapsed", "boolean"), ("label", "string")]),
        "tool" => (
            vec![("title", "string"), ("status", "status")],
            vec![
                ("summary", "string"),
                ("collapsed", "boolean"),
                ("finished", "boolean"),
            ],
        ),
        "diff" => (
            vec![
                ("path", "string"),
                ("additions", "count"),
                ("deletions", "count"),
            ],
            vec![("turnId", "string")],
        ),
        "plan" => (vec![("title", "string"), ("items", "planItems")], vec![]),
        "approval" => (
            vec![
                ("requestId", "string"),
                ("title", "string"),
                ("decisions", "decisions"),
                ("labels", "strings"),
            ],
            vec![
                ("detail", "string"),
                ("command", "string"),
                ("resolved", "boolean"),
            ],
        ),
        "subagent" => (
            vec![
                ("threadId", "string"),
                ("title", "string"),
                ("status", "status"),
            ],
            vec![
                ("detail", "string"),
                ("canSteer", "boolean"),
                ("steerLabel", "string"),
            ],
        ),
        "artifact" => (
            vec![("artifactId", "string"), ("title", "string")],
            vec![
                ("subtitle", "string"),
                ("templateId", "string"),
                ("templateLabel", "string"),
            ],
        ),
        "media" => (vec![("items", "mediaItems")], vec![]),
        "status" => (vec![("tone", "tone")], vec![]),
        "separator" => (vec![("label", "string")], vec![]),
        "botActivity" => (
            vec![
                ("threadId", "string"),
                ("title", "string"),
                ("status", "status"),
            ],
            vec![("machine", "string"), ("detail", "string")],
        ),
        "htmlRender" => (
            vec![("uri", "url"), ("title", "string"), ("height", "height")],
            vec![
                ("preloadScript", "string"),
                ("themeScript", "string"),
                ("restoreLabel", "string"),
            ],
        ),
        "mcpApp" => (
            vec![
                ("title", "string"),
                ("appUri", "url"),
                ("document", "string"),
                ("frameDomains", "strings"),
                ("height", "height"),
            ],
            vec![("restoreLabel", "string")],
        ),
        _ => unreachable!("unknown kind {kind}"),
    }
}

fn is_count(value: &Value) -> bool {
    value.as_u64().is_some_and(|n| n < (1u64 << 53))
}

/// `isHttpUrl`, on UTF-16 units like the TS.
pub fn is_http_url(value: &str) -> bool {
    let lower = value.to_lowercase();
    let rest = if lower.starts_with("https://") {
        &value[8..]
    } else if lower.starts_with("http://") {
        &value[7..]
    } else {
        return false;
    };
    if value.encode_utf16().any(|u| u <= 0x20 || u == 0x7f) {
        return false;
    }
    let end = ["/", "?", "#"]
        .iter()
        .filter_map(|stop| rest.find(stop))
        .min()
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    !authority.is_empty() && !authority.contains('@')
}

fn field_valid(ty: &str, value: &Value) -> bool {
    match ty {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "count" => is_count(value),
        "height" => value.as_f64().is_some_and(|h| h.is_finite() && h > 0.0),
        "status" => matches!(
            value.as_str(),
            Some("running" | "waiting" | "done" | "failed")
        ),
        "tone" => matches!(value.as_str(), Some("info" | "warning" | "danger")),
        "url" => value.as_str().is_some_and(is_http_url),
        "strings" => value
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string)),
        "decisions" => value.as_array().is_some_and(|a| {
            let set: HashSet<String> = a.iter().map(|v| v.to_string()).collect();
            !a.is_empty()
                && set.len() == a.len()
                && a.iter().all(|v| {
                    matches!(
                        v.as_str(),
                        Some("accept" | "acceptForSession" | "decline" | "cancel")
                    )
                })
        }),
        "planItems" => value.as_array().is_some_and(|a| {
            a.iter().all(|item| {
                item.is_object()
                    && item["text"].is_string()
                    && matches!(item["state"].as_str(), Some("pending" | "active" | "done"))
            })
        }),
        "mediaItems" => value.as_array().is_some_and(|a| {
            a.iter().all(|item| {
                item.is_object()
                    && item["id"].is_string()
                    && item["label"].is_string()
                    && matches!(item["kind"].as_str(), Some("image" | "video" | "file"))
            })
        }),
        // A missing `symbol` is fine; a present one (null included) must be a string, as `=== undefined` in the TS.
        "actions" => value.as_array().is_some_and(|a| {
            a.iter().all(|item| {
                item.as_object().is_some_and(|o| {
                    o.get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| !id.is_empty())
                        && o.get("label").is_some_and(Value::is_string)
                        && o.get("symbol").is_none_or(Value::is_string)
                })
            })
        }),
        other => unreachable!("field type {other}"),
    }
}

fn lane_valid(value: &Value) -> bool {
    value.is_object() && is_count(&value["base"]) && value["value"].is_string()
}

/// `validateRow`: the row if it satisfies its kind's schema.
pub fn validate_row(value: &Value) -> Option<Map<String, Value>> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    if id.is_empty() {
        return None;
    }
    let kind = obj.get("kind")?.as_str()?;
    if !KINDS.contains(&kind) {
        return None;
    }
    for lane in ["text", "output"] {
        let Some(v) = obj.get(lane) else { continue };
        if !lanes_of(kind).contains(&lane) || !lane_valid(v) {
            return None;
        }
    }
    let (required, optional) = schema(kind);
    for (field, ty) in required {
        if !obj.get(field).is_some_and(|v| field_valid(ty, v)) {
            return None;
        }
    }
    for (field, ty) in optional {
        if let Some(v) = obj.get(field)
            && !field_valid(ty, v)
        {
            return None;
        }
    }
    if kind == "approval" && obj["labels"].as_array()?.len() != obj["decisions"].as_array()?.len() {
        return None;
    }
    Some(obj.clone())
}

fn lane_of(row: &Map<String, Value>, lane: &str) -> (u64, Vec<u16>) {
    match row.get(lane) {
        Some(v) => (
            v["base"].as_u64().unwrap(),
            v["value"].as_str().unwrap().encode_utf16().collect(),
        ),
        None => (0, Vec::new()),
    }
}

fn set_lane(row: &mut Map<String, Value>, lane: &str, base: u64, units: &[u16]) {
    let value = String::from_utf16(units).expect("lanes never hold a split pair");
    row.insert(lane.to_owned(), json!({ "base": base, "value": value }));
}

fn is_high(u: u16) -> bool {
    (0xd800..=0xdbff).contains(&u)
}
fn is_low(u: u16) -> bool {
    (0xdc00..=0xdfff).contains(&u)
}

struct Reject(&'static str);

/// `applyRowBatch`: the next state and the result (`{ accepted, revision, diff }` or `{ accepted, revision, reason,
/// opIndex }`); a refused batch leaves the state as it was.
pub fn apply_row_batch(state: &FeedState, batch: &Value) -> (FeedState, Value) {
    let refuse = |reason: &str, op_index: i64| {
        (
            state.clone(),
            json!({ "accepted": false, "revision": state.revision, "reason": reason, "opIndex": op_index }),
        )
    };
    if !batch.is_object()
        || !is_count(&batch["fromRevision"])
        || !is_count(&batch["revision"])
        || !batch["ops"].is_array()
    {
        return refuse("invalid", -1);
    }
    let from = batch["fromRevision"].as_u64().unwrap();
    let revision = batch["revision"].as_u64().unwrap();
    if from != state.revision {
        return refuse("revision_gap", -1);
    }
    if revision <= from {
        return refuse("invalid", -1);
    }
    let mut rows: Vec<Map<String, Value>> = state.rows.clone();
    let mut removed_during: HashSet<String> = HashSet::new();
    let mut updated: HashSet<String> = HashSet::new();
    let mut text_keys: HashSet<String> = HashSet::new();
    let mut reset = false;
    let id_of = |row: &Map<String, Value>| row["id"].as_str().unwrap().to_owned();
    for (index, op) in batch["ops"].as_array().unwrap().iter().enumerate() {
        let result: Result<(), Reject> = (|| {
            let o = op.as_object().ok_or(Reject("invalid"))?;
            let position =
                |rows: &Vec<Map<String, Value>>, id: &str| rows.iter().position(|r| r["id"] == id);
            match o.get("op").and_then(Value::as_str) {
                Some("insert") => {
                    let after = o.get("afterId").ok_or(Reject("invalid"))?;
                    if !(after.is_null() || after.is_string())
                        || !o.get("rows").is_some_and(Value::is_array)
                    {
                        return Err(Reject("invalid"));
                    }
                    let incoming: Vec<Map<String, Value>> = o["rows"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|raw| validate_row(raw).ok_or(Reject("invalid")))
                        .collect::<Result<_, _>>()?;
                    let mut seen = HashSet::new();
                    for row in &incoming {
                        let id = id_of(row);
                        if !seen.insert(id.clone()) || position(&rows, &id).is_some() {
                            return Err(Reject("duplicate_id"));
                        }
                    }
                    let at = match after.as_str() {
                        None => 0,
                        Some(after) => position(&rows, after).ok_or(Reject("unknown_id"))? + 1,
                    };
                    rows.splice(at..at, incoming);
                }
                Some("appendText") => {
                    let (Some(id), Some(lane), Some(text)) = (
                        o.get("id").and_then(Value::as_str),
                        o.get("lane").and_then(Value::as_str),
                        o.get("text").and_then(Value::as_str),
                    ) else {
                        return Err(Reject("invalid"));
                    };
                    if !(lane == "text" || lane == "output")
                        || !o.get("offset").is_some_and(is_count)
                        || !o.get("base").is_some_and(is_count)
                    {
                        return Err(Reject("invalid"));
                    }
                    let at = position(&rows, id).ok_or(Reject("unknown_id"))?;
                    let kind = rows[at]["kind"].as_str().unwrap().to_owned();
                    if !lanes_of(&kind).contains(&lane) {
                        return Err(Reject("invalid"));
                    }
                    let (held_base, held) = lane_of(&rows[at], lane);
                    if o["offset"].as_u64().unwrap() != held_base + held.len() as u64 {
                        return Err(Reject("offset_mismatch"));
                    }
                    let base = o["base"].as_u64().unwrap();
                    if base < held_base {
                        return Err(Reject("invalid"));
                    }
                    let mut joined = held;
                    joined.extend(text.encode_utf16());
                    let drop = (base - held_base) as usize;
                    if drop > joined.len() {
                        return Err(Reject("invalid"));
                    }
                    if drop > 0
                        && drop < joined.len()
                        && is_high(joined[drop - 1])
                        && is_low(joined[drop])
                    {
                        return Err(Reject("invalid"));
                    }
                    set_lane(&mut rows[at], lane, base, &joined[drop..]);
                    text_keys.insert(format!("{id}:{lane}"));
                }
                Some("replaceText") => {
                    let (Some(id), Some(lane), Some(text)) = (
                        o.get("id").and_then(Value::as_str),
                        o.get("lane").and_then(Value::as_str),
                        o.get("text").and_then(Value::as_str),
                    ) else {
                        return Err(Reject("invalid"));
                    };
                    if !(lane == "text" || lane == "output") || !o.get("base").is_some_and(is_count)
                    {
                        return Err(Reject("invalid"));
                    }
                    let at = position(&rows, id).ok_or(Reject("unknown_id"))?;
                    let kind = rows[at]["kind"].as_str().unwrap().to_owned();
                    if !lanes_of(&kind).contains(&lane) {
                        return Err(Reject("invalid"));
                    }
                    let units: Vec<u16> = text.encode_utf16().collect();
                    set_lane(&mut rows[at], lane, o["base"].as_u64().unwrap(), &units);
                    text_keys.insert(format!("{id}:{lane}"));
                }
                Some("updateItem") => {
                    let incoming = o
                        .get("row")
                        .and_then(validate_row)
                        .ok_or(Reject("invalid"))?;
                    let id = id_of(&incoming);
                    let at = position(&rows, &id).ok_or(Reject("unknown_id"))?;
                    if rows[at]["kind"] != incoming["kind"] {
                        return Err(Reject("invalid"));
                    }
                    let mut next = incoming;
                    for lane in ["text", "output"] {
                        if !next.contains_key(lane)
                            && let Some(held) = rows[at].get(lane)
                        {
                            next.insert(lane.to_owned(), held.clone());
                        }
                    }
                    rows[at] = next;
                    updated.insert(id);
                }
                Some("remove") => {
                    let ids = o
                        .get("ids")
                        .and_then(Value::as_array)
                        .ok_or(Reject("invalid"))?;
                    if !ids.iter().all(Value::is_string) {
                        return Err(Reject("invalid"));
                    }
                    let ids: Vec<String> =
                        ids.iter().map(|v| v.as_str().unwrap().to_owned()).collect();
                    if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
                        return Err(Reject("invalid"));
                    }
                    for id in &ids {
                        position(&rows, id).ok_or(Reject("unknown_id"))?;
                    }
                    let gone: HashSet<&String> = ids.iter().collect();
                    rows.retain(|row| !gone.contains(&id_of(row)));
                    removed_during.extend(ids);
                }
                Some("resetWindow") => {
                    let raw = o
                        .get("rows")
                        .and_then(Value::as_array)
                        .ok_or(Reject("invalid"))?;
                    let incoming: Vec<Map<String, Value>> = raw
                        .iter()
                        .map(|r| validate_row(r).ok_or(Reject("invalid")))
                        .collect::<Result<_, _>>()?;
                    if incoming.iter().map(id_of).collect::<HashSet<_>>().len() != incoming.len() {
                        return Err(Reject("duplicate_id"));
                    }
                    rows = incoming;
                    reset = true;
                }
                _ => return Err(Reject("invalid")),
            }
            Ok(())
        })();
        if let Err(Reject(reason)) = result {
            return refuse(reason, index as i64);
        }
    }
    let diff = if reset {
        json!({ "reset": true, "inserted": [], "removed": [], "reloaded": [], "updated": [], "text": [] })
    } else {
        let old_ids: HashSet<String> = state.rows.iter().map(id_of).collect();
        let new_ids: HashSet<String> = rows.iter().map(id_of).collect();
        let (mut inserted, mut reloaded, mut upd, mut text) = (vec![], vec![], vec![], vec![]);
        for row in &rows {
            let id = id_of(row);
            if !old_ids.contains(&id) {
                inserted.push(id);
            } else if removed_during.contains(&id) {
                reloaded.push(id);
            } else if updated.contains(&id) {
                upd.push(id);
            } else {
                for lane in ["text", "output"] {
                    let key = format!("{id}:{lane}");
                    if text_keys.contains(&key) {
                        text.push(key);
                    }
                }
            }
        }
        let removed: Vec<String> = state
            .rows
            .iter()
            .map(id_of)
            .filter(|id| !new_ids.contains(id))
            .collect();
        json!({ "reset": false, "inserted": inserted, "removed": removed, "reloaded": reloaded, "updated": upd, "text": text })
    };
    (
        FeedState { revision, rows },
        json!({ "accepted": true, "revision": revision, "diff": diff }),
    )
}

/// `summarizeRows`: id, kind and held lanes as `[base, value]`.
pub fn summarize_rows(state: &FeedState) -> Vec<Value> {
    state
        .rows
        .iter()
        .map(|row| {
            let mut out = Map::new();
            out.insert("id".into(), row["id"].clone());
            out.insert("kind".into(), row["kind"].clone());
            for lane in ["text", "output"] {
                if let Some(l) = row.get(lane) {
                    out.insert(lane.into(), json!([l["base"], l["value"]]));
                }
            }
            Value::Object(out)
        })
        .collect()
}

/// A native feed fed every batch as JSON text, as the view receives it.
#[derive(Debug, Default)]
pub struct NativeFeed {
    pub state: FeedState,
    pub batches: u64,
    pub ops_by_kind: HashMap<String, u64>,
}

impl NativeFeed {
    /// Applies one batch from its JSON text; panics with the refusal when the feed refuses it.
    pub fn apply_json(&mut self, json_text: &str) -> Value {
        let batch: Value = serde_json::from_str(json_text)
            .unwrap_or_else(|e| panic!("batch is not JSON ({e}): {json_text}"));
        let (next, result) = apply_row_batch(&self.state, &batch);
        assert_eq!(
            result["accepted"], true,
            "feed refused {result} for batch {json_text:.2000}"
        );
        for op in batch["ops"].as_array().unwrap() {
            *self
                .ops_by_kind
                .entry(op["op"].as_str().unwrap().to_owned())
                .or_default() += 1;
        }
        self.state = next;
        self.batches += 1;
        result
    }

    /// Applies one batch from its JSON text and returns the result, refused or not.
    pub fn try_apply_json(&mut self, json_text: &str) -> Value {
        let batch: Value = serde_json::from_str(json_text).unwrap();
        let (next, result) = apply_row_batch(&self.state, &batch);
        self.state = next;
        result
    }

    /// The held rows as full JSON objects.
    pub fn rows(&self) -> Vec<Value> {
        self.state.rows.iter().cloned().map(Value::Object).collect()
    }
}
