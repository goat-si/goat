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
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskWebhookSignature {
    pub header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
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
    pub secret_ref: Option<String>,
}

/// Deduplication and coalescing rules for webhook triggers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskWebhookDedupe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replay_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub coalesce_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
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
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskWebhookFilter {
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
    rename_all_fields = "camelCase"
)]
pub enum ScheduledTaskSchedule {
    Interval {
        #[serde(with = "crate::serde_util::safe_u64")]
        #[ts(as = "u64")]
        #[schemars(with = "u64", range(min = 60_000))]
        every_ms: u64,
    },
    FixedTime {
        time_of_day: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        weekdays: Option<Vec<u8>>,
    },
    Webhook {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        signature: Option<ScheduledTaskWebhookSignature>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        max_delivery_age_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        dedupe: Option<ScheduledTaskWebhookDedupe>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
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
    pub status: String,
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

/// Public wire representation of a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskView {
    pub routine_mode: Option<String>,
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
