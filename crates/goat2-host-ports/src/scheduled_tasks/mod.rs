//! Persistent scheduled tasks (interval, fixed-time, and webhook triggers) and background
//! dispatch runner for GOAT 2.
//!
//! Storage lives in `<dataDir>/scheduled-tasks.sqlite` (WAL mode, foreign keys enabled).
//! Tasks are dispatched asynchronously into bound or freshly-created host threads without
//! ever blocking callers on an agent turn.
//!
//! This crate holds the model (records, store, time); the runner and its gate stay in goat2-host
//! (PART_HOT Wave 2 W2-ports), which re-exports everything here at `crate::scheduled_tasks`.

pub mod edit;
pub mod guards;
pub mod quiet_endings;
pub mod run_log;
pub mod semantic_filter;
pub mod service;
pub mod store;
pub mod time;
pub mod timing;
pub mod webhook_dry_run;
pub mod webhook_routing;
pub mod webhook_template;

use std::sync::Arc;

use goat2_contracts::{ModelSelection, RuntimeMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use service::ScheduledTaskService;
pub use store::{RunSettlement, ScheduleStore};
pub use time::{compute_next_run_ms, format_rfc3339_ms, parse_time_of_day};
pub use timing::{
    STAGGER_WINDOW_MS, StoredActiveHours, StoredTiming, compute_next_run_for,
    defer_into_active_hours, stagger_offset_ms,
};
pub use webhook_routing::{StoredSemanticFilter, StoredWebhookDeliveryMode, StoredWebhookRouting};

/// SQLite filename inside `<dataDir>`.
pub const SCHEDULED_TASKS_DB_FILE: &str = "scheduled-tasks.sqlite";

/// Minimum allowed interval cadence in milliseconds (1 minute).
pub const MIN_INTERVAL_MS: u64 = 60_000;
/// Maximum allowed length (in chars) for an optional 0-token `gate_script` pre-check.
pub const GATE_SCRIPT_MAX_CHARS: usize = 8_192;
/// Default, minimum, and maximum timeout (in ms) for a `gate_script` pre-check.
pub const DEFAULT_GATE_TIMEOUT_MS: u64 = 15_000;
pub const MIN_GATE_TIMEOUT_MS: u64 = 100;
pub const MAX_GATE_TIMEOUT_MS: u64 = 120_000;

/// Prefix used for scheduled task firing client request IDs.
pub const SCHEDULED_FIRING_PREFIX: &str = "fire_";
pub const WEBHOOK_FIRING_PREFIX: &str = "whdel-";

pub fn is_scheduled_firing_id(id: &str) -> bool {
    id.starts_with(SCHEDULED_FIRING_PREFIX) || id.starts_with(WEBHOOK_FIRING_PREFIX)
}

/// Request id prefix of a declarative team routine step's input
/// (`team:<routine>:<firing>:<step>`): its run counts as scheduled for the recursion guard.
pub const TEAM_STEP_PREFIX: &str = "team:";

/// A queued wake a deleted schedule may leave behind: a firing or a team routine step
/// (`schedule.delete` purges both).
pub fn is_scheduled_wake_id(id: &str) -> bool {
    is_scheduled_firing_id(id) || id.starts_with(TEAM_STEP_PREFIX)
}

/// Maximum number of recent run records retained per task.
pub const MAX_RECENT_RUNS: usize = 20;

/// Default maximum number of webhook deliveries returned by `list_deliveries`.
pub const DEFAULT_DELIVERIES_LIMIT: usize = 50;

/// Message returned in `webhookUrlUnavailableReason` for webhook tasks when no public
/// GOAT Connect tunnel is configured on this host.
pub const WEBHOOK_URL_UNAVAILABLE_REASON: &str = "No public GOAT Connect tunnel is configured on this host. Configure a tunnel or send directly to this host's local address in Settings -> Scheduled Tasks.";

/// Clock returning Unix epoch milliseconds. Tests may inject a controllable clock.
pub type ScheduleClock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Default wall-clock implementation backed by `chrono::Utc::now()`.
pub fn system_clock() -> ScheduleClock {
    Arc::new(|| chrono::Utc::now().timestamp_millis())
}

/// Errors returned by the scheduled task store and service.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    InvalidRequest(String),
    #[error("{0}")]
    PermissionDenied(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Internal(String),
}

/// Notification policy for a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredNotificationPolicy {
    AllRuns,
    FailedRunsOnly,
    ImportantUpdates,
}

