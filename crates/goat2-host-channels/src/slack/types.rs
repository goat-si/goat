//! Public types, error definitions, secret-key naming, and error redaction for Slack channels.

use std::sync::LazyLock;

use goat2_contracts::{
    BotId, InputSource, ReplyAddress, RuntimeMode, SlackAuthMode, SlackBotBinding,
    SlackChannelScope, SlackConnectionStatus, SlackLeaseState,
};
use regex::Regex;

use crate::secrets::store::StoreError;

use super::auth::{SlackAuthDenyReason, SlackAuthStoreError, SlackBotBindingError};
use super::config_store::SlackConfigStoreError;
use super::dedup::{DedupMatchKind, SlackDedupError};
use super::lease::LeaseError;
use super::outbox::OutboxError;

/// Secret store key for a Slack connection's App-Level Token (`xapp-...`).
pub fn app_token_secret_name(connection_id: &str) -> String {
    format!("slack-{connection_id}-app-token")
}

/// Secret store key for a Slack connection's Bot User OAuth Token (`xoxb-...`).
pub fn bot_token_secret_name(connection_id: &str) -> String {
    format!("slack-{connection_id}-bot-token")
}

/// Secret store key for a Slack connection's user token (`xoxp-...`, search opt-in only).
pub fn user_token_secret_name(connection_id: &str) -> String {
    format!("slack-{connection_id}-user-token")
}

/// Secret store key for a Slack connection's Signing Secret.
pub fn signing_secret_name(connection_id: &str) -> String {
    format!("slack-{connection_id}-signing-secret")
}

static SLACK_APP_TOKEN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bxapp-[A-Za-z0-9-]{10,}").expect("slack app token regex compiles")
});

/// Redacts Slack tokens (`xoxb-`, `xapp-`, `xoxp-`, etc.), generic credentials via
/// `goat2-secret-redaction`, and any explicit connection secret values so credentials never
/// persist into `last_error` or SQLite outbox rows.
pub fn redact_slack_error(raw: &str, extra_secrets: &[&str]) -> String {
    let replacement = goat2_secret_redaction::replacement();
    let without_exact =
        goat2_secret_redaction::redact_exact_needles(raw, extra_secrets, replacement);
    let without_app_tokens = SLACK_APP_TOKEN_RE.replace_all(&without_exact, replacement);
    goat2_secret_redaction::redact_text(&without_app_tokens)
}

/// Write-only credential update payload supplied when configuring a Slack connection.
///
/// Omitted fields preserve existing secrets; `clear_credentials: true` removes all stored secrets
/// for the connection before applying any newly provided values.
#[derive(Clone, Default)]
pub struct SlackCredentialsUpdate {
    pub app_token: Option<String>,
    pub bot_token: Option<String>,
    pub signing_secret: Option<String>,
    /// `xoxp-` user token for the search opt-in.
    pub user_token: Option<String>,
    pub clear_user_token: bool,
    pub clear_credentials: bool,
}

impl std::fmt::Debug for SlackCredentialsUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackCredentialsUpdate")
            .field("has_app_token", &self.app_token.is_some())
            .field("has_bot_token", &self.bot_token.is_some())
            .field("has_signing_secret", &self.signing_secret.is_some())
            .field("has_user_token", &self.user_token.is_some())
            .field("clear_user_token", &self.clear_user_token)
            .field("clear_credentials", &self.clear_credentials)
            .finish()
    }
}

/// Tokens for one Socket Mode bridge start. [`std::fmt::Debug`] never prints them.
#[derive(Clone)]
pub struct SlackSocketCredentials {
    pub app_token: String,
    pub bot_token: String,
}

impl std::fmt::Debug for SlackSocketCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SlackSocketCredentials(<redacted>)")
    }
}

/// Configuration request for creating or updating a Slack connection.
#[derive(Debug, Clone, Default)]
pub struct SlackConfigureRequest {
    pub connection_id: String,
    pub enabled: bool,
    pub credentials: Option<SlackCredentialsUpdate>,
    pub team_id: Option<String>,
    pub bot_user_id: Option<String>,
    pub auth_mode: Option<SlackAuthMode>,
    pub unlinked_runtime_mode_ceiling: Option<RuntimeMode>,
    pub channel_scope: Option<SlackChannelScope>,
    pub allowed_channel_ids: Option<Vec<String>>,
    pub bot_bindings: Option<Vec<SlackBotBinding>>,
    /// None keeps the saved Slack tool opt-ins.
    pub tool_opt_ins: Option<goat2_contracts::SlackToolOptIns>,
}

/// Normalized inbound Slack message envelope delivered by the Socket Mode bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackInboundEvent {
    pub connection_id: String,
    pub holder_machine_id: String,
    pub lease_seq: u64,
    pub event_id: Option<String>,
    pub client_msg_id: Option<String>,
    pub team_id: String,
    pub team_name: Option<String>,
    pub channel_id: String,
    pub channel_name: Option<String>,
    /// Explicit DM flag derived from Slack's `surface === "dm"` / `channel_type === "im"`.
    pub is_direct_message: bool,
    pub user_id: String,
    pub user_name: Option<String>,
    /// Slack `bot_id` of the message author, when a bot or app posted it.
    pub bot_id: Option<String>,
    /// Slack `app_id` of the message author, when an app posted it.
    pub app_id: Option<String>,
    pub thread_ts: Option<String>,
    pub message_ts: String,
    pub reply_broadcast: bool,
    pub text: String,
    pub requested_runtime_mode: Option<RuntimeMode>,
}

