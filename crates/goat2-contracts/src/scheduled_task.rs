//! Wire contracts for scheduled task management over the host WebSocket RPC surface.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

mod webhook_routing;
pub use webhook_routing::*;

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

/// How a signed webhook proves its sender: the signature or token a routine verifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskWebhookScheme {
    /// HMAC-SHA256 over the raw body in `header` (with `prefix` and `encoding`), no timestamp.
    Hmac,
    /// GitHub `X-Hub-Signature-256: sha256=<hex>`.
    Github,
    /// Slack `X-Slack-Signature` + `X-Slack-Request-Timestamp`.
    Slack,
    /// Standard Webhooks / Svix: `webhook-id`, `webhook-timestamp`, `webhook-signature`
    /// (or the `svix-*` names) and a `whsec_` base64 secret.
    StandardWebhooks,
    /// Stripe `Stripe-Signature: t=<unix seconds>,v1=<hex>`: HMAC-SHA256 over `<t>.<raw body>`.
    Stripe,
    /// Linear `Linear-Signature: <hex>`: HMAC-SHA256 over the raw body.
    Linear,
    /// GitLab `X-Gitlab-Token`: the secret itself, compared in constant time.
    GitlabToken,
    /// Vercel `x-vercel-signature: <hex>`: HMAC-SHA1 over the raw body.
    VercelSha1,
}

/// Webhook signature verification metadata. `scheme` and `secret` are write-only: a host reads
/// them on create and update and never sends them back (the view carries `webhookAuth`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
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
    /// Write-only: a view leaves it out (older clients refuse it there) and carries `webhookAuth`. Omitted: `hmac`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scheme: Option<ScheduledTaskWebhookScheme>,
    /// Write-only signing secret (`whsec_...` for `standard_webhooks`). Omitted: keep the stored one.
    #[serde(default, skip_serializing)]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 1024))]
    pub secret: Option<String>,
}

impl std::fmt::Debug for ScheduledTaskWebhookSignature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScheduledTaskWebhookSignature")
            .field("header", &self.header)
            .field("prefix", &self.prefix)
            .field("encoding", &self.encoding)
            .field("required", &self.required)
            .field("secret_set", &self.secret_set)
            .field("secret_ref", &self.secret_ref)
            .field("scheme", &self.scheme)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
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
    /// Omitted: `latest`. Views leave `latest` out, because older clients refuse a field they do not know here.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScheduledTaskWebhookCoalesceMode")]
    pub coalesce_mode: Option<ScheduledTaskWebhookCoalesceMode>,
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
    /// The text contains `value`.
    Contains,
    /// The text does not contain `value`; for a `[]` path, no item does.
    NotContains,
    /// [Self::Contains] without regard to letter case.
    ContainsIgnoreCase,
    /// The text matches `value`, a pattern in Rust `regex` syntax (linear time, no lookaround or backreferences).
    Regex,
}

/// Most characters of a `regex` filter pattern.
pub const WEBHOOK_FILTER_REGEX_MAX_CHARS: usize = 256;

/// Single JSON-path filter predicate for webhook triggers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(extend("allOf" = [
    {"if": {"properties": {"op": {"enum": ["contains", "notContains", "containsIgnoreCase", "regex"]}}},
     "then": {"required": ["value"], "properties": {"value": {"type": "string", "minLength": 1}}}},
    {"if": {"properties": {"op": {"const": "regex"}}}, "then": {"properties": {"value": {"maxLength": 256}}}}
]))]
pub struct ScheduledTaskWebhookFilter {
    #[schemars(length(min = 1, max = 256))]
    pub path: String,
    pub op: ScheduledTaskWebhookFilterOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "unknown")]
    pub value: Option<serde_json::Value>,
}

impl ScheduledTaskWebhookFilter {
    /// Checks the value of a text or regex operator. The host checks the other operators when it saves a routine.
    pub fn validate(&self) -> Result<(), &'static str> {
        use ScheduledTaskWebhookFilterOp as Op;
        if !matches!(
            self.op,
            Op::Contains | Op::NotContains | Op::ContainsIgnoreCase | Op::Regex
        ) {
            return Ok(());
        }
        match &self.value {
            Some(serde_json::Value::String(text)) if !text.is_empty() => {
                if self.op == Op::Regex && text.chars().count() > WEBHOOK_FILTER_REGEX_MAX_CHARS {
                    return Err("a regex filter pattern must be at most 256 characters");
                }
                Ok(())
            }
            _ => Err(
                "a contains, notContains, containsIgnoreCase or regex filter needs a non-empty text value",
            ),
        }
    }
}

