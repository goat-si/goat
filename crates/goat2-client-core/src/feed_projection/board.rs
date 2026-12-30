//! Stateless Board (`BoardReadResult`, `BoardUpdate`) projector (`P0-12`).
//!
//! Accurately decodes `BoardPrincipal` (`person` / `system` / `member.memberId`),
//! `resolvedReceipts`, `active` / `muted`, `Plan` / `Channels` / `Resync`, and `machine`.

use super::{FeedProjectionError, json_string_array, parse_json_object};
use crate::routing::WireMachineRef;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// Decoded `BoardPrincipal` (`crates/goat2-contracts/src/board.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectedBoardPrincipal {
    Person,
    System,
    Member { member_id: String },
    Unknown { raw_kind: String },
}

/// Decoded `BoardDeliveryReceipt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardReceipt {
    pub event_id: String,
    pub member_id: String,
    pub state: String,
    pub at: Option<String>,
}

/// Decoded `BoardEvent` with resolved state derived from `resolvedReceipts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardEvent {
    pub board_id: String,
    pub epoch: String,
    pub seq: u64,
    pub event_id: String,
    pub author: ProjectedBoardPrincipal,
    pub kind: String,
    pub text: String,
    pub to: Vec<String>,
    pub broadcast: bool,
    pub reply_to: Option<String>,
    pub root_event_id: String,
    pub hop: u32,
    pub urgent: bool,
    pub channel: Option<String>,
    pub outcome_id: Option<String>,
    pub created_at: String,
    pub system_change_type: Option<String>,
    /// Set when the text is data from outside (its source, empty when the host names none). `None` for trusted text.
    pub untrusted_source: Option<String>,
    pub is_resolved: bool,
}

/// Decoded `BoardMembership` (`active` + `muted`, NEVER nonexistent `leftAt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardMember {
    pub member_id: String,
    pub thread_key: String,
    pub origin: String,
    pub membership_generation: u64,
    pub joined_at_seq: u64,
    pub active: bool,
    pub muted: bool,
    pub last_read_seq: u64,
    pub trust_partition: String,
    pub alias: Option<String>,
    pub host_name: Option<String>,
    pub status: Option<String>,
    pub channels: Vec<String>,
}

/// Decoded `BoardChannel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardChannel {
    pub name: String,
    pub topic: Option<String>,
    pub archived: bool,
    pub subscribers: Vec<String>,
    pub created_at: Option<String>,
}

/// Decoded `BoardOutcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardOutcome {
    pub id: String,
    pub text: String,
    pub channel: Option<String>,
    pub members: Vec<String>,
}

/// Decoded `BoardPlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardPlan {
    pub board_id: String,
    pub revision: u64,
    pub goal_title: Option<String>,
    pub goal_line: Option<String>,
    pub outcomes: Vec<ProjectedBoardOutcome>,
}

/// Decoded `BoardReadResult` (`P0-12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardReadResult {
    pub board_id: String,
    pub epoch: String,
    pub high_water: u64,
    pub retained_from_seq: u64,
    pub next_after_seq: u64,
    pub more: bool,
    pub unavailable_seqs: Vec<u64>,
    pub events: Vec<ProjectedBoardEvent>,
    pub resolved_receipts: Vec<ProjectedBoardReceipt>,
    pub members: Vec<ProjectedBoardMember>,
}

/// Decoded `BoardUpdate` payload variants (`crates/goat2-contracts/src/board_ws.rs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "updateType", rename_all = "snake_case")]
pub enum ProjectedBoardUpdateKind {
    Event {
        event: ProjectedBoardEvent,
    },
    Member {
        membership: ProjectedBoardMember,
    },
    Receipt {
        board_id: String,
        receipt: ProjectedBoardReceipt,
    },
    Plan {
        plan: ProjectedBoardPlan,
    },
    Channels {
        board_id: String,
        revision: u64,
        channels: Vec<ProjectedBoardChannel>,
    },
    Summary {
        board_id: String,
        owner_thread_id: Option<String>,
        epoch: Option<String>,
        high_water: Option<u64>,
        active_member_count: Option<u32>,
        read_only: Option<bool>,
        tombstoned: Option<bool>,
    },
    Resync {
        board_id: String,
        code: String,
        message: Option<String>,
        retained_from_seq: Option<u64>,
        current_epoch: Option<String>,
        requires_full_reload: bool,
    },
    Unknown {
        raw_type: String,
    },
}