impl StoredNotificationPolicy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AllRuns => "all_runs",
            Self::FailedRunsOnly => "failed_runs_only",
            Self::ImportantUpdates => "important_updates",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ScheduleError> {
        match raw {
            "all_runs" => Ok(Self::AllRuns),
            "failed_runs_only" => Ok(Self::FailedRunsOnly),
            "important_updates" => Ok(Self::ImportantUpdates),
            other => Err(ScheduleError::Internal(format!(
                "unknown notification policy '{other}'"
            ))),
        }
    }
}

/// High-level status of the most recent run of a scheduled task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LastRunStatus {
    Never,
    Running,
    Succeeded,
    Failed,
}

impl LastRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, ScheduleError> {
        match raw {
            "never" => Ok(Self::Never),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            other => Err(ScheduleError::Internal(format!(
                "unknown last run status '{other}'"
            ))),
        }
    }
}

/// Non-secret metadata describing webhook signature verification.
/// Never carries a raw webhook secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWebhookSignature {
    pub header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default)]
    pub secret_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
}

/// Deduplication / coalescing rules for webhook triggers (GOAT 1 parity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWebhookDedupe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_window_seconds: Option<u32>,
}

/// Predicate operators supported by webhook payload filters (GOAT 1 parity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoredWebhookFilterOp {
    Equals,
    NotEquals,
    StartsWith,
    In,
    Exists,
}

/// Single JSON-path filter predicate for webhook triggers (GOAT 1 parity).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredWebhookFilter {
    pub path: String,
    pub op: StoredWebhookFilterOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
}

/// Canonical schedule configuration stored in `scheduled_tasks.schedule_json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum StoredSchedule {
    Interval {
        every_ms: u64,
    },
    FixedTime {
        time_of_day: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weekdays: Option<Vec<u8>>,
    },
    Webhook {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<StoredWebhookSignature>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_delivery_age_minutes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dedupe: Option<StoredWebhookDedupe>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filters: Option<Vec<StoredWebhookFilter>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_checks_without_pull_request: Option<bool>,
    },
}

impl StoredSchedule {
    pub fn is_webhook(&self) -> bool {
        matches!(self, Self::Webhook { .. })
    }

    pub fn webhook_signature(&self) -> Option<&StoredWebhookSignature> {
        match self {
            Self::Webhook { signature, .. } => signature.as_ref(),
            _ => None,
        }
    }

    pub fn webhook_signature_mut(&mut self) -> Option<&mut StoredWebhookSignature> {
        match self {
            Self::Webhook { signature, .. } => signature.as_mut(),
            _ => None,
        }
    }

