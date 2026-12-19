//! Argument types, limits and validators of the `schedule.*` MCP paths (moved from goat2-host
//! `mcp/schedule.rs`, PART_HOT Wave 2 W2-ports). `scheduler.status` stays in goat2-host.

use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Maximum allowed prompt length in UTF-16 code units (GOAT 1 parity).
pub const MAX_PROMPT_UTF16: usize = 120_000;

/// Maximum allowed title length in UTF-16 code units.
pub const MAX_TITLE_UTF16: usize = 200;

/// Maximum allowed identifier / clientRequestId / header / path length in UTF-16 code units.
pub const MAX_ID_UTF16: usize = 256;

/// Maximum allowed webhook signature prefix length in UTF-16 code units.
pub const MAX_SIGNATURE_PREFIX_UTF16: usize = 64;

/// Minimum allowed interval cadence in milliseconds (1 minute).
pub use crate::scheduled_tasks::MIN_INTERVAL_MS;

/// Allowed webhook delivery replay age window in minutes.
pub const MIN_DELIVERY_AGE_MINUTES: u32 = 1;
pub const MAX_DELIVERY_AGE_MINUTES: u32 = 1_440;

/// Allowed webhook dedupe coalescing window in seconds.
pub const MIN_COALESCE_WINDOW_SECONDS: u32 = 10;
pub const MAX_COALESCE_WINDOW_SECONDS: u32 = 3_600;

/// Maximum number of webhook filters per task.
pub const MAX_WEBHOOK_FILTERS: usize = 16;

/// Maximum number of values in a single webhook `in` filter.
pub const MAX_WEBHOOK_FILTER_IN_VALUES: usize = 64;

/// Maximum concurrent Pen 2 peer RPCs during a `scheduler.status` fan-out.
pub const MAX_FANOUT_CONCURRENCY: usize = 8;

/// Maximum remote peers included in a single `scheduler.status` fan-out.
pub const MAX_FANOUT_REMOTES: usize = 32;

/// Overall wall-clock budget for Pen 2 fan-out so dead or slow peers never stall callers.
pub const FANOUT_TOTAL_BUDGET: Duration = Duration::from_secs(5);

/// Cap providers serialized per host entry to keep responses compact.
pub const MAX_PROVIDERS_PER_HOST: usize = 16;

pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

pub fn deserialize_present_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// Notification policy for scheduled task run outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationPolicy {
    AllRuns,
    FailedRunsOnly,
    ImportantUpdates,
}

/// Supported schedule trigger kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleTriggerKind {
    Interval,
    FixedTime,
    Webhook,
}

/// HMAC signature verification configuration for webhook triggers (GOAT 1 parity).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookSignatureInput {
    pub header: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_set: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
    /// `hmac` (default), `github`, `slack` or `standard_webhooks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
}

impl std::fmt::Debug for WebhookSignatureInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookSignatureInput")
            .field("header", &self.header)
            .field("prefix", &self.prefix)
            .field("encoding", &self.encoding)
            .field("required", &self.required)
            .field("secret_set", &self.secret_set)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field("secret_ref", &self.secret_ref)
            .field("scheme", &self.scheme)
            .finish()
    }
}

/// Deduplication / coalescing configuration for webhook triggers (GOAT 1 parity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookDedupeInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coalesce_window_seconds: Option<u32>,
}

/// Predicate operators supported by webhook payload filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WebhookFilterOp {
    Equals,
    NotEquals,
    StartsWith,
    In,
    Exists,
}

/// Single JSON-path filter predicate for webhook triggers (GOAT 1 parity).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookFilterInput {
    pub path: String,
    pub op: WebhookFilterOp,
    #[serde(
        default,
        deserialize_with = "deserialize_present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub value: Option<Value>,
}

/// Natural-language semantic filter of a webhook trigger (B-06).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SemanticFilterInput {
    pub instruction: String,
    /// 0..=1; default [crate::scheduled_tasks::webhook_routing::DEFAULT_MIN_CONFIDENCE].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_confidence: Option<f64>,
}

impl SemanticFilterInput {
    pub fn to_stored(&self) -> crate::scheduled_tasks::StoredSemanticFilter {
        crate::scheduled_tasks::StoredSemanticFilter {
            instruction: self.instruction.clone(),
            min_confidence: self
                .min_confidence
                .unwrap_or(crate::scheduled_tasks::webhook_routing::DEFAULT_MIN_CONFIDENCE),
        }
    }
}

