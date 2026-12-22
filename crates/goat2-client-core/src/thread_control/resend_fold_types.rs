//! Shared snapshot DTOs and JSON field parsers for R-20B (`resend_fold`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::trim_non_empty;
use super::turn_state::TurnControlState;

/// Item id prefix of a runless engine session request (`crates/goat2-host-core/src/core/actor/support.rs`).
pub const SESSION_REQUEST_ITEM_PREFIX: &str = "engine-session:";

/// One queued, starting, steering, steered, or held input entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedQueuedInput {
    pub input_id: String,
    pub text: String,
    pub mode: String,
    pub source_kind: String,
    pub is_child_wake: bool,
    pub attachments_count: u32,
    pub context_records_count: u32,
    pub has_model_override: bool,
}

/// One open unconfirmed resend item combining `openRequests(kind == "resend")` and `heldInputs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedResendItem {
    pub request_id: String,
    pub run_id: Option<String>,
    pub summary: String,
    pub opened_at: Option<String>,
    pub held_inputs: Vec<ProjectedQueuedInput>,
    pub held_input_texts: Vec<String>,
}

/// One open request in the thread's fold (run-bound or runless).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedOpenRequest {
    pub request_id: String,
    pub run_id: Option<String>,
    pub item_id: Option<String>,
    pub kind: String,
    pub summary: String,
    pub context: Option<String>,
    pub origin: Option<String>,
    pub response_mode: Option<String>,
    pub resumed_after_restart: bool,
    pub opened_at: Option<String>,
    pub expires_at: Option<String>,
    pub is_runless: bool,
    pub is_engine_session_request: bool,
    pub blocks_provider_switch: bool,
    pub blocks_composer_input: bool,
}

/// Canonical `ThreadCard.startHold.reason` classification.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartHoldReasonKind {
    UnownedTurn,
    RestartSurvivor,
    Other { raw: String },
}

/// Projected `ThreadCard.startHold` state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedStartHold {
    pub run_id: String,
    pub reason: StartHoldReasonKind,
    pub native_turn_id: Option<String>,
    pub is_active: bool,
    pub stoppable_native_turn_id: Option<String>,
    pub title: String,
    pub description: String,
}

/// Primary reason a cross-provider model switch is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchBlockerKind {
    None,
    Fenced,
    ActiveRun,
    PendingSteer,
    StartingInput,
    UnconfirmedResend,
    OpenRunlessRequest,
    StartHold,
}

/// Host-parity switch-blocker assessment (`crates/goat2-host-ports/src/core/mod.rs` `switch_blocker`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchBlockerState {
    pub can_switch_cross_provider: bool,
    pub blocked_before_session_stop: bool,
    pub blocked_after_session_stop: bool,
    pub blocked_by_fence: bool,
    pub blocked_by_active_run: bool,
    pub blocked_by_pending_steer: bool,
    pub blocked_by_starting_input: bool,
    pub blocked_by_resend: bool,
    pub blocked_by_open_runless_request: bool,
    pub blocked_by_non_engine_runless_request: bool,
    pub blocked_by_start_hold: bool,
    pub primary_kind: SwitchBlockerKind,
    pub message: Option<String>,
}

/// Full structured snapshot produced by `ThreadControlFoldProjector`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadControlFoldSnapshot {
    pub active_run_id: Option<String>,
    pub active_run_started_at: Option<String>,
    pub active_run_reached_engine: bool,
    pub last_run_outcome: Option<String>,
    pub queue_revision: Option<u64>,
    pub fenced: bool,
    pub has_pending_handoff: bool,
    pub visible_queued_inputs: Vec<ProjectedQueuedInput>,
    pub starting_inputs: Vec<ProjectedQueuedInput>,
    pub pending_steers: Vec<ProjectedQueuedInput>,
    pub steered_inputs: Vec<ProjectedQueuedInput>,
    pub open_resend_items: Vec<ProjectedResendItem>,
    pub open_runless_requests: Vec<ProjectedOpenRequest>,
    pub all_open_requests: Vec<ProjectedOpenRequest>,
    pub start_hold: Option<ProjectedStartHold>,
    pub switch_blocker: SwitchBlockerState,
    /// The running turn as a device sees it that knows nothing of its own. Use
    /// ThreadControlFoldProjector::turn_control to add the clock, setting and rights.
    pub turn: TurnControlState,
}

#[derive(Debug, Clone)]
pub(crate) struct RawStartHold {
    pub(crate) run_id: String,
    pub(crate) reason: StartHoldReasonKind,
    pub(crate) native_turn_id: Option<String>,
}

pub(crate) fn json_str_trimmed(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .and_then(trim_non_empty)
        .map(str::to_owned)
}

pub(crate) fn json_u64(value: Option<&Value>) -> Option<u64> {
    let val = value?;
    if let Some(u) = val.as_u64() {
        return Some(u);
    }
    if let Some(i) = val.as_i64()
        && i >= 0
    {
        return u64::try_from(i).ok();
    }
    None
}