    /// Normalize and validate the schedule definition.
    pub fn validate_and_normalize(self) -> Result<Self, ScheduleError> {
        match self {
            Self::Interval { every_ms } => {
                if every_ms < MIN_INTERVAL_MS {
                    return Err(ScheduleError::InvalidRequest(format!(
                        "interval schedule everyMs must be at least {MIN_INTERVAL_MS} (1 minute)"
                    )));
                }
                Ok(Self::Interval { every_ms })
            }
            Self::FixedTime {
                time_of_day,
                weekdays,
            } => {
                let (hour, minute) =
                    parse_time_of_day(&time_of_day).map_err(ScheduleError::InvalidRequest)?;
                let canonical_time = format!("{hour:02}:{minute:02}");
                let normalized_weekdays = match weekdays {
                    None => None,
                    Some(mut days) => {
                        for &d in &days {
                            if d > 6 {
                                return Err(ScheduleError::InvalidRequest(format!(
                                    "invalid weekday {d}: expected integer 0 (Sunday) through 6 (Saturday)"
                                )));
                            }
                        }
                        days.sort_unstable();
                        days.dedup();
                        if days.is_empty() { None } else { Some(days) }
                    }
                };
                Ok(Self::FixedTime {
                    time_of_day: canonical_time,
                    weekdays: normalized_weekdays,
                })
            }
            Self::Webhook {
                signature,
                max_delivery_age_minutes,
                dedupe,
                filters,
                allow_checks_without_pull_request,
            } => {
                if let Some(sig) = &signature
                    && sig.header.trim().is_empty()
                {
                    return Err(ScheduleError::InvalidRequest(
                        "webhook signature header must be non-empty".to_owned(),
                    ));
                }
                if let Some(age) = max_delivery_age_minutes
                    && age == 0
                {
                    return Err(ScheduleError::InvalidRequest(
                        "webhook maxDeliveryAgeMinutes must be greater than 0".to_owned(),
                    ));
                }
                let normalized_filters = match filters {
                    Some(list) if list.is_empty() => None,
                    other => other,
                };
                Ok(Self::Webhook {
                    signature,
                    max_delivery_age_minutes,
                    dedupe,
                    filters: normalized_filters,
                    allow_checks_without_pull_request,
                })
            }
        }
    }
}

/// Summary of a single firing/run of a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastRunRecord {
    pub firing_id: String,
    pub run_id: Option<String>,
    pub thread_id: Option<String>,
    /// `"running"` | `"completed"` | `"failed"`
    pub status: String,
    /// `"accepted"` | `"failed"`
    pub dispatch_status: String,
    #[serde(alias = "startedAt")]
    pub requested_at: String,
    #[serde(default)]
    pub dispatched_at: Option<String>,
    #[serde(default, alias = "finishedAt")]
    pub completed_at: Option<String>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_suppressed: Option<bool>,
    /// The run ended with a silent marker (`[SILENT]` / `nothing_to_do`): a normal, quiet
    /// completion with nothing to report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nothing_to_do: Option<bool>,
}

/// Full persisted scheduled task record.
#[derive(Clone, PartialEq)]
pub struct TaskRecord {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub bound_thread_id: Option<String>,
    pub fresh_session: bool,
    pub schedule: StoredSchedule,
    pub notification_policy: StoredNotificationPolicy,
    pub next_run_at_ms: Option<i64>,
    pub last_run_status: LastRunStatus,
    pub last_run: Option<LastRunRecord>,
    pub recent_runs: Vec<LastRunRecord>,
    pub last_run_error: Option<String>,
    pub run_count: u64,
    pub last_run_at_ms: Option<i64>,
    pub webhook_token: Option<String>,
    pub webhook_secret_digest: Option<String>,
    pub webhook_signature_secret_ref: Option<String>,
    pub creator_model_selection: Option<ModelSelection>,
    pub creator_runtime_mode: Option<RuntimeMode>,
    pub creator_cwd: Option<String>,
    /// Optional 0-token shell pre-check command; no-op exit skips LLM turn.
    pub gate_script: Option<String>,
    /// Optional timeout (ms) for `gate_script` (`100..=120_000`, default `15_000`).
    pub gate_timeout_ms: Option<u64>,
    /// Stagger opt-out and `activeHours` window for automatic firings.
    pub timing: StoredTiming,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl std::fmt::Debug for TaskRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskRecord")
            .field("id", &self.id)
            .field("project_id", &self.project_id)
            .field("title", &self.title)
            .field("enabled", &self.enabled)
            .field("bound_thread_id", &self.bound_thread_id)
            .field("fresh_session", &self.fresh_session)
            .field("schedule", &self.schedule)
            .field("notification_policy", &self.notification_policy)
            .field("next_run_at_ms", &self.next_run_at_ms)
            .field("timing", &self.timing)
            .field("last_run_status", &self.last_run_status)
            .field("run_count", &self.run_count)
            .field(
                "webhook_token",
                &self.webhook_token.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "webhook_secret_digest",
                &self.webhook_secret_digest.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "webhook_signature_secret_ref",
                &self.webhook_signature_secret_ref,
            )
            .field("created_at_ms", &self.created_at_ms)
            .field("updated_at_ms", &self.updated_at_ms)
            .finish_non_exhaustive()
    }
}

