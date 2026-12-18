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

/// Category of an external MCP server event (`goat://mcp/events`) that can fire a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskMcpEventKind {
    ToolsListChanged,
    ResourcesUpdated,
    ResourcesListChanged,
    PromptsListChanged,
    ServerStateChanged,
    ToolApprovalBlocked,
    Notification,
}

/// Optional narrowing of an MCP event trigger. Every set field must match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskMcpEventFilter {
    /// Exact JSON-RPC notification method, e.g. `notifications/resources/updated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 128))]
    pub method: Option<String>,
    /// Prefix the event's resource URI must start with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 512))]
    pub uri_prefix: Option<String>,
    /// Predicates over the event payload (paths are relative to the payload root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 16))]
    pub payload: Option<Vec<ScheduledTaskWebhookFilter>>,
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
    /// Fires on each matching event an external MCP server publishes on this host.
    McpEvent {
        #[schemars(length(min = 1, max = 128))]
        server: String,
        event_kind: ScheduledTaskMcpEventKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        filter: Option<ScheduledTaskMcpEventFilter>,
    },
    /// Fires on a lifecycle event of a thread in the routine's own project (opt-in; the routine's
    /// own run threads and bot threads never fire it). Filters see only the safe_generic payload.
    ThreadEvent {
        event_kind: ScheduledTaskThreadEventKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        filter: Option<ScheduledTaskThreadEventFilter>,
    },
}

/// Thread lifecycle event that can fire a `thread_event` scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
pub enum ScheduledTaskThreadEventKind {
    /// A run of the thread finished with outcome `completed`.
    #[serde(rename = "thread.completed")]
    ThreadCompleted,
    /// The thread now waits for a person (a question, sign-in or resend).
    #[serde(rename = "thread.needs_input")]
    ThreadNeedsInput,
    /// A run of the thread finished with outcome `failed`.
    #[serde(rename = "thread.failed")]
    ThreadFailed,
    /// The thread now waits for a person's approval.
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    /// A pull request linked to the thread appeared or changed state.
    #[serde(rename = "pr.updated")]
    PrUpdated,
}

/// Optional narrowing of a thread event trigger: predicates over its safe_generic payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskThreadEventFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 16))]
    pub payload: Option<Vec<ScheduledTaskWebhookFilter>>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gate_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gate_timeout_ms: Option<u32>,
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

/// How a team routine reacts when an individual step fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TeamRoutineStepFailurePolicy {
    Abort,
    SkipDependents,
    Continue,
}

/// Public wire representation of one step inside a declarative team routine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamRoutineStepView {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_id: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gate_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gate_timeout_ms: Option<u32>,
    pub on_failure: TeamRoutineStepFailurePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeout_ms: Option<u32>,
}

/// Public wire representation of a declarative multi-bot team routine spec from `<dataDir>/team-routines/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamRoutineView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub schedule: ScheduledTaskSchedule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gate_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gate_timeout_ms: Option<u32>,
    pub max_parallel_steps: u32,
    pub steps: Vec<TeamRoutineStepView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source_file: Option<String>,
}

/// Non-fatal parse or validation issue for a file in `<dataDir>/team-routines/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamRoutineParseIssue {
    pub file: String,
    pub error: String,
}

/// Result of `list_team_routines`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TeamRoutinesListResult {
    pub routines: Vec<TeamRoutineView>,
    #[serde(default)]
    pub issues: Vec<TeamRoutineParseIssue>,
}