pub(crate) fn parse_source_kind(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => trim_non_empty(s).unwrap_or("user").to_ascii_lowercase(),
        Some(Value::Object(obj)) => json_str_trimmed(obj, "kind")
            .unwrap_or_else(|| "user".to_owned())
            .to_ascii_lowercase(),
        _ => "user".to_owned(),
    }
}

pub(crate) fn parse_queued_input(
    obj: &serde_json::Map<String, Value>,
) -> Option<ProjectedQueuedInput> {
    let input_id = json_str_trimmed(obj, "inputId")?;
    let text = obj
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mode = json_str_trimmed(obj, "mode").unwrap_or_else(|| "followup".to_owned());
    let source_kind = parse_source_kind(obj.get("source").or_else(|| obj.get("from")));
    let is_child_wake = source_kind == "child";
    let attachments_count = obj
        .get("attachments")
        .and_then(Value::as_array)
        .map_or(0, |a| u32::try_from(a.len()).unwrap_or(u32::MAX));
    let context_records_count = obj
        .get("contextRecords")
        .and_then(Value::as_array)
        .map_or(0, |a| u32::try_from(a.len()).unwrap_or(u32::MAX));
    let has_model_override = obj.get("modelOverride").is_some_and(|v| !v.is_null());

    Some(ProjectedQueuedInput {
        input_id,
        text,
        mode,
        source_kind,
        is_child_wake,
        attachments_count,
        context_records_count,
        has_model_override,
    })
}

#[allow(clippy::too_many_arguments)] // -- mirrors canonical goat2_contracts::RequestOpened wire fields 1:1
pub(crate) fn build_open_request(
    request_id: String,
    run_id: Option<String>,
    item_id: Option<String>,
    kind: String,
    summary: String,
    context: Option<String>,
    origin: Option<String>,
    response_mode: Option<String>,
    resumed_after_restart: bool,
    opened_at: Option<String>,
    expires_at: Option<String>,
) -> ProjectedOpenRequest {
    let kind_lower = kind.to_ascii_lowercase();
    let origin_lower = origin.as_deref().map(str::to_ascii_lowercase);
    let response_mode_lower = response_mode.as_deref().map(str::to_ascii_lowercase);
    let is_runless = run_id.is_none();
    let is_engine_session_request = item_id
        .as_deref()
        .is_some_and(|id| id.starts_with(SESSION_REQUEST_ITEM_PREFIX));
    let blocks_provider_switch = is_runless
        && kind_lower != "resend"
        && kind_lower != "usage_limit"
        && origin_lower.as_deref() != Some("agent");
    let blocks_composer_input =
        kind_lower != "usage_limit" && response_mode_lower.as_deref() != Some("async");

    ProjectedOpenRequest {
        request_id,
        run_id,
        item_id,
        kind: kind_lower,
        summary,
        context,
        origin: origin_lower,
        response_mode: response_mode_lower,
        resumed_after_restart,
        opened_at,
        expires_at,
        is_runless,
        is_engine_session_request,
        blocks_provider_switch,
        blocks_composer_input,
    }
}

pub(crate) fn parse_open_request(
    obj: &serde_json::Map<String, Value>,
    fallback_at: Option<&str>,
) -> Option<ProjectedOpenRequest> {
    let request_id = json_str_trimmed(obj, "requestId")?;
    let run_id = json_str_trimmed(obj, "runId");
    let item_id = json_str_trimmed(obj, "itemId");
    let kind = json_str_trimmed(obj, "kind").unwrap_or_else(|| "unknown".to_owned());
    let summary = obj
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let context = json_str_trimmed(obj, "context");
    let origin = json_str_trimmed(obj, "origin");
    let response_mode = json_str_trimmed(obj, "responseMode");
    let resumed_after_restart = obj
        .get("resumedAfterRestart")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let opened_at = json_str_trimmed(obj, "openedAt")
        .or_else(|| fallback_at.and_then(trim_non_empty).map(str::to_owned));
    let expires_at = json_str_trimmed(obj, "expiresAt");

    Some(build_open_request(
        request_id,
        run_id,
        item_id,
        kind,
        summary,
        context,
        origin,
        response_mode,
        resumed_after_restart,
        opened_at,
        expires_at,
    ))
}

pub(crate) fn parse_start_hold(obj: &serde_json::Map<String, Value>) -> Option<RawStartHold> {
    let run_id = json_str_trimmed(obj, "runId")?;
    let raw_reason = json_str_trimmed(obj, "reason").unwrap_or_else(|| "unowned_turn".to_owned());
    let reason = match raw_reason.to_ascii_lowercase().as_str() {
        "unowned_turn" => StartHoldReasonKind::UnownedTurn,
        "restart_survivor" => StartHoldReasonKind::RestartSurvivor,
        _ => StartHoldReasonKind::Other { raw: raw_reason },
    };
    let native_turn_id = json_str_trimmed(obj, "nativeTurnId");
    Some(RawStartHold {
        run_id,
        reason,
        native_turn_id,
    })
}

pub(crate) fn parse_string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter_map(trim_non_empty)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