impl TaskRecord {
    /// Convert this persisted record into the public API `TaskView` JSON shape.
    pub fn to_view(&self) -> TaskView {
        let is_webhook = self.schedule.is_webhook();
        let (webhook_url, webhook_url_unavailable_reason, webhook_signature, secret_ref) =
            if is_webhook {
                let sig_status = if self.schedule.webhook_signature().is_some() {
                    Some("set".to_owned())
                } else {
                    Some("none".to_owned())
                };
                (
                    None,
                    Some(WEBHOOK_URL_UNAVAILABLE_REASON.to_owned()),
                    sig_status,
                    self.webhook_signature_secret_ref.clone(),
                )
            } else {
                (None, None, None, None)
            };

        TaskView {
            routine_mode: None,
            scheduled_task_id: self.id.clone(),
            title: self.title.clone(),
            prompt: self.prompt.clone(),
            enabled: self.enabled,
            project_id: self.project_id.clone(),
            bound_thread_id: self.bound_thread_id.clone(),
            fresh_session: self.fresh_session,
            schedule: self.schedule.clone(),
            notification_policy: self.notification_policy,
            next_run_at: self.next_run_at_ms.map(format_rfc3339_ms),
            last_run_status: self.last_run_status,
            last_run: self.last_run.clone(),
            recent_runs: self.recent_runs.clone(),
            recent_runs_incomplete: (self.run_count as usize) > self.recent_runs.len(),
            last_run_error: self.last_run_error.clone(),
            run_count: self.run_count,
            last_run_at: self.last_run_at_ms.map(format_rfc3339_ms),
            webhook_url,
            webhook_url_unavailable_reason,
            webhook_signature,
            webhook_signature_secret_ref: secret_ref,
            gate_script: self.gate_script.clone(),
            gate_timeout_ms: self.gate_timeout_ms,
            timing: (self.timing != StoredTiming::default()).then(|| self.timing.clone()),
            webhook_routing: None,
        }
    }
}

/// Public API view of a scheduled task matching the GOAT 1 JSON output contract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub routine_mode: Option<String>,
    pub scheduled_task_id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub project_id: String,
    pub bound_thread_id: Option<String>,
    pub fresh_session: bool,
    pub schedule: StoredSchedule,
    pub notification_policy: StoredNotificationPolicy,
    pub next_run_at: Option<String>,
    pub last_run_status: LastRunStatus,
    pub last_run: Option<LastRunRecord>,
    pub recent_runs: Vec<LastRunRecord>,
    pub recent_runs_incomplete: bool,
    pub last_run_error: Option<String>,
    pub run_count: u64,
    pub last_run_at: Option<String>,
    pub webhook_url: Option<String>,
    pub webhook_url_unavailable_reason: Option<String>,
    /// `"none"` | `"set"` for webhook tasks; `None` for non-webhook tasks (GOAT 1 parity).
    pub webhook_signature: Option<String>,
    pub webhook_signature_secret_ref: Option<String>,
    /// Optional 0-token pre-check command; omitted when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_timeout_ms: Option<u64>,
    /// Stagger opt-out and `activeHours`, present only when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<StoredTiming>,
    /// Webhook routing (semantic filter, delivery mode), present only when set (B-06).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_routing: Option<StoredWebhookRouting>,
}

/// Immediate outcome returned by `ScheduledTaskService::run_now`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunNowOutcome {
    pub scheduled_task_id: String,
    pub firing_id: String,
    pub thread_id: String,
    pub link: Option<String>,
    pub run_id: Option<String>,
    pub dispatch_status: String,
    pub task: TaskView,
}

