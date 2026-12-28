// Parity-Pair: packages/goat2-client/src/approvalKind.ts
//! Pending approval card projections from thread page `LogLine`s and live `thread_event*` /
//! `request.*` frames.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::domains::bot_session::projections::normalize_raw_thread_id;
use crate::domains::bot_session::types::{
    ApprovalDecision, ApprovalOption, ApprovalRequestKind, ApprovalResponseCapability,
    BotApprovalCard, BotSessionDomainError, FullAccessOverride,
};

fn non_empty_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn default_approval_options() -> Vec<ApprovalOption> {
    vec![
        ApprovalOption {
            decision: ApprovalDecision::Accept,
            label: "Approve".to_owned(),
            is_primary: true,
            warning: None,
        },
        ApprovalOption {
            decision: ApprovalDecision::AcceptForSession,
            label: "Approve for session".to_owned(),
            is_primary: false,
            warning: None,
        },
        ApprovalOption {
            decision: ApprovalDecision::Decline,
            label: "Decline".to_owned(),
            is_primary: false,
            warning: None,
        },
    ]
}

fn parse_approval_decision(raw: &str) -> Option<ApprovalDecision> {
    match raw.trim() {
        "accept" => Some(ApprovalDecision::Accept),
        "acceptForSession" | "accept_for_session" => Some(ApprovalDecision::AcceptForSession),
        "acceptAlways" | "accept_always" => Some(ApprovalDecision::AcceptAlways),
        "decline" => Some(ApprovalDecision::Decline),
        "cancel" => Some(ApprovalDecision::Cancel),
        "decided" => Some(ApprovalDecision::Decided),
        "answered" => Some(ApprovalDecision::Answered),
        _ => None,
    }
}

