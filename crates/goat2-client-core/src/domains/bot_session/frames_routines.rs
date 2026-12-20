//! Closed-schema `ClientFrame` builders for routine CRUD, toggling, and manual runs.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::domains::bot_session::frames::{
    BotClientFrameSpec, MAX_TITLE_CHARS, finalize_frame, validate_frame_id,
};
use crate::domains::bot_session::projections::normalize_raw_thread_id;
use crate::domains::bot_session::types::BotSessionDomainError;

const MAX_PROMPT_CHARS: usize = 120_000;
const MAX_GATE_SCRIPT_CHARS: usize = 4_000;
const MIN_INTERVAL_MS: i64 = 60_000;
const MIN_GATE_TIMEOUT_MS: i32 = 100;
const MAX_GATE_TIMEOUT_MS: i32 = 120_000;

/// Deserializer distinguishing an omitted key (`None`) from an explicit JSON `null` (`Some(None)`),
/// matching `goat2_contracts::serde_util::present_nullable`.
fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Request to build a closed-schema `list_scheduled_tasks` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListScheduledTasksFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
}

/// Schedule definition for creating or updating a routine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduleCreateInput {
    Interval {
        #[serde(rename = "everyMs")]
        every_ms: i64,
    },
    FixedTime {
        #[serde(rename = "timeOfDay")]
        time_of_day: String,
        #[serde(default)]
        weekdays: Option<Vec<i32>>,
    },
    Webhook,
    AppEvent {
        provider: String,
        #[serde(rename = "connectionId")]
        connection_id: String,
        #[serde(default, rename = "accountId")]
        account_id: Option<String>,
        #[serde(rename = "eventType")]
        event_type: String,
        #[serde(default, rename = "coalesceWindowSeconds")]
        coalesce_window_seconds: Option<i32>,
        #[serde(default, rename = "sameConversation")]
        same_conversation: bool,
    },
}

/// Request to build a closed-schema `create_scheduled_task` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateScheduledTaskFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub prompt: String,
    pub schedule: ScheduleCreateInput,
    #[serde(default)]
    pub notification_policy: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub bound_thread_id: Option<String>,
    #[serde(default)]
    pub fresh_session: Option<bool>,
    #[serde(default)]
    pub gate_script: Option<String>,
    #[serde(default)]
    pub gate_timeout_ms: Option<i32>,
}

/// Request to build a closed-schema `update_scheduled_task` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateScheduledTaskFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub scheduled_task_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub schedule: Option<ScheduleCreateInput>,
    #[serde(default)]
    pub notification_policy: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// `None` = omit field; `Some(None)` = explicit JSON `null`; `Some(Some(id))` = bind thread.
    #[serde(default, deserialize_with = "present_nullable")]
    pub bound_thread_id: Option<Option<String>>,
    #[serde(default)]
    pub fresh_session: Option<bool>,
    #[serde(default, deserialize_with = "present_nullable")]
    pub gate_script: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_nullable")]
    pub gate_timeout_ms: Option<Option<i32>>,
}

/// Request to toggle a routine's `enabled` state via `update_scheduled_task`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToggleScheduledTaskFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub scheduled_task_id: String,
    pub enabled: bool,
}

/// Request to build a closed-schema `delete_scheduled_task` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteScheduledTaskFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub scheduled_task_id: String,
}

/// Request to build a closed-schema `run_scheduled_task` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunScheduledTaskFrameRequest {
    pub req_id: String,
    pub client_request_id: String,
    pub scheduled_task_id: String,
}

fn validate_notification_policy(raw: &str) -> Result<&'static str, BotSessionDomainError> {
    match raw.trim() {
        "all_runs" => Ok("all_runs"),
        "failed_runs_only" => Ok("failed_runs_only"),
        "important_updates" => Ok("important_updates"),
        _ => Err(BotSessionDomainError::InvalidInput {
            field: "notificationPolicy".to_owned(),
            reason: "must be all_runs, failed_runs_only, or important_updates".to_owned(),
        }),
    }
}