impl RunNowOutcome {
    /// GOAT 2 `schedule.run` MCP output shape (adds `firingId` for coalesced runs).
    pub fn to_mcp_json(&self) -> serde_json::Value {
        serde_json::json!({
            "taskId": self.scheduled_task_id,
            "firingId": self.firing_id,
            "threadId": self.thread_id,
            "link": self.link,
            "lastRunStatus": self.task.last_run_status,
            "lastRun": self.task.last_run,
            "lastRunError": self.task.last_run_error,
            "runCount": self.task.run_count,
            "nextRunAt": self.task.next_run_at,
        })
    }
}

/// Persisted webhook delivery record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookDeliveryRecord {
    pub id: String,
    pub task_id: String,
    pub received_at_ms: i64,
    pub method: String,
    pub content_type: Option<String>,
    pub body_bytes: u64,
    pub outcome: String,
    pub signature_verified: bool,
    pub pending_window: Option<bool>,
    pub firing_accepted: Option<bool>,
    pub missing_fields: Vec<String>,
    pub error: Option<String>,
}

impl WebhookDeliveryRecord {
    pub fn to_view(&self) -> WebhookDeliveryView {
        WebhookDeliveryView {
            id: self.id.clone(),
            task_id: self.task_id.clone(),
            received_at: format_rfc3339_ms(self.received_at_ms),
            method: self.method.clone(),
            content_type: self.content_type.clone(),
            body_bytes: self.body_bytes,
            outcome: self.outcome.clone(),
            signature_verified: self.signature_verified,
            pending_window: self.pending_window,
            firing_accepted: self.firing_accepted,
            missing_fields: self.missing_fields.clone(),
            error: self.error.clone(),
        }
    }
}

/// Public API view of a recorded webhook delivery (exact GOAT 1 field names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDeliveryView {
    pub id: String,
    pub task_id: String,
    pub received_at: String,
    pub method: String,
    pub content_type: Option<String>,
    pub body_bytes: u64,
    pub outcome: String,
    pub signature_verified: bool,
    pub pending_window: Option<bool>,
    pub firing_accepted: Option<bool>,
    pub missing_fields: Vec<String>,
    pub error: Option<String>,
}

/// Input for recording a webhook delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWebhookDelivery {
    pub id: Option<String>,
    pub task_id: String,
    pub received_at_ms: Option<i64>,
    pub method: String,
    pub content_type: Option<String>,
    pub body_bytes: u64,
    pub outcome: String,
    pub signature_verified: bool,
    pub pending_window: Option<bool>,
    pub firing_accepted: Option<bool>,
    pub missing_fields: Vec<String>,
    pub error: Option<String>,
}

/// Request to create a scheduled task.
#[derive(Clone)]
pub struct CreateTaskRequest {
    pub project_id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub bound_thread_id: Option<String>,
    pub fresh_session: bool,
    pub schedule: StoredSchedule,
    pub notification_policy: StoredNotificationPolicy,
    /// Optional raw webhook secret; hashed to `webhook_secret_digest` and never stored in plaintext.
    pub webhook_secret: Option<String>,
    pub webhook_signature_secret_ref: Option<String>,
    pub creator_model_selection: Option<ModelSelection>,
    pub creator_runtime_mode: Option<RuntimeMode>,
    pub creator_cwd: Option<String>,
    pub gate_script: Option<String>,
    pub gate_timeout_ms: Option<u64>,
    /// Webhook routing (semantic filter, delivery mode); only for webhook schedules (B-06).
    pub webhook_routing: Option<StoredWebhookRouting>,
}

