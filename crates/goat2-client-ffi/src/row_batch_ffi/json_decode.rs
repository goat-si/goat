//! Legacy JSON compatibility decoder (for OTA pre-refactor JS bundles & tests).

use crate::error::ClientCoreError;
use goat2_client_core::projection::{
    ApprovalDecision, FeedRow, MAX_SAFE_INTEGER, MediaItem, MediaItemKind, MessageAction, PlanItem,
    PlanItemState, RowBatchInput, RowBody, RowOp, RowOpInput, StatusTone, TextLane, TextLaneName,
    WorkStatus,
};
use serde_json::{Map, Value};

use super::bounds::check_batch_input_bounds;
use super::{MAX_ROW_BATCH_BYTES, MAX_ROW_BATCH_OPS};

fn json_safe_count(value: &Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return (n <= MAX_SAFE_INTEGER).then_some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f.fract() == 0.0 && f >= 0.0 && f <= MAX_SAFE_INTEGER as f64 {
        Some(f as u64)
    } else {
        None
    }
}

fn json_lane_name(value: &Value) -> Option<TextLaneName> {
    match value.as_str()? {
        "text" => Some(TextLaneName::Text),
        "output" => Some(TextLaneName::Output),
        _ => None,
    }
}

fn json_lane(value: &Value) -> Option<TextLane> {
    let obj = value.as_object()?;
    Some(TextLane {
        base: json_safe_count(obj.get("base")?)?,
        value: obj.get("value")?.as_str()?.to_owned(),
    })
}

fn json_status(value: &Value) -> Option<WorkStatus> {
    match value.as_str()? {
        "running" => Some(WorkStatus::Running),
        "waiting" => Some(WorkStatus::Waiting),
        "done" => Some(WorkStatus::Done),
        "failed" => Some(WorkStatus::Failed),
        _ => None,
    }
}

fn json_tone(value: &Value) -> Option<StatusTone> {
    match value.as_str()? {
        "info" => Some(StatusTone::Info),
        "warning" => Some(StatusTone::Warning),
        "danger" => Some(StatusTone::Danger),
        _ => None,
    }
}

fn json_opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => v.as_str().map(|s| Some(s.to_owned())).ok_or(()),
    }
}

fn json_opt_bool(obj: &Map<String, Value>, key: &str) -> Result<Option<bool>, ()> {
    match obj.get(key) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(()),
    }
}

fn json_opt_actions(obj: &Map<String, Value>) -> Result<Option<Vec<MessageAction>>, ()> {
    let Some(raw) = obj.get("actions") else {
        return Ok(None);
    };
    let arr = raw.as_array().ok_or(())?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let o = item.as_object().ok_or(())?;
        let id = o.get("id").and_then(Value::as_str).ok_or(())?.to_owned();
        let label = o.get("label").and_then(Value::as_str).ok_or(())?.to_owned();
        let symbol = json_opt_str(o, "symbol")?;
        out.push(MessageAction { id, label, symbol });
    }
    Ok(Some(out))
}

fn json_strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