impl<'de> Deserialize<'de> for ScheduledTaskWebhookFilter {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            path: String,
            op: ScheduledTaskWebhookFilterOp,
            #[serde(default)]
            value: Option<serde_json::Value>,
        }
        let Raw { path, op, value } = Raw::deserialize(deserializer)?;
        let filter = Self { path, op, value };
        filter.validate().map_err(serde::de::Error::custom)?;
        Ok(filter)
    }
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
        /// Write-only: `true` stores the next request as a sample without running (0 LLM),
        /// then turns itself off. The view reports it as `captureMode`.
        #[serde(default, skip_serializing)]
        #[ts(optional)]
        capture_mode: Option<bool>,
        /// Checked by a model after `filters`. On update: omitted keeps the stored one, null removes it. Written
        /// here and read from the view's `semanticFilter`: older clients refuse a schedule field they do not know.
        #[serde(
            default,
            deserialize_with = "crate::serde_util::present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        semantic_filter: Option<Option<ScheduledTaskSemanticFilter>>,
        /// `run` or `post` (to the bound thread). On update: omitted keeps the stored one, null means `run`.
        /// Read from the view's `deliveryMode`.
        #[serde(
            default,
            deserialize_with = "crate::serde_util::present_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        delivery_mode: Option<Option<ScheduledTaskWebhookDeliveryMode>>,
        /// What `post` renders instead of the prompt. On update: omitted keeps the stored one, null goes back to
        /// the prompt. Read from the view's `postTemplate`.
        #[serde(
            default,
            deserialize_with = "present_post_template",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 120_000))]
        post_template: Option<Option<String>>,
    },
    /// Runs when an event happens in a connected app (email, chat, repository, sidecar,
    /// connector). The event reaches the prompt only inside a nonce-delimited untrusted frame.
    AppEvent {
        provider: crate::AppEventProvider,
        /// The connection the event comes from: a chat connection, a gateway webhook endpoint
        /// (email, GitHub push), a sidecar slot or a connector id. See `list_app_event_catalog`.
        #[schemars(length(min = 1, max = 256))]
        connection_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 256))]
        account_id: Option<String>,
        /// Event type, such as `message`, `app_mention`, `pull_request` or `*` for every type.
        #[schemars(length(min = 1, max = 128))]
        event_type: String,
        #[serde(default)]
        config: crate::AppEventSourceConfig,
        /// JSON-path filters over the event payload (`body.<path>`), all must match.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(max = 16))]
        filters: Option<Vec<ScheduledTaskWebhookFilter>>,
        /// Collect events for this many seconds into one run (at most 20 events). Omitted or 0:
        /// run per event.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(range(min = 0, max = 3600))]
        coalesce_window_seconds: Option<u32>,
        /// Keep one chat per source conversation instead of one per run.
        #[serde(default)]
        same_conversation: bool,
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