impl Default for CreateTaskRequest {
    fn default() -> Self {
        Self {
            project_id: String::new(),
            title: String::new(),
            prompt: String::new(),
            enabled: true,
            bound_thread_id: None,
            fresh_session: false,
            schedule: StoredSchedule::Interval {
                every_ms: MIN_INTERVAL_MS,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: None,
            webhook_signature_secret_ref: None,
            creator_model_selection: None,
            creator_runtime_mode: None,
            creator_cwd: None,
            gate_script: None,
            gate_timeout_ms: None,
            webhook_routing: None,
        }
    }
}

impl std::fmt::Debug for CreateTaskRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateTaskRequest")
            .field("project_id", &self.project_id)
            .field("title", &self.title)
            .field("enabled", &self.enabled)
            .field("bound_thread_id", &self.bound_thread_id)
            .field("fresh_session", &self.fresh_session)
            .field("schedule", &self.schedule)
            .field("notification_policy", &self.notification_policy)
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "webhook_signature_secret_ref",
                &self.webhook_signature_secret_ref,
            )
            .finish_non_exhaustive()
    }
}

/// Partial update request for an existing scheduled task.
/// `None` preserves the existing value; for nullable fields (`Option<Option<T>>`),
/// `Some(None)` clears the value and `Some(Some(v))` sets it.
#[derive(Clone, Default)]
pub struct UpdateTaskRequest {
    pub id: String,
    pub caller_project_id: Option<String>,
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub enabled: Option<bool>,
    pub bound_thread_id: Option<Option<String>>,
    pub fresh_session: Option<bool>,
    pub schedule: Option<StoredSchedule>,
    pub notification_policy: Option<StoredNotificationPolicy>,
    /// Optional explicit override for webhook filters (`None` = no override; `Some(None)` or
    /// `Some(Some(vec![]))` clears filters; `Some(Some(non_empty))` replaces filters).
    pub webhook_filters: Option<Option<Vec<StoredWebhookFilter>>>,
    /// When true and replacing a webhook schedule with another webhook schedule, preserve
    /// existing filters if the new schedule omitted them (GOAT 1 parity).
    pub preserve_webhook_filters: bool,
    /// When true and replacing a webhook schedule with another webhook schedule, preserve
    /// existing dedupe settings if the new schedule omitted them (GOAT 1 parity).
    pub preserve_webhook_dedupe: bool,
    /// Optional raw webhook secret update (`None` = preserve, `Some(None)` = clear,
    /// `Some(Some(secret))` = hash & replace).
    pub webhook_secret: Option<Option<String>>,
    pub webhook_signature_secret_ref: Option<Option<String>>,
    /// Optional updated runtime mode (never escalates above caller's mode when unbinding).
    pub creator_runtime_mode: Option<RuntimeMode>,
    /// Optional 0-token pre-check script (`None` = keep, `Some(None)` = clear, `Some(Some(s))` = set).
    pub gate_script: Option<Option<String>>,
    /// Optional gate script timeout ms (`None` = keep, `Some(None)` = clear, `Some(Some(ms))` = set).
    pub gate_timeout_ms: Option<Option<u64>>,
    /// Webhook routing (`None` = keep, `Some(None)` = clear, `Some(Some(r))` = replace). A change to
    /// a non-webhook schedule always clears it (B-06).
    pub webhook_routing: Option<Option<StoredWebhookRouting>>,
}

impl std::fmt::Debug for UpdateTaskRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateTaskRequest")
            .field("id", &self.id)
            .field("caller_project_id", &self.caller_project_id)
            .field("title", &self.title)
            .field("enabled", &self.enabled)
            .field("bound_thread_id", &self.bound_thread_id)
            .field("fresh_session", &self.fresh_session)
            .field("schedule", &self.schedule)
            .field("notification_policy", &self.notification_policy)
            .field("webhook_filters", &self.webhook_filters)
            .field(
                "webhook_secret",
                &self
                    .webhook_secret
                    .as_ref()
                    .map(|inner| inner.as_ref().map(|_| "<redacted>")),
            )
            .field(
                "webhook_signature_secret_ref",
                &self.webhook_signature_secret_ref,
            )
            .finish_non_exhaustive()
    }
}

/// Derive a concise default title from a scheduled task prompt when no title is provided.
pub fn derive_schedule_title(prompt: &str) -> String {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Scheduled task");
    goat2_contracts::text::clamp_chars(first, 80)
}