/// Validated, deduplicated, and authorized Slack input ready to enter a GOAT thread mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedSlackInput {
    pub connection_id: String,
    pub input_source: InputSource,
    pub text: String,
    pub goat_account_id: Option<String>,
    pub linked: bool,
    pub effective_runtime_mode: RuntimeMode,
    pub bound_bot_id: Option<BotId>,
    /// Keys the host records with [`super::SlackChannelManager::commit_admitted`] once the input is on disk.
    pub dedup_keys: SlackDedupKeys,
}

/// Inbound dedup keys of one admitted Slack message: recorded only after the host committed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackDedupKeys {
    pub connection_id: String,
    pub event_id: Option<String>,
    pub client_msg_id: Option<String>,
    /// `team_id:channel_id:message_ts`.
    pub message_key: Option<String>,
}

/// Outcome of ingesting one inbound Slack event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackIngestOutcome {
    Accepted(Box<AcceptedSlackInput>),
    AccountLinked {
        goat_account_id: String,
        slack_user_id: String,
        reply_address: ReplyAddress,
    },
    LinkCodeRejected {
        reply_address: ReplyAddress,
    },
    Duplicate {
        matched_by: DedupMatchKind,
    },
    Denied {
        reason: SlackAuthDenyReason,
    },
    RejectedStaleLease {
        error: LeaseError,
    },
    /// The bot's own message (its user, any `bot_id`, or any `app_id`) echoed back: ignored, and
    /// nothing is recorded.
    OwnMessage,
}

/// Verified Slack workspace and bot identity returned by [`SlackTokenVerifier::verify`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSlackIdentity {
    pub team_id: String,
    pub bot_user_id: String,
    pub team_name: Option<String>,
}

/// Alias matching channel-level error reporting for [`SlackTokenVerifier`].
pub type SlackChannelError = SlackManagerError;

/// Pluggable Slack token verification hook (e.g. `auth.test` + `apps.connections.open`).
pub trait SlackTokenVerifier: Send + Sync {
    fn verify(
        &self,
        app_token: &str,
        bot_token: &str,
    ) -> Result<VerifiedSlackIdentity, SlackChannelError>;
}

/// Outcome of renewing a Slack Socket Mode control lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackLeaseRenewOutcome {
    Renewed(SlackLeaseState),
    Lost {
        shutdown_sidecar: bool,
        reason: String,
    },
}

/// Delivery callback outcome passed to [`super::SlackChannelManager::flush_outbox`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackDeliveryResult {
    Delivered {
        slack_message_ts: String,
    },
    RetryableError {
        message: String,
        retry_after_ms: Option<u64>,
    },
    PermanentError {
        code: String,
        message: String,
    },
    /// The send may have reached Slack (timeout or dropped connection after the request left):
    /// recorded as ambiguous and never sent again.
    Ambiguous {
        message: String,
    },
}

/// Non-secret readiness check report returned by [`super::SlackChannelManager::test_ping`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackPingReport {
    pub connection_id: String,
    pub ready: bool,
    pub status: SlackConnectionStatus,
    pub has_app_token: bool,
    pub has_bot_token: bool,
    pub has_signing_secret: bool,
    pub lease_active: bool,
    pub lease_seq: Option<u64>,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SlackManagerError {
    #[error("invalid slack connection_id: {0}")]
    InvalidConnectionId(String),
    #[error("slack connection not found: {0}")]
    ConnectionNotFound(String),
    #[error("slack connection is disabled: {0}")]
    ConnectionDisabled(String),
    #[error("missing required slack credentials for {connection_id}: {missing}")]
    MissingCredentials {
        connection_id: String,
        missing: &'static str,
    },
    #[error("invalid slack token: {0}")]
    InvalidToken(String),
    #[error("invalid slack tool opt-ins: {0}")]
    InvalidToolOptIns(String),
    #[error("slack workspace mismatch: expected {expected}, verified {actual}")]
    WorkspaceMismatch { expected: String, actual: String },
    #[error(transparent)]
    BotBinding(#[from] SlackBotBindingError),
    #[error(transparent)]
    Lease(#[from] LeaseError),
    #[error(transparent)]
    Dedup(#[from] SlackDedupError),
    #[error(transparent)]
    Outbox(#[from] OutboxError),
    #[error(transparent)]
    AuthStore(#[from] SlackAuthStoreError),
    #[error(transparent)]
    ConfigStore(#[from] SlackConfigStoreError),
    #[error("secret store error ({0})")]
    SecretStore(&'static str),
    #[error("{0}")]
    EgressSecretHeld(String),
}

impl From<StoreError> for SlackManagerError {
    fn from(err: StoreError) -> Self {
        Self::SecretStore(err.kind())
    }
}