pub(crate) fn present_post_template<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<String>>, D::Error> {
    let text = Option::<String>::deserialize(d)?;
    if text
        .as_deref()
        .is_some_and(|t| t.is_empty() || t.chars().count() > 120_000)
    {
        return Err(serde::de::Error::custom(
            "postTemplate must be 1 to 120000 characters",
        ));
    }
    Ok(Some(text))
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
    /// Webhook routines: `url_token` (no signature: the URL token in the path, a Bearer token or
    /// `X-Webhook-Secret`), `hmac`, `github`, `slack` or `standard_webhooks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub webhook_auth: Option<String>,
    /// Webhook routines: the path on this host that receives requests, `/v1/hooks/<id>/<token>`
    /// (prepend this host's address). Carries the URL token, so only the owner's clients get it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub webhook_path: Option<String>,
    /// Webhook routines: the next request is stored as a sample without a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capture_mode: Option<bool>,
    /// When the routine starts (RFC 3339); absent without a start. Before it only a manual run starts one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub starts_at: Option<String>,
    /// When the routine ends (RFC 3339); absent without an end. It then turns itself off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expires_at: Option<String>,
    /// Webhook routines: the semantic filter in effect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub semantic_filter: Option<ScheduledTaskSemanticFilter>,
    /// Webhook routines: absent means `run`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery_mode: Option<ScheduledTaskWebhookDeliveryMode>,
    /// Webhook routines: what `post` renders instead of the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub post_template: Option<String>,
    /// Webhook routines: until when (RFC 3339) the signing secret or URL token before the last rotation still
    /// works; absent when only the current one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub previous_secret_grace_until: Option<String>,
    /// Webhook routines: whether a relay takes requests for this routine from the internet now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub public_route_active: Option<bool>,
    /// Webhook routines: the state of the public route, `closed`, `active`, `held` (the serving machine is moving)
    /// or `offline` (no relay connection). Open set. Never an address or a token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub public_route_status: Option<String>,
}

/// A recorded webhook request of a routine. The request fields (`query`, `headers`, `body`,
/// `bodyTruncated`, `renderedPrompt`) come only when one delivery is asked for; credential
/// headers and query values are redacted and the body is cut at 64 KiB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskWebhookDelivery {
    pub id: String,
    pub task_id: String,
    pub received_at: String,
    pub method: String,
    pub content_type: Option<String>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub body_bytes: u64,
    /// `pending`, `accepted`, `dispatch_failed`, `filtered`, `captured`, ... (open set).
    pub outcome: String,
    pub signature_verified: bool,
    pub pending_window: Option<bool>,
    pub firing_accepted: Option<bool>,
    pub missing_fields: Vec<String>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub body_truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rendered_prompt: Option<String>,
    /// Why a filter held the request back. Never quotes the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub filter_reason: Option<String>,
    /// The ingress refused the request (signature, age, size, rate) before the routine saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ingress_rejected: Option<bool>,
    /// The HTTP status the sender got.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(range(min = 100, max = 599))]
    pub http_status: Option<u16>,
    /// The recorded request this one replays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replay_of_delivery_id: Option<String>,
}

/// What a routine's gate script decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GateScriptOutcome {
    /// The routine would run.
    Proceed,
    /// Nothing to do: the routine would not run.
    Skip,
    /// The script did not work: the routine would fail.
    Failed,
}

/// Result of `test_gate_script`. The routine did not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateScriptTest {
    pub outcome: GateScriptOutcome,
    /// What the script printed, without secrets, when the routine would run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output: Option<String>,
    /// Why the routine would not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    pub duration_ms: u32,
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

/// Outcome of `rotate_scheduled_task_webhook_token`: the signed webhook routine with its new signing
/// secret in place (its URL token unchanged).
///
/// `webhook_secret_once` carries the new plaintext signing secret only in the live reply to the
/// request that minted it. The host never stores it: the routine keeps a digest, and the
/// clientRequestId receipt keeps this result with `webhook_secret_once: None` and
/// `secret_already_revealed: true`, so a retry, a duplicate request or a crash recovery answers
/// without the secret and never mints a second one.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RotateWebhookTokenResult {
    pub task: ScheduledTaskView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub webhook_secret_once: Option<String>,
    pub secret_already_revealed: bool,
    /// Until when (RFC 3339) the previous secret still works; absent when it stopped at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub grace_until: Option<String>,
}

impl RotateWebhookTokenResult {
    /// The same result without the one-time secret, as receipts and repeats keep it.
    pub fn scrubbed(&self) -> Self {
        Self {
            task: self.task.clone(),
            webhook_secret_once: None,
            secret_already_revealed: true,
            grace_until: self.grace_until.clone(),
        }
    }
}

impl std::fmt::Debug for RotateWebhookTokenResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RotateWebhookTokenResult")
            .field("task", &self.task.scheduled_task_id)
            .field(
                "webhook_secret_once",
                &self.webhook_secret_once.as_ref().map(|_| "<redacted>"),
            )
            .field("secret_already_revealed", &self.secret_already_revealed)
            .field("grace_until", &self.grace_until)
            .finish()
    }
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