/// Compute a hex-encoded SHA-256 digest of a webhook secret (raw secret is never persisted).
pub fn digest_webhook_secret(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

impl From<goat2_contracts::ScheduledTaskNotificationPolicy> for StoredNotificationPolicy {
    fn from(value: goat2_contracts::ScheduledTaskNotificationPolicy) -> Self {
        match value {
            goat2_contracts::ScheduledTaskNotificationPolicy::AllRuns => Self::AllRuns,
            goat2_contracts::ScheduledTaskNotificationPolicy::FailedRunsOnly => {
                Self::FailedRunsOnly
            }
            goat2_contracts::ScheduledTaskNotificationPolicy::ImportantUpdates => {
                Self::ImportantUpdates
            }
        }
    }
}

impl From<StoredNotificationPolicy> for goat2_contracts::ScheduledTaskNotificationPolicy {
    fn from(value: StoredNotificationPolicy) -> Self {
        match value {
            StoredNotificationPolicy::AllRuns => Self::AllRuns,
            StoredNotificationPolicy::FailedRunsOnly => Self::FailedRunsOnly,
            StoredNotificationPolicy::ImportantUpdates => Self::ImportantUpdates,
        }
    }
}

impl From<LastRunStatus> for goat2_contracts::ScheduledTaskLastRunStatus {
    fn from(value: LastRunStatus) -> Self {
        match value {
            LastRunStatus::Never => Self::Never,
            LastRunStatus::Running => Self::Running,
            LastRunStatus::Succeeded => Self::Succeeded,
            LastRunStatus::Failed => Self::Failed,
        }
    }
}

impl From<goat2_contracts::ScheduledTaskSchedule> for StoredSchedule {
    fn from(value: goat2_contracts::ScheduledTaskSchedule) -> Self {
        match value {
            goat2_contracts::ScheduledTaskSchedule::Interval { every_ms } => {
                Self::Interval { every_ms }
            }
            goat2_contracts::ScheduledTaskSchedule::FixedTime {
                time_of_day,
                weekdays,
            } => Self::FixedTime {
                time_of_day,
                weekdays,
            },
            goat2_contracts::ScheduledTaskSchedule::Webhook {
                signature,
                max_delivery_age_minutes,
                dedupe,
                filters,
                allow_checks_without_pull_request,
            } => Self::Webhook {
                signature: signature.map(|s| StoredWebhookSignature {
                    header: s.header,
                    prefix: s.prefix,
                    encoding: s.encoding,
                    required: s.required,
                    secret_set: s.secret_set,
                    secret_ref: s.secret_ref,
                }),
                max_delivery_age_minutes,
                dedupe: dedupe.map(|d| StoredWebhookDedupe {
                    replay_key: d.replay_key,
                    coalesce_key: d.coalesce_key,
                    coalesce_window_seconds: d.coalesce_window_seconds,
                }),
                filters: filters.map(|list| {
                    list.into_iter()
                        .map(|f| StoredWebhookFilter {
                            path: f.path,
                            op: match f.op {
                                goat2_contracts::ScheduledTaskWebhookFilterOp::Equals => {
                                    StoredWebhookFilterOp::Equals
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::NotEquals => {
                                    StoredWebhookFilterOp::NotEquals
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::StartsWith => {
                                    StoredWebhookFilterOp::StartsWith
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::In => {
                                    StoredWebhookFilterOp::In
                                }
                                goat2_contracts::ScheduledTaskWebhookFilterOp::Exists => {
                                    StoredWebhookFilterOp::Exists
                                }
                            },
                            value: f.value,
                        })
                        .collect()
                }),
                allow_checks_without_pull_request,
            },
        }
    }
}

impl From<StoredSchedule> for goat2_contracts::ScheduledTaskSchedule {
    fn from(value: StoredSchedule) -> Self {
        match value {
            StoredSchedule::Interval { every_ms } => Self::Interval { every_ms },
            StoredSchedule::FixedTime {
                time_of_day,
                weekdays,
            } => Self::FixedTime {
                time_of_day,
                weekdays,
            },
            StoredSchedule::Webhook {
                signature,
                max_delivery_age_minutes,
                dedupe,
                filters,
                allow_checks_without_pull_request,
            } => Self::Webhook {
                signature: signature.map(|s| goat2_contracts::ScheduledTaskWebhookSignature {
                    header: s.header,
                    prefix: s.prefix,
                    encoding: s.encoding,
                    required: s.required,
                    secret_set: s.secret_set,
                    secret_ref: s.secret_ref,
                }),
                max_delivery_age_minutes,
                dedupe: dedupe.map(|d| goat2_contracts::ScheduledTaskWebhookDedupe {
                    replay_key: d.replay_key,
                    coalesce_key: d.coalesce_key,
                    coalesce_window_seconds: d.coalesce_window_seconds,
                }),
                filters: filters.map(|list| {
                    list.into_iter()
                        .map(|f| goat2_contracts::ScheduledTaskWebhookFilter {
                            path: f.path,
                            op: match f.op {
                                StoredWebhookFilterOp::Equals => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::Equals
                                }
                                StoredWebhookFilterOp::NotEquals => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::NotEquals
                                }
                                StoredWebhookFilterOp::StartsWith => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::StartsWith
                                }
                                StoredWebhookFilterOp::In => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::In
                                }
                                StoredWebhookFilterOp::Exists => {
                                    goat2_contracts::ScheduledTaskWebhookFilterOp::Exists
                                }
                            },
                            value: f.value,
                        })
                        .collect()
                }),
                allow_checks_without_pull_request,
            },
        }
    }
}

