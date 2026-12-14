//! Thin JSON test adapter over the production Rust SSOT (`goat2_client_core::FeedReducer`).
//!
//! All row validation, ordering, UTF-16 lane splicing, diffing, and atomic rollback live in
//! `crates/goat2-client-core/src/projection/reducer.rs`; this helper only decodes JSON fixture
//! inputs into `RowBatchInput` and formats outcomes back into fixture-shaped JSON values.

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of these helpers

use goat2_client_core::projection::{
    ApprovalDecision, FeedApplyOutcome, FeedReducer, FeedRow, MAX_SAFE_INTEGER, MediaItem,
    MediaItemKind, MessageAction, PlanItem, PlanItemState, RowBatchInput, RowBody, RowOp,
    RowOpInput, StatusTone, TextLane, TextLaneName, WorkStatus, is_http_url as core_is_http_url,
};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct FeedState {
    pub reducer: FeedReducer,
    pub revision: u64,
    pub rows: Vec<Map<String, Value>>,
}

impl FeedState {
    fn sync_from_reducer(&mut self) {
        self.revision = self.reducer.revision();
        self.rows = self
            .reducer
            .rows()
            .into_iter()
            .map(|row| {
                serde_json::from_str::<Value>(&row.to_json())
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .clone()
            })
            .collect();
    }
}

pub fn is_http_url(value: &str) -> bool {
    core_is_http_url(value)
}

fn is_count(value: &Value) -> Option<u64> {
    value.as_u64().filter(|&n| n <= MAX_SAFE_INTEGER)
}

fn parse_lane_name(value: &Value) -> Option<TextLaneName> {
    match value.as_str()? {
        "text" => Some(TextLaneName::Text),
        "output" => Some(TextLaneName::Output),
        _ => None,
    }
}

fn parse_lane(value: &Value) -> Option<TextLane> {
    let obj = value.as_object()?;
    let base = is_count(obj.get("base")?)?;
    let text = obj.get("value")?.as_str()?.to_owned();
    Some(TextLane { base, value: text })
}

fn parse_status(value: &Value) -> Option<WorkStatus> {
    match value.as_str()? {
        "running" => Some(WorkStatus::Running),
        "waiting" => Some(WorkStatus::Waiting),
        "done" => Some(WorkStatus::Done),
        "failed" => Some(WorkStatus::Failed),
        _ => None,
    }
}

fn parse_tone(value: &Value) -> Option<StatusTone> {
    match value.as_str()? {
        "info" => Some(StatusTone::Info),
        "warning" => Some(StatusTone::Warning),
        "danger" => Some(StatusTone::Danger),
        _ => None,
    }
}

fn opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => v.as_str().map(|s| Some(s.to_owned())).ok_or(()),
    }
}

fn opt_bool(obj: &Map<String, Value>, key: &str) -> Result<Option<bool>, ()> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(()),
    }
}

fn opt_actions(obj: &Map<String, Value>) -> Result<Option<Vec<MessageAction>>, ()> {
    let Some(raw) = obj.get("actions") else {
        return Ok(None);
    };
    let arr = raw.as_array().ok_or(())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let o = item.as_object().ok_or(())?;
        let id = o.get("id").and_then(Value::as_str).ok_or(())?.to_owned();
        let label = o.get("label").and_then(Value::as_str).ok_or(())?.to_owned();
        let symbol = match o.get("symbol") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?.to_owned()),
        };
        out.push(MessageAction { id, label, symbol });
    }
    Ok(Some(out))
}

fn parse_strings(value: &Value) -> Option<Vec<String>> {
    let arr = value.as_array()?;
    arr.iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
}