/// Delivery mode of a webhook trigger (B-06): `run` starts a turn, `post` posts the rendered
/// template without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookDeliveryModeInput {
    Run,
    Post,
}

impl WebhookDeliveryModeInput {
    pub fn to_stored(self) -> crate::scheduled_tasks::StoredWebhookDeliveryMode {
        match self {
            Self::Run => crate::scheduled_tasks::StoredWebhookDeliveryMode::Run,
            Self::Post => crate::scheduled_tasks::StoredWebhookDeliveryMode::Post,
        }
    }
}

/// Trigger configuration accepted by `schedule.create` and `schedule.update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleTriggerInput {
    #[serde(rename = "type")]
    pub kind: ScheduleTriggerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_of_day: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub weekdays: Option<Option<Vec<u8>>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub signature: Option<Option<WebhookSignatureInput>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_delivery_age_minutes: Option<Option<u32>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub dedupe: Option<Option<WebhookDedupeInput>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub filters: Option<Option<Vec<WebhookFilterInput>>>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub allow_checks_without_pull_request: Option<Option<bool>>,
    /// `true`: store the next request as a sample without a run, then switch off.
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub capture_mode: Option<Option<bool>>,
    /// Natural-language LLM event classifier run after `filters` (B-06).
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub semantic_filter: Option<Option<SemanticFilterInput>>,
    /// `run` (default) or `post` (0-LLM post of the rendered template) (B-06).
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub delivery_mode: Option<Option<WebhookDeliveryModeInput>>,
}

impl ScheduleTriggerInput {
    /// Whether any B-06 routing field is present (`null` counts: it clears).
    pub fn has_routing_fields(&self) -> bool {
        self.semantic_filter.is_some() || self.delivery_mode.is_some()
    }

    /// A webhook trigger that only changes the routing: on `schedule.update` it leaves the stored
    /// trigger (signature, age, dedupe, filters) as it is instead of replacing it, so an omitted
    /// `signature` is never read as "clear the signature".
    pub fn is_routing_only(&self) -> bool {
        self.kind == ScheduleTriggerKind::Webhook
            && self.has_routing_fields()
            && self.every_ms.is_none()
            && self.time_of_day.is_none()
            && self.weekdays.is_none()
            && self.signature.is_none()
            && self.max_delivery_age_minutes.is_none()
            && self.dedupe.is_none()
            && self.filters.is_none()
            && self.allow_checks_without_pull_request.is_none()
            && self.capture_mode.is_none()
    }

    fn sets_webhook_options(&self) -> bool {
        self.signature.as_ref().is_some_and(Option::is_some)
            || self
                .max_delivery_age_minutes
                .as_ref()
                .is_some_and(Option::is_some)
            || self.dedupe.as_ref().is_some_and(Option::is_some)
            || self.filters.as_ref().is_some_and(Option::is_some)
            || self
                .allow_checks_without_pull_request
                .as_ref()
                .is_some_and(Option::is_some)
            || self.semantic_filter.as_ref().is_some_and(Option::is_some)
            || self.delivery_mode.as_ref().is_some_and(Option::is_some)
    }
}

/// `schedule.create` (`goat_schedule_create`) MCP arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleCreateArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub prompt: String,
    pub schedule: ScheduleTriggerInput,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_policy: Option<NotificationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_to_current_thread: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    /// Optional 0-token shell pre-check command (requires full-access runtime mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_script: Option<String>,
    /// Optional timeout (ms) for `gate_script` (`100..=120_000`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_timeout_ms: Option<u64>,
    /// The machine whose scheduled tasks these are (a peer's node id or name); omit for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl ScheduleCreateArgs {
    /// Returns an error message if `gate_script` is set while `mode` is not `FullAccess`.
    pub fn check_gate_script_mode(
        &self,
        mode: &goat2_contracts::RuntimeMode,
    ) -> Result<(), &'static str> {
        if self.gate_script.is_some() && !matches!(mode, goat2_contracts::RuntimeMode::FullAccess) {
            return Err("gateScript requires full-access runtime mode");
        }
        Ok(())
    }

    /// [Self::check_gate_script_mode] for the creator's mode (none = approval-required), as a
    /// schedule write refusal.
    pub fn require_gate_script_mode(
        &self,
        creator_mode: Option<&goat2_contracts::RuntimeMode>,
    ) -> Result<(), crate::scheduled_tasks::ScheduleError> {
        self.check_gate_script_mode(
            creator_mode.unwrap_or(&goat2_contracts::RuntimeMode::ApprovalRequired),
        )
        .map_err(|msg| crate::scheduled_tasks::ScheduleError::PermissionDenied(msg.to_owned()))
    }
}