impl From<LastRunRecord> for goat2_contracts::ScheduledTaskLastRun {
    fn from(value: LastRunRecord) -> Self {
        Self {
            firing_id: value.firing_id,
            run_id: value.run_id,
            thread_id: value.thread_id,
            status: value.status,
            dispatch_status: value.dispatch_status,
            requested_at: value.requested_at,
            dispatched_at: value.dispatched_at,
            completed_at: value.completed_at,
            error: value.error,
            notification_suppressed: value.notification_suppressed,
        }
    }
}

impl From<TaskView> for goat2_contracts::ScheduledTaskView {
    fn from(value: TaskView) -> Self {
        Self {
            routine_mode: value.routine_mode,
            scheduled_task_id: value.scheduled_task_id,
            title: value.title,
            prompt: value.prompt,
            enabled: value.enabled,
            project_id: value.project_id,
            bound_thread_id: value.bound_thread_id,
            fresh_session: value.fresh_session,
            schedule: value.schedule.into(),
            notification_policy: value.notification_policy.into(),
            next_run_at: value.next_run_at,
            last_run_status: value.last_run_status.into(),
            last_run: value.last_run.map(Into::into),
            recent_runs: value.recent_runs.into_iter().map(Into::into).collect(),
            recent_runs_incomplete: value.recent_runs_incomplete,
            last_run_error: value.last_run_error,
            run_count: value.run_count,
            last_run_at: value.last_run_at,
            webhook_url: value.webhook_url,
            webhook_url_unavailable_reason: value.webhook_url_unavailable_reason,
            webhook_signature: value.webhook_signature,
            webhook_signature_secret_ref: value.webhook_signature_secret_ref,
            gate_script: value.gate_script,
            gate_timeout_ms: value.gate_timeout_ms.and_then(|ms| u32::try_from(ms).ok()),
        }
    }
}

impl From<RunNowOutcome> for goat2_contracts::ScheduledTaskRunResult {
    fn from(value: RunNowOutcome) -> Self {
        Self {
            scheduled_task_id: value.scheduled_task_id,
            firing_id: value.firing_id,
            thread_id: value.thread_id,
            link: value.link,
            run_id: value.run_id,
            dispatch_status: value.dispatch_status,
            task: value.task.into(),
        }
    }
}
