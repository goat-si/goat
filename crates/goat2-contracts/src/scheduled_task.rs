//! Wire contracts for scheduled task management over the host WebSocket RPC surface.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Notification policy for a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskNotificationPolicy {
    AllRuns,
    FailedRunsOnly,
    ImportantUpdates,
}

/// High-level status of the most recent run of a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskLastRunStatus {
    Never,
    Running,
    Succeeded,
    Failed,
}

/// Non-secret webhook signature verification metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskWebhookSignature {
    #[schemars(length(min = 1, max = 256))]
    pub header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 64))]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub required: Option<bool>,
    #[serde(default)]
    pub secret_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub secret_ref: Option<String>,
}

/// Deduplication and coalescing rules for webhook triggers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskWebhookDedupe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub replay_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub coalesce_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(range(min = 10, max = 3600))]
    pub coalesce_window_seconds: Option<u32>,
}

/// Predicate operators supported by webhook payload filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduledTaskWebhookFilterOp {
    Equals,
    NotEquals,
    StartsWith,
    In,
    Exists,
}

/// Single JSON-path filter predicate for webhook triggers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskWebhookFilter {
    #[schemars(length(min = 1, max = 256))]
    pub path: String,
    pub op: ScheduledTaskWebhookFilterOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub value: Option<serde_json::Value>,
}

/// Trigger configuration for a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduledTaskSchedule {
    Interval {
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(min = 60_000))]
        every_ms: u64,
    },
    FixedTime {
        #[schemars(regex(pattern = r"^([01]\d|2[0-3]):[0-5]\d$"))]
        time_of_day: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 7))]
        weekdays: Option<Vec<u8>>,
    },
    Webhook {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        signature: Option<ScheduledTaskWebhookSignature>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(range(min = 1, max = 1440))]
        max_delivery_age_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        dedupe: Option<ScheduledTaskWebhookDedupe>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(max = 16))]
        filters: Option<Vec<ScheduledTaskWebhookFilter>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        allow_checks_without_pull_request: Option<bool>,
    },
}

/// Summary of a single firing/run of a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskLastRun {
    pub firing_id: String,
    pub run_id: Option<String>,
    pub thread_id: Option<String>,
    /// Includes `missed` when the due firing was skipped without dispatch.
    pub status: String,
    /// Includes `missed` for a skipped firing.
    pub dispatch_status: String,
    #[serde(alias = "startedAt")]
    pub requested_at: String,
    #[serde(default)]
    pub dispatched_at: Option<String>,
    #[serde(default, alias = "finishedAt")]
    pub completed_at: Option<String>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notification_suppressed: Option<bool>,
}

crate::open_enum! {
    /// Bot routine kind (GOAT 1 `packages/contracts/src/scheduledTask.ts:269-272` @ 916b5ccc1b2).
    pub enum ScheduledTaskRoutineMode {
        CheckIn => "check_in",
        Work => "work",
    }
}

/// Public wire representation of a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskView {
    /// `check_in` checks for work; `work` is a work routine. GOAT 2 currently creates only check-ins.
    pub routine_mode: Option<ScheduledTaskRoutineMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub active_hours: Option<ScheduledTaskActiveHours>,
    pub scheduled_task_id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub project_id: String,
    pub bound_thread_id: Option<String>,
    pub fresh_session: bool,
    pub schedule: ScheduledTaskSchedule,
    pub notification_policy: ScheduledTaskNotificationPolicy,
    pub next_run_at: Option<String>,
    pub last_run_status: ScheduledTaskLastRunStatus,
    pub last_run: Option<ScheduledTaskLastRun>,
    pub recent_runs: Vec<ScheduledTaskLastRun>,
    pub recent_runs_incomplete: bool,
    pub last_run_error: Option<String>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub run_count: u64,
    pub last_run_at: Option<String>,
    pub webhook_url: Option<String>,
    pub webhook_url_unavailable_reason: Option<String>,
    pub webhook_signature: Option<String>,
    pub webhook_signature_secret_ref: Option<String>,
}

/// Automatic firing window in the configured time zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskActiveHours {
    pub start: String,
    pub end: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timezone: Option<String>,
}

/// Immediate outcome returned by `run_scheduled_task`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskRunResult {
    pub scheduled_task_id: String,
    pub firing_id: String,
    pub thread_id: String,
    pub link: Option<String>,
    pub run_id: Option<String>,
    pub dispatch_status: String,
    pub task: ScheduledTaskView,
}