/// `schedule.list` (`goat_schedule_list`) MCP arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleListArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// The machine whose scheduled tasks these are (a peer's node id or name); omit for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `schedule.update` (`goat_schedule_update`) MCP arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleUpdateArgs {
    pub scheduled_task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleTriggerInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_policy: Option<NotificationPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_to_current_thread: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    /// Optional 0-token pre-check command (`null` clears; requires full-access when set).
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub gate_script: Option<Option<String>>,
    /// Optional timeout (ms) for `gate_script` (`null` resets to default).
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub gate_timeout_ms: Option<Option<u64>>,
    /// The machine whose scheduled tasks these are (a peer's node id or name); omit for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl ScheduleUpdateArgs {
    /// Whether this update changes what, when, or how the task executes (centralized across
    /// MCP pipeline, dispatch, and host-core privilege-ceiling gates).
    pub fn mutates_execution(&self) -> bool {
        self.prompt.is_some()
            || self.schedule.is_some()
            || self.bind_to_current_thread.is_some()
            // B-14: a fresh session per run changes how it runs, either way.
            || self.fresh_session.is_some()
            || self.enabled == Some(true)
            || self.gate_script.is_some()
            || self.gate_timeout_ms.is_some()
    }

    /// Returns an error message if setting/modifying a non-null `gate_script` outside `FullAccess`.
    pub fn check_gate_script_mode(
        &self,
        mode: &goat2_contracts::RuntimeMode,
    ) -> Result<(), &'static str> {
        if matches!(self.gate_script, Some(Some(_)))
            && !matches!(mode, goat2_contracts::RuntimeMode::FullAccess)
        {
            return Err("gateScript requires full-access runtime mode");
        }
        Ok(())
    }
}

/// `schedule.delete` (`goat_schedule_delete`) MCP arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleDeleteArgs {
    pub scheduled_task_id: String,
    /// The machine whose scheduled tasks these are (a peer's node id or name); omit for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `schedule.run` (`goat_schedule_run`) MCP arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleRunArgs {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
}

/// `schedule.delivery_list` (`goat_schedule_delivery_list`) MCP arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleDeliveryListArgs {
    pub scheduled_task_id: String,
    /// The machine whose scheduled tasks these are (a peer's node id or name); omit for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// `scheduler.status` (`goat_scheduler_status`) MCP arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchedulerStatusArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<bool>,
    /// The machine whose scheduled tasks these are (a peer's node id or name); omit for this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// A sample webhook request for `schedule.test_filter` (B-06).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookSampleInput {
    /// A JSON string is sent as the raw body; any other JSON value is sent serialized.
    #[serde(default)]
    pub body: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// `schedule.test_filter` (`goat_schedule_test_filter`) MCP arguments (B-06): dry-run a webhook
/// task's filters, semantic classifier and template against a sample. Fields given here override
/// the saved task's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleTestFilterArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<WebhookFilterInput>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_filter: Option<SemanticFilterInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<WebhookDeliveryModeInput>,
    pub sample: WebhookSampleInput,
    /// The signature header the gateway scrubs from the sample, as for a live delivery; default:
    /// the saved task's `signature.header`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_header: Option<String>,
    /// Call the semantic classifier (one model call). Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluate_semantic_filter: Option<bool>,
}

/// Maximum UTF-16 length of a sample header value or query string.
pub const MAX_SAMPLE_TEXT_UTF16: usize = 8_192;

fn validate_semantic_filter(field: &str, filter: &SemanticFilterInput) -> Result<(), String> {
    let instruction = filter.instruction.trim();
    if instruction.is_empty() {
        return Err(format!("{field}.instruction must not be empty"));
    }
    let max = crate::scheduled_tasks::webhook_routing::MAX_SEMANTIC_INSTRUCTION_CHARS;
    if instruction.chars().count() > max {
        return Err(format!(
            "{field}.instruction must be at most {max} characters"
        ));
    }
    if let Some(min) = filter.min_confidence
        && (!min.is_finite() || !(0.0..=1.0).contains(&min))
    {
        return Err(format!(
            "{field}.minConfidence must be a number from 0 to 1"
        ));
    }
    Ok(())
}