fn validate_hh_mm(value: &str) -> Result<String, BotSessionDomainError> {
    let b = value.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return Err(BotSessionDomainError::InvalidInput {
            field: "schedule.timeOfDay".to_owned(),
            reason: "must match HH:MM (24-hour)".to_owned(),
        });
    }
    let hh = value
        .get(0..2)
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|&h| h <= 23);
    let mm = value
        .get(3..5)
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|&m| m <= 59);
    if hh.is_none() || mm.is_none() {
        return Err(BotSessionDomainError::InvalidInput {
            field: "schedule.timeOfDay".to_owned(),
            reason: "must match HH:MM (24-hour)".to_owned(),
        });
    }
    Ok(value.to_owned())
}

fn encode_schedule(input: &ScheduleCreateInput) -> Result<Value, BotSessionDomainError> {
    let mut obj = Map::new();
    match input {
        ScheduleCreateInput::Interval { every_ms } => {
            if *every_ms < MIN_INTERVAL_MS {
                return Err(BotSessionDomainError::InvalidInput {
                    field: "schedule.everyMs".to_owned(),
                    reason: "must be >= 60000 ms".to_owned(),
                });
            }
            obj.insert("type".to_owned(), Value::String("interval".to_owned()));
            obj.insert("everyMs".to_owned(), Value::from(*every_ms));
        }
        ScheduleCreateInput::FixedTime {
            time_of_day,
            weekdays,
        } => {
            let valid_time = validate_hh_mm(time_of_day.trim())?;
            obj.insert("type".to_owned(), Value::String("fixed_time".to_owned()));
            obj.insert("timeOfDay".to_owned(), Value::String(valid_time));
            if let Some(days) = weekdays
                && !days.is_empty()
            {
                let mut normalized = Vec::with_capacity(days.len());
                for &d in days {
                    if !(0..=6).contains(&d) {
                        return Err(BotSessionDomainError::InvalidInput {
                            field: "schedule.weekdays".to_owned(),
                            reason: "weekday entries must be 0..=6".to_owned(),
                        });
                    }
                    normalized.push(d);
                }
                normalized.sort_unstable();
                normalized.dedup();
                obj.insert(
                    "weekdays".to_owned(),
                    Value::Array(normalized.into_iter().map(Value::from).collect()),
                );
            }
        }
        ScheduleCreateInput::Webhook => {
            obj.insert("type".to_owned(), Value::String("webhook".to_owned()));
        }
        ScheduleCreateInput::AppEvent {
            provider,
            connection_id,
            account_id,
            event_type,
            coalesce_window_seconds,
            same_conversation,
        } => {
            let normalized_provider = provider.trim().to_ascii_lowercase();
            if !matches!(
                normalized_provider.as_str(),
                "email" | "slack" | "discord" | "telegram" | "github" | "sidecar" | "connector"
            ) {
                return Err(BotSessionDomainError::InvalidInput {
                    field: "schedule.provider".to_owned(),
                    reason: "unsupported app_event provider".to_owned(),
                });
            }
            let conn = validate_frame_id("schedule.connectionId", connection_id)?;
            let ev = validate_frame_id("schedule.eventType", event_type)?;
            obj.insert("type".to_owned(), Value::String("app_event".to_owned()));
            obj.insert("provider".to_owned(), Value::String(normalized_provider));
            obj.insert("connectionId".to_owned(), Value::String(conn));
            if let Some(acc) = account_id.as_deref() {
                obj.insert(
                    "accountId".to_owned(),
                    Value::String(validate_frame_id("schedule.accountId", acc)?),
                );
            }
            obj.insert("eventType".to_owned(), Value::String(ev));
            if let Some(window) = coalesce_window_seconds {
                if !(0..=3600).contains(window) {
                    return Err(BotSessionDomainError::InvalidInput {
                        field: "schedule.coalesceWindowSeconds".to_owned(),
                        reason: "must be in 0..=3600".to_owned(),
                    });
                }
                obj.insert("coalesceWindowSeconds".to_owned(), Value::from(*window));
            }
            if *same_conversation {
                obj.insert("sameConversation".to_owned(), Value::Bool(true));
            }
        }
    }
    Ok(Value::Object(obj))
}