/// Extracts a pending approval card from a canonical `goat2_contracts::RequestOpened` or
/// checkpoint open-request object.
///
/// Non-approval `RequestKind`s (`question`, `decision`, `usage_limit`, `signin`, `resend`,
/// `secret`, `handoff`) are excluded.
pub(crate) fn decode_approval_card(
    thread_id: &str,
    obj: &Map<String, Value>,
    can_operate: bool,
) -> Option<BotApprovalCard> {
    let kind = obj
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if matches!(
        kind.as_str(),
        "question" | "decision" | "usage_limit" | "signin" | "resend" | "secret" | "handoff"
    ) {
        return None;
    }
    let request_id = non_empty_str(obj.get("requestId"))
        .or_else(|| non_empty_str(obj.get("request_id")))
        .or_else(|| non_empty_str(obj.get("id")))?;

    let item_obj = obj.get("item").and_then(Value::as_object);
    let approval_obj = obj
        .get("approval")
        .and_then(Value::as_object)
        .or_else(|| item_obj.and_then(|item| item.get("approval").and_then(Value::as_object)));

    let raw_kind = approval_obj
        .and_then(|a| a.get("kind").and_then(Value::as_str))
        .or_else(|| {
            item_obj.and_then(|item| {
                item.get("requestKind")
                    .or_else(|| item.get("kind"))
                    .and_then(Value::as_str)
            })
        })
        .or_else(|| obj.get("requestKind").and_then(Value::as_str))
        .unwrap_or(&kind)
        .trim()
        .to_ascii_lowercase();

    let request_kind = match raw_kind.as_str() {
        "file" | "file_change" | "file-change" | "edit" => ApprovalRequestKind::FileChange,
        "read" | "file_read" | "file-read" => ApprovalRequestKind::FileRead,
        "mcp_elicitation" | "mcp-elicitation" => ApprovalRequestKind::McpElicitation,
        "permission" => ApprovalRequestKind::Permission,
        _ => ApprovalRequestKind::Command,
    };

    let app_name = approval_obj
        .and_then(|a| non_empty_str(a.get("appName")))
        .or_else(|| item_obj.and_then(|i| non_empty_str(i.get("appName"))))
        .or_else(|| non_empty_str(obj.get("appName")))
        .or_else(|| {
            obj.get("computerUseApp").and_then(|v| {
                v.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        v.as_object().and_then(|m| {
                            non_empty_str(m.get("name")).or_else(|| non_empty_str(m.get("appName")))
                        })
                    })
            })
        });

    let detail = approval_obj
        .and_then(|a| {
            non_empty_str(a.get("command"))
                .or_else(|| non_empty_str(a.get("prompt")))
                .or_else(|| non_empty_str(a.get("detail")))
        })
        .or_else(|| {
            item_obj.and_then(|i| {
                non_empty_str(i.get("command"))
                    .or_else(|| non_empty_str(i.get("detail")))
                    .or_else(|| non_empty_str(i.get("text")))
            })
        })
        .or_else(|| non_empty_str(obj.get("context")))
        .or_else(|| non_empty_str(obj.get("summary")))
        .or_else(|| non_empty_str(obj.get("text")));

    let reason = approval_obj
        .and_then(|a| non_empty_str(a.get("reason")))
        .or_else(|| item_obj.and_then(|i| non_empty_str(i.get("reason"))))
        .or_else(|| non_empty_str(obj.get("reason")));

    let thread_title = non_empty_str(obj.get("title"))
        .or_else(|| approval_obj.and_then(|a| non_empty_str(a.get("title"))))
        .or_else(|| item_obj.and_then(|i| non_empty_str(i.get("title"))))
        .or_else(|| non_empty_str(obj.get("summary")))
        .unwrap_or_else(|| "Approval required".to_owned());

    let parsed_options: Vec<ApprovalOption> = approval_obj
        .and_then(|a| a.get("options"))
        .or_else(|| item_obj.and_then(|i| i.get("options")))
        .or_else(|| obj.get("options"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_object)
                .filter_map(|opt| {
                    let dec_str = opt
                        .get("decision")
                        .or_else(|| opt.get("outcome"))
                        .and_then(Value::as_str)?;
                    let decision = parse_approval_decision(dec_str)?;
                    let label = non_empty_str(opt.get("label"))
                        .unwrap_or_else(|| decision.wire_value().to_owned());
                    Some(ApprovalOption {
                        decision,
                        label,
                        is_primary: decision == ApprovalDecision::Accept,
                        warning: non_empty_str(opt.get("warning")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let options = if parsed_options.is_empty() {
        default_approval_options()
    } else {
        parsed_options
    };

    let response_capability = approval_obj
        .and_then(|a| a.get("responseCapability").and_then(Value::as_str))
        .or_else(|| item_obj.and_then(|i| i.get("responseCapability").and_then(Value::as_str)))
        .or_else(|| obj.get("responseCapability").and_then(Value::as_str))
        .or_else(|| obj.get("responseMode").and_then(Value::as_str))
        .map(|s| s.trim().to_ascii_lowercase())
        .map_or(ApprovalResponseCapability::Live, |s| {
            if s == "not_resumable" || s == "message" {
                ApprovalResponseCapability::NotResumable
            } else {
                ApprovalResponseCapability::Live
            }
        });

    let full_access_override = approval_obj
        .and_then(|a| a.get("fullAccessOverride").and_then(Value::as_str))
        .or_else(|| item_obj.and_then(|i| i.get("fullAccessOverride").and_then(Value::as_str)))
        .or_else(|| obj.get("fullAccessOverride").and_then(Value::as_str))
        .and_then(|s| match s.trim().to_ascii_lowercase().as_str() {
            "ask_rule" => Some(FullAccessOverride::AskRule),
            "safety_check" => Some(FullAccessOverride::SafetyCheck),
            _ => None,
        });

    Some(BotApprovalCard {
        request_id,
        thread_id: normalize_raw_thread_id(thread_id),
        thread_title,
        request_kind,
        kind_title: request_kind.title().to_owned(),
        app_name,
        detail,
        reason,
        options,
        response_capability,
        can_operate,
        full_access_override,
    })
}

/// Applies one thread `LogLine` JSON object (`checkpoint`, `request.opened`, `request.resolved`)
/// to an ordered list of pending approval cards. Returns `true` if the line affected approvals.
pub(crate) fn apply_approval_log_line(
    approvals: &mut Vec<BotApprovalCard>,
    thread_id: &str,
    obj: &Map<String, Value>,
    can_operate: bool,
) -> bool {
    let tag = obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match tag.as_str() {
        "checkpoint" => {
            if let Some(fold) = obj.get("fold").and_then(Value::as_object) {
                for key in ["openRequests", "pendingRequests", "openApprovals"] {
                    if let Some(arr) = fold.get(key).and_then(Value::as_array) {
                        for item in arr.iter().filter_map(Value::as_object) {
                            upsert_approval_card(approvals, thread_id, item, can_operate);
                        }
                    } else if let Some(map) = fold.get(key).and_then(Value::as_object) {
                        for item in map.values().filter_map(Value::as_object) {
                            upsert_approval_card(approvals, thread_id, item, can_operate);
                        }
                    }
                }
            }
            true
        }
        "request.opened" | "request_opened" => {
            upsert_approval_card(approvals, thread_id, obj, can_operate);
            true
        }
        "request.resolved" | "request_resolved" => {
            if let Some(req_id) = non_empty_str(obj.get("requestId"))
                .or_else(|| non_empty_str(obj.get("request_id")))
                .or_else(|| non_empty_str(obj.get("id")))
            {
                approvals.retain(|c| c.request_id != req_id);
            }
            true
        }
        _ => false,
    }
}

fn upsert_approval_card(
    approvals: &mut Vec<BotApprovalCard>,
    thread_id: &str,
    req_obj: &Map<String, Value>,
    can_operate: bool,
) {
    if let Some(card) = decode_approval_card(thread_id, req_obj, can_operate) {
        if let Some(existing) = approvals
            .iter_mut()
            .find(|c| c.request_id == card.request_id)
        {
            *existing = card;
        } else {
            approvals.push(card);
        }
    }
}

/// Puts log lines in the order of their `seq`. A line without one stays behind every line that came before it, so its place
/// is that of the highest `seq` so far. Comparing such a line by arrival and the others by `seq` is no total order, and
/// Rust's sort can panic on that.
pub(super) fn in_seq_order<T>(
    lines: impl IntoIterator<Item = T>,
    seq_of: impl Fn(&T) -> Option<i64>,
) -> Vec<T> {
    let mut highest = i64::MIN;
    let mut placed: Vec<(i64, T)> = lines
        .into_iter()
        .map(|line| {
            let seq = seq_of(&line);
            highest = highest.max(seq.unwrap_or(highest));
            (seq.unwrap_or(highest), line)
        })
        .collect();
    // The sort is stable: lines of one place stay in the order they came.
    placed.sort_by_key(|(place, _)| *place);
    placed.into_iter().map(|(_, line)| line).collect()
}

/// Projects open approval cards from a `read_page` / `HostFrame::Page` JSON document,
/// honoring `checkpoint.fold.{openRequests,pendingRequests,openApprovals}`, `request.opened`,
/// and `request.resolved` in ascending `seq` order.
pub fn parse_approvals_from_page_json(
    thread_id: &str,
    raw_page_json: &str,
    can_operate: bool,
) -> Result<Vec<BotApprovalCard>, BotSessionDomainError> {
    let root: Value =
        serde_json::from_str(raw_page_json).map_err(|e| BotSessionDomainError::InvalidJson {
            reason: e.to_string(),
        })?;
    let page_obj = root
        .get("page")
        .and_then(Value::as_object)
        .or_else(|| root.as_object())
        .ok_or_else(|| BotSessionDomainError::InvalidJson {
            reason: "expected JSON object for thread page".to_owned(),
        })?;
    let lines = page_obj
        .get("lines")
        .or_else(|| page_obj.get("items"))
        .or_else(|| page_obj.get("messages"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let lines = in_seq_order(lines, |line| line.get("seq").and_then(Value::as_i64));

    let mut open_by_id: BTreeMap<String, BotApprovalCard> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();

    for entry in lines {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let tag = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match tag.as_str() {
            "checkpoint" => {
                if let Some(fold) = obj.get("fold").and_then(Value::as_object) {
                    for key in ["openRequests", "pendingRequests", "openApprovals"] {
                        if let Some(arr) = fold.get(key).and_then(Value::as_array) {
                            for item in arr.iter().filter_map(Value::as_object) {
                                record_open_approval(
                                    &mut open_by_id,
                                    &mut order,
                                    thread_id,
                                    item,
                                    can_operate,
                                );
                            }
                        } else if let Some(map) = fold.get(key).and_then(Value::as_object) {
                            for item in map.values().filter_map(Value::as_object) {
                                record_open_approval(
                                    &mut open_by_id,
                                    &mut order,
                                    thread_id,
                                    item,
                                    can_operate,
                                );
                            }
                        }
                    }
                }
            }
            "request.opened" | "request_opened" => {
                record_open_approval(&mut open_by_id, &mut order, thread_id, obj, can_operate);
            }
            "request.resolved" | "request_resolved" => {
                if let Some(req_id) = non_empty_str(obj.get("requestId"))
                    .or_else(|| non_empty_str(obj.get("request_id")))
                    .or_else(|| non_empty_str(obj.get("id")))
                {
                    open_by_id.remove(&req_id);
                }
            }
            _ => {}
        }
    }

    Ok(order
        .into_iter()
        .filter_map(|id| open_by_id.remove(&id))
        .collect())
}

fn record_open_approval(
    open_by_id: &mut BTreeMap<String, BotApprovalCard>,
    order: &mut Vec<String>,
    thread_id: &str,
    req_obj: &Map<String, Value>,
    can_operate: bool,
) {
    if let Some(card) = decode_approval_card(thread_id, req_obj, can_operate) {
        if !open_by_id.contains_key(&card.request_id) {
            order.push(card.request_id.clone());
        }
        open_by_id.insert(card.request_id.clone(), card);
    }
}