/// Pure pre-reservation validation for `schedule.test_filter`.
pub fn validate_test_filter(args: &ScheduleTestFilterArgs) -> Result<(), String> {
    match args.scheduled_task_id.as_deref() {
        Some(id) => validate_nonblank_bounded("scheduledTaskId", id, MAX_ID_UTF16)?,
        None if args.prompt.is_none() => {
            return Err("scheduledTaskId or prompt is required".into());
        }
        None => {}
    }
    if let Some(prompt) = args.prompt.as_deref() {
        validate_prompt(prompt)?;
    }
    if let Some(filters) = args.filters.as_ref() {
        if filters.len() > MAX_WEBHOOK_FILTERS {
            return Err(format!(
                "filters must contain at most {MAX_WEBHOOK_FILTERS} filters"
            ));
        }
        for (index, filter) in filters.iter().enumerate() {
            validate_webhook_filter(index, filter)?;
        }
    }
    if let Some(filter) = args.semantic_filter.as_ref() {
        validate_semantic_filter("semanticFilter", filter)?;
    }
    if let Some(header) = args.signature_header.as_deref() {
        validate_nonblank_bounded("signatureHeader", header, MAX_ID_UTF16)?;
    }
    let body_bytes = match &args.sample.body {
        Value::String(raw) => raw.len(),
        other => other.to_string().len(),
    };
    let max_body = crate::scheduled_tasks::webhook_dry_run::MAX_SAMPLE_BODY_BYTES;
    if body_bytes > max_body {
        return Err(format!("sample.body must be at most {max_body} bytes"));
    }
    if let Some(headers) = args.sample.headers.as_ref() {
        let max_headers = crate::scheduled_tasks::webhook_dry_run::MAX_SAMPLE_HEADERS;
        if headers.len() > max_headers {
            return Err(format!(
                "sample.headers must have at most {max_headers} entries"
            ));
        }
        for (name, value) in headers {
            validate_nonblank_bounded("sample.headers name", name, MAX_ID_UTF16)?;
            if value.encode_utf16().count() > MAX_SAMPLE_TEXT_UTF16
                || value.chars().any(char::is_control)
            {
                return Err(format!(
                    "sample.headers[{name}] must be at most {MAX_SAMPLE_TEXT_UTF16} UTF-16 code units without control characters"
                ));
            }
        }
    }
    if let Some(query) = args.sample.query.as_deref()
        && (query.encode_utf16().count() > MAX_SAMPLE_TEXT_UTF16
            || query.chars().any(char::is_control))
    {
        return Err(format!(
            "sample.query must be at most {MAX_SAMPLE_TEXT_UTF16} UTF-16 code units without control characters"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- validation

pub fn validate_nonblank_bounded(field: &str, raw: &str, max_utf16: usize) -> Result<(), String> {
    if raw.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if raw.encode_utf16().count() > max_utf16 {
        return Err(format!(
            "{field} must be at most {max_utf16} UTF-16 code units"
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(format!("{field} must not contain control characters"));
    }
    Ok(())
}

pub fn validate_prompt(prompt: &str) -> Result<(), String> {
    if prompt.trim().is_empty() {
        return Err("prompt must not be empty".into());
    }
    if prompt.encode_utf16().count() > MAX_PROMPT_UTF16 {
        return Err(format!(
            "prompt must be at most {MAX_PROMPT_UTF16} UTF-16 code units"
        ));
    }
    Ok(())
}

pub fn validate_title(title: &str) -> Result<(), String> {
    validate_nonblank_bounded("title", title, MAX_TITLE_UTF16)
}

pub fn validate_client_request_id(id: &str) -> Result<(), String> {
    validate_nonblank_bounded("clientRequestId", id, MAX_ID_UTF16)
}

pub fn validate_time_of_day(raw: &str) -> Result<(), String> {
    let bytes = raw.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return Err("schedule.timeOfDay must use 24-hour HH:MM format (00:00..=23:59)".into());
    }
    let hour = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
    let minute = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
    if hour > 23 || minute > 59 {
        return Err("schedule.timeOfDay must be a valid 24-hour time (00:00..=23:59)".into());
    }
    Ok(())
}

pub fn is_scalar_json(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

pub fn validate_webhook_filter(index: usize, filter: &WebhookFilterInput) -> Result<(), String> {
    validate_nonblank_bounded(
        &format!("schedule.filters[{index}].path"),
        &filter.path,
        MAX_ID_UTF16,
    )?;
    match filter.op {
        WebhookFilterOp::Equals | WebhookFilterOp::NotEquals => match filter.value.as_ref() {
            Some(v) if is_scalar_json(v) => Ok(()),
            Some(_) => Err(format!(
                "schedule.filters[{index}].value must be a scalar JSON value"
            )),
            None => Err(format!(
                "schedule.filters[{index}].value is required for equals/notEquals"
            )),
        },
        WebhookFilterOp::StartsWith => match filter.value.as_ref() {
            Some(Value::String(s)) if !s.is_empty() => Ok(()),
            _ => Err(format!(
                "schedule.filters[{index}].value must be a non-empty string for startsWith"
            )),
        },
        WebhookFilterOp::In => {
            let Some(Value::Array(values)) = filter.value.as_ref() else {
                return Err(format!(
                    "schedule.filters[{index}].value must be a non-empty array for op \"in\""
                ));
            };
            if values.is_empty() || values.len() > MAX_WEBHOOK_FILTER_IN_VALUES {
                return Err(format!(
                    "schedule.filters[{index}].value must contain between 1 and {MAX_WEBHOOK_FILTER_IN_VALUES} items"
                ));
            }
            for item in values {
                let Some(s) = item.as_str() else {
                    return Err(format!(
                        "schedule.filters[{index}].value items for op \"in\" must be non-empty strings"
                    ));
                };
                if s.is_empty() || s.trim() != s || s.contains(',') {
                    return Err(format!(
                        "schedule.filters[{index}].value items for op \"in\" must be non-empty without commas or surrounding whitespace"
                    ));
                }
            }
            Ok(())
        }
        WebhookFilterOp::Exists => match filter.value.as_ref() {
            None | Some(Value::Bool(_)) => Ok(()),
            Some(_) => Err(format!(
                "schedule.filters[{index}].value must be omitted or a boolean for op \"exists\""
            )),
        },
    }
}

/// Validate a `ScheduleTriggerInput` across `interval`, `fixed_time`, and `webhook` kinds.
pub fn validate_trigger(trigger: &ScheduleTriggerInput) -> Result<(), String> {
    match trigger.kind {
        ScheduleTriggerKind::Interval => {
            let Some(every_ms) = trigger.every_ms else {
                return Err(
                    "schedule.everyMs is required when schedule.type is \"interval\"".into(),
                );
            };
            if every_ms < MIN_INTERVAL_MS {
                return Err(format!(
                    "schedule.everyMs must be at least {MIN_INTERVAL_MS} (1 minute)"
                ));
            }
            if trigger.time_of_day.is_some()
                || trigger.weekdays.as_ref().is_some_and(Option::is_some)
            {
                return Err(
                    "schedule.timeOfDay and schedule.weekdays are only valid for fixed_time schedules"
                        .into(),
                );
            }
            if trigger.sets_webhook_options() {
                return Err("webhook options are only valid for webhook schedules".into());
            }
            Ok(())
        }
        ScheduleTriggerKind::FixedTime => {
            if trigger.every_ms.is_some() {
                return Err("schedule.everyMs is only valid for interval schedules".into());
            }
            if trigger.sets_webhook_options() {
                return Err("webhook options are only valid for webhook schedules".into());
            }
            let Some(time_of_day) = trigger.time_of_day.as_deref() else {
                return Err(
                    "schedule.timeOfDay is required when schedule.type is \"fixed_time\"".into(),
                );
            };
            validate_time_of_day(time_of_day)?;
            if let Some(Some(weekdays)) = trigger.weekdays.as_ref() {
                if weekdays.is_empty() {
                    return Err("schedule.weekdays must not be empty when specified".into());
                }
                let mut seen: u8 = 0;
                for &day in weekdays {
                    if day > 6 {
                        return Err(
                            "schedule.weekdays entries must be between 0 (Sunday) and 6 (Saturday)"
                                .into(),
                        );
                    }
                    let bit = 1u8 << day;
                    if seen & bit != 0 {
                        return Err("schedule.weekdays must not contain duplicate days".into());
                    }
                    seen |= bit;
                }
            }
            Ok(())
        }
        ScheduleTriggerKind::Webhook => {
            if trigger.every_ms.is_some()
                || trigger.time_of_day.is_some()
                || trigger.weekdays.as_ref().is_some_and(Option::is_some)
            {
                return Err(
                    "schedule.everyMs, timeOfDay, and weekdays are not valid for webhook schedules"
                        .into(),
                );
            }
            if let Some(Some(sig)) = trigger.signature.as_ref() {
                validate_nonblank_bounded("schedule.signature.header", &sig.header, MAX_ID_UTF16)?;
                if let Some(prefix) = sig.prefix.as_deref() {
                    if prefix.encode_utf16().count() > MAX_SIGNATURE_PREFIX_UTF16 {
                        return Err(format!(
                            "schedule.signature.prefix must be at most {MAX_SIGNATURE_PREFIX_UTF16} UTF-16 code units"
                        ));
                    }
                    if prefix.chars().any(char::is_control) {
                        return Err(
                            "schedule.signature.prefix must not contain control characters".into(),
                        );
                    }
                }
                if let Some(encoding) = sig.encoding.as_deref()
                    && !matches!(encoding, "hex" | "base64")
                {
                    return Err("schedule.signature.encoding must be \"hex\" or \"base64\"".into());
                }
                if let Some(scheme) = sig.scheme.as_deref()
                    && !crate::scheduled_tasks::WEBHOOK_SIGNATURE_SCHEMES.contains(&scheme)
                {
                    return Err(
                        "schedule.signature.scheme must be \"hmac\", \"github\", \"slack\" or \"standard_webhooks\"".into(),
                    );
                }
                if sig
                    .secret
                    .as_deref()
                    .is_some_and(|v| v.encode_utf16().count() > 1024)
                {
                    return Err(
                        "schedule.signature.secret must be at most 1024 UTF-16 code units".into(),
                    );
                }
                if sig.secret.is_some() && sig.secret_ref.is_some() {
                    return Err(
                        "schedule.signature cannot specify both secret and secretRef".into(),
                    );
                }
                if let Some(secret_ref) = sig.secret_ref.as_deref() {
                    validate_nonblank_bounded(
                        "schedule.signature.secretRef",
                        secret_ref,
                        MAX_ID_UTF16,
                    )?;
                }
            }
            if let Some(Some(age)) = trigger.max_delivery_age_minutes
                && !(MIN_DELIVERY_AGE_MINUTES..=MAX_DELIVERY_AGE_MINUTES).contains(&age)
            {
                return Err(format!(
                    "schedule.maxDeliveryAgeMinutes must be between {MIN_DELIVERY_AGE_MINUTES} and {MAX_DELIVERY_AGE_MINUTES}"
                ));
            }
            if let Some(Some(dedupe)) = trigger.dedupe.as_ref() {
                if let Some(replay_key) = dedupe.replay_key.as_deref() {
                    validate_nonblank_bounded(
                        "schedule.dedupe.replayKey",
                        replay_key,
                        MAX_ID_UTF16,
                    )?;
                }
                if let Some(coalesce_key) = dedupe.coalesce_key.as_deref() {
                    validate_nonblank_bounded(
                        "schedule.dedupe.coalesceKey",
                        coalesce_key,
                        MAX_ID_UTF16,
                    )?;
                }
                if let Some(window) = dedupe.coalesce_window_seconds
                    && !(MIN_COALESCE_WINDOW_SECONDS..=MAX_COALESCE_WINDOW_SECONDS)
                        .contains(&window)
                {
                    return Err(format!(
                        "schedule.dedupe.coalesceWindowSeconds must be between {MIN_COALESCE_WINDOW_SECONDS} and {MAX_COALESCE_WINDOW_SECONDS}"
                    ));
                }
            }
            if let Some(Some(filters)) = trigger.filters.as_ref() {
                if filters.len() > MAX_WEBHOOK_FILTERS {
                    return Err(format!(
                        "schedule.filters must contain at most {MAX_WEBHOOK_FILTERS} filters"
                    ));
                }
                for (index, filter) in filters.iter().enumerate() {
                    validate_webhook_filter(index, filter)?;
                }
            }
            if let Some(Some(filter)) = trigger.semantic_filter.as_ref() {
                validate_semantic_filter("schedule.semanticFilter", filter)?;
            }
            Ok(())
        }
    }
}

/// Pure pre-reservation validation for `schedule.create`.
pub fn validate_create(args: &ScheduleCreateArgs) -> Result<(), String> {
    if let Some(project_id) = args.project_id.as_deref() {
        validate_nonblank_bounded("projectId", project_id, MAX_ID_UTF16)?;
    }
    validate_prompt(&args.prompt)?;
    validate_trigger(&args.schedule)?;
    if let Some(title) = args.title.as_deref() {
        validate_title(title)?;
    }
    if let Some(client_request_id) = args.client_request_id.as_deref() {
        validate_client_request_id(client_request_id)?;
    }
    if let Some(script) = args.gate_script.as_deref() {
        crate::scheduled_tasks::edit::normalize_gate_script(Some(script.to_owned()))
            .map_err(|e| e.to_string())?;
    }
    if let Some(timeout) = args.gate_timeout_ms {
        crate::scheduled_tasks::edit::normalize_gate_timeout_ms(Some(timeout))
            .map_err(|e| e.to_string())?;
    }
    if args.notification_policy == Some(NotificationPolicy::ImportantUpdates)
        && args.bind_to_current_thread == Some(false)
    {
        return Err(
            "notificationPolicy \"important_updates\" cannot be combined with bindToCurrentThread: false"
                .into(),
        );
    }
    Ok(())
}

/// Pure pre-reservation validation for `schedule.list`.
pub fn validate_list(args: &ScheduleListArgs) -> Result<(), String> {
    if let Some(project_id) = args.project_id.as_deref() {
        validate_nonblank_bounded("projectId", project_id, MAX_ID_UTF16)?;
    }
    Ok(())
}

/// Pure pre-reservation validation for `schedule.update`.
pub fn validate_update(args: &ScheduleUpdateArgs) -> Result<(), String> {
    validate_nonblank_bounded("scheduledTaskId", &args.scheduled_task_id, MAX_ID_UTF16)?;
    if let Some(prompt) = args.prompt.as_deref() {
        validate_prompt(prompt)?;
    }
    if let Some(title) = args.title.as_ref().and_then(|t| t.as_deref()) {
        validate_title(title)?;
    }
    if let Some(schedule) = args.schedule.as_ref() {
        validate_trigger(schedule)?;
    }
    if let Some(client_request_id) = args.client_request_id.as_deref() {
        validate_client_request_id(client_request_id)?;
    }
    if let Some(script) = args.gate_script.as_ref().and_then(|s| s.as_deref()) {
        crate::scheduled_tasks::edit::normalize_gate_script(Some(script.to_owned()))
            .map_err(|e| e.to_string())?;
    }
    if let Some(Some(timeout)) = args.gate_timeout_ms {
        crate::scheduled_tasks::edit::normalize_gate_timeout_ms(Some(timeout))
            .map_err(|e| e.to_string())?;
    }
    if args.notification_policy == Some(NotificationPolicy::ImportantUpdates)
        && args.bind_to_current_thread == Some(false)
    {
        return Err(
            "notificationPolicy \"important_updates\" cannot be combined with bindToCurrentThread: false"
                .into(),
        );
    }
    Ok(())
}

/// Pure pre-reservation validation for `schedule.delete`.
pub fn validate_delete(args: &ScheduleDeleteArgs) -> Result<(), String> {
    validate_nonblank_bounded("scheduledTaskId", &args.scheduled_task_id, MAX_ID_UTF16)
}

/// Pure pre-reservation validation for `schedule.run`.
pub fn validate_run(args: &ScheduleRunArgs) -> Result<(), String> {
    validate_nonblank_bounded("taskId", &args.task_id, MAX_ID_UTF16)?;
    if let Some(client_request_id) = args.client_request_id.as_deref() {
        validate_client_request_id(client_request_id)?;
    }
    Ok(())
}

/// Pure pre-reservation validation for `schedule.delivery_list`.
pub fn validate_delivery_list(args: &ScheduleDeliveryListArgs) -> Result<(), String> {
    validate_nonblank_bounded("scheduledTaskId", &args.scheduled_task_id, MAX_ID_UTF16)
}