fn json_decode_row(value: &Value) -> Option<FeedRow> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?.to_owned();
    let kind = obj.get("kind")?.as_str()?;
    let text = match obj.get("text") {
        None => None,
        Some(v) => Some(json_lane(v)?),
    };
    let output = match obj.get("output") {
        None => None,
        Some(v) => Some(json_lane(v)?),
    };
    let body = match kind {
        "user" => RowBody::User {
            pending: json_opt_bool(obj, "pending").ok()?,
            timestamp: json_opt_str(obj, "timestamp").ok()?,
            meta: json_opt_str(obj, "meta").ok()?,
            actions: json_opt_actions(obj).ok()?,
        },
        "assistant" => RowBody::Assistant {
            streaming: json_opt_bool(obj, "streaming").ok()?,
            model: json_opt_str(obj, "model").ok()?,
            meta: json_opt_str(obj, "meta").ok()?,
            actions: json_opt_actions(obj).ok()?,
        },
        "reasoning" => RowBody::Reasoning {
            collapsed: json_opt_bool(obj, "collapsed").ok()?,
            label: json_opt_str(obj, "label").ok()?,
        },
        "tool" => RowBody::Tool {
            title: obj.get("title")?.as_str()?.to_owned(),
            status: json_status(obj.get("status")?)?,
            summary: json_opt_str(obj, "summary").ok()?,
            collapsed: json_opt_bool(obj, "collapsed").ok()?,
            finished: json_opt_bool(obj, "finished").ok()?,
        },
        "diff" => RowBody::Diff {
            path: obj.get("path")?.as_str()?.to_owned(),
            additions: json_safe_count(obj.get("additions")?)?,
            deletions: json_safe_count(obj.get("deletions")?)?,
            turn_id: json_opt_str(obj, "turnId").ok()?,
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
            let labels = json_strings(obj.get("labels")?)?;
            RowBody::Approval {
                request_id,
                title,
                detail: json_opt_str(obj, "detail").ok()?,
                command: json_opt_str(obj, "command").ok()?,
                decisions,
                labels,
                resolved: json_opt_bool(obj, "resolved").ok()?,
            }
        }
        "subagent" => RowBody::Subagent {
            thread_id: obj.get("threadId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            status: json_status(obj.get("status")?)?,
            detail: json_opt_str(obj, "detail").ok()?,
            can_steer: json_opt_bool(obj, "canSteer").ok()?,
            steer_label: json_opt_str(obj, "steerLabel").ok()?,
        },
        "artifact" => RowBody::Artifact {
            artifact_id: obj.get("artifactId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            subtitle: json_opt_str(obj, "subtitle").ok()?,
            template_id: json_opt_str(obj, "templateId").ok()?,
            template_label: json_opt_str(obj, "templateLabel").ok()?,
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
            tone: json_tone(obj.get("tone")?)?,
        },
        "separator" => RowBody::Separator {
            label: obj.get("label")?.as_str()?.to_owned(),
        },
        "botActivity" => RowBody::BotActivity {
            thread_id: obj.get("threadId")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            status: json_status(obj.get("status")?)?,
            machine: json_opt_str(obj, "machine").ok()?,
            detail: json_opt_str(obj, "detail").ok()?,
        },
        "htmlRender" => RowBody::HtmlRender {
            uri: obj.get("uri")?.as_str()?.to_owned(),
            title: obj.get("title")?.as_str()?.to_owned(),
            height: obj.get("height")?.as_f64()?,
            preload_script: json_opt_str(obj, "preloadScript").ok()?,
            theme_script: json_opt_str(obj, "themeScript").ok()?,
            restore_label: json_opt_str(obj, "restoreLabel").ok()?,
        },
        "mcpApp" => RowBody::McpApp {
            title: obj.get("title")?.as_str()?.to_owned(),
            app_uri: obj.get("appUri")?.as_str()?.to_owned(),
            document: obj.get("document")?.as_str()?.to_owned(),
            frame_domains: json_strings(obj.get("frameDomains")?)?,
            height: obj.get("height")?.as_f64()?,
            restore_label: json_opt_str(obj, "restoreLabel").ok()?,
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

fn json_decode_op(op: &Value) -> RowOpInput {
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
                .map(json_decode_row)
                .collect::<Option<Vec<_>>>()?;
            Some(RowOp::Insert { after_id, rows })
        })(),
        Some("appendText") => (|| {
            Some(RowOp::AppendText {
                id: o.get("id")?.as_str()?.to_owned(),
                lane: json_lane_name(o.get("lane")?)?,
                offset: json_safe_count(o.get("offset")?)?,
                text: o.get("text")?.as_str()?.to_owned(),
                base: json_safe_count(o.get("base")?)?,
            })
        })(),
        Some("replaceText") => (|| {
            Some(RowOp::ReplaceText {
                id: o.get("id")?.as_str()?.to_owned(),
                lane: json_lane_name(o.get("lane")?)?,
                base: json_safe_count(o.get("base")?)?,
                text: o.get("text")?.as_str()?.to_owned(),
            })
        })(),
        Some("updateItem") => (|| {
            Some(RowOp::UpdateItem {
                row: json_decode_row(o.get("row")?)?,
            })
        })(),
        Some("remove") => (|| {
            Some(RowOp::Remove {
                ids: json_strings(o.get("ids")?)?,
            })
        })(),
        Some("resetWindow") => (|| {
            let rows = o
                .get("rows")?
                .as_array()?
                .iter()
                .map(json_decode_row)
                .collect::<Option<Vec<_>>>()?;
            Some(RowOp::ResetWindow { rows })
        })(),
        _ => None,
    };
    match parsed {
        Some(op) => RowOpInput::Valid(op),
        None => RowOpInput::Invalid,
    }
}

pub(super) fn json_decode_batch_input(raw_json: &str) -> Result<RowBatchInput, ClientCoreError> {
    if raw_json.len() > MAX_ROW_BATCH_BYTES {
        return Err(ClientCoreError::BatchTooLarge {
            frames: raw_json.len() as u64,
            max: MAX_ROW_BATCH_BYTES as u64,
        });
    }
    let Ok(value) = serde_json::from_str::<Value>(raw_json) else {
        return Ok(RowBatchInput {
            header_valid: false,
            from_revision: 0,
            revision: 0,
            ops: Vec::new(),
            has_more: false,
        });
    };
    let Some(obj) = value.as_object() else {
        return Ok(RowBatchInput {
            header_valid: false,
            from_revision: 0,
            revision: 0,
            ops: Vec::new(),
            has_more: false,
        });
    };
    let from = obj.get("fromRevision").and_then(json_safe_count);
    let rev = obj.get("revision").and_then(json_safe_count);
    let ops_arr = obj.get("ops").and_then(Value::as_array);
    let has_more = obj.get("hasMore").and_then(Value::as_bool).unwrap_or(false);
    let (Some(from_revision), Some(revision), Some(ops_arr)) = (from, rev, ops_arr) else {
        return Ok(RowBatchInput {
            header_valid: false,
            from_revision: 0,
            revision: 0,
            ops: Vec::new(),
            has_more: false,
        });
    };
    if ops_arr.len() > MAX_ROW_BATCH_OPS {
        return Err(ClientCoreError::BatchTooLarge {
            frames: ops_arr.len() as u64,
            max: MAX_ROW_BATCH_OPS as u64,
        });
    }
    let ops = ops_arr.iter().map(json_decode_op).collect();
    let input = RowBatchInput {
        header_valid: true,
        from_revision,
        revision,
        ops,
        has_more,
    };
    check_batch_input_bounds(&input)?;
    Ok(input)
}
