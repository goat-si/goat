//! Stateless `LogLine` classifier (`user.notified`, `input.accepted`, `item.completed`,
//! `request.opened`, `request.resolved`, run/child lifecycle).

use super::FeedProjectionError;
use super::requests::{
    ProjectedRequestOpened, ProjectedRequestResolved, project_request_opened,
    project_request_resolved,
};
use super::turn_items::{
    InheritedInputRole, ProjectedAutoReviewDecision, ProjectedMessageRole, ProjectedTurnItem,
    is_placeholder_reply, mirror_dedup_key, parse_auto_review_decision, project_turn_item,
    resolve_input_attribution,
};
use crate::indexes::js_trim;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Watchdog stall metadata on `user.notified` (`P0-06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedWorkStall {
    pub thread_id: String,
    pub run_id: String,
    pub last_activity_at: String,
    /// Canonical dedup key: `stall:<threadId>:<runId>:<lastActivityAt>`.
    pub dedup_key: String,
    /// Available stall recovery RPC actions (`work_stall_stop`, `work_stall_wait`).
    pub actions: Vec<String>,
}

/// Top-level classification of one `LogLine` (`classify_log_line`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "eventKind", rename_all = "snake_case")]
pub enum ProjectedLogEvent {
    UserNotified {
        run_id: Option<String>,
        notify_kind: String,
        role: ProjectedMessageRole,
        text: String,
        source: Option<String>,
        suppressed_placeholder: bool,
        mirror_dedup_key: Option<String>,
        stall: Option<ProjectedWorkStall>,
    },
    InputAccepted {
        input_id: String,
        role: ProjectedMessageRole,
        is_human: bool,
        channel_source: String,
        mode: String,
        text: String,
        starts_run: bool,
        context_record_mention_ids: Vec<String>,
    },
    ItemCompleted {
        item_id: String,
        run_id: Option<String>,
        ordinal: u32,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_review: Option<ProjectedAutoReviewDecision>,
        item: ProjectedTurnItem,
    },
    RequestOpened {
        request: ProjectedRequestOpened,
    },
    RequestResolved {
        resolution: ProjectedRequestResolved,
    },
    RunLifecycle {
        event_type: String,
        run_id: Option<String>,
        outcome: Option<String>,
        stopped_by: Option<String>,
        reason: Option<String>,
    },
    ChildLifecycle {
        event_type: String,
        child_thread_id: Option<String>,
        status: Option<String>,
        summary: Option<String>,
    },
    Other {
        raw_type: String,
    },
}

/// Complete stateless projection for one `LogLine`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedLogLine {
    pub seq: Option<u64>,
    pub at: Option<String>,
    pub raw_type: String,
    /// `true` ONLY when this line represents an authentic human turn that should clear/reset
    /// assistant streaming bubbles (`P0-06`, `P0-07`).
    pub clears_assistant_streaming: bool,
    pub event: ProjectedLogEvent,
}

fn parse_inherited_roles_map(
    inherited_input_roles_json: Option<&str>,
) -> Result<BTreeMap<String, InheritedInputRole>, FeedProjectionError> {
    let Some(raw) = inherited_input_roles_json
        .map(js_trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(BTreeMap::new());
    };
    let val: Value =
        serde_json::from_str(raw).map_err(|e| FeedProjectionError::InvalidJson(e.to_string()))?;
    let obj = val.as_object().ok_or_else(|| {
        FeedProjectionError::InvalidJson("inherited_input_roles_json must be a JSON object".into())
    })?;
    let mut out = BTreeMap::new();
    for (key, entry) in obj {
        if let Some(kind_str) = entry.as_str() {
            out.insert(
                key.clone(),
                InheritedInputRole {
                    from_kind: kind_str.to_owned(),
                    created_by: None,
                    creation_source: None,
                    sender_thread_id: None,
                },
            );
        } else if let Some(eo) = entry.as_object() {
            let from_kind = eo
                .get("fromKind")
                .and_then(Value::as_str)
                .or_else(|| {
                    eo.get("from")
                        .and_then(Value::as_object)
                        .and_then(|f| f.get("kind"))
                        .and_then(Value::as_str)
                })
                .or_else(|| eo.get("kind").and_then(Value::as_str))
                .unwrap_or_default()
                .to_owned();
            out.insert(
                key.clone(),
                InheritedInputRole {
                    from_kind,
                    created_by: eo
                        .get("createdBy")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    creation_source: eo
                        .get("creationSource")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    sender_thread_id: eo
                        .get("senderThreadId")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                },
            );
        }
    }
    Ok(out)
}

/// Extract `(inputId, InheritedInputRole)` from an `input.accepted` log line so clients can
/// build the `inherited_input_roles` map for subsequent `item.completed(user_message)` echoes.
pub fn extract_inherited_input_role(line_json: &str) -> Option<(String, InheritedInputRole)> {
    let val: Value = serde_json::from_str(line_json).ok()?;
    let obj = val.as_object()?;
    if obj.get("type").and_then(Value::as_str)? != "input.accepted" {
        return None;
    }
    let input_id = obj.get("inputId").and_then(Value::as_str)?.to_owned();
    let from_kind = obj
        .get("from")
        .and_then(Value::as_object)
        .and_then(|f| f.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Some((
        input_id,
        InheritedInputRole {
            from_kind,
            created_by: obj
                .get("createdBy")
                .and_then(Value::as_str)
                .map(str::to_owned),
            creation_source: obj
                .get("creationSource")
                .and_then(Value::as_str)
                .map(str::to_owned),
            sender_thread_id: obj
                .get("senderThreadId")
                .and_then(Value::as_str)
                .map(str::to_owned),
        },
    ))
}

/// Stateless classifier for one `LogLine` JSON string.
pub fn classify_log_line(
    line_json: &str,
    inherited_input_roles_json: Option<&str>,
) -> Result<ProjectedLogLine, FeedProjectionError> {
    let val: Value = serde_json::from_str(line_json)
        .map_err(|e| FeedProjectionError::InvalidJson(e.to_string()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| FeedProjectionError::InvalidJson("expected JSON object".into()))?;
    let inherited_roles = parse_inherited_roles_map(inherited_input_roles_json)?;

    let seq = obj.get("seq").and_then(Value::as_u64);
    let at = obj.get("at").and_then(Value::as_str).map(str::to_owned);
    let raw_type = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("type"))?
        .to_owned();

    let (event, clears_assistant_streaming) = match raw_type.as_str() {
        "user.notified" => {
            let run_id = obj.get("runId").and_then(Value::as_str).map(str::to_owned);
            let notify_kind = obj
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("notice")
                .to_owned();
            let text = obj
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let source = obj.get("source").and_then(Value::as_str).map(str::to_owned);
            let stall = obj.get("stall").and_then(Value::as_object).and_then(|st| {
                let thread_id = st.get("threadId")?.as_str()?.to_owned();
                let stall_run_id = st.get("runId")?.as_str()?.to_owned();
                let last_activity_at = st.get("lastActivityAt")?.as_str()?.to_owned();
                let dedup_key = format!("stall:{thread_id}:{stall_run_id}:{last_activity_at}");
                Some(ProjectedWorkStall {
                    thread_id,
                    run_id: stall_run_id,
                    last_activity_at,
                    dedup_key,
                    actions: vec!["work_stall_stop".into(), "work_stall_wait".into()],
                })
            });

            let (role, suppressed_placeholder, dedup) =
                if stall.is_some() || notify_kind == "notice" {
                    (ProjectedMessageRole::System, false, None)
                } else if matches!(notify_kind.as_str(), "ack" | "result") {
                    (
                        ProjectedMessageRole::Assistant,
                        is_placeholder_reply(&text),
                        mirror_dedup_key(run_id.as_deref(), &text),
                    )
                } else {
                    (ProjectedMessageRole::System, false, None)
                };

            (
                ProjectedLogEvent::UserNotified {
                    run_id,
                    notify_kind,
                    role,
                    text,
                    source,
                    suppressed_placeholder,
                    mirror_dedup_key: dedup,
                    stall,
                },
                false,
            )
        }
        "input.accepted" => {
            let input_id = obj
                .get("inputId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let from_kind = obj
                .get("from")
                .and_then(Value::as_object)
                .and_then(|f| f.get("kind"))
                .and_then(Value::as_str)
                .unwrap_or("system")
                .to_owned();
            let (role, is_human) = resolve_input_attribution(
                Some(from_kind.as_str()),
                obj.get("createdBy").and_then(Value::as_str),
                obj.get("creationSource").and_then(Value::as_str),
                obj.get("senderThreadId").and_then(Value::as_str),
            );
            let context_record_mention_ids = obj
                .get("contextRecords")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|rec| rec.get("mentionId").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();

            (
                ProjectedLogEvent::InputAccepted {
                    input_id,
                    role,
                    is_human,
                    channel_source: from_kind,
                    mode: obj
                        .get("mode")
                        .and_then(Value::as_str)
                        .unwrap_or("followup")
                        .to_owned(),
                    text: obj
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    starts_run: obj
                        .get("startsRun")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    context_record_mention_ids,
                },
                is_human,
            )
        }
        "item.completed" => {
            let item_obj = obj
                .get("item")
                .and_then(Value::as_object)
                .ok_or(FeedProjectionError::MissingField("item"))?;
            let item_id = item_obj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let run_id = obj
                .get("runId")
                .or_else(|| item_obj.get("runId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let ordinal = item_obj
                .get("ordinal")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0);
            let status = item_obj
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed")
                .to_owned();
            let auto_review = parse_auto_review_decision(item_obj);
            let item = project_turn_item(item_obj, run_id.as_deref(), &inherited_roles)?;
            let clears_streaming =
                matches!(item, ProjectedTurnItem::UserMessage { is_human: true, .. });
            (
                ProjectedLogEvent::ItemCompleted {
                    item_id,
                    run_id,
                    ordinal,
                    status,
                    auto_review,
                    item,
                },
                clears_streaming,
            )
        }
        "request.opened" => (
            ProjectedLogEvent::RequestOpened {
                request: project_request_opened(obj)?,
            },
            false,
        ),
        "request.resolved" => (
            ProjectedLogEvent::RequestResolved {
                resolution: project_request_resolved(obj)?,
            },
            false,
        ),
        "run.started" | "run.finished" => (
            ProjectedLogEvent::RunLifecycle {
                event_type: raw_type.clone(),
                run_id: obj.get("runId").and_then(Value::as_str).map(str::to_owned),
                outcome: obj
                    .get("outcome")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                stopped_by: obj
                    .get("stoppedBy")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                reason: obj.get("reason").and_then(Value::as_str).map(str::to_owned),
            },
            false,
        ),
        "child.started" | "child.reported" => (
            ProjectedLogEvent::ChildLifecycle {
                event_type: raw_type.clone(),
                child_thread_id: obj
                    .get("childThreadId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                status: obj.get("status").and_then(Value::as_str).map(str::to_owned),
                summary: obj
                    .get("summary")
                    .or_else(|| obj.get("task"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            },
            false,
        ),
        _ => (
            ProjectedLogEvent::Other {
                raw_type: raw_type.clone(),
            },
            false,
        ),
    };

    Ok(ProjectedLogLine {
        seq,
        at,
        raw_type,
        clears_assistant_streaming,
        event,
    })
}