pub fn decode_row(value: &Value) -> Option<FeedRow> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?.to_owned();
    let kind = obj.get("kind")?.as_str()?;
    let text = match obj.get("text") {
        None => None,
        Some(v) => Some(parse_lane(v)?),
    };
    let output = match obj.get("output") {
        None => None,
        Some(v) => Some(parse_lane(v)?),
    };
    let body = match kind {
        "user" => RowBody::User {
            pending: opt_bool(obj, "pending").ok()?,
            timestamp: opt_str(obj, "timestamp").ok()?,
            meta: opt_str(obj, "meta").ok()?,
            actions: opt_actions(obj).ok()?,
        },
        "assistant" => RowBody::Assistant {
            streaming: opt_bool(obj, "streaming").ok()?,
            model: opt_str(obj, "model").ok()?,
            meta: opt_str(obj, "meta").ok()?,
            actions: opt_actions(obj).ok()?,
        },
        "reasoning" => RowBody::Reasoning {
            collapsed: opt_bool(obj, "collapsed").ok()?,
            label: opt_str(obj, "label").ok()?,
        },
        "tool" => RowBody::Tool {
            title: obj.get("title")?.as_str()?.to_owned(),
            status: parse_status(obj.get("status")?)?,
            summary: opt_str(obj, "summary").ok()?,
            collapsed: opt_bool(obj, "collapsed").ok()?,
            finished: opt_bool(obj, "finished").ok()?,
        },
        "diff" => RowBody::Diff {
            path: obj.get("path")?.as_str()?.to_owned(),
            additions: is_count(obj.get("additions")?)?,
            deletions: is_count(obj.get("deletions")?)?,
            turn_id: opt_str(obj, "turnId").ok()?,
        },
        "plan" => {
            let title = obj.get("title")?.as_str()?.to_owned();
            let raw_items = obj.get("items")?.as_array()?;
            let mut items = Vec::with_capacity(raw_items.len());
            for item in raw_items {
                let o = item.as_object()?;
                let text = o.get("text")?.as_str()?.to_owned();
                let state = match o.get("state")?.as_str()? {
                    "pending" => PlanItemState::Pending,
                    "active" => PlanItemState::Active,
                    "done" => PlanItemState::Done,
                    _ => return None,
                };
                items.push(PlanItem { text, state });
            }
            RowBody::Plan { title, items }
        }
        "approval" => {
            let request_id = obj.get("requestId")?.as_str()?.to_owned();
            let title = obj.get("title")?.as_str()?.to_owned();
            let raw_decisions = obj.get("decisions")?.as_array()?;
            let mut decisions = Vec::with_capacity(raw_decisions.len());
            for d in raw_decisions {
                let parsed = match d.as_str()? {
                    "accept" => ApprovalDecision::Accept,
                    "acceptForSession" => ApprovalDecision::AcceptForSession,
                    "decline" => ApprovalDecision::Decline,
                    "cancel" => ApprovalDecision::Cancel,
                    _ => return None,
                };
                decisions.push(parsed);
            }
            let labels = parse_strings(obj.get("labels")?)?;
            RowBody::Approval {
                request_id,
                title,
                detail: opt_str(obj, "detail").ok()?,
                command: opt_str(obj, "command").ok()?,
                decisions,
                labels,
                resolved: opt_bool(obj, "resolved").ok()?,
            }
        }
        "subagent" => RowBody::Subagent {
            thread_id: obj.get("threadId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            status: parse_status(obj.get("status")?)?,
            detail: opt_str(obj, "detail").ok()?,
            can_steer: opt_bool(obj, "canSteer").ok()?,
            steer_label: opt_str(obj, "steerLabel").ok()?,
        },
        "artifact" => RowBody::Artifact {
            artifact_id: obj.get("artifactId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            subtitle: opt_str(obj, "subtitle").ok()?,
            template_id: opt_str(obj, "templateId").ok()?,
            template_label: opt_str(obj, "templateLabel").ok()?,
        },
        "media" => {
            let raw_items = obj.get("items")?.as_array()?;
            let mut items = Vec::with_capacity(raw_items.len());
            for item in raw_items {
                let o = item.as_object()?;
                let id = o.get("id")?.as_str()?.to_owned();
                let label = o.get("label")?.as_str()?.to_owned();
                let kind = match o.get("kind")?.as_str()? {
                    "image" => MediaItemKind::Image,
                    "video" => MediaItemKind::Video,
                    "file" => MediaItemKind::File,
                    _ => return None,
                };
                items.push(MediaItem { id, kind, label });
            }
            RowBody::Media { items }
        }
        "status" => RowBody::Status {
            tone: parse_tone(obj.get("tone")?)?,
        },
        "separator" => RowBody::Separator {
            label: obj.get("label")?.as_str()?.to_owned(),
        },
        "botActivity" => RowBody::BotActivity {
            thread_id: obj.get("threadId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            status: parse_status(obj.get("status")?)?,
            machine: opt_str(obj, "machine").ok()?,
            detail: opt_str(obj, "detail").ok()?,
        },
        "htmlRender" => RowBody::HtmlRender {
            uri: obj.get("uri")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            height: obj.get("height")?.as_f64()?,
            preload_script: opt_str(obj, "preloadScript").ok()?,
            theme_script: opt_str(obj, "themeScript").ok()?,
            restore_label: opt_str(obj, "restoreLabel").ok()?,
        },
        "mcpApp" => RowBody::McpApp {
            title: obj.get("title")?.as_str()?.to_owned(),
            app_uri: obj.get("appUri")?.as_str()?.to_owned(),
            document: obj.get("document")?.as_str()?.to_owned(),
            frame_domains: parse_strings(obj.get("frameDomains")?)?,
            height: obj.get("height")?.as_f64()?,
            restore_label: opt_str(obj, "restoreLabel").ok()?,
        },
        _ => return None,
    };
    Some(FeedRow {
        id,
        body,
        text,
        output,
    })
}

/// Validates one JSON row through production `FeedRow::validate_for_ingress`.
pub fn validate_row(value: &Value) -> Option<Map<String, Value>> {
    let row = decode_row(value)?;
    row.validate_for_ingress().ok()?;
    Some(value.as_object()?.clone())
}

fn decode_op(op: &Value) -> RowOpInput {
    let Some(o) = op.as_object() else {
        return RowOpInput::Invalid;
    };
    let parsed = match o.get("op").and_then(Value::as_str) {
        Some("insert") => (|| {
            let after = o.get("afterId")?;
            let after_id = if after.is_null() {
                None
            } else {
                Some(after.as_str()?.to_owned())
            };
            let rows = o
                .get("rows")?
                .as_array()?
                .iter()
                .map(decode_row)
                .collect::<Option<Vec<_>>>()?;
            Some(RowOp::Insert { after_id, rows })
        })(),
        Some("appendText") => (|| {
            Some(RowOp::AppendText {
                id: o.get("id")?.as_str()?.to_owned(),
                lane: parse_lane_name(o.get("lane")?)?,
                offset: is_count(o.get("offset")?)?,
                text: o.get("text")?.as_str()?.to_owned(),
                base: is_count(o.get("base")?)?,
            })
        })(),
        Some("replaceText") => (|| {
            Some(RowOp::ReplaceText {
                id: o.get("id")?.as_str()?.to_owned(),
                lane: parse_lane_name(o.get("lane")?)?,
                base: is_count(o.get("base")?)?,
                text: o.get("text")?.as_str()?.to_owned(),
            })
        })(),
        Some("updateItem") => {
            decode_row(o.get("row").unwrap_or(&Value::Null)).map(|row| RowOp::UpdateItem { row })
        }
        Some("remove") => o
            .get("ids")
            .and_then(parse_strings)
            .map(|ids| RowOp::Remove { ids }),
        Some("resetWindow") => o
            .get("rows")
            .and_then(Value::as_array)
            .and_then(|arr| arr.iter().map(decode_row).collect::<Option<Vec<_>>>())
            .map(|rows| RowOp::ResetWindow { rows }),
        _ => None,
    };
    parsed.map_or(RowOpInput::Invalid, RowOpInput::Valid)
}

pub fn decode_batch_input(batch: &Value) -> RowBatchInput {
    let invalid_header = RowBatchInput {
        header_valid: false,
        from_revision: 0,
        revision: 0,
        ops: Vec::new(),
        has_more: false,
    };
    let Some(obj) = batch.as_object() else {
        return invalid_header;
    };
    let (Some(from_revision), Some(revision), Some(raw_ops)) = (
        obj.get("fromRevision").and_then(is_count),
        obj.get("revision").and_then(is_count),
        obj.get("ops").and_then(Value::as_array),
    ) else {
        return invalid_header;
    };
    let ops = raw_ops.iter().map(decode_op).collect();
    RowBatchInput {
        header_valid: true,
        from_revision,
        revision,
        ops,
        has_more: obj.get("hasMore").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// Applies one JSON batch via production `FeedReducer`.
pub fn apply_row_batch(state: &FeedState, batch: &Value) -> (FeedState, Value) {
    let mut next = state.clone();
    let input = decode_batch_input(batch);
    match next.reducer.apply_batch_input(input) {
        FeedApplyOutcome::Rejected {
            revision,
            reason,
            op_index,
        } => (
            state.clone(),
            json!({
                "accepted": false,
                "revision": revision,
                "reason": reason.as_wire(),
                "opIndex": op_index,
            }),
        ),
        FeedApplyOutcome::Applied { batch: applied } => {
            next.sync_from_reducer();
            let diff = json!({
                "reset": applied.diff.reset,
                "inserted": applied.diff.inserted,
                "removed": applied.diff.removed,
                "reloaded": applied.diff.reloaded,
                "updated": applied.diff.updated,
                "text": applied.diff.text,
            });
            (
                next,
                json!({
                    "accepted": true,
                    "revision": applied.revision,
                    "diff": diff,
                }),
            )
        }
    }
}

/// `summarizeRows`: id, kind and held lanes as `[base, value]`.
pub fn summarize_rows(state: &FeedState) -> Vec<Value> {
    state
        .reducer
        .rows()
        .into_iter()
        .map(|row| {
            let mut out = Map::new();
            out.insert("id".into(), Value::String(row.id.clone()));
            out.insert("kind".into(), Value::String(row.kind().as_wire().into()));
            if let Some(l) = row.text {
                out.insert("text".into(), json!([l.base, l.value]));
            }
            if let Some(l) = row.output {
                out.insert("output".into(), json!([l.base, l.value]));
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