/// Top-level projected `board_update` frame (preserves `boardId`, `machine`, and optional `subId`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedBoardUpdate {
    pub board_id: Option<String>,
    pub machine: Option<WireMachineRef>,
    pub sub_id: Option<String>,
    pub update: ProjectedBoardUpdateKind,
}

pub(crate) fn parse_machine_ref(val: Option<&Value>) -> Option<WireMachineRef> {
    let obj = val?.as_object()?;
    let node_id = obj.get("nodeId")?.as_str()?.to_owned();
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(&node_id)
        .to_owned();
    Some(WireMachineRef { node_id, name })
}

fn parse_board_principal(val: Option<&Value>) -> ProjectedBoardPrincipal {
    let Some(obj) = val.and_then(Value::as_object) else {
        return ProjectedBoardPrincipal::Unknown {
            raw_kind: "missing".into(),
        };
    };
    match obj.get("kind").and_then(Value::as_str) {
        Some("person") => ProjectedBoardPrincipal::Person,
        Some("system") => ProjectedBoardPrincipal::System,
        Some("member") => ProjectedBoardPrincipal::Member {
            member_id: obj
                .get("memberId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        Some(other) => ProjectedBoardPrincipal::Unknown {
            raw_kind: other.to_owned(),
        },
        None => ProjectedBoardPrincipal::Unknown {
            raw_kind: "missing".into(),
        },
    }
}

fn parse_board_receipt(val: &Value) -> Option<ProjectedBoardReceipt> {
    let obj = val.as_object()?;
    Some(ProjectedBoardReceipt {
        event_id: obj.get("eventId")?.as_str()?.to_owned(),
        member_id: obj
            .get("memberId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        state: obj
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        at: obj
            .get("at")
            .or_else(|| obj.get("updatedAt"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn str_array(obj: &serde_json::Map<String, Value>, key: &str) -> Vec<String> {
    json_string_array(obj, key)
}

/// Every provenance except `trusted` marks outside data, so a kind this build does not know is never shown as trusted.
fn untrusted_source(event: &serde_json::Map<String, Value>) -> Option<String> {
    let provenance = event.get("provenance")?.as_object()?;
    if provenance.get("kind").and_then(Value::as_str) == Some("trusted") {
        return None;
    }
    Some(
        provenance
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    )
}

fn parse_board_event(
    val: &Value,
    resolved_event_ids: &BTreeSet<String>,
) -> Option<ProjectedBoardEvent> {
    let obj = val.as_object()?;
    let event_id = obj.get("eventId")?.as_str()?.to_owned();
    let is_resolved = resolved_event_ids.contains(&event_id);
    Some(ProjectedBoardEvent {
        board_id: obj
            .get("boardId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        epoch: obj
            .get("epoch")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        seq: obj.get("seq").and_then(Value::as_u64).unwrap_or(0),
        event_id,
        author: parse_board_principal(obj.get("author")),
        kind: obj
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned(),
        text: obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        to: str_array(obj, "to"),
        broadcast: obj
            .get("broadcast")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        reply_to: obj
            .get("replyTo")
            .and_then(Value::as_str)
            .map(str::to_owned),
        root_event_id: obj
            .get("rootEventId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        hop: obj
            .get("hop")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0),
        urgent: obj.get("urgent").and_then(Value::as_bool).unwrap_or(false),
        channel: obj
            .get("channel")
            .and_then(Value::as_str)
            .map(str::to_owned),
        outcome_id: obj
            .get("outcomeId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        created_at: obj
            .get("createdAt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        system_change_type: obj
            .get("system")
            .and_then(Value::as_object)
            .and_then(|s| s.get("type"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        untrusted_source: untrusted_source(obj),
        is_resolved,
    })
}

fn parse_board_member(val: &Value) -> Option<ProjectedBoardMember> {
    let obj = val.as_object()?;
    Some(ProjectedBoardMember {
        member_id: obj.get("memberId")?.as_str()?.to_owned(),
        thread_key: obj
            .get("threadKey")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        origin: obj
            .get("origin")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        membership_generation: obj
            .get("membershipGeneration")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        joined_at_seq: obj.get("joinedAtSeq").and_then(Value::as_u64).unwrap_or(0),
        active: obj.get("active").and_then(Value::as_bool).unwrap_or(false),
        muted: obj.get("muted").and_then(Value::as_bool).unwrap_or(false),
        last_read_seq: obj.get("lastReadSeq").and_then(Value::as_u64).unwrap_or(0),
        trust_partition: obj
            .get("trustPartition")
            .and_then(Value::as_str)
            .unwrap_or("personal")
            .to_owned(),
        alias: obj.get("alias").and_then(Value::as_str).map(str::to_owned),
        host_name: obj
            .get("hostName")
            .and_then(Value::as_str)
            .map(str::to_owned),
        status: obj.get("status").and_then(Value::as_str).map(str::to_owned),
        channels: str_array(obj, "channels"),
    })
}

fn parse_board_plan(val: &Value) -> Option<ProjectedBoardPlan> {
    let obj = val.as_object()?;
    let goal = obj.get("goal").and_then(Value::as_object);
    let outcomes = obj
        .get("outcomes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let oo = o.as_object()?;
                    Some(ProjectedBoardOutcome {
                        id: oo.get("id")?.as_str()?.to_owned(),
                        text: oo
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        channel: oo.get("channel").and_then(Value::as_str).map(str::to_owned),
                        members: str_array(oo, "members"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(ProjectedBoardPlan {
        board_id: obj
            .get("boardId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        revision: obj.get("revision").and_then(Value::as_u64).unwrap_or(0),
        goal_title: goal
            .and_then(|g| g.get("title"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        goal_line: goal
            .and_then(|g| g.get("line"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        outcomes,
    })
}

/// Project a `BoardReadResult` JSON payload (`P0-12`).
pub fn project_board_read_result(
    json: &str,
) -> Result<ProjectedBoardReadResult, FeedProjectionError> {
    let obj = parse_json_object(json)?;

    let board_id = obj
        .get("boardId")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("boardId"))?
        .to_owned();
    let epoch = obj
        .get("epoch")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("epoch"))?
        .to_owned();

    let resolved_receipts: Vec<ProjectedBoardReceipt> = obj
        .get("resolvedReceipts")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_board_receipt).collect())
        .unwrap_or_default();
    let resolved_ids: BTreeSet<String> = resolved_receipts
        .iter()
        .filter(|r| r.state.is_empty() || r.state == "resolved")
        .map(|r| r.event_id.clone())
        .collect();

    let events = obj
        .get("events")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| parse_board_event(e, &resolved_ids))
                .collect()
        })
        .unwrap_or_default();
    let members = obj
        .get("members")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_board_member).collect())
        .unwrap_or_default();
    let unavailable_seqs = obj
        .get("unavailableSeqs")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_u64).collect())
        .unwrap_or_default();

    Ok(ProjectedBoardReadResult {
        board_id,
        epoch,
        high_water: obj.get("highWater").and_then(Value::as_u64).unwrap_or(0),
        retained_from_seq: obj
            .get("retainedFromSeq")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        next_after_seq: obj.get("nextAfterSeq").and_then(Value::as_u64).unwrap_or(0),
        more: obj.get("more").and_then(Value::as_bool).unwrap_or(false),
        unavailable_seqs,
        events,
        resolved_receipts,
        members,
    })
}

/// Project a `HostFrame::BoardUpdate` or inner `BoardUpdate` JSON payload (`P0-12`).
pub fn project_board_update(json: &str) -> Result<ProjectedBoardUpdate, FeedProjectionError> {
    let root = parse_json_object(json)?;

    let machine = parse_machine_ref(root.get("machine"));
    let sub_id = root.get("subId").and_then(Value::as_str).map(str::to_owned);
    let top_board_id = root
        .get("boardId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let update_obj = if root.get("type").and_then(Value::as_str) == Some("board_update") {
        root.get("update")
            .and_then(Value::as_object)
            .ok_or(FeedProjectionError::MissingField("update"))?
    } else {
        &root
    };
    let update_type = update_obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or(FeedProjectionError::MissingField("update.type"))?;

    let empty_resolved = BTreeSet::new();
    let update = match update_type {
        "event" => ProjectedBoardUpdateKind::Event {
            event: update_obj
                .get("event")
                .and_then(|v| parse_board_event(v, &empty_resolved))
                .ok_or(FeedProjectionError::MissingField("event"))?,
        },
        "member" => ProjectedBoardUpdateKind::Member {
            membership: update_obj
                .get("membership")
                .and_then(parse_board_member)
                .ok_or(FeedProjectionError::MissingField("membership"))?,
        },
        "receipt" => ProjectedBoardUpdateKind::Receipt {
            board_id: update_obj
                .get("boardId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            receipt: update_obj
                .get("receipt")
                .and_then(parse_board_receipt)
                .ok_or(FeedProjectionError::MissingField("receipt"))?,
        },
        "plan" => ProjectedBoardUpdateKind::Plan {
            plan: update_obj
                .get("plan")
                .and_then(parse_board_plan)
                .ok_or(FeedProjectionError::MissingField("plan"))?,
        },
        "channels" => {
            let channels = update_obj
                .get("channels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| {
                            let co = c.as_object()?;
                            Some(ProjectedBoardChannel {
                                name: co.get("name")?.as_str()?.to_owned(),
                                topic: co.get("topic").and_then(Value::as_str).map(str::to_owned),
                                archived: co
                                    .get("archived")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                                subscribers: str_array(co, "subscribers"),
                                created_at: co
                                    .get("createdAt")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            ProjectedBoardUpdateKind::Channels {
                board_id: update_obj
                    .get("boardId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                revision: update_obj
                    .get("revision")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                channels,
            }
        }
        "summary" => {
            let summary = update_obj.get("summary").and_then(Value::as_object);
            let flag = |key: &str| summary.and_then(|s| s.get(key)).and_then(Value::as_bool);
            ProjectedBoardUpdateKind::Summary {
                board_id: summary
                    .and_then(|s| s.get("boardId"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                owner_thread_id: summary
                    .and_then(|s| s.get("ownerThreadId"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                epoch: summary
                    .and_then(|s| s.get("epoch"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                high_water: summary
                    .and_then(|s| s.get("highWater"))
                    .and_then(Value::as_u64),
                active_member_count: summary
                    .and_then(|s| s.get("activeMemberCount"))
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok()),
                read_only: flag("readOnly"),
                tombstoned: flag("tombstoned"),
            }
        }
        "resync" => {
            let err = update_obj.get("error").and_then(Value::as_object);
            ProjectedBoardUpdateKind::Resync {
                board_id: update_obj
                    .get("boardId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                code: err
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("resync_required")
                    .to_owned(),
                message: err
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                retained_from_seq: err
                    .and_then(|e| e.get("retainedFromSeq"))
                    .and_then(Value::as_u64),
                current_epoch: err
                    .and_then(|e| e.get("currentEpoch"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                requires_full_reload: true,
            }
        }
        other => ProjectedBoardUpdateKind::Unknown {
            raw_type: other.to_owned(),
        },
    };

    let fallback_board_id = match &update {
        ProjectedBoardUpdateKind::Event { event } if !event.board_id.is_empty() => {
            Some(event.board_id.clone())
        }
        ProjectedBoardUpdateKind::Receipt { board_id, .. }
        | ProjectedBoardUpdateKind::Channels { board_id, .. }
        | ProjectedBoardUpdateKind::Summary { board_id, .. }
        | ProjectedBoardUpdateKind::Resync { board_id, .. }
            if !board_id.is_empty() =>
        {
            Some(board_id.clone())
        }
        ProjectedBoardUpdateKind::Plan { plan } if !plan.board_id.is_empty() => {
            Some(plan.board_id.clone())
        }
        _ => None,
    };

    Ok(ProjectedBoardUpdate {
        board_id: top_board_id.or(fallback_board_id),
        machine,
        sub_id,
        update,
    })
}