/// Builds a closed-schema `list_scheduled_tasks` `ClientFrame`.
pub fn build_list_scheduled_tasks_frame(
    req: &ListScheduledTasksFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let mut params = Map::new();
    if let Some(project_id) = req.project_id.as_deref() {
        params.insert(
            "projectId".to_owned(),
            Value::String(validate_frame_id("projectId", project_id)?),
        );
    }
    finalize_frame(
        "list_scheduled_tasks",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Builds a closed-schema `create_scheduled_task` `ClientFrame`.
pub fn build_create_scheduled_task_frame(
    req: &CreateScheduledTaskFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let prompt = req.prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(BotSessionDomainError::InvalidInput {
            field: "prompt".to_owned(),
            reason: "must be 1..=120000 characters".to_owned(),
        });
    }
    let mut params = Map::new();
    if let Some(project_id) = req.project_id.as_deref() {
        params.insert(
            "projectId".to_owned(),
            Value::String(validate_frame_id("projectId", project_id)?),
        );
    }
    if let Some(title) = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if title.chars().count() > MAX_TITLE_CHARS {
            return Err(BotSessionDomainError::InvalidInput {
                field: "title".to_owned(),
                reason: "exceeds 200 characters".to_owned(),
            });
        }
        params.insert("title".to_owned(), Value::String(title.to_owned()));
    }
    params.insert("prompt".to_owned(), Value::String(prompt.to_owned()));
    params.insert("schedule".to_owned(), encode_schedule(&req.schedule)?);
    if let Some(policy) = req.notification_policy.as_deref() {
        params.insert(
            "notificationPolicy".to_owned(),
            Value::String(validate_notification_policy(policy)?.to_owned()),
        );
    }
    if let Some(enabled) = req.enabled {
        params.insert("enabled".to_owned(), Value::Bool(enabled));
    }
    if let Some(bound) = req.bound_thread_id.as_deref() {
        let tid = normalize_raw_thread_id(bound);
        params.insert(
            "boundThreadId".to_owned(),
            Value::String(validate_frame_id("boundThreadId", &tid)?),
        );
    }
    if let Some(fresh) = req.fresh_session {
        params.insert("freshSession".to_owned(), Value::Bool(fresh));
    }
    if let Some(gate) = req.gate_script.as_deref() {
        if gate.trim().is_empty() || gate.chars().count() > MAX_GATE_SCRIPT_CHARS {
            return Err(BotSessionDomainError::InvalidInput {
                field: "gateScript".to_owned(),
                reason: "must be 1..=4000 characters".to_owned(),
            });
        }
        params.insert("gateScript".to_owned(), Value::String(gate.to_owned()));
    }
    if let Some(timeout) = req.gate_timeout_ms {
        if !(MIN_GATE_TIMEOUT_MS..=MAX_GATE_TIMEOUT_MS).contains(&timeout) {
            return Err(BotSessionDomainError::InvalidInput {
                field: "gateTimeoutMs".to_owned(),
                reason: "must be in 100..=120000".to_owned(),
            });
        }
        params.insert("gateTimeoutMs".to_owned(), Value::from(timeout));
    }
    finalize_frame(
        "create_scheduled_task",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Builds a closed-schema `update_scheduled_task` `ClientFrame`.
pub fn build_update_scheduled_task_frame(
    req: &UpdateScheduledTaskFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let task_id = validate_frame_id("scheduledTaskId", &req.scheduled_task_id)?;
    let mut params = Map::new();
    params.insert("scheduledTaskId".to_owned(), Value::String(task_id));
    if let Some(title) = req.title.as_deref() {
        let trimmed = title.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_TITLE_CHARS {
            return Err(BotSessionDomainError::InvalidInput {
                field: "title".to_owned(),
                reason: "must be 1..=200 characters".to_owned(),
            });
        }
        params.insert("title".to_owned(), Value::String(trimmed.to_owned()));
    }
    if let Some(prompt) = req.prompt.as_deref() {
        let trimmed = prompt.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_PROMPT_CHARS {
            return Err(BotSessionDomainError::InvalidInput {
                field: "prompt".to_owned(),
                reason: "must be 1..=120000 characters".to_owned(),
            });
        }
        params.insert("prompt".to_owned(), Value::String(trimmed.to_owned()));
    }
    if let Some(schedule) = &req.schedule {
        params.insert("schedule".to_owned(), encode_schedule(schedule)?);
    }
    if let Some(policy) = req.notification_policy.as_deref() {
        params.insert(
            "notificationPolicy".to_owned(),
            Value::String(validate_notification_policy(policy)?.to_owned()),
        );
    }
    if let Some(enabled) = req.enabled {
        params.insert("enabled".to_owned(), Value::Bool(enabled));
    }
    if let Some(bound_opt) = &req.bound_thread_id {
        match bound_opt {
            Some(bound) => {
                let tid = normalize_raw_thread_id(bound);
                params.insert(
                    "boundThreadId".to_owned(),
                    Value::String(validate_frame_id("boundThreadId", &tid)?),
                );
            }
            None => {
                params.insert("boundThreadId".to_owned(), Value::Null);
            }
        }
    }
    if let Some(fresh) = req.fresh_session {
        params.insert("freshSession".to_owned(), Value::Bool(fresh));
    }
    if let Some(gate_opt) = &req.gate_script {
        match gate_opt {
            Some(gate) => {
                if gate.trim().is_empty() || gate.chars().count() > MAX_GATE_SCRIPT_CHARS {
                    return Err(BotSessionDomainError::InvalidInput {
                        field: "gateScript".to_owned(),
                        reason: "must be 1..=4000 characters".to_owned(),
                    });
                }
                params.insert("gateScript".to_owned(), Value::String(gate.to_owned()));
            }
            None => {
                params.insert("gateScript".to_owned(), Value::Null);
            }
        }
    }
    if let Some(timeout_opt) = req.gate_timeout_ms {
        match timeout_opt {
            Some(timeout) => {
                if !(MIN_GATE_TIMEOUT_MS..=MAX_GATE_TIMEOUT_MS).contains(&timeout) {
                    return Err(BotSessionDomainError::InvalidInput {
                        field: "gateTimeoutMs".to_owned(),
                        reason: "must be in 100..=120000".to_owned(),
                    });
                }
                params.insert("gateTimeoutMs".to_owned(), Value::from(timeout));
            }
            None => {
                params.insert("gateTimeoutMs".to_owned(), Value::Null);
            }
        }
    }
    finalize_frame(
        "update_scheduled_task",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Builds a minimal closed-schema toggle `update_scheduled_task` `ClientFrame`.
pub fn build_toggle_scheduled_task_frame(
    req: &ToggleScheduledTaskFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let task_id = validate_frame_id("scheduledTaskId", &req.scheduled_task_id)?;
    let mut params = Map::new();
    params.insert("scheduledTaskId".to_owned(), Value::String(task_id));
    params.insert("enabled".to_owned(), Value::Bool(req.enabled));
    finalize_frame(
        "update_scheduled_task",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Builds a closed-schema `delete_scheduled_task` `ClientFrame`.
pub fn build_delete_scheduled_task_frame(
    req: &DeleteScheduledTaskFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let task_id = validate_frame_id("scheduledTaskId", &req.scheduled_task_id)?;
    let mut params = Map::new();
    params.insert("scheduledTaskId".to_owned(), Value::String(task_id));
    finalize_frame(
        "delete_scheduled_task",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}

/// Builds a closed-schema `run_scheduled_task` `ClientFrame`.
pub fn build_run_scheduled_task_frame(
    req: &RunScheduledTaskFrameRequest,
) -> Result<BotClientFrameSpec, BotSessionDomainError> {
    let task_id = validate_frame_id("scheduledTaskId", &req.scheduled_task_id)?;
    let mut params = Map::new();
    params.insert("scheduledTaskId".to_owned(), Value::String(task_id));
    finalize_frame(
        "run_scheduled_task",
        &req.req_id,
        &req.client_request_id,
        params,
    )
}
